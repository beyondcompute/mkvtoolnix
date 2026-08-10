//! The visual mechanics shared by path surfaces.
//!
//! This knows how a typed path, candidate rows, caret, frame and footer look.
//! It deliberately does not know which filesystem objects belong in a list or
//! what Enter does; Open and Save provide those semantics separately.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::{fit, View};

const MOST: usize = 14;
pub struct Row {
    pub shown: String,
    pub chosen: bool,
    pub marked: bool,
    pub dim: bool,
}

pub struct Field {
    pub label: Option<&'static str>,
    pub value: String,
    pub caret: bool,
    pub dim: bool,
}

pub struct Surface {
    pub fields_before: Vec<Field>,
    pub rows: Vec<Row>,
    pub at: usize,
    pub fields_after: Vec<Field>,
    pub action: Option<Action>,
    pub title: String,
    pub empty: &'static str,
    pub footer: String,
}

pub struct Action {
    pub shown: &'static str,
    pub chosen: bool,
}

fn most_in(area: Rect, before: usize, after: usize, action: bool) -> usize {
    let lower = after > 0 || action;
    let action_lines = usize::from(action) + usize::from(action && after > 0);
    let furniture = 4usize + before + after + usize::from(lower) + action_lines;
    (area.height as usize)
        .saturating_sub(furniture)
        .clamp(1, MOST)
}

fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 72)
}

fn shown_in(total: usize, area: Rect, before: usize, after: usize, action: bool) -> usize {
    total.min(most_in(area, before, after, action))
}

fn lines_in(total: usize, area: Rect, before: usize, after: usize, action: bool) -> usize {
    let lower = after > 0 || action;
    let action_lines = usize::from(action) + usize::from(action && after > 0);
    before
        + after
        + 2
        + shown_in(total, area, before, after, action).max(1)
        + usize::from(lower)
        + action_lines
}

fn placed(area: Rect, height: u16) -> Rect {
    let width = box_width(area);
    let height = height.min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

pub fn hit(
    area: Rect,
    before: usize,
    after: usize,
    total: usize,
    at: usize,
    action: Option<usize>,
    x: u16,
    y: u16,
) -> Option<Option<usize>> {
    let box_area = placed(
        area,
        lines_in(total, area, before, after, action.is_some()) as u16 + 2,
    );
    let inside = x >= box_area.x
        && x < box_area.x + box_area.width
        && y >= box_area.y
        && y < box_area.y + box_area.height;
    if !inside {
        return None;
    }
    if total == 0 {
        return Some(None);
    }

    let first = box_area.y + 2 + before as u16;
    let shown = shown_in(total, area, before, after, action.is_some()) as u16;
    let from = window(at, total, most_in(area, before, after, action.is_some()));
    if (y >= first) && (y < first + shown) {
        return Some(Some(from + (y - first) as usize));
    }

    let action_y = first + shown + 1 + after as u16 + u16::from(action.is_some() && after > 0);
    Some(
        (action.is_some() && y == action_y)
            .then_some(action)
            .flatten(),
    )
}

pub fn render(frame: &mut Frame, area: Rect, view: &View, surface: Surface) {
    let lines = body(
        &surface,
        view,
        box_width(area).saturating_sub(2),
        most_in(
            area,
            surface.fields_before.len(),
            surface.fields_after.len(),
            surface.action.is_some(),
        ),
    );
    let box_area = placed(area, lines.len() as u16 + 2);
    debug_assert_eq!(
        lines.len(),
        lines_in(
            surface.rows.len(),
            area,
            surface.fields_before.len(),
            surface.fields_after.len(),
            surface.action.is_some(),
        )
    );

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(surface.title, view.theme.heading())),
            true,
        )),
        box_area,
    );
}

fn body(surface: &Surface, view: &View, width: u16, most: usize) -> Vec<Line<'static>> {
    let path = Style::default().fg(view.theme.destination);
    let mut lines = Vec::new();
    for field in &surface.fields_before {
        lines.push(field_line(field, view, width, path));
    }
    lines.push(Line::from(""));

    let room = (width as usize).saturating_sub(3);

    if surface.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            surface.empty,
            view.theme.read_only(),
        )));
    } else {
        let from = window(surface.at, surface.rows.len(), most);
        for row in surface.rows.iter().skip(from).take(most) {
            let style = if row.chosen {
                view.theme.text_entry()
            } else if row.dim {
                view.theme.dim()
            } else {
                Style::default().fg(view.theme.text)
            };
            let mark = if row.marked { "\u{2713}" } else { " " };
            let shown = super::elide_middle(&row.shown, room.saturating_sub(2));
            lines.push(Line::from(vec![
                Span::styled(format!(" {mark} "), style),
                Span::styled(shown, style),
            ]));
        }
    }

    if !surface.fields_after.is_empty() || surface.action.is_some() {
        lines.push(Line::from(""));
    }
    for field in &surface.fields_after {
        lines.push(field_line(field, view, width, path));
    }
    if let Some(action) = &surface.action {
        if !surface.fields_after.is_empty() {
            lines.push(Line::from(""));
        }
        let button = format!("[ {} ]", action.shown);
        let inset = (width as usize).saturating_sub(button.len()) / 2;
        let style = if action.chosen {
            Style::default()
                .fg(view.theme.destination)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(view.theme.text)
        };
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(inset)),
            Span::styled(button, style),
        ]));
    }
    lines.push(Line::from(Span::styled(
        fit(&surface.footer, width as usize),
        view.theme.footer(),
    )));
    lines
}

fn field_line(field: &Field, view: &View, width: u16, path: Style) -> Line<'static> {
    let label_width = field.label.map_or(0, |label| label.len() + 2);
    let room = (width as usize).saturating_sub(2 + label_width + usize::from(field.caret));
    let shown = super::elide_start(&field.value, room);
    let value = if field.dim { view.theme.dim() } else { path };
    let mut spans = vec![Span::raw(" ")];
    if let Some(label) = field.label {
        spans.push(Span::styled(format!("{label}  "), view.theme.dim()));
    }
    spans.push(Span::styled(shown, value));
    if field.caret {
        spans.push(Span::styled(" ", value.add_modifier(Modifier::REVERSED)));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_position() {
        for most in [1usize, 3, 8, MOST] {
            for total in 1..25usize {
                for at in 0..total {
                    let from = window(at, total, most);
                    assert!(at >= from && at < from + total.min(most));
                }
            }
        }
    }
}
