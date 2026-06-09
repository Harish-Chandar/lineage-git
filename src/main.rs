mod git;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode},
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
use git::{GitBackend, GitCommitData};

#[derive(PartialEq)]
enum ZoomLevel {
    Micro,
    Macro,
}

struct App {
    zoom_level: ZoomLevel,
    collapsed: bool,
    nodes: Vec<GitCommitData>,
    state: ListState,
    git_backend: Option<GitBackend>,
}

impl App {
    fn new() -> App {
        let mut app = App {
            zoom_level: ZoomLevel::Micro,
            collapsed: false,
            nodes: vec![],
            state: ListState::default(),
            git_backend: None,
        };

        // Open live directory repo
        if let Ok(backend) = GitBackend::open() {
            if let Ok(history) = backend.get_history() {
                app.nodes = history;
            }
            app.git_backend = Some(backend);
        }

        app.state.select(Some(0));
        app
    }

    fn next(&mut self) {
        let i = match self.state.selected() {
            Some(i) => {
                if i >= self.filtered_nodes().len().saturating_sub(1) {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.state.select(Some(i));
    }

    fn previous(&mut self) {
        let i = match self.state.selected() {
            Some(i) => {
                if i == 0 {
                    self.filtered_nodes().len().saturating_sub(1)
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.state.select(Some(i));
    }

    fn toggle_zoom(&mut self) {
        self.zoom_level = match self.zoom_level {
            ZoomLevel::Micro => ZoomLevel::Macro,
            ZoomLevel::Macro => ZoomLevel::Micro,
        };
        self.state.select(Some(0));
    }

    fn toggle_collapse(&mut self) {
        self.collapsed = !self.collapsed;
        self.state.select(Some(0));
    }

    fn filtered_nodes(&self) -> Vec<&GitCommitData> {
        self.nodes
            .iter()
            .filter(|n| {
                if self.zoom_level == ZoomLevel::Macro && !n.is_merge_or_branch {
                    return false;
                }
                // Hide branches marked with dynamic visual clues if collapsing is turned on
                if self.collapsed && !n.is_merge_or_branch && n.graph_visual.contains("│  │") {
                    return false;
                }
                true
            })
            .collect()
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
        println!("Error running lineage lineage: {:?}", err)
    }

    Ok(())
}

fn run_app<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> io::Result<()> {
    loop {
        terminal.draw(|f| ui(f, app))?;

        if let Event::Key(key) = event::read()? {
            match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Down | KeyCode::Char('j') => app.next(),
                KeyCode::Up | KeyCode::Char('k') => app.previous(),
                KeyCode::Char('z') => app.toggle_zoom(),
                KeyCode::Char('c') => app.toggle_collapse(),
                _ => {}
            }
        }
    }
}

fn ui(f: &mut Frame, app: &mut App) {
    let main_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)].as_ref())
        .split(f.size());

    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
        .split(main_chunks[1]);

    let filtered_nodes = app.filtered_nodes();
    let current_selected_idx = app.state.selected();

    // 1. Gather descriptive textual contents safely
    let mut details_content = "No commit selected".to_string();
    let mut files_content = String::new();

    if let Some(idx) = current_selected_idx {
        if let Some(node) = filtered_nodes.get(idx) {
            details_content = format!(
                "Commit: #{}\nAuthor: {}\nTimestamp: {}\n\nTopology Context:\n{}",
                node.hash, node.author, node.date, node.message
            );

            // Fetch live disk adjustments safely from git2 diff systems
            if let Some(ref backend) = app.git_backend {
                if let Ok(files) = backend.get_files_changed(node.id) {
                    files_content = files.join("\n");
                }
            }
        }
    }

    // --- LEFT PANE: LIVE GENERATED GRAPH ---
    let items: Vec<ListItem> = filtered_nodes
        .iter()
        .map(|node| {
            let content = Line::from(Span::styled(
                format!("{}", node.graph_visual),
                Style::default().fg(Color::Cyan),
            ));
            ListItem::new(content)
        })
        .collect();

    let title = format!(
        " lineage Graph | Zoom: {} | Collapsed: {} ",
        if app.zoom_level == ZoomLevel::Micro { "Micro" } else { "Macro" },
        app.collapsed
    );

    let graph_block = List::new(items)
        .block(Block::default().title(title).borders(Borders::ALL))
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(">> ");

    f.render_stateful_widget(graph_block, main_chunks[0], &mut app.state);

    // --- RIGHT TOP PANE: COMMIT DETAILS ---
    let details_block = Paragraph::new(details_content)
        .block(Block::default().title(" Details ").borders(Borders::ALL))
        .style(Style::default().fg(Color::Yellow));
    f.render_widget(details_block, right_chunks[0]);

    // --- RIGHT BOTTOM PANE: AFFECTED FILES ---
    let files_block = Paragraph::new(files_content)
        .block(Block::default().title(" Affected Files ").borders(Borders::ALL))
        .style(Style::default().fg(Color::Green));
    f.render_widget(files_block, right_chunks[1]);
}
