//! The source files, with appended ones shown under their parent.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, fit, inner, titled_block, Focus, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let focused = view.focus == Focus::Files;
    let block = titled_block(view.layout, &format!("Files ({})", view.state.files.len()), focused);
    let body = inner(view.layout, area);

    // The name flexes, but the container and size stay together at the right
    // edge rather than drifting apart: they are read as a pair, and an earlier
    // version left forty columns of whitespace between them.
    let size_width = 9usize;
    let container_width = 10usize;
    let name_width = (body.width as usize).saturating_sub(size_width + container_width + 2);

    let mut lines: Vec<Line> = Vec::new();

    lines.push(Line::from(Span::styled(
        format!(
            "{} {} {:>width$}",
            fit("file", name_width),
            fit("container", container_width),
            "size",
            width = size_width
        ),
        Style::default().fg(Color::DarkGray).add_modifier(Modifier::UNDERLINED),
    )));

    for (index, file) in view.state.files.iter().enumerate() {
        // "+" marks a file joined onto the one above rather than muxed beside
        // it. Two very different things that otherwise look identical in a list.
        let prefix = if file.appended { "  + " } else { "" };
        let label = format!("{prefix}{}", file.base_name());

        // The size is right-aligned: sizes are compared against each other, and
        // a ragged left edge makes that harder than it needs to be.
        let size = file.human_size();
        let cells = format!(
            "{} {} {:>width$}",
            fit(&elide_start(&label, name_width), name_width),
            fit(&file.container, container_width),
            size,
            width = size_width,
        );

        let mut style = Style::default();
        if file.appended {
            style = style.fg(Color::DarkGray);
        }
        // As in the track table: no cursor at all unless this pane has focus.
        if index == view.file_cursor && focused {
            style = style.bg(Color::Cyan).fg(Color::Black).add_modifier(Modifier::BOLD);
        }

        lines.push(Line::from(Span::styled(cells, style)));
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled("(none)", Style::default().fg(Color::DarkGray))));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
