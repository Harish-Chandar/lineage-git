# Technical Structure

## Overview

`lineage` is a Rust terminal user interface for browsing a repository's commit
history. It discovers the Git repository in the current directory, builds a
topological history, renders a colored commit graph, and displays details and
changed files for the selected commit.

The application is a single binary with two source modules:

```text
.
├── Cargo.toml
├── Cargo.lock
├── src/
│   ├── main.rs
│   └── git.rs
└── target/                  # generated build artifacts
```

## Runtime Architecture

The program has two cooperating layers:

```text
Terminal input
      │
      ▼
  App in main.rs ────────► ratatui rendering
      │
      │ GitCommand channel
      ▼
 GitManager / GitWorker in git.rs
      │
      ├── git2 repository discovery and revision walking
      └── GitResponse channel
                │
                ▼
       App background-event consumption
```

### UI and application state (`src/main.rs`)

`main.rs` initializes the terminal in raw mode and an alternate screen, then
creates an `App` and enters the event loop. Each loop iteration:

1. Consumes any responses received from the Git worker.
2. Draws the commit list and the two detail panes.
3. Polls for keyboard input.

`App` stores the UI state and presentation caches:

- Current zoom level (`Micro` or `Macro`).
- Selected list position and a window offset for the visible commit range.
- Loaded `CachedCommit` values and the repository commit count.
- Pending numeric navigation prefix.
- Cached file lists keyed by Git object ID.
- The file request currently being loaded.
- An optional system clipboard context.

The left pane renders commits. The upper-right pane renders commit metadata,
and the lower-right pane renders files changed relative to the first parent.

### Git integration (`src/git.rs`)

`GitManager` exposes a command sender and response receiver to the UI. Its
constructor starts a worker thread containing a `GitWorker`, so repository
operations do not run directly inside the terminal rendering loop.

The worker owns:

- An optional `git2::Repository` discovered from the current directory.
- A topologically and time-sorted list of commit IDs.
- Parent-to-child counts used to identify branch points.
- Active graph tracks used to assign branch colors and construct display lines.
- A per-commit changed-file cache.
- History loading state and the total repository commit count.

Commands currently supported are:

- `FetchFiles(Oid)`: calculate or retrieve the changed files for a commit.
- `LoadMoreCommits`: request additional history loading.

Responses currently supported are:

- `FilesLoaded(Oid, Vec<String>)`
- `NewCommitsAppended(Vec<CachedCommit>, usize)`

## Commit Processing

When the worker starts, it discovers the repository and calls
`initialize_topology`. This performs a `git2` revision walk from `HEAD` using
topological and time sorting. It records every reachable commit and counts
how many child commits point to each parent.

`load_next_chunk` converts commits into `CachedCommit` values. A commit is
marked as a graph-significant node when it is a merge commit or a branch point.
Each value also contains a precomputed `ratatui::ListItem`, allowing the UI to
render the existing styled line without rebuilding it on every frame.

The UI supports two views:

- **Micro**: displays all loaded commits.
- **Macro**: displays only merge and branch-point commits.

The visible list is limited to a 100-item window. Cursor movement adjusts the
window offset to keep the selected item within that range.

## File Diff Processing

When selection changes, `App::update_selected_context` sends a `FetchFiles`
command for the selected commit if its files are not already cached.

The worker compares the selected commit's tree with the first parent's tree
using `git2::Repository::diff_tree_to_tree`. It records the new path for each
diff entry and sends the result back to the UI. Root commits have no parent
tree, so they produce an empty file list.

## Input Controls

| Key | Action |
| --- | --- |
| `q` | Quit |
| `j` / Down | Move down |
| `k` / Up | Move up |
| Digits followed by `j` or `k` | Move by a numeric step |
| `g`, then `g` | Jump to the top |
| `G` | Jump to the bottom |
| `z` | Toggle Micro/Macro view |
| `r` | Refresh repository history |
| `h` / `l` | Move between the commit tree, affected files, and diff views |
| Enter | Copy the selected short commit hash |

## Dependencies

Dependencies are declared in `Cargo.toml`:

- `crossterm`: terminal modes, input events, and screen control.
- `ratatui`: terminal layout, widgets, styling, and stateful list rendering.
- `git2`: repository discovery, revision walking, commit metadata, and diffs.
- `copypasta`: copying the selected commit hash to the system clipboard.

The release profile enables link-time optimization, uses one code-generation
unit, and aborts on panic to favor a small optimized binary.

## Current Implementation Notes

- The Git worker performs the initial history load during startup.
- `LoadMoreCommits` exists in the command protocol, but the current loader
  marks history as fully read after its first load; incremental loading is not
  currently active.
- Repository discovery failure is represented by `None`; in that state the UI
  remains active but has no commits to display.
- File diffs use only the first parent of a merge commit.
- Git dates are displayed in `YYYY-MM-DD` form using the commit timestamp in
  UTC.
- Pressing `r` reloads repository history and clears the UI caches.
- From the home view, `l` opens the affected-files and diff view. In that view,
  `j` and `k` select files, then scroll the selected unified diff. `h` moves
  back through those panes and returns to the home view.
- File paths are sent to the UI before their patches are ready. Unified diffs
  are generated on a separate worker thread and replace the loading placeholder
  asynchronously.
- The worker thread is stopped when its command receiver is dropped during
  application shutdown.
