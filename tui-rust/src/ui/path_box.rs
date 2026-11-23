//! Shared layout, rendering, and hit-testing for path modal dialogs (Open and Save).

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::{fit, View};

const LIST_ROWS: usize = 14;
const MAX_LIST_ROWS: usize = 18;

pub struct Row {
    pub shown: String,
    pub chosen: bool,
    pub marked: bool,
    /// Highlighted in a distinct hue (e.g. `.mtxcfg` configuration files in Open).
    pub apart: bool,
    /// Superscript position in an ordered multi-file selection.
    pub order: Option<&'static str>,
    pub dim: bool,
}

pub struct Field {
    pub label: Option<&'static str>,
    pub value: String,
    pub caret: Option<usize>,
    pub dim: bool,
}

pub struct Surface {
    pub fields_before: Vec<Field>,
    pub rows: Vec<Row>,
    pub at: usize,
    pub error: Option<String>,
    pub actions: Vec<Action>,
    pub title: String,
    pub empty: String,
    pub footer: String,
}

pub struct Action {
    pub shown: &'static str,
    pub chosen: bool,
    pub available: bool,
    pub at: usize,
}

pub(super) fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 72)
}

fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

/// Geometry shared by drawing and hit testing. The form and terminal size
/// determine the layout, so changing the candidates or error keeps it in place.
struct Placement {
    area: Rect,
    inner: Rect,
    fields: usize,
    gap: bool,
    capacity: usize,
    shown: usize,
    from: usize,
    rows_y: u16,
    status: bool,
    actions_y: Option<u16>,
}

impl Placement {
    fn of(area: Rect, surface: &Surface) -> Self {
        const BORDER: u16 = 1;
        const FRAME: u16 = 2;
        let available = usize::from(area.height.saturating_sub(FRAME));
        let footer = usize::from(available > 0);
        let fields = surface.fields_before.len().min(available - footer);
        let mut remaining = available - footer - fields;
        let actions = !surface.actions.is_empty() && remaining > 0;
        remaining -= usize::from(actions);

        // Put errors in the gap above the buttons. On a short terminal keep
        // one list row ahead of this gap and leave the upper gap out as needed.
        let status = actions && remaining > 1;
        remaining -= usize::from(status);
        // Extra entries get the space left after the upper gap and one
        // uncovered terminal row above and below the dialog.
        let capacity = remaining
            .saturating_sub(3)
            .clamp(LIST_ROWS, MAX_LIST_ROWS)
            .min(remaining);
        let gap = remaining > capacity;
        let shown = surface.rows.len().min(capacity);
        let lines = fields
            + usize::from(gap)
            + capacity
            + usize::from(status)
            + usize::from(actions)
            + footer;

        let width = box_width(area).min(area.width);
        let height = (lines as u16 + FRAME).min(area.height);
        let area = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };

        let inner = Rect {
            x: area.x + BORDER.min(width),
            y: area.y + 1.min(height),
            width: width.saturating_sub(2 * BORDER),
            height: height.saturating_sub(FRAME),
        };
        let rows_y = inner.y + fields as u16 + u16::from(gap);

        Self {
            area,
            inner,
            fields,
            gap,
            capacity,
            shown,
            from: window(surface.at, surface.rows.len(), capacity),
            rows_y,
            status,
            actions_y: actions.then_some(rows_y + capacity as u16 + u16::from(status)),
        }
    }
}

pub fn hit(area: Rect, surface: &Surface, x: u16, y: u16) -> Option<Option<usize>> {
    let placement = Placement::of(area, surface);
    let point = (x, y).into();
    if !placement.area.contains(point) {
        return None;
    }
    if !placement.inner.contains(point) {
        return Some(None);
    }

    if y >= placement.rows_y && y < placement.rows_y + placement.shown as u16 {
        return Some(Some(placement.from + (y - placement.rows_y) as usize));
    }

    if Some(y) != placement.actions_y {
        return Some(None);
    }
    let width = usize::from(placement.inner.width);
    let relative = usize::from(x - placement.inner.x);
    Some(
        button_positions(width, &surface.actions)
            .into_iter()
            .find_map(|(from, to, at)| {
                (to - from >= 2 && (from..to).contains(&relative)).then_some(at)
            }),
    )
}

pub fn render(frame: &mut Frame, area: Rect, view: &View, surface: Surface) {
    let placement = Placement::of(area, &surface);
    let lines = body(&surface, view, &placement);

    frame.render_widget(Clear, placement.area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(surface.title, view.theme.heading())),
            true,
        )),
        placement.area,
    );
}

fn body(surface: &Surface, view: &View, placement: &Placement) -> Vec<Line<'static>> {
    if placement.inner.height == 0 {
        return Vec::new();
    }
    let width = placement.inner.width;
    let path = Style::default().fg(view.theme.destination);

    // Align all field values to the widest visible label.
    let fields = &surface.fields_before[surface.fields_before.len() - placement.fields..];
    let labels = fields
        .iter()
        .filter_map(|field| field.label)
        .map(|label| super::display_width(label) + 2)
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(placement.inner.height as usize);
    for field in fields {
        lines.push(field_line(field, view, width, path, labels));
    }
    if placement.gap {
        lines.push(Line::default());
    }
    let list_end = lines.len() + placement.capacity;

    let room = (width as usize).saturating_sub(3);

    if surface.rows.is_empty() && placement.capacity > 0 {
        lines.push(Line::from(Span::styled(
            surface.empty.clone(),
            view.theme.read_only(),
        )));
    } else {
        for row in surface
            .rows
            .iter()
            .skip(placement.from)
            .take(placement.shown)
        {
            let style = if row.chosen {
                view.theme.text_entry()
            } else if row.dim {
                view.theme.dim()
            } else if row.apart {
                Style::default().fg(view.theme.glyph_blue)
            } else {
                Style::default().fg(view.theme.text)
            };
            let tick = if row.marked { "\u{2713}" } else { " " };
            let marks = match row.order {
                Some(order) => format!("{order}{tick} "),
                None => format!(" {tick} "),
            };

            let shown = super::elide_middle(&row.shown, room.saturating_sub(2));
            let used = super::display_width(&marks) + super::display_width(&shown);
            lines.push(Line::from(vec![
                Span::styled(marks, style),
                Span::styled(shown, style),
                Span::styled(" ".repeat((width as usize).saturating_sub(used)), style),
            ]));
        }
    }
    lines.resize_with(list_end, Line::default);

    if placement.status {
        let status = surface.error.as_ref().map_or_else(Line::default, |error| {
            Line::from(Span::styled(
                fit(&format!(" {error}"), width as usize),
                view.theme.dim(),
            ))
        });
        lines.push(status);
    }
    if placement.actions_y.is_some() {
        let positions = button_positions(width as usize, &surface.actions);
        let mut spans = Vec::new();
        let mut used = 0;
        for ((from, to, _), action) in positions.into_iter().zip(&surface.actions) {
            spans.push(Span::raw(" ".repeat(from.saturating_sub(used))));
            let style = if action.chosen {
                view.theme.text_entry()
            } else if !action.available {
                view.theme.dim()
            } else {
                Style::default().fg(view.theme.text)
            };
            spans.push(Span::styled(button(action.shown, to - from), style));
            used = to;
        }
        lines.push(Line::from(spans));
    }
    let footer = match (&surface.error, placement.status) {
        (Some(error), false) => fit(&format!(" {error} ·{}", surface.footer), width as usize),
        _ => fit(&surface.footer, width as usize),
    };
    lines.push(Line::from(Span::styled(footer, view.theme.footer())));
    lines
}

/// Horizontal `(start, end, action_index)` spans for centred action buttons within `width`.
pub(super) fn button_positions(width: usize, actions: &[Action]) -> Vec<(usize, usize, usize)> {
    let gaps = actions.len().saturating_sub(1);
    let wanted: Vec<usize> = actions
        .iter()
        .map(|action| super::display_width(action.shown) + 4)
        .collect();

    let widths: Vec<usize> = if wanted.iter().sum::<usize>() + gaps <= width {
        wanted
    } else {
        let each = width.saturating_sub(gaps) / actions.len().max(1);
        wanted.iter().map(|wanted| each.min(*wanted)).collect()
    };

    let total = widths.iter().sum::<usize>() + gaps;
    let mut from = width.saturating_sub(total) / 2;
    actions
        .iter()
        .zip(widths)
        .map(|(action, wanted)| {
            let start = from.min(width);
            let end = (start + wanted).min(width);
            from = end + 1;
            (start, end, action.at)
        })
        .collect()
}

/// Formats a bracketed button label fitted to `width` cells.
pub(super) fn button(shown: &str, width: usize) -> String {
    if width < 2 {
        return String::new();
    }

    let label = super::elide_middle(shown, width.saturating_sub(4));
    match super::display_width(&label) + 4 <= width {
        true => format!("[ {label} ]"),
        false => format!("[{}]", super::elide_middle(shown, width - 2)),
    }
}

fn field_line(field: &Field, view: &View, width: u16, path: Style, labels: usize) -> Line<'static> {
    let room = (width as usize).saturating_sub(2 + labels);
    let value = if field.dim { view.theme.dim() } else { path };
    let mut spans = vec![Span::raw(" ")];
    if labels > 0 {
        let label = field.label.unwrap_or("");
        let padding = labels.saturating_sub(super::display_width(label));
        spans.push(Span::styled(
            format!("{label}{}", " ".repeat(padding)),
            view.theme.dim(),
        ));
    }
    if let Some(caret) = field.caret {
        spans.extend(super::caret_spans(&field.value, caret, room, value));
    } else {
        spans.push(Span::styled(super::elide_start(&field.value, room), value));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_position() {
        for most in [1usize, 3, 8, LIST_ROWS, MAX_LIST_ROWS] {
            for total in 1..25usize {
                for at in 0..total {
                    let from = window(at, total, most);
                    assert!(at >= from && at < from + total.min(most));
                }
            }
        }
    }

    fn buttons(shown: &[&'static str]) -> Vec<Action> {
        shown
            .iter()
            .enumerate()
            .map(|(at, shown)| Action {
                shown,
                chosen: false,
                available: true,
                at,
            })
            .collect()
    }

    #[test]
    fn buttons_stay_inside_the_box_at_every_width() {
        for width in 1..80usize {
            for shown in [
                &["Save"][..],
                &["Use destination", "New directory…"][..],
                &["Create", "Cancel"][..],
            ] {
                let actions = buttons(shown);
                let positions = button_positions(width, &actions);

                for ((from, to, _), action) in positions.iter().zip(&actions) {
                    assert!(
                        *to <= width,
                        "{:?} at width {width} ends at {to}",
                        action.shown
                    );
                    let drawn = button(action.shown, to - from);
                    assert!(
                        super::super::display_width(&drawn) <= to - from,
                        "{drawn:?} overflows the {} cells it was given",
                        to - from
                    );
                }

                for pair in positions.windows(2) {
                    assert!(pair[0].1 <= pair[1].0, "buttons overlap at width {width}");
                }
            }
        }
    }
}
