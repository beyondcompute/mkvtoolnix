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
    /// Drawn in a hue of its own, because it is a different kind of thing from
    /// the rows around it. What kind is the caller's business -- this only says
    /// that it is not one of its neighbours, the way `dim` only says that it is
    /// not what the list is for.
    pub apart: bool,
    /// Which position this row has in an ordered set, drawn in the blank the
    /// mark column already leaves between the tick and the name. `None` leaves
    /// that blank alone, which is every row of a box with no order to show.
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

pub(super) fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 72)
}

fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

/// Where every part of the box lands, worked out once from what is in it.
///
/// This was three functions over the same four loose parameters, each
/// recomputing the others, plus a fourth copy of the arithmetic inline in `hit`
/// -- and the drawing and the hit-testing each rebuilt the whole box from
/// scratch. A `debug_assert_eq!` in `render` compared two of the four, which is
/// the shape of a duplication somebody had already noticed.
///
/// Both callers take the surface and ask this, so a box is now hit-tested where
/// it is drawn by construction rather than by agreement.
struct Placement {
    area: Rect,
    /// Listing rows there is room for, and how many of them there are.
    most: usize,
    shown: usize,
    /// The first listing row drawn, which the selection has to stay inside.
    from: usize,
    /// Screen rows of the first listed entry and of the button line.
    rows_y: u16,
    actions_y: u16,
}

impl Placement {
    fn of(area: Rect, surface: &Surface) -> Self {
        let before = surface.fields_before.len();
        let after = surface.fields_after.len();
        let actions = !surface.actions.is_empty();

        // A blank line separates the listing from whatever is under it, and a
        // second one separates trailing fields from the buttons.
        let lower = usize::from(after > 0 || actions);
        let action_lines = usize::from(actions) + usize::from(actions && after > 0);
        let furniture = 4 + before + after + lower + action_lines;

        let most = (area.height as usize)
            .saturating_sub(furniture)
            .clamp(1, MOST);
        let shown = surface.rows.len().min(most);

        // An empty listing still draws its one "nothing here" line, so what is
        // below it sits where it would with a single row.
        let drawn = shown.max(1);
        let lines = before + 1 + drawn + lower + after + action_lines + 1;

        let width = box_width(area);
        let height = (lines as u16 + 2).min(area.height);
        let area = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };

        // One border and one field row per `fields_before`, then the blank.
        let rows_y = area.y + 1 + before as u16 + 1;

        Self {
            area,
            most,
            shown,
            from: window(surface.at, surface.rows.len(), most),
            rows_y,
            actions_y: rows_y
                + drawn as u16
                + lower as u16
                + after as u16
                + u16::from(actions && after > 0),
        }
    }

    fn holds(&self, x: u16, y: u16) -> bool {
        x >= self.area.x
            && x < self.area.x + self.area.width
            && y >= self.area.y
            && y < self.area.y + self.area.height
    }

    /// The width the block's contents are drawn into.
    fn inner(&self) -> usize {
        self.area.width.saturating_sub(2) as usize
    }
}

pub fn hit(area: Rect, surface: &Surface, x: u16, y: u16) -> Option<Option<usize>> {
    let placement = Placement::of(area, surface);
    if !placement.holds(x, y) {
        return None;
    }

    if y >= placement.rows_y && y < placement.rows_y + placement.shown as u16 {
        return Some(Some(placement.from + (y - placement.rows_y) as usize));
    }

    if y != placement.actions_y {
        return Some(None);
    }
    let width = placement.inner();
    let relative = x.saturating_sub(placement.area.x + 1) as usize;
    // Dimmed buttons included. The arrows can land on one and Enter then says
    // why it will not act, so a pointer that ignored the same button would be
    // the quieter of two answers to the same question -- and silence is what
    // reads as a broken program. Availability styles the button; activating it
    // is what explains it.
    Some(
        button_positions(width, &surface.actions)
            .into_iter()
            .find_map(|(from, to, at)| (relative >= from && relative < to).then_some(at)),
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
    let width = placement.inner() as u16;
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
        for row in surface
            .rows
            .iter()
            .skip(placement.from)
            .take(placement.most)
        {
            let style = if row.chosen {
                view.theme.text_entry()
            } else if row.dim {
                view.theme.dim()
            } else if row.apart {
                // The theme's blue, which is the one hue the sixteen ANSI
                // colours do not give in a form that survives both grounds --
                // see `Theme::glyph_blue`. It carries chapters and tags in the
                // table, which is the same kind of statement: this row is
                // metadata, not material.
                Style::default().fg(view.theme.glyph_blue)
            } else {
                Style::default().fg(view.theme.text)
            };
            // Three cells, however much is in them, so the names line up in
            // every state -- and the tick keeps its own column in all of them.
            // The order goes in the leading blank, to the tick's left: the tick
            // is the thing you scan the column for, so it is the thing that
            // should not move, and a superscript pushed against the name reads
            // as part of it.
            let tick = if row.marked { "\u{2713}" } else { " " };
            let marks = match row.order {
                Some(order) => format!("{order}{tick} "),
                None => format!(" {tick} "),
            };

            let shown = super::elide_middle(&row.shown, room.saturating_sub(2));

            // Padded to the box's width, so the chosen row is a band of one
            // length rather than one that measures whatever name it landed on.
            // A highlight that changes width as the cursor moves reads as the
            // rows changing rather than the cursor.
            let used = super::display_width(&marks) + super::display_width(&shown);
            lines.push(Line::from(vec![
                Span::styled(marks, style),
                Span::styled(shown, style),
                Span::styled(" ".repeat((width as usize).saturating_sub(used)), style),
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
pub(super) fn button_positions(width: usize, actions: &[Action]) -> Vec<(usize, usize, usize)> {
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
pub(super) fn button(shown: &str, width: usize) -> String {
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
