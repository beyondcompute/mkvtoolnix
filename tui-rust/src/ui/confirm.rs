//! Confirmation modal dialog surface.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::{View, fit, path_box};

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

    let inner_right = placement.area.x + placement.area.width.saturating_sub(1);
    let inner_bottom = placement.area.y + placement.area.height.saturating_sub(1);
    if x <= placement.area.x
        || x >= inner_right
        || y <= placement.area.y
        || y >= inner_bottom
        || y != placement.buttons_y
    {
        return Some(None);
    }

    let relative = (x - (placement.area.x + 1)) as usize;
    Some(
        path_box::button_positions(placement.inner(), &answers(None))
            .into_iter()
            .find_map(|(from, to, at)| {
                (to.saturating_sub(from) >= 2 && relative >= from && relative < to)
                    .then_some(at == 1)
            }),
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

    lines.push(path_box::action_line(
        width,
        &answers(confirm.chosen()),
        view.theme,
    ));

    let footer = format!(" {}", crate::app::confirm_keys_row(confirm.chosen().is_some()));
    lines.push(Line::from(Span::styled(
        fit(&footer, width),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_clicks_and_clipped_buttons_never_confirm() {
        // Narrow terminal (width 19..=21): left/right border on buttons_y must not fire Yes/No.
        for width in [19u16, 20, 21] {
            let area = Rect::new(0, 0, width, 10);
            let placement = Placement::of(area, "Replace?");
            assert_eq!(
                hit(area, "Replace?", placement.area.x, placement.buttons_y),
                Some(None),
                "left border at width {width} must not confirm"
            );
            assert_eq!(
                hit(
                    area,
                    "Replace?",
                    placement.area.x + placement.area.width - 1,
                    placement.buttons_y
                ),
                Some(None),
                "right border at width {width} must not confirm"
            );
        }

        // Short terminal (height 4): buttons_y lands on the bottom border and is clipped.
        let short = Rect::new(0, 0, 60, 4);
        let placement = Placement::of(short, "Replace?");
        assert_eq!(
            placement.buttons_y,
            placement.area.y + placement.area.height - 1
        );
        for x in placement.area.x..placement.area.x + placement.area.width {
            assert_eq!(
                hit(short, "Replace?", x, placement.buttons_y),
                Some(None),
                "clipped bottom-border click at x={x} must not confirm"
            );
        }

        // Normal terminal: clicking inside yes/no buttons still works.
        let normal = Rect::new(0, 0, 80, 24);
        let placement = Placement::of(normal, "Replace?");
        let buttons = path_box::button_positions(placement.inner(), &answers(None));
        let (yes_from, _, _) = buttons.iter().find(|(_, _, at)| *at == 1).copied().unwrap();
        let (no_from, _, _) = buttons.iter().find(|(_, _, at)| *at == 0).copied().unwrap();
        assert_eq!(
            hit(
                normal,
                "Replace?",
                placement.area.x + 1 + yes_from as u16,
                placement.buttons_y
            ),
            Some(Some(true))
        );
        assert_eq!(
            hit(
                normal,
                "Replace?",
                placement.area.x + 1 + no_from as u16,
                placement.buttons_y
            ),
            Some(Some(false))
        );
    }
}
