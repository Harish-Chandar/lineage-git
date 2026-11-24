mod git;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use git::{CachedCommit, FileChange, GitCommand, GitManager, GitResponse};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::{collections::HashMap, error::Error, io};

use copypasta::{ClipboardContext, ClipboardProvider};

// define zoom levels
#[derive(PartialEq)]
enum ZoomLevel {
    Micro,
    Macro,
}

#[derive(PartialEq)]
enum Focus {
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
        terminal.draw(|f| ui(f, app))?;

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

fn ui(f: &mut Frame, app: &mut App) {
    let filtered = app.filtered_commits();

    let end_window = std::cmp::min(app.window_start + 100, filtered.len());
    let visible_slice = if filtered.is_empty() {
        vec![]
    } else {
        filtered[app.window_start..end_window].to_vec()
    };

    let items: Vec<ListItem> = visible_slice
        .iter()
        .map(|n| n.precomputed_item.clone())
        .collect();

    let title = format!(
        " lineage Graph | Commits: {} | Count prefix: {} ",
        filtered.len(),
        if app.pending_count.is_empty() {
            "None"
        } else {
            &app.pending_count
        }
    );

    // Fix: Explicitly remove row height expansion logic by forcing the widget layout tree to sit flat
    let graph_block = List::new(items)
        .block(Block::default().title(title).borders(Borders::ALL))
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(">> ");

    let current_rel_idx = app.state.selected().unwrap_or(0);
    let current_abs_idx = app.window_start + current_rel_idx;

    let mut details_str = "No commit selected".to_string();
    if let Some(node) = filtered.get(current_abs_idx) {
        details_str = format!(
            "Commit: #{}\nAuthor: {}\nDate: {}\n\nMessage:\n{}",
            node.hash, node.author, node.date, node.message
        );
    }

    if app.focus == Focus::Home {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)].as_ref())
            .split(f.size());
        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
            .split(chunks[1]);
        let files = app
            .selected_files()
            .map(|files| {
                files
                    .iter()
                    .map(|file| format!("> {}  [*]", file.path))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_else(|| {
                if app.currently_loading_file_oid.is_some() {
                    "Loading structural diff information...".to_string()
                } else {
                    String::new()
                }
            });
        
        // Display error message if not a git repository
        if app.not_a_git_repo {
            f.render_widget(
                Paragraph::new("   Not a git repository  ")
                    .block(Block::default().title(" lineage ").borders(Borders::ALL))
                    .style(Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))
                    .alignment(ratatui::layout::Alignment::Center),
                chunks[0],
            );
            f.render_widget(
                Paragraph::new(details_str)
                    .block(Block::default().title(" Details ").borders(Borders::ALL))
                    .style(Style::default().fg(Color::Yellow))
                    .wrap(Wrap { trim: false }),
                right_chunks[0],
            );
            f.render_widget(
                Paragraph::new(files)
                    .block(
                        Block::default()
                            .title(" Affected Files ")
                            .borders(Borders::ALL),
                    )
                    .style(Style::default().fg(Color::Green)),
                right_chunks[1],
            );
            return;
        }
        
        f.render_stateful_widget(graph_block, chunks[0], &mut app.state);
        f.render_widget(
            Paragraph::new(details_str)
                .block(Block::default().title(" Details ").borders(Borders::ALL))
                .style(Style::default().fg(Color::Yellow))
                .wrap(Wrap { trim: false }),
            right_chunks[0],
        );
        f.render_widget(
            Paragraph::new(files)
                .block(
                    Block::default()
                        .title(" Affected Files ")
                        .borders(Borders::ALL),
                )
                .style(Style::default().fg(Color::Green)),
            right_chunks[1],
        );
        return;
    }

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)].as_ref())
        .split(f.size());
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
        .split(columns[0]);
    let files = app.selected_files().cloned().unwrap_or_default();
    let file_items: Vec<ListItem> = files
        .iter()
        .map(|file| ListItem::new(format!("> {}  [*]", file.path)))
        .collect();
    let mut file_state = ListState::default();
    if !files.is_empty() {
        file_state.select(Some(app.selected_file.min(files.len() - 1)));
    }
    let files_title = if app.focus == Focus::Files {
        " Affected Files [focus] "
    } else {
        " Affected Files "
    };
    f.render_widget(
        Paragraph::new(details_str)
            .block(Block::default().title(" Details ").borders(Borders::ALL))
            .style(Style::default().fg(Color::Yellow))
            .wrap(Wrap { trim: false }),
        left[0],
    );
    f.render_stateful_widget(
        List::new(file_items)
            .block(Block::default().title(files_title).borders(Borders::ALL))
            .highlight_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol(">> "),
        left[1],
        &mut file_state,
    );

    let diff = files
        .get(app.selected_file)
        .map(|file| file.diff.as_str())
        .unwrap_or("No file selected");
    let diff_block = Block::default()
        .title(if app.focus == Focus::Diff {
            " Git Diff [focus] "
        } else {
            " Git Diff "
        })
        .borders(Borders::ALL);
    if diff == "File is not human readable" {
        let pattern = (0..columns[1].height.saturating_sub(2))
            .map(|_| "# ".repeat((columns[1].width.saturating_sub(2) as usize / 2).max(1)))
            .collect::<Vec<_>>()
            .join("\n");
        f.render_widget(
            Paragraph::new(Text::from(Line::styled(
                pattern,
                Style::default().fg(Color::DarkGray),
            )))
            .block(diff_block.clone()),
            columns[1],
        );
        f.render_widget(
            Paragraph::new("File is not human readable")
                .block(diff_block)
                .alignment(ratatui::layout::Alignment::Center),
            columns[1],
        );
    } else {
        f.render_widget(
            Paragraph::new(styled_diff(diff, app.diff_scroll as usize))
                .block(diff_block)
                .scroll((app.diff_scroll, 0))
                .wrap(Wrap { trim: false }),
            columns[1],
        );
    }
}

fn styled_diff(diff: &str, highlighted_line: usize) -> Text<'static> {
    let lines: Vec<Line<'static>> = diff
        .lines()
        .enumerate()
        .map(|(line_number, line)| {
            let color = if line.starts_with("diff --git")
                || line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
            {
                Color::Magenta
            } else if line.starts_with("@@") {
                Color::Blue
            } else if line.starts_with('+') {
                Color::Green
            } else if line.starts_with('-') {
                Color::Red
            } else {
                Color::Reset
            };
            let mut style = Style::default().fg(color);
            if line_number == highlighted_line {
                style = style.bg(Color::DarkGray).add_modifier(Modifier::BOLD);
            }
            Line::from(Span::styled(line.to_string(), style))
        })
        .collect();
    Text::from(lines)
}
