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
#[derive(PartialEq)]
pub enum ZoomLevel {
    Micro,
    Macro,
}

#[derive(PartialEq)]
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
                let is_shift = key.modifiers.contains(KeyModifiers::SHIFT);
                match key.code {
                    KeyCode::Char('q') => return Ok(()),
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
        }
    }
}
