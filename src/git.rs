use git2::{Oid, Repository, Sort};
use std::collections::HashMap;

pub struct GitCommitData {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub graph_visual: String,
    pub is_merge_or_branch: bool,
    pub id: Oid,
    pub track_color_idx: usize, // Used by UI to give distinct colors to distinct branches
}

pub struct GitBackend {
    repo: Repository,
    cached_history: Vec<GitCommitData>,
}

impl GitBackend {
    pub fn open() -> Result<Self, git2::Error> {
        let repo = Repository::discover(".")?;
        let mut backend = GitBackend { repo, cached_history: Vec::new() };
        backend.refresh_cache()?;
        Ok(backend)
    }

    /// Pre-calculates and caches the entire topography ONCE at startup or checkout.
    fn refresh_cache(&mut self) -> Result<(), git2::Error> {
        let mut revwalk = self.repo.revwalk()?;
        revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        
        if revwalk.push_head().is_err() {
            return Ok(());
        }

        let mut child_counts = HashMap::new();
        let mut walked_commits = Vec::new();

        for oid_result in revwalk {
            let oid = oid_result?;
            if let Ok(commit) = self.repo.find_commit(oid) {
                for parent_id in commit.parent_ids() {
                    *child_counts.entry(parent_id).or_insert(0) += 1;
                }
                walked_commits.push(commit);
            }
        }

        let mut active_tracks: Vec<Oid> = Vec::new();
        let mut history = Vec::new();

        for commit in walked_commits {
            let id = commit.id();
            let parent_count = commit.parent_count();
            let is_branch_point = child_counts.get(&id).cloned().unwrap_or(0) > 1;
            let is_merge = parent_count > 1;

            let mut current_track_idx = active_tracks.iter().position(|&x| x == id);
            if current_track_idx.is_none() && active_tracks.is_empty() {
                active_tracks.push(id);
                current_track_idx = Some(0);
            }

            let idx = current_track_idx.unwrap_or(active_tracks.len());
            
            // Assign a color index based on the track's vertical column position
            let track_color_idx = idx % 6; 

            if idx < active_tracks.len() {
                if parent_count > 0 {
                    active_tracks[idx] = commit.parent_id(0).unwrap();
                } else {
                    active_tracks.remove(idx);
                }
            } else if parent_count > 0 {
                active_tracks.push(commit.parent_id(0).unwrap());
            }

            for p_idx in 1..parent_count {
                let p_id = commit.parent_id(p_idx).unwrap();
                if !active_tracks.contains(&p_id) {
                    active_tracks.push(p_id);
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

            history.push(GitCommitData {
                hash: id.to_string()[..7].to_string(),
                author,
                date,
                message: message.clone(),
                graph_visual: format!("{}{}", graph_str, message),
                is_merge_or_branch: is_merge || is_branch_point,
                id,
                track_color_idx,
            });
        }

        self.cached_history = history;
        Ok(())
    }

    /// Lazy windowing: Serves pre-calculated nodes out of memory seamlessly
    pub fn get_windowed_nodes(&self, start_idx: usize, limit: usize, macro_mode: bool) -> Vec<&GitCommitData> {
        self.cached_history
            .iter()
            .filter(|n| !macro_mode || n.is_merge_or_branch)
            .skip(start_idx)
            .take(limit)
            .collect()
        // Anything outside of this range remains completely untouched and unloaded by UI rendering
    }

    pub fn total_count(&self, macro_mode: bool) -> usize {
        self.cached_history
            .iter()
            .filter(|n| !macro_mode || n.is_merge_or_branch)
            .count()
    }

    pub fn get_files_changed(&self, commit_id: Oid) -> Result<Vec<String>, git2::Error> {
        let mut files = Vec::new();
        let commit = self.repo.find_commit(commit_id)?;
        if commit.parent_count() > 0 {
            let parent_tree = commit.parent(0)?.tree()?;
            let diff = self.repo.diff_tree_to_tree(Some(&parent_tree), Some(&commit.tree()?), None)?;
            diff.foreach(&mut |delta, _| {
                if let Some(path) = delta.new_file().path() {
                    files.push(format!("> {}  [*]", path.display()));
                }
                true
            }, None, None, None)?;
        }
        Ok(files)
    }
}
