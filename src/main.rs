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
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame, Terminal,
};
use std::{error::Error, io};
use git::GitBackend;

#[derive(PartialEq)]
enum ZoomLevel {
    Micro,
    Macro,
}

struct App {
    zoom_level: ZoomLevel,
    state: ListState,
    git_backend: Option<GitBackend>,
    window_start: usize, // Dynamic sliding window track boundaries
    g_key_pressed: bool, // Tracks double 'g' sequence states
}

impl App {
    fn new() -> App {
        let mut app = App {
            zoom_level: ZoomLevel::Micro,
            state: ListState::default(),
            git_backend: GitBackend::open().ok(),
            window_start: 0,
            g_key_pressed: false,
        };
        app.state.select(Some(0));
        app
    }

    fn total_available(&self) -> usize {
        self.git_backend.as_ref()
            .map(|b| b.total_count(self.zoom_level == ZoomLevel::Macro))
            .unwrap_or(0)
    }

    fn next(&mut self) {
        let total = self.total_available();
        if total == 0 { return; }

        let current = self.state.selected().unwrap_or(0);
        if current < total - 1 {
            let next_idx = current + 1;
            self.state.select(Some(next_idx));
            
            // Intelligently slide the 100-limit viewing viewport window forward
            if next_idx >= self.window_start + 85 && self.window_start + 100 < total {
                self.window_start += 1;
            }
        }
    }

    fn previous(&mut self) {
        let current = self.state.selected().unwrap_or(0);
        if current > 0 {
            let prev_idx = current - 1;
            self.state.select(Some(prev_idx));

            // Intelligently slide the 100-limit viewing viewport window backward
            if prev_idx < self.window_start + 15 && self.window_start > 0 {
                self.window_start -= 1;
            }
        }
    }

    fn jump_to_top(&mut self) {
        self.window_start = 0;
        self.state.select(Some(0));
    }

    fn jump_to_bottom(&mut self) {
        let total = self.total_available();
        if total > 100 {
            self.window_start = total - 100;
        } else {
            self.window_start = 0;
        }
        self.state.select(Some(total.saturating_sub(1)));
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

    if let Err(err) = res { println!("Execution Error: {:?}", err) }
    Ok(())
}

fn run_app<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> io::Result<()> {
    loop {
        terminal.draw(|f| ui(f, app))?;

        if let Event::Key(key) = event::read()? {
            let is_shift = key.modifiers.contains(KeyModifiers::SHIFT);
            
            match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Down | KeyCode::Char('j') => { app.next(); app.g_key_pressed = false; },
                KeyCode::Up | KeyCode::Char('k') => { app.previous(); app.g_key_pressed = false; },
                KeyCode::Char('z') => {
                    app.zoom_level = if app.zoom_level == ZoomLevel::Micro { ZoomLevel::Macro } else { ZoomLevel::Micro };
                    app.jump_to_top();
                }
                KeyCode::Char('g') => {
                    if is_shift {
                        app.jump_to_bottom(); // 'G' goes to the bottom of the tree
                        app.g_key_pressed = false;
                    } else if app.g_key_pressed {
                        app.jump_to_top(); // Second 'g' of 'gg' sequence triggers top jump
                        app.g_key_pressed = false;
                    } else {
                        app.g_key_pressed = true; // First 'g' captured
                    }
                }
                _ => app.g_key_pressed = false,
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

    // Track dynamic color layouts
    let branch_colors = [
        Color::Cyan,
        Color::Green,
        Color::Magenta,
        Color::Yellow,
        Color::LightRed,
        Color::Blue,
    ];

    // Lazy load exactly 100 commits relative to the current sliding window index position
    let visible_nodes = if let Some(ref backend) = app.git_backend {
        backend.get_windowed_nodes(app.window_start, 100, app.zoom_level == ZoomLevel::Macro)
    } else {
        vec![]
    };

    let items: Vec<ListItem> = visible_nodes
        .iter()
        .map(|node| {
            let color = branch_colors[node.track_color_idx];
            let content = Line::from(Span::styled(&node.graph_visual, Style::default().fg(color)));
            ListItem::new(content)
        })
        .collect();

    // Adjust widget list state selection to lock onto viewport scope mappings
    let current_absolute_idx = app.state.selected().unwrap_or(0);
    let mut relative_state = ListState::default();
    relative_state.select(Some(current_absolute_idx.saturating_sub(app.window_start)));

    let title = format!(
        " Graph | Window: {}-{} Total: {} | Zoom: {} ",
        app.window_start,
        app.window_start + visible_nodes.len(),
        app.total_available(),
        if app.zoom_level == ZoomLevel::Micro { "Micro" } else { "Macro" }
    );

    let graph_block = List::new(items)
        .block(Block::default().title(title).borders(Borders::ALL))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol(">> ");

    f.render_stateful_widget(graph_block, chunks[0], &mut relative_state);

    // Context details resolution
    let mut details = "No commit selected".to_string();
    let mut files = String::new();

    if let Some(node) = visible_nodes.get(current_absolute_idx.saturating_sub(app.window_start)) {
        details = format!(
            "Commit: #{}\nAuthor: {}\n\nMessage:\n{}",
            node.hash, node.author, node.message
        );
        if let Some(ref backend) = app.git_backend {
            if let Ok(file_list) = backend.get_files_changed(node.id) {
                files = file_list.join("\n");
            }
        }
    }

    f.render_widget(Paragraph::new(details).block(Block::default().title(" Details ").borders(Borders::ALL)).style(Style::default().fg(Color::Yellow)), right_chunks[0]);
    f.render_widget(Paragraph::new(files).block(Block::default().title(" Affected Files ").borders(Borders::ALL)).style(Style::default().fg(Color::Green)), right_chunks[1]);
}

