mod git;
mod ui;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use git::{CachedCommit, FileChange, GitCommand, GitManager, GitResponse};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    widgets::ListState,
    Terminal,
};
use std::{collections::HashMap, error::Error, io};

use copypasta::{ClipboardContext, ClipboardProvider};

// define zoom levels
#[derive(PartialEq, Clone, Copy)]
pub enum ZoomLevel {
    Micro,
    Macro,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Focus {
    Home,
    Files,
    Diff,
}

struct App {
    zoom_level: ZoomLevel,
    state: ListState,
    git_manager: GitManager,
    nodes: Vec<CachedCommit>,
    total_repo_count: usize,
    window_start: usize,
    g_key_pressed: bool,
    pending_count: String,
    file_view_cache: HashMap<git2::Oid, Vec<FileChange>>,
    currently_loading_file_oid: Option<git2::Oid>,
    focus: Focus,
    selected_file: usize,
    diff_scroll: u16,
    clipboard: Option<ClipboardContext>,
    not_a_git_repo: bool,
    search_mode: bool,
    search_query: String,
    search_results: Vec<usize>,
    search_index: usize,
    case_sensitive: bool,
    search_view: Focus,  // Which view we're searching in (Home, Diff, etc.)
}

impl App {
    fn new() -> App {
        App {
            zoom_level: ZoomLevel::Micro,
            state: ListState::default(),
            git_manager: GitManager::spawn(),
            nodes: Vec::new(),
            total_repo_count: 0,
            window_start: 0,
            g_key_pressed: false,
            pending_count: String::new(),
            file_view_cache: HashMap::new(),
            currently_loading_file_oid: None,
            focus: Focus::Home,
            selected_file: 0,
            diff_scroll: 0,
            clipboard: ClipboardContext::new().ok(),
            not_a_git_repo: false,
            search_mode: false,
            search_query: String::new(),
            search_results: Vec::new(),
            search_index: 0,
            case_sensitive: false,
            search_view: Focus::Home,
        }
    }

    fn consume_background_events(&mut self) {
        while let Ok(response) = self.git_manager.rx.try_recv() {
            match response {
                GitResponse::NewCommitsAppended(new_nodes, total_count) => {
                    let first_load = self.nodes.is_empty();
                    self.nodes.extend(new_nodes);
                    self.total_repo_count = total_count;
                    if first_load {
                        self.state.select(Some(0));
                        self.update_selected_context();
                    }
                }

                GitResponse::FilesLoaded(oid, file_list) => {
                    self.file_view_cache.insert(oid, file_list);
                    self.selected_file = 0;
                    self.diff_scroll = 0;
                }
                GitResponse::DiffsLoaded(oid, file_list) => {
                    self.file_view_cache.insert(oid, file_list);
                    if self.currently_loading_file_oid == Some(oid) {
                        self.currently_loading_file_oid = None;
                    }
                }
                GitResponse::NotAGitRepository => {
                    self.not_a_git_repo = true;
                    self.nodes.clear();
                    self.total_repo_count = 0;
                    self.state.select(None);
                }
            }
        }
    }

    fn refresh(&mut self) {
        self.nodes.clear();
        self.total_repo_count = 0;
        self.window_start = 0;
        self.state.select(None);
        self.file_view_cache.clear();
        self.currently_loading_file_oid = None;
        self.focus = Focus::Home;
        self.selected_file = 0;
        self.diff_scroll = 0;
        self.not_a_git_repo = false;
        let _ = self.git_manager.tx.send(GitCommand::Reload);
    }

    fn filtered_commits(&self) -> Vec<&CachedCommit> {
        self.nodes
            .iter()
            .filter(|n| self.zoom_level == ZoomLevel::Micro || n.is_merge_or_branch)
            .collect()
    }

    fn update_selected_context(&mut self) {
        let current_rel_idx = self.state.selected().unwrap_or(0);
        let current_absolute_idx = self.window_start + current_rel_idx;
        let filtered = self.filtered_commits();

        if let Some(commit) = filtered.get(current_absolute_idx) {
            let oid = commit.id;
            if !self.file_view_cache.contains_key(&oid) {
                self.currently_loading_file_oid = Some(oid);
                let _ = self.git_manager.tx.send(GitCommand::FetchFiles(oid));
            }
        }
    }

    fn move_cursor(&mut self, step: usize, forward: bool) {
        let total = self.filtered_commits().len();
        if total == 0 {
            return;
        }

        let current_rel_idx = self.state.selected().unwrap_or(0);
        let current_abs_idx = self.window_start + current_rel_idx;

        let next_abs_idx = if forward {
            std::cmp::min(current_abs_idx + step, total.saturating_sub(1))
        } else {
            current_abs_idx.saturating_sub(step)
        };

        if total > 100 {
            if forward && next_abs_idx >= self.window_start + 85 {
                self.window_start = std::cmp::min(next_abs_idx - 85, total - 100);
            } else if !forward && next_abs_idx < self.window_start + 15 {
                self.window_start = next_abs_idx.saturating_sub(15);
            }
        } else {
            self.window_start = 0;
        }

        let relative_idx = next_abs_idx.saturating_sub(self.window_start);
        self.state.select(Some(relative_idx));

        self.update_selected_context();
    }

    fn selected_commit(&self) -> Option<&CachedCommit> {
        let current_rel_idx = self.state.selected().unwrap_or(0);
        let current_absolute_idx = self.window_start + current_rel_idx;
        self.filtered_commits().get(current_absolute_idx).copied()
    }

    fn selected_files(&self) -> Option<&Vec<FileChange>> {
        self.selected_commit()
            .and_then(|commit| self.file_view_cache.get(&commit.id))
    }

    fn move_file_cursor(&mut self, step: usize, forward: bool) {
        let Some(files) = self.selected_files() else {
            return;
        };
        if files.is_empty() {
            return;
        }
        self.selected_file = if forward {
            std::cmp::min(self.selected_file + step, files.len() - 1)
        } else {
            self.selected_file.saturating_sub(step)
        };
        self.diff_scroll = 0;
    }

    fn scroll_diff(&mut self, step: usize, forward: bool) {
        let max_line = self
            .selected_files()
            .and_then(|files| files.get(self.selected_file))
            .map(|file| file.diff.lines().count().saturating_sub(1) as u16)
            .unwrap_or(0);
        self.diff_scroll = if forward {
            self.diff_scroll.saturating_add(step as u16).min(max_line)
        } else {
            self.diff_scroll.saturating_sub(step as u16)
        };
    }

    fn jump_focus_top(&mut self) {
        match self.focus {
            Focus::Home => self.jump_top(),
            Focus::Files => {
                self.selected_file = 0;
                self.diff_scroll = 0;
            }
            Focus::Diff => {
                self.diff_scroll = 0;
            }
        }
    }

    fn jump_focus_bottom(&mut self) {
        match self.focus {
            Focus::Home => self.jump_bottom(),
            Focus::Files => {
                let last_file = self
                    .selected_files()
                    .map(|files| files.len().saturating_sub(1))
                    .unwrap_or(0);
                self.selected_file = last_file;
                self.diff_scroll = 0;
            }
            Focus::Diff => {
                self.diff_scroll = self
                    .selected_files()
                    .and_then(|files| files.get(self.selected_file))
                    .map(|file| file.diff.lines().count().saturating_sub(1) as u16)
                    .unwrap_or(0);
            }
        }
    }

    fn jump_top(&mut self) {
        self.window_start = 0;
        self.state.select(Some(0));
        self.update_selected_context();
    }

    fn jump_bottom(&mut self) {
        let total = self.filtered_commits().len();
        if total == 0 {
            return;
        }

        if total > 100 {
            self.window_start = total - 100;
            self.state.select(Some(99));
        } else {
            self.window_start = 0;
            self.state.select(Some(total.saturating_sub(1)));
        }
        self.update_selected_context();
    }

    fn get_parse_count(&mut self) -> usize {
        let count = self.pending_count.parse::<usize>().unwrap_or(1);
        self.pending_count.clear();
        count
    }

    fn copy_selected_hash(&mut self) {
        let current_rel_idx = self.state.selected().unwrap_or(0);
        let current_abs_idx = self.window_start + current_rel_idx;

        let target_hash = {
            let filtered = self.filtered_commits();
            filtered
                .get(current_abs_idx)
                .map(|node| node.id.to_string())
        };

        if let Some(hash_str) = target_hash {
            if let Some(ref mut ctx) = self.clipboard {
                let _ = ctx.set_contents(hash_str);
            }
        }
    }

    fn start_search(&mut self) {
        self.search_mode = true;
        self.search_query.clear();
        self.search_results.clear();
        self.search_index = 0;
        self.search_view = self.focus;  // Remember which view we started searching in
    }

    fn clear_search(&mut self) {
        self.search_mode = false;
        self.search_query.clear();
        self.search_results.clear();
        self.search_index = 0;
        self.search_view = Focus::Home;
    }

    fn update_search(&mut self) {
        if self.search_query.is_empty() {
            self.search_results.clear();
            self.search_index = 0;
            return;
        }

        // Determine case sensitivity based on query content
        self.case_sensitive = self.search_query.chars().any(|c| c.is_uppercase());

        let query = if self.case_sensitive {
            self.search_query.clone()
        } else {
            self.search_query.to_lowercase()
        };

        self.search_results.clear();

        match self.search_view {
            Focus::Home => {
                // Search in commit messages
                let commits: Vec<_> = self.filtered_commits().iter().map(|c| c.message.clone()).collect();
                for (idx, text) in commits.iter().enumerate() {
                    let check_text = if self.case_sensitive {
                        text.clone()
                    } else {
                        text.to_lowercase()
                    };
                    if check_text.contains(&query) {
                        self.search_results.push(idx);
                    }
                }
            }
            Focus::Diff => {
                // Search in diff content (and file path)
                let Some(files) = self.selected_files() else {
                    return;
                };
                let Some(file) = files.get(self.selected_file) else {
                    return;
                };
                
                // Search in both file path and diff content line by line
                let combined = format!("{}\n{}", file.path, file.diff);
                let check_text = if self.case_sensitive {
                    combined.clone()
                } else {
                    combined.to_lowercase()
                };
                
                // Track line indices that contain the query
                let mut current_line = 0;
                for line in check_text.lines() {
                    if line.contains(&query) {
                        self.search_results.push(current_line);
                    }
                    current_line += 1;
                }
            }
            Focus::Files => {
                // Not implemented - search in files view doesn't make much sense
            }
        }

        // Clamp search index to valid range
        if !self.search_results.is_empty() {
            self.search_index = self.search_index % self.search_results.len();
        }
    }

    fn next_search(&mut self) {
        if self.search_results.is_empty() {
            return;
        }
        self.search_index = (self.search_index + 1) % self.search_results.len();
    }

    fn prev_search(&mut self) {
        if self.search_results.is_empty() {
            return;
        }
        if self.search_index == 0 {
            self.search_index = self.search_results.len() - 1;
        } else {
            self.search_index = self.search_index.saturating_sub(1);
        }
    }

    fn select_search_result(&mut self) {
        if self.search_results.is_empty() {
            return;
        }
        
        match self.search_view {
            Focus::Home => {
                let abs_idx = self.search_results[self.search_index];
                let filtered = self.filtered_commits();
                let total = filtered.len();

                // Update window to show the result
                if total > 100 {
                    self.window_start = std::cmp::min(abs_idx.saturating_sub(15), total - 100);
                } else {
                    self.window_start = 0;
                }

                let relative_idx = abs_idx.saturating_sub(self.window_start);
                self.state.select(Some(relative_idx));
                self.update_selected_context();
            }
            Focus::Diff => {
                // Scroll to show the matched line at the top of diff view
                let matched_line = self.search_results[self.search_index];
                
                // Scroll to show matched line (minus 1 to show the actual match line)
                self.diff_scroll = matched_line.saturating_sub(1) as u16;
            }
            Focus::Files => {
                // Not implemented
            }
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    enable_raw_mode()?;
    let mut stderr = io::stderr();
    execute!(stderr, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stderr);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    let res = run_app(&mut terminal, &mut app);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = res {
        println!("Runtime Fatal Error: {:?}", err);
    }
    Ok(())
}

fn run_app<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> io::Result<()> {
    loop {
        app.consume_background_events();
        terminal.draw(|f| ui::render_ui(f, app))?;

        if event::poll(std::time::Duration::from_millis(16))? {
            if let Event::Key(key) = event::read()? {
                // Handle search mode first - all keys go to search when active
                if app.search_mode {
                    handle_search_key(app, key);
                } else {
                    handle_normal_key(app, key);
                    // Check for quit after handling key
                    if key.code == KeyCode::Char('q') {
                        return Ok(());
                    }
                }
            }
        }
    }
}

fn handle_search_key(app: &mut App, key: crossterm::event::KeyEvent) {
    match key.code {
        KeyCode::Char('/') => {
            // If focus is Files, ignore / and just exit search mode
            if app.focus == Focus::Files {
                app.clear_search();
            }
            // Otherwise just redraw with current query (focus back on search)
        }
        KeyCode::Char(c) if c.is_ascii() => {
            app.search_query.push(c);
            app.update_search();
            app.select_search_result();
        }
        KeyCode::Backspace => {
            // Clear the query if it's empty or would become empty after pop
            if app.search_query.is_empty() {
                app.clear_search();
            } else {
                app.search_query.pop();
                app.update_search();
                app.select_search_result();
            }
        }
        KeyCode::Esc => {
            app.clear_search();
        }
        KeyCode::Enter => {
            // Just exit search mode, keep the query for potential later use
            // The search was already executed as the user typed
            app.search_mode = false;
        }
        KeyCode::Char('n') => {
            app.next_search();
            app.select_search_result();
        }
        KeyCode::Char('N') => {
            app.prev_search();
            app.select_search_result();
        }
        _ => {}
    }
}

fn handle_normal_key(app: &mut App, key: crossterm::event::KeyEvent) {
    let is_shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('/') => {
            // Don't allow search in Files view
            if app.focus != Focus::Files {
                app.start_search();
            }
            app.g_key_pressed = false;
        }
        KeyCode::Char('q') => {}
        // Handle search navigation in normal mode when search results exist
        KeyCode::Char('n') => {
            if !app.search_results.is_empty() {
                app.search_index = (app.search_index + 1) % app.search_results.len();
                app.select_search_result();
            }
        }
        KeyCode::Char('N') => {
            if !app.search_results.is_empty() {
                if app.search_index == 0 {
                    app.search_index = app.search_results.len() - 1;
                } else {
                    app.search_index = app.search_index.saturating_sub(1);
                }
                app.select_search_result();
            }
        }
        KeyCode::Char(c) if c.is_ascii_digit() => {
            if !(c == '0' && app.pending_count.is_empty()) {
                app.pending_count.push(c);
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let step = app.get_parse_count();
            match app.focus {
                Focus::Home => app.move_cursor(step, true),
                Focus::Files => app.move_file_cursor(step, true),
                Focus::Diff => app.scroll_diff(step, true),
            }
            app.g_key_pressed = false;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            let step = app.get_parse_count();
            match app.focus {
                Focus::Home => app.move_cursor(step, false),
                Focus::Files => app.move_file_cursor(step, false),
                Focus::Diff => app.scroll_diff(step, false),
            }
            app.g_key_pressed = false;
        }
        KeyCode::Enter => {
            if app.focus == Focus::Home {
                app.copy_selected_hash();
            }
        }
        KeyCode::Char('h') => match app.focus {
            Focus::Home => {}
            Focus::Files => app.focus = Focus::Home,
            Focus::Diff => app.focus = Focus::Files,
        },
        KeyCode::Char('l') => match app.focus {
            Focus::Home => app.focus = Focus::Files,
            Focus::Files => {
                app.focus = Focus::Diff;
                app.diff_scroll = 0;
            }
            Focus::Diff => {}
        },
        KeyCode::Char('r') => {
            app.refresh();
            app.g_key_pressed = false;
        }
        KeyCode::Char('z') => {
            app.zoom_level = if app.zoom_level == ZoomLevel::Micro {
                ZoomLevel::Macro
            } else {
                ZoomLevel::Micro
            };
            app.jump_top();
        }
        KeyCode::Char('G') => {
            app.jump_focus_bottom();
            app.g_key_pressed = false;
        }
        KeyCode::Char('g') => {
            if is_shift {
                app.jump_focus_bottom();
                app.g_key_pressed = false;
            } else if app.g_key_pressed {
                app.jump_focus_top();
                app.g_key_pressed = false;
            } else {
                app.g_key_pressed = true;
            }
        }
        _ => app.g_key_pressed = false,
    }
}
