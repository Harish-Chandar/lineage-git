# Technical Structure

## Overview

`lineage` is a Rust terminal user interface for browsing a repository's commit
history. It discovers the Git repository in the current directory, builds a
topological history, renders a colored commit graph, and displays details and
changed files for the selected commit.

The application is a single binary with three source modules:

```text
.
├── Cargo.toml
├── Cargo.lock
├── src/
│   ├── main.rs     # App state, event loop, input handling
│   ├── git.rs      # Git worker thread and operations
│   └── ui.rs       # TUI rendering logic
└── target/         # generated build artifacts
```

## Runtime Architecture

The program has three cooperating layers:

```text
Terminal input
      │
      ▼
  App in main.rs ────────► ratatui rendering ───────► ui.rs
      │                                          (render_ui)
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
2. Draws the commit list and the two detail panes via `ui::render_ui`.
3. Polls for keyboard input.

`App` stores the UI state and presentation caches:

- Current zoom level (`Micro` or `Macro`).
- Selected list position and a window offset for the visible commit range.
- Loaded `CachedCommit` values and the repository commit count.
- Pending numeric navigation prefix.
- Cached file lists keyed by Git object ID.
- The file request currently being loaded.
- An optional system clipboard context.
- `not_a_git_repo` flag indicating whether the current directory is a valid Git repository.
- Search state including query, results list, current index, case sensitivity, and search view.

The three focus modes control keyboard navigation:
- **Home**: Navigate commits, press `l` to open files/diff views
- **Files**: Select files from the affected files list, press `h` to return or `l` for diff
- **Diff**: Scroll the selected file's diff, press `h` to return to files

Search functionality is available:
- **`/`**: Enter search mode (in Home or Diff view only)
- **`/` in search mode**: Return focus to search query (in Diff view), or exit search mode (in Files view)
- **`Esc`**: Clear search and exit search mode
- **`Enter` in search mode**: Exit search mode (keep query)
- **`n`**: Next search result (case-insensitive search) or next match in current view
- **`N`**: Previous search result (case-insensitive search) or previous match in current view
- **Backspace**: Delete last character from query, exit search mode if query becomes empty

Search is context-aware:
- **Home view**: Searches commit messages (case-insensitive by default, case-sensitive if query contains any uppercase)
- **Diff view**: Searches both file path and diff content line by line, scrolls to show matched lines
- **Files view**: Search cannot be activated - `/` key is ignored line by line, scrolls to show matched lines
- **Files view**: Search cannot be activated - `/` key is ignored

Search UI:
- Search bar appears on the bottom line of the currently focused pane (Home or Diff)
- Search count shows in bottom-right corner as " x/n " when search results exist
- Search bar format: ` / <query> ` with borders

### Git integration (`src/git.rs`)

`GitManager` exposes a command sender and response receiver to the UI. Its
constructor starts a worker thread containing a `GitWorker`, so repository
operations do not run directly inside the terminal rendering loop.

The worker owns:

- An optional `git2::Repository` discovered from the current directory.
- A flag `is_git_repo` indicating whether repository discovery succeeded.
- A topologically and time-sorted list of commit IDs.
- Parent-to-child counts used to identify branch points.
- Active graph tracks used to assign branch colors and construct display lines.
- A per-commit changed-file cache.
- History loading state and the total repository commit count.

Commands currently supported are:

- `FetchFiles(Oid)`: calculate or retrieve the changed files for a commit.
- `Reload`: reload the repository and reset state.

Responses currently supported are:

- `FilesLoaded(Oid, Vec<FileChange>)`: file list for a commit
- `DiffsLoaded(Oid, Vec<FileChange>)`: file diffs for a commit
- `NewCommitsAppended(Vec<CachedCommit>, usize)`: new commits loaded
- `NotAGitRepository`: sent when repository discovery fails

### UI rendering (`src/ui.rs`)

The `ui` module handles all TUI rendering:

- `render_ui()`: Main entry point that computes visible commits and delegates
  to appropriate view based on current focus mode
- `render_home_view()`: Renders the left commit list with commit details and
  affected files on the right; displays red error message if not a Git repository
  and shows search bar/status when in search mode
- `render_detail_views()`: Renders commit details on the left, files list and
  diff on the right
- `get_files_display()`: Formats the affected files list display
- `styled_diff()`: Syntax highlighting for unified diff format

The error message display shows "   Not a git repository  " in red with bold
styling, centered in the main pane when the current directory is not a Git
repository.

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
| `j` / Down | Move down (or scroll down in diff view) |
| `k` / Up | Move up (or scroll up in diff view) |
| Digits followed by `j` or `k` | Move by a numeric step |
| `/` | Enter search mode (in Home or Diff view only) |
| `/` in search mode | Return focus to search query (in Diff view), exit search mode (in Files view) |
| `Esc` in search mode | Clear search and exit |
| `Enter` in search mode | Exit search mode (keep query) |
| `n` | Next search result or next match |
| `N` | Previous search result or previous match |
| Backspace | Delete last character from query, exit search mode if empty |
| `g`, then `g` | Jump to the top |
| `G` | Jump to the bottom |
| `z` | Toggle Micro/Macro view |
| `r` | Refresh repository history |
| `h` / `l` | Move between views (Home ↔ Files ↔ Diff) |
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
- Repository discovery failure is detected immediately and the
  `NotAGitRepository` response is sent to the UI.
- When not in a Git repository, the main pane displays a red centered error
  message: "   Not a git repository  "
- Search is context-aware:
  - **Home view**: Searches commit messages (case-insensitive by default, case-sensitive if query contains any uppercase)
  - **Diff view**: Searches both file path and diff content (case-insensitive by default)
- Search displays result counter in bottom-right as "x/n".
- Search bar appears on the bottom line of the currently focused pane (Home or Diff view)
- Search bar format: ` / <query> ` with borders on top/left/right, search bar has bottom border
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
