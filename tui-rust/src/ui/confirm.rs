//! Confirmation modal dialog surface.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::{fit, path_box, View};

fn answers(chosen: Option<bool>) -> Vec<path_box::Action> {
    vec![
        path_box::Action {
            shown: "y  yes",
            chosen: chosen == Some(true),
            available: true,
            at: 1,
        },
        path_box::Action {
            shown: "n  no",
            chosen: chosen == Some(false),
            available: true,
            at: 0,
        },
    ]
}

struct Placement {
    area: Rect,
    lines: Vec<String>,
    buttons_y: u16,
}

impl Placement {
    fn of(area: Rect, question: &str) -> Self {
        let width = path_box::box_width(area);
        let lines = super::editor::wrap(question, width.saturating_sub(4) as usize);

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

/// Hit-tests a click at `(x, y)`: `None` outside the box, `Some(None)` inside off buttons, `Some(Some(answer))` on a button.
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
        path_box::button_positions(placement.inner(), &answers(None))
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

    let actions = answers(confirm.chosen());
    let mut spans = Vec::new();
    let mut used = 0;
    for ((from, to, _), action) in path_box::button_positions(width, &actions)
        .into_iter()
        .zip(&actions)
    {
        spans.push(Span::raw(" ".repeat(from.saturating_sub(used))));
        let style = match action.chosen {
            true => view.theme.text_entry(),
            false => Style::default().fg(view.theme.text),
        };
        spans.push(Span::styled(
            path_box::button(action.shown, to - from),
            style,
        ));
        used = to;
    }
    lines.push(Line::from(spans));

    let footer = match confirm.chosen().is_some() {
        true => " arrows choose  enter answers  esc cancel",
        false => " arrows choose  esc cancel",
    };
    lines.push(Line::from(Span::styled(
        fit(footer, width),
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
