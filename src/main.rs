mod git;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::{error::Error, io, collections::HashMap};
use git::{GitCommand, GitManager, GitResponse, CachedCommit};

use copypasta::{ClipboardContext, ClipboardProvider};

// define zoom levels
#[derive(PartialEq)]
enum ZoomLevel {
    Micro,
    Macro,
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
    file_view_cache: HashMap<git2::Oid, Vec<String>>,
    currently_loading_file_oid: Option<git2::Oid>,
    clipboard: Option<ClipboardContext>,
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
            clipboard: ClipboardContext::new().ok(),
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
                    if self.currently_loading_file_oid == Some(oid) {
                        self.currently_loading_file_oid = None;
                    }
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
        if total == 0 { return; }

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

    fn jump_top(&mut self) {
        self.window_start = 0;
        self.state.select(Some(0));
        self.update_selected_context();
    }

    fn jump_bottom(&mut self) {
        let total = self.filtered_commits().len();
        if total == 0 { return; }
        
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
            filtered.get(current_abs_idx).map(|node| node.id.to_string())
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
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;

    if let Err(err) = res { println!("Runtime Fatal Error: {:?}", err); }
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
                        app.move_cursor(step, true);
                        app.g_key_pressed = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        let step = app.get_parse_count();
                        app.move_cursor(step, false);
                        app.g_key_pressed = false;
                    }
                    KeyCode::Enter => {
                        app.copy_selected_hash();
                    }
                    KeyCode::Char('r') => {
                        app.refresh();
                        app.g_key_pressed = false;
                    }
                    KeyCode::Char('z') => {
                        app.zoom_level = if app.zoom_level == ZoomLevel::Micro { ZoomLevel::Macro } else { ZoomLevel::Micro };
                        app.jump_top();
                    }
                    KeyCode::Char('g') => {
                        if is_shift {
                            app.jump_bottom();
                            app.g_key_pressed = false;
                        } else if app.g_key_pressed {
                            app.jump_top();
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
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)].as_ref())
        .split(f.size());

    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
        .split(chunks[1]);

    let filtered = app.filtered_commits();
    
    let end_window = std::cmp::min(app.window_start + 100, filtered.len());
    let visible_slice = if filtered.is_empty() { 
        vec![] 
    } else { 
        filtered[app.window_start..end_window].to_vec() 
    };
    
    let items: Vec<ListItem> = visible_slice.iter().map(|n| n.precomputed_item.clone()).collect();

    let title = format!(
        " lineage Graph | Commits: {} | Count prefix: {} ",
        filtered.len(),
        if app.pending_count.is_empty() { "None" } else { &app.pending_count }
    );

    // Fix: Explicitly remove row height expansion logic by forcing the widget layout tree to sit flat
    let graph_block = List::new(items)
        .block(Block::default().title(title).borders(Borders::ALL))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol(">> ");

    let current_rel_idx = app.state.selected().unwrap_or(0);
    let current_abs_idx = app.window_start + current_rel_idx;
    
    let mut details_str = "No commit selected".to_string();
    let mut files_str = String::new();

    if let Some(node) = filtered.get(current_abs_idx) {
        details_str = format!(
            "Commit: #{}\nAuthor: {}\nDate: {}\n\nMessage:\n{}", 
            node.hash, node.author, node.date, node.message
        );
        
        if let Some(cached_files) = app.file_view_cache.get(&node.id) {
            files_str = cached_files.join("\n");
        } else if app.currently_loading_file_oid == Some(node.id) {
            files_str = "Loading structural diff information...".to_string();
        }
    }
    
    // Render the list with our verified relative-bounded app state 
    f.render_stateful_widget(graph_block, chunks[0], &mut app.state);

    let details_block = Paragraph::new(details_str)
        .block(Block::default().title(" Details ").borders(Borders::ALL))
        .style(Style::default().fg(Color::Yellow))
        .wrap(Wrap { trim: false });
        
    f.render_widget(details_block, right_chunks[0]);
    f.render_widget(Paragraph::new(files_str).block(Block::default().title(" Affected Files ").borders(Borders::ALL)).style(Style::default().fg(Color::Green)), right_chunks[1]);
}
