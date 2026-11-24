use chrono::{DateTime, Utc};
use git2::{DiffFormat, DiffOptions, Oid, Repository, Sort};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::{collections::HashMap, path::PathBuf};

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
    pub precomputed_item: ListItem<'static>,
}

#[derive(Clone)]
pub struct FileChange {
    pub path: String,
    pub diff: String,
}

pub enum GitCommand {
    FetchFiles(Oid),
    Reload,
}

pub enum GitResponse {
    FilesLoaded(Oid, Vec<FileChange>),
    DiffsLoaded(Oid, Vec<FileChange>),
    NewCommitsAppended(Vec<CachedCommit>, usize),
    NotAGitRepository,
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
                    GitCommand::Reload => worker.reload(),
                }
            }
        });

        GitManager {
            tx: tx_to_worker,
            rx: rx_from_worker,
        }
    }
}

struct GitWorker {
    repo: Option<Repository>,
    tx: Sender<GitResponse>,
    walked_oids: Vec<Oid>,
    child_counts: HashMap<Oid, usize>,
    active_tracks: Vec<Oid>,
    history_fully_read: bool,
    total_repo_commits: usize,
    is_git_repo: bool,
}

impl GitWorker {
    fn new(tx: Sender<GitResponse>) -> Self {
        let repo = Repository::discover(".").ok();
        let is_git_repo = repo.is_some();
        
        let mut worker = GitWorker {
            repo,
            tx,
            walked_oids: Vec::new(),
            child_counts: HashMap::new(),
            active_tracks: Vec::new(),
            history_fully_read: false,
            total_repo_commits: 0,
            is_git_repo,
        };
        
        // Send NotAGitRepository immediately if not a git repo
        if !is_git_repo {
            let _ = worker.tx.send(GitResponse::NotAGitRepository);
            return worker;
        }
        
        worker.initialize_topology();
        worker.load_next_chunk();
        worker
    }

    fn initialize_topology(&mut self) {
        if !self.is_git_repo {
            return;
        }
        let Some(ref repo) = self.repo else {
            return;
        };
        let Ok(mut revwalk) = repo.revwalk() else {
            return;
        };
        let _ = revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME);
        if revwalk.push_head().is_err() {
            return;
        }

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

    fn reload(&mut self) {
        let repo = Repository::discover(".").ok();
        let is_git_repo = repo.is_some();
        
        // Send NotAGitRepository if we just discovered it's not a git repo
        if !is_git_repo && self.is_git_repo {
            self.is_git_repo = false;
            self.repo = repo;
            self.walked_oids.clear();
            self.child_counts.clear();
            self.active_tracks.clear();
            self.history_fully_read = false;
            self.total_repo_commits = 0;
            let _ = self.tx.send(GitResponse::NotAGitRepository);
            return;
        }
        
        self.is_git_repo = is_git_repo;
        self.repo = repo;
        self.walked_oids.clear();
        self.child_counts.clear();
        self.active_tracks.clear();
        self.history_fully_read = false;
        self.total_repo_commits = 0;
        self.initialize_topology();
        self.load_next_chunk();
    }

    fn load_next_chunk(&mut self) {
        if self.history_fully_read || !self.is_git_repo {
            return;
        }

        let repo = self.repo.as_ref().unwrap();
        let end = std::cmp::min(self.walked_oids.len(), self.walked_oids.len()); // Read matching sets cleanly

        let mut next_chunk = Vec::new();
        let chunk_slice = &self.walked_oids[next_chunk.len()..end];

        for &id in chunk_slice {
            let Ok(commit) = repo.find_commit(id) else {
                continue;
            };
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
                    graph_str.push_str(if is_merge { "* " } else { "* " }); // Replaced non-standard dot with plain clean characters
                } else {
                    graph_str.push_str("| ");
                }
            }

            let author = commit.author().name().unwrap_or("Unknown").to_string();
            let date = DateTime::<Utc>::from_timestamp(commit.time().seconds(), 0)
                .map(|timestamp| timestamp.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "Unknown".to_string());
            let message = commit.summary().unwrap_or("No message").to_string();

            // Fix: Clean display string formatting ensures ratatui layout cells stay uniform
            let display_line = format!(
                "{} [{}] {}",
                graph_str,
                id.to_string()[..7].to_string(),
                message
            );

            let style = Style::default().fg(BRANCH_COLORS[color_idx]);
            let precomputed_item = ListItem::new(Line::from(Span::styled(display_line, style)));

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

        self.history_fully_read = true;
        let _ = self.tx.send(GitResponse::NewCommitsAppended(
            next_chunk,
            self.total_repo_commits,
        ));
    }

    fn fetch_files(&mut self, oid: Oid) {
        let Some(repo) = self.repo.as_ref() else {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, Vec::new()));
            return;
        };
        let Ok(commit) = repo.find_commit(oid) else {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, Vec::new()));
            return;
        };
        let Some(parent_tree) = commit.parent(0).ok().and_then(|parent| parent.tree().ok()) else {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, Vec::new()));
            return;
        };
        let Ok(tree) = commit.tree() else {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, Vec::new()));
            return;
        };
        let Ok(diff) = repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), None) else {
            let _ = self.tx.send(GitResponse::FilesLoaded(oid, Vec::new()));
            return;
        };

        let paths: Vec<String> = diff
            .deltas()
            .filter_map(|delta| {
                delta
                    .new_file()
                    .path()
                    .or_else(|| delta.old_file().path())
                    .map(|path| path.display().to_string())
            })
            .collect();
        let files = paths
            .iter()
            .map(|path| FileChange {
                path: path.clone(),
                diff: "Loading diff...".to_string(),
            })
            .collect::<Vec<_>>();
        let _ = self.tx.send(GitResponse::FilesLoaded(oid, files.clone()));

        let repo_path = repo.path().to_path_buf();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let diffs = load_file_diffs(repo_path, oid, paths);
            let _ = tx.send(GitResponse::DiffsLoaded(oid, diffs));
        });
    }
}

fn load_file_diffs(repo_path: PathBuf, oid: Oid, paths: Vec<String>) -> Vec<FileChange> {
    let Ok(repo) = Repository::open(repo_path) else {
        return paths
            .into_iter()
            .map(|path| FileChange {
                path,
                diff: "Unable to load diff".to_string(),
            })
            .collect();
    };
    let Ok(commit) = repo.find_commit(oid) else {
        return Vec::new();
    };
    let Some(parent_tree) = commit.parent(0).ok().and_then(|parent| parent.tree().ok()) else {
        return Vec::new();
    };
    let Ok(tree) = commit.tree() else {
        return Vec::new();
    };

    paths
        .into_iter()
        .map(|path| {
            let mut patch = String::new();
            let mut options = DiffOptions::new();
            options.pathspec(&path);
            let diff = repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), Some(&mut options));
            let is_binary = diff
                .as_ref()
                .ok()
                .and_then(|diff| diff.get_delta(0))
                .map(|delta| delta.new_file().is_binary() || delta.old_file().is_binary())
                .unwrap_or(false);

            if !is_binary {
                if let Ok(diff) = diff {
                    let _ = diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
                        match line.origin() {
                            '+' | '-' | ' ' | '=' | '>' | '<' => patch.push(line.origin()),
                            _ => {}
                        }
                        patch.push_str(std::str::from_utf8(line.content()).unwrap_or(""));
                        true
                    });
                }
            }
            if is_binary || patch.is_empty() {
                patch = "File is not human readable".to_string();
            }
            FileChange { path, diff: patch }
        })
        .collect()
}
