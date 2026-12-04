use crate::{App, Focus};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

/// Renders the UI for the given frame
pub fn render_ui(f: &mut Frame, app: &mut App) {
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
        .block(Block::default().title(title.clone()).borders(Borders::ALL))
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
        render_home_view(f, app, &graph_block, &title, &details_str);
        return;
    }

    render_detail_views(f, app, &details_str);
}

fn render_home_view(f: &mut Frame, app: &mut App, graph_block: &List, title: &str, details_str: &str) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)].as_ref())
        .split(f.size());
    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
        .split(chunks[1]);
    
    // If in search mode, show search bar on the bottom line of graph area
    if app.search_mode {
        let search_bar = format!(" / {} ", app.search_query);
        
        // Draw the graph block without bottom border, search bar goes below it
        let block = Block::default()
            .title(title)
            .borders(Borders::TOP | Borders::LEFT | Borders::RIGHT);
        
        // Use an empty block for the bottom line to render the search bar
        let search_block = Block::default()
            .title(search_bar)
            .title_style(Style::default().fg(Color::White))
            .borders(Borders::BOTTOM);
        
        f.render_stateful_widget(
            graph_block.clone().block(block),
            chunks[0],
            &mut app.state,
        );
        
        // Render search bar at bottom of graph area
        let search_area = Rect::new(
            chunks[0].x,
            chunks[0].y + chunks[0].height - 1,
            chunks[0].width,
            1,
        );
        f.render_widget(search_block, search_area);
        
        // Render search count in bottom-right of right pane
        if !app.search_results.is_empty() {
            let count_str = format!(" {} / {} ", app.search_index + 1, app.search_results.len());
            let count_area = Rect::new(
                chunks[1].x + chunks[1].width - count_str.len() as u16 - 2,
                chunks[1].y + chunks[1].height - 1,
                count_str.len() as u16,
                1,
            );
            f.render_widget(
                Paragraph::new(count_str),
                count_area,
            );
        }
        
        f.render_widget(
            Paragraph::new(details_str)
                .block(Block::default().title(" Details ").borders(Borders::ALL))
                .style(Style::default().fg(Color::Yellow))
                .wrap(Wrap { trim: false }),
            right_chunks[0],
        );
        f.render_widget(
            Paragraph::new(get_files_display(app))
                .block(
                    Block::default()
                        .title(" Affected Files ")
                        .borders(Borders::ALL),
                )
                .style(Style::default().fg(Color::Green)),
            right_chunks[1],
        );
    } else {
        // Normal mode - just render normally
        f.render_stateful_widget(
            graph_block.clone().block(Block::default().title(title).borders(Borders::ALL)),
            chunks[0],
            &mut app.state,
        );
        
        // Show search count even when not in search mode (if there are results)
        if !app.search_results.is_empty() {
            let count_str = format!(" {} / {} ", app.search_index + 1, app.search_results.len());
            let count_area = Rect::new(
                chunks[1].x + chunks[1].width - count_str.len() as u16 - 2,
                chunks[1].y + chunks[1].height - 1,
                count_str.len() as u16,
                1,
            );
            f.render_widget(Paragraph::new(count_str), count_area);
        }
        
        f.render_widget(
            Paragraph::new(details_str)
                .block(Block::default().title(" Details ").borders(Borders::ALL))
                .style(Style::default().fg(Color::Yellow))
                .wrap(Wrap { trim: false }),
            right_chunks[0],
        );
        f.render_widget(
            Paragraph::new(get_files_display(app))
                .block(
                    Block::default()
                        .title(" Affected Files ")
                        .borders(Borders::ALL),
                )
                .style(Style::default().fg(Color::Green)),
            right_chunks[1],
        );
    }
}

fn render_detail_views(f: &mut Frame, app: &App, details_str: &str) {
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
    
    // If in search mode for diff view, show search bar below the diff
    if app.search_view == Focus::Diff && app.search_mode {
        let search_bar = format!(" / {} ", app.search_query);
        
        let diff_block = Block::default()
            .title(if app.focus == Focus::Diff {
                " Git Diff [focus] "
            } else {
                " Git Diff "
            })
            .borders(Borders::TOP | Borders::LEFT | Borders::RIGHT);
        
        let search_block = Block::default()
            .title(search_bar)
            .title_style(Style::default().fg(Color::White))
            .borders(Borders::BOTTOM);
        
        // Calculate the area for diff content (minus bottom line for search bar)
        let diff_area = Rect::new(
            columns[1].x,
            columns[1].y,
            columns[1].width,
            columns[1].height - 1,
        );
        
        // Calculate the area for search bar
        let search_area = Rect::new(
            columns[1].x,
            columns[1].y + columns[1].height - 1,
            columns[1].width,
            1,
        );
        
        if diff == "File is not human readable" {
            f.render_widget(
                Paragraph::new("File is not human readable")
                    .block(diff_block)
                    .alignment(ratatui::layout::Alignment::Center),
                diff_area,
            );
        } else {
            f.render_widget(
                Paragraph::new(styled_diff(diff, app.diff_scroll as usize))
                    .block(diff_block)
                    .scroll((app.diff_scroll, 0))
                    .wrap(Wrap { trim: false }),
                diff_area,
            );
        }
        
        f.render_widget(search_block, search_area);
        
        // Show search count in bottom-right
        if !app.search_results.is_empty() {
            let count_str = format!(" {} / {} ", app.search_index + 1, app.search_results.len());
            let count_area = Rect::new(
                columns[1].x + columns[1].width - count_str.len() as u16 - 2,
                columns[1].y + columns[1].height - 1,
                count_str.len() as u16,
                1,
            );
            f.render_widget(Paragraph::new(count_str), count_area);
        }
    } else {
        // Normal mode
        let diff_block = Block::default()
            .title(if app.focus == Focus::Diff {
                " Git Diff [focus] "
            } else {
                " Git Diff "
            })
            .borders(Borders::ALL);
        
        if diff == "File is not human readable" {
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
        
        // Show search count in bottom-right
        if !app.search_results.is_empty() {
            let count_str = format!(" {} / {} ", app.search_index + 1, app.search_results.len());
            let count_area = Rect::new(
                columns[1].x + columns[1].width - count_str.len() as u16 - 2,
                columns[1].y + columns[1].height - 1,
                count_str.len() as u16,
                1,
            );
            f.render_widget(Paragraph::new(count_str), count_area);
        }
    }
}

fn get_files_display(app: &App) -> String {
    app.selected_files()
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
        })
}

pub fn styled_diff(diff: &str, highlighted_line: usize) -> Text<'static> {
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
