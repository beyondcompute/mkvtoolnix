//! A question, asked where the thing being questioned was.
//!
//! This was a row in the status bar. The bar is where things that *have
//! happened* are reported, and both questions raised here follow a box closing
//! -- replacing a configuration, overwriting an output -- so the question read
//! as a report of something already done, in the place a report would appear,
//! at the moment the surface that raised it vanished.
//!
//! It replaces that surface rather than sitting over it: `Mode` holds one
//! surface at a time, so answering returns to the table rather than to a box
//! that is still open behind this one.
//!
//! The buttons name their keys instead of being a cursor. `y` and `n` are the
//! answer, deliberately with no Enter -- see `CONFIRM_KEYS`: the question
//! arrives *after* an Enter, and a second buffered or repeated one would make
//! replacing a whole configuration a habitual double press. Nothing here is
//! selected, so nothing here can be activated by leaning on a key.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::{fit, path_box, View};

/// The two answers, in the order they are drawn. `at` is what `hit` reports.
fn answers() -> Vec<path_box::Action> {
    vec![
        path_box::Action {
            shown: "y  yes",
            chosen: false,
            available: true,
            at: 1,
        },
        path_box::Action {
            shown: "n  no",
            chosen: false,
            available: true,
            at: 0,
        },
    ]
}

/// Where the box lands, worked out once from the question it has to hold.
///
/// The same shape `path_box::Placement` has and for the same reason: the
/// drawing and the hit-testing ask this rather than each other.
struct Placement {
    area: Rect,
    lines: Vec<String>,
    buttons_y: u16,
}

impl Placement {
    fn of(area: Rect, question: &str) -> Self {
        let width = path_box::box_width(area);
        let lines = super::editor::wrap(question, width.saturating_sub(4) as usize);

        // Borders, the question, a blank, the buttons, and the footer.
        let height = (lines.len() as u16 + 5).min(area.height);
        let area = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };

        Self {
            buttons_y: area.y + 1 + lines.len() as u16 + 1,
            area,
            lines,
        }
    }

    fn holds(&self, x: u16, y: u16) -> bool {
        x >= self.area.x
            && x < self.area.x + self.area.width
            && y >= self.area.y
            && y < self.area.y + self.area.height
    }

    fn inner(&self) -> usize {
        self.area.width.saturating_sub(2) as usize
    }
}

/// What a click means: `None` for a click outside the box, `Some(None)` for one
/// inside it that answers nothing, and `Some(Some(answer))` on a button.
///
/// A click is not a buffered keystroke, so the buttons are pressable even though
/// Enter is not bound: the gesture that would make a double press dangerous is
/// the one this surface deliberately does not accept.
pub fn hit(area: Rect, question: &str, x: u16, y: u16) -> Option<Option<bool>> {
    let placement = Placement::of(area, question);
    if !placement.holds(x, y) {
        return None;
    }
    if y != placement.buttons_y {
        return Some(None);
    }

    let relative = x.saturating_sub(placement.area.x + 1) as usize;
    Some(
        path_box::button_positions(placement.inner(), &answers())
            .into_iter()
            .find_map(|(from, to, at)| (relative >= from && relative < to).then_some(at == 1)),
    )
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(confirm) = view.mode.confirming() else {
        return;
    };

    let placement = Placement::of(area, confirm.question());
    let width = placement.inner();

    let mut lines: Vec<Line<'static>> = placement
        .lines
        .iter()
        .map(|line| Line::from(Span::styled(format!(" {line}"), view.theme.notice())))
        .collect();
    lines.push(Line::from(""));

    let actions = answers();
    let mut spans = Vec::new();
    let mut used = 0;
    for ((from, to, _), action) in path_box::button_positions(width, &actions)
        .into_iter()
        .zip(&actions)
    {
        spans.push(Span::raw(" ".repeat(from.saturating_sub(used))));
        spans.push(Span::styled(
            path_box::button(action.shown, to - from),
            Style::default().fg(view.theme.text),
        ));
        used = to;
    }
    lines.push(Line::from(spans));

    // Escape answers no, and is the one key here the buttons do not name.
    lines.push(Line::from(Span::styled(
        fit(" esc cancel", width),
        view.theme.footer(),
    )));

    frame.render_widget(Clear, placement.area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(" confirm ", view.theme.heading())),
            true,
        )),
        placement.area,
    );
}
