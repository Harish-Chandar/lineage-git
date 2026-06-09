use git2::{Oid, Repository, Sort};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

// Distinct styles mapped out-of-band for rendering optimization
const BRANCH_COLORS: [Color; 6] = [
    Color::Cyan,
    Color::Green,
    Color::Magenta,
    Color::Yellow,
    Color::LightRed,
    Color::Blue,
];

#[derive(Clone)]
pub struct CachedCommit {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub is_merge_or_branch: bool,
    pub id: Oid,
    // Pre-allocated TUI text element to prevent allocation inside the render loop
    pub precomputed_item: ListItem<'static>, 
}

/// Commands passing from TUI thread to Git Background Worker Thread
pub enum GitCommand {
    FetchFiles(Oid),
    LoadMoreCommits,
}

/// Events returning from Git Worker Thread back to UI Thread
pub enum GitResponse {
    FilesLoaded(Oid, Vec<String>),
    NewCommitsAppended(Vec<CachedCommit>, usize), // (new chunks, total potential count)
}

pub struct GitManager {
    pub tx: Sender<GitCommand>,
    pub rx: Receiver<GitResponse>,
}

impl GitManager {
    pub fn spawn() -> Self {
        let (tx_to_worker, rx_from_ui) = mpsc::channel::<GitCommand>();
        let (tx_to_ui, rx_from_worker) = mpsc::channel::<GitResponse>();

        thread::spawn(move || {
            let mut worker = GitWorker::new(tx_to_ui);
            while let Ok(cmd) = rx_from_ui.recv() {
                match cmd {
                    GitCommand::FetchFiles(oid) => worker.fetch_files(oid),
                    GitCommand::LoadMoreCommits => worker.load_next_chunk(),
                }
            }
        });

        GitManager { tx: tx_to_worker, rx: rx_from_worker }
    }
}

struct GitWorker {
    repo: Option<Repository>,
    tx: Sender<GitResponse>,
    walked_oids: Vec<Oid>,
    child_counts: HashMap<Oid, usize>,
    active_tracks: Vec<Oid>,
    diff_cache: HashMap<Oid, Vec<String>>,
    history_fully_read: bool,
    total_repo_commits: usize,
}

impl GitWorker {
    fn new(tx: Sender<GitResponse>) -> Self {
        let mut worker = GitWorker {
            repo: Repository::discover(".").ok(),
            tx,
            walked_oids: Vec::new(),
            child_counts: HashMap::new(),
            active_tracks: Vec::new(),
            diff_cache: HashMap::new(),
            history_fully_read: false,
            total_repo_commits: 0,
        };
        worker.initialize_topology();
        worker.load_next_chunk(); // Seed the initial 500-commit pool immediately
        worker
    }

    /// Run a lightweight pass to map out the topological skeleton index structure
    fn initialize_topology(&mut self) {
        let Some(ref repo) = self.repo else { return; };
        let Ok(mut revwalk) = repo.revwalk() else { return; };
        let _ = revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME);
        if revwalk.push_head().is_err() { return; }

        for oid_res in revwalk {
            if let Ok(oid) = oid_res {
                self.walked_oids.push(oid);
                if let Ok(commit) = repo.find_commit(oid) {
                    for parent_id in commit.parent_ids() {
                        *self.child_counts.entry(parent_id).or_insert(0) += 1;
                    }
                }
            }
        }
        self.total_repo_commits = self.walked_oids.len();
    }

    /// Optimization 4: Lazy Chunk Loading (500 entries processed per window trigger)
    fn load_next_chunk(&mut self) {
        if self.history_fully_read || self.repo.is_none() { return; }
        
        let repo = self.repo.as_ref().unwrap();
        let start = self.active_tracks.len();
        let end = std::cmp::min(start + 500, self.walked_oids.len());
        
        if start >= self.walked_oids.len() {
            self.history_fully_read = true;
            return;
        }

        let mut next_chunk = Vec::new();
        let chunk_slice = &self.walked_oids[start..end];

        for &id in chunk_slice {
            let Ok(commit) = repo.find_commit(id) else { continue; };
            let parent_count = commit.parent_count();
            let is_branch_point = self.child_counts.get(&id).cloned().unwrap_or(0) > 1;
            let is_merge = parent_count > 1;

            let mut current_track_idx = self.active_tracks.iter().position(|&x| x == id);
            if current_track_idx.is_none() && self.active_tracks.is_empty() {
                self.active_tracks.push(id);
                current_track_idx = Some(0);
            }

            let idx = current_track_idx.unwrap_or(self.active_tracks.len());
            let color_idx = idx % 6;

            if idx < self.active_tracks.len() {
                if parent_count > 0 {
                    self.active_tracks[idx] = commit.parent_id(0).unwrap();
                } else {
                    self.active_tracks.remove(idx);
                }
            } else if parent_count > 0 {
                self.active_tracks.push(commit.parent_id(0).unwrap());
            }

            for p_idx in 1..parent_count {
                let p_id = commit.parent_id(p_idx).unwrap();
                if !self.active_tracks.contains(&p_id) {
                    self.active_tracks.push(p_id);
                }
            }

            let mut graph_str = String::new();
            for i in 0..=idx {
                if i == idx {
                    graph_str.push_str(if is_merge { "● (Merge)" } else { "● " });
                } else {
                    graph_str.push_str("│  ");
                }
            }

            let author = commit.author().name().unwrap_or("Unknown").to_string();
            let date = format!("{}", commit.time().seconds());
            let message = commit.summary().unwrap_or("No message").to_string();
            let graph_visual = format!("{}{}", graph_str, message);

            // Optimization 2: Pre-compute Text Layouts static allocations
            let style = Style::default().fg(BRANCH_COLORS[color_idx]);
            let span = Span::styled(graph_visual.clone(), style);
            let precomputed_item = ListItem::new(Line::from(span));

            next_chunk.push(CachedCommit {
                hash: id.to_string()[..7].to_string(),
                author,
                date,
                message,
                is_merge_or_branch: is_merge || is_branch_point,
                id,
                precomputed_item,
            });
        }

        // Trick: allocate elements to match static lifespan tracking requirements
        let _ = self.tx.send(GitResponse::NewCommitsAppended(next_chunk, self.total_repo_commits));
    }

    /// Optimization 3: Least-Recently used / In-memory Hash Mapping for Diff Operations
    fn fetch_files(&mut self, oid: Oid) {
        if let Some(cached_files) = self.diff_cache.get(&oid) {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, cached_files.clone()));
            return;
        }

        let mut files = Vec::new();
        if let Some(ref repo) = self.repo {
            if let Ok(commit) = repo.find_commit(oid) {
                if commit.parent_count() > 0 {
                    if let Ok(parent_tree) = commit.parent(0).and_then(|p| p.tree()) {
                        if let Ok(tree) = commit.tree() {
                            if let Ok(diff) = repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), None) {
                                let _ = diff.foreach(&mut |delta, _| {
                                    if let Some(path) = delta.new_file().path() {
                                        files.push(format!("> {}  [*]", path.display()));
                                    }
                                    true
                                }, None, None, None);
                            }
                        }
                    }
                }
            }
        }

        self.diff_cache.insert(oid, files.clone());
        let _ = self.tx.send(GitResponse::FilesLoaded(oid, files));
    }
}
