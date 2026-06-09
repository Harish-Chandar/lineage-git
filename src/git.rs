use git2::{Commit, Oid, Repository, Revwalk, Sort};
use std::collections::HashSet;

pub struct GitCommitData {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub graph_visual: String,
    pub is_merge_or_branch: bool,
    pub id: Oid,
}

pub struct GitBackend {
    repo: Repository,
}

impl GitBackend {
    pub fn open() -> Result<Self, git2::Error> {
        // Discovers and opens a git repo starting from the current directory
        let repo = Repository::discover(".")?;
        Ok(GitBackend { repo })
    }

    pub fn get_history(&self) -> Result<Vec<GitCommitData>, git2::Error> {
        let mut revwalk = self.repo.revwalk()?;
        // Sort by topology so parents come after children, matching graph flows
        revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        
        if revwalk.push_head().is_err() {
            // If HEAD doesn't exist (e.g., an empty repo), return empty history
            return Ok(vec![]);
        }

        // Track seen OIDs to detect branch junctions and merge points
        let mut history = Vec::new();
        let mut child_counts = std::collections::HashMap::new();
        let mut walked_commits = Vec::new();

        // First pass: gather commits and calculate topological structure
        for oid_result in revwalk {
            let oid = oid_result?;
            if let Ok(commit) = self.repo.find_commit(oid) {
                for parent_id in commit.parent_ids() {
                    *child_counts.entry(parent_id).or_insert(0) += 1;
                }
                walked_commits.push(commit);
            }
        }

        // Active vertical columns in our graph visualization
        let mut active_tracks: Vec<Oid> = Vec::new();

        // Second pass: generate the visual graph tracks dynamically
        for commit in walked_commits {
            let id = commit.id();
            let parent_count = commit.parent_count();
            let is_branch_point = child_counts.get(&id).cloned().unwrap_or(0) > 1;
            let is_merge = parent_count > 1;

            // Update columns: replace this commit with its first parent, append others
            let mut current_track_idx = active_tracks.iter().position(|&x| x == id);
            
            if current_track_idx.is_none() && active_tracks.is_empty() {
                active_tracks.push(id);
                current_track_idx = Some(0);
            }

            let idx = current_track_idx.unwrap_or(active_tracks.len());
            if idx < active_tracks.len() {
                if parent_count > 0 {
                    active_tracks[idx] = commit.parent_id(0).unwrap();
                } else {
                    active_tracks.remove(idx);
                }
            } else if parent_count > 0 {
                active_tracks.push(commit.parent_id(0).unwrap());
            }

            // Inject extra parents (for merges) into the track list
            for p_idx in 1..parent_count {
                let p_id = commit.parent_id(p_idx).unwrap();
                if !active_tracks.contains(&p_id) {
                    active_tracks.push(p_id);
                }
            }

            // Build the string representation for this line
            let mut graph_str = String::new();
            for i in 0..=idx {
                if i == idx {
                    graph_str.push_str(if is_merge { "● (Merge)" } else { "● " });
                } else {
                    graph_str.push_str("│  ");
                }
            }

            let author = commit.author().name().unwrap_or("Unknown").to_string();
            let time = commit.time();
            let date = format!("{}", time.seconds()); // Simplistic epoch format for layout stability
            let message = commit.summary().unwrap_or("No message").to_string();
            let short_hash = id.to_string()[..7].to_string();

            history.push(GitCommitData {
                hash: short_hash,
                author,
                date,
                message: format!("{}{}", graph_str, message),
                graph_visual: format!("{} {}", graph_str, message),
                is_merge_or_branch: is_merge || is_branch_point,
                id,
            });
        }

        Ok(history)
    }

    /// Dynamically fetches the list of files modified in a specific commit by diffing against its parent
    pub fn get_files_changed(&self, commit_id: Oid) -> Result<Vec<String>, git2::Error> {
        let mut files = Vec::new();
        let commit = self.repo.find_commit(commit_id)?;
        let tree = commit.tree()?;

        if commit.parent_count() > 0 {
            let parent = commit.parent(0)?;
            let parent_tree = parent.tree()?;
            let diff = self.repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), None)?;
            
            diff.foreach(
                &mut |delta, _| {
                    if let Some(path) = delta.new_file().path() {
                        files.push(format!("> {}  [*]", path.display()));
                    }
                    true
                },
                None, None, None,
            )?;
        } else {
            // First commit in the repository (no parent)
            tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
                if let Some(name) = entry.name() {
                    files.push(format!("> {}{}  [+]", root, name));
                }
                0
            })?;
        }

        Ok(files)
    }
}
