//! The visual mechanics shared by path surfaces.
//!
//! This knows how a typed path, candidate rows, caret, frame and footer look.
//! It deliberately does not know which filesystem objects belong in a list or
//! what Enter does; Open and Save provide those semantics separately.

use ratatui::layout::Rect;
use ratatui::style::Style;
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
    pub caret: Option<usize>,
    pub dim: bool,
}

pub struct Surface {
    pub fields_before: Vec<Field>,
    pub rows: Vec<Row>,
    pub at: usize,
    pub fields_after: Vec<Field>,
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
    actions: &[Action],
    x: u16,
    y: u16,
) -> Option<Option<usize>> {
    let box_area = placed(
        area,
        lines_in(total, area, before, after, !actions.is_empty()) as u16 + 2,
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
    let shown = shown_in(total, area, before, after, !actions.is_empty()) as u16;
    let from = window(at, total, most_in(area, before, after, !actions.is_empty()));
    if (y >= first) && (y < first + shown) {
        return Some(Some(from + (y - first) as usize));
    }

    let action_y = first + shown + 1 + after as u16 + u16::from(!actions.is_empty() && after > 0);
    if y != action_y {
        return Some(None);
    }
    let width = box_area.width.saturating_sub(2) as usize;
    let relative = x.saturating_sub(box_area.x + 1) as usize;
    // Dimmed buttons included. The arrows can land on one and Enter then says
    // why it will not act, so a pointer that ignored the same button would be
    // the quieter of two answers to the same question -- and silence is what
    // reads as a broken program. Availability styles the button; activating it
    // is what explains it.
    Some(
        button_positions(width, actions)
            .into_iter()
            .find_map(|(from, to, at)| (relative >= from && relative < to).then_some(at)),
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
            !surface.actions.is_empty(),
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
            !surface.actions.is_empty(),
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

    // One column for every value in the box, taken from the widest label rather
    // than from each label's own width. Indenting each value by its own label
    // put `in` and `directory name` -- the new-directory sub-box's pair -- eleven
    // cells apart, so the two things being typed did not line up with each other.
    let labels = surface
        .fields_before
        .iter()
        .chain(&surface.fields_after)
        .filter_map(|field| field.label)
        .map(|label| super::display_width(label) + 2)
        .max()
        .unwrap_or(0);

    let mut lines = Vec::new();
    for field in &surface.fields_before {
        lines.push(field_line(field, view, width, path, labels));
    }
    lines.push(Line::from(""));

    let room = (width as usize).saturating_sub(3);

    if surface.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            surface.empty.clone(),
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

    if !surface.fields_after.is_empty() || !surface.actions.is_empty() {
        lines.push(Line::from(""));
    }
    for field in &surface.fields_after {
        lines.push(field_line(field, view, width, path, labels));
    }
    if !surface.actions.is_empty() {
        if !surface.fields_after.is_empty() {
            lines.push(Line::from(""));
        }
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
    lines.push(Line::from(Span::styled(
        fit(&surface.footer, width as usize),
        view.theme.footer(),
    )));
    lines
}

/// Where each button sits on its row: start, end, and the row index it stands
/// for.
///
/// Rendering and hit-testing both come from here, so a button drawn somewhere is
/// a button pressable there by construction.
///
/// Buttons that do not fit share what room there is instead of running off the
/// end. Two full-width labels wanted 38 cells; below that the row was laid out
/// anyway, the terminal clipped whatever crossed the border, and the second
/// button became invisible *and* unclickable -- `hit` rejected the click for
/// being outside the box it had itself pushed the button out of.
fn button_positions(width: usize, actions: &[Action]) -> Vec<(usize, usize, usize)> {
    let gaps = actions.len().saturating_sub(1);
    let wanted: Vec<usize> = actions
        .iter()
        .map(|action| super::display_width(action.shown) + 4)
        .collect();

    let widths: Vec<usize> = if wanted.iter().sum::<usize>() + gaps <= width {
        wanted
    } else {
        // An equal share of what there is.
        let each = width.saturating_sub(gaps) / actions.len().max(1);
        wanted.iter().map(|wanted| each.min(*wanted)).collect()
    };

    let total = widths.iter().sum::<usize>() + gaps;
    let mut from = width.saturating_sub(total) / 2;
    actions
        .iter()
        .zip(widths)
        .map(|(action, wanted)| {
            // Clamped, so that a row too narrow for what is on it ends at the
            // border rather than past it. Anything squeezed to nothing sits at
            // the edge with no width, which draws as nothing and catches no
            // click -- both true of a button there is no room for.
            let start = from.min(width);
            let end = (start + wanted).min(width);
            from = end + 1;
            (start, end, action.at)
        })
        .collect()
}

/// One button, drawn to exactly the room it was given.
fn button(shown: &str, width: usize) -> String {
    if width < 2 {
        return String::new();
    }

    let label = super::elide_middle(shown, width.saturating_sub(4));
    match super::display_width(&label) + 4 <= width {
        true => format!("[ {label} ]"),
        // Too narrow for the padding before it is too narrow for the brackets:
        // the brackets are what says "button", so they are what survives.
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
        for most in [1usize, 3, 8, MOST] {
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

    /// A button is drawn inside the box at every width the box can be.
    ///
    /// Two full labels want 38 cells. Narrower than that, the row used to be laid
    /// out at its natural width anyway: the terminal clipped what crossed the
    /// border, so the second button was invisible -- and unclickable, because
    /// `hit` rejects a click outside the box it had pushed the button out of.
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

                // And they never sit on top of one another.
                for pair in positions.windows(2) {
                    assert!(pair[0].1 <= pair[1].0, "buttons overlap at width {width}");
                }
            }
        }
    }
}
