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

/// Rendered interactive geometry of a confirmation dialog, emitted directly by `render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub area: Rect,
    pub buttons: Vec<(Rect, bool)>,
}

impl Rendered {
    /// Hit-tests `(x, y)`: `None` outside the box, `Some(None)` inside off buttons,
    /// `Some(Some(answer))` on a visible button.
    pub fn hit(&self, x: u16, y: u16) -> Option<Option<bool>> {
        let point = (x, y).into();
        if !self.area.contains(point) {
            return None;
        }
        Some(
            self.buttons
                .iter()
                .find_map(|(rect, answer)| rect.contains(point).then_some(*answer)),
        )
    }
}

struct Placement {
    area: Rect,
    inner: Rect,
    lines: Vec<String>,
    #[cfg(test)]
    buttons_y: u16,
}

impl Placement {
    fn of(area: Rect, question: &str) -> Self {
        let width = area.width.saturating_sub(8).clamp(20, 72).min(area.width);
        let lines = super::editor::wrap(question, width.saturating_sub(4) as usize);

        let height = (lines.len() as u16 + 5).min(area.height);
        let area = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };
        let inner = Rect {
            x: area.x + 1.min(width),
            y: area.y + 1.min(height),
            width: width.saturating_sub(2),
            height: height.saturating_sub(2),
        };

        Self {
            #[cfg(test)]
            buttons_y: area.y + 1 + lines.len() as u16 + 1,
            area,
            inner,
            lines,
        }
    }
}

fn build(
    area: Rect,
    question: &str,
    chosen: Option<bool>,
    theme: &crate::theme::Theme,
) -> (Vec<Line<'static>>, Rendered) {
    let placement = Placement::of(area, question);
    let width = usize::from(placement.inner.width);

    let mut lines: Vec<Line<'static>> = placement
        .lines
        .iter()
        .map(|line| Line::from(Span::styled(format!(" {line}"), theme.notice())))
        .collect();
    lines.push(Line::from(""));

    let buttons_row = lines.len();
    let (action_line, raw_buttons) = path_box::action_line_with_rects(
        placement.inner.x,
        placement.inner.y.saturating_add(buttons_row as u16),
        width,
        &answers(chosen),
        theme,
    );
    lines.push(action_line);

    let footer = format!(" {}", crate::app::confirm_keys_row(chosen.is_some()));
    lines.push(Line::from(Span::styled(
        fit(&footer, width),
        theme.footer(),
    )));

    let buttons = if placement.inner.width > 0 && buttons_row < usize::from(placement.inner.height)
    {
        raw_buttons
            .into_iter()
            .map(|(rect, at)| (rect, at == 1))
            .collect()
    } else {
        Vec::new()
    };

    (
        lines,
        Rendered {
            area: placement.area,
            buttons,
        },
    )
}

/// Hit-tests a click at `(x, y)`: `None` outside the box, `Some(None)` inside off buttons, `Some(Some(answer))` on a button.
pub fn hit(area: Rect, question: &str, x: u16, y: u16) -> Option<Option<bool>> {
    build(area, question, None, &crate::theme::Theme::dark())
        .1
        .hit(x, y)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<Rendered> {
    let confirm = view.mode.confirming()?;

    let (lines, rendered) = build(area, confirm.question(), confirm.chosen(), view.theme);

    frame.render_widget(Clear, rendered.area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(" confirm ", view.theme.heading())),
            true,
        )),
        rendered.area,
    );
    Some(rendered)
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
        let buttons = path_box::button_positions(usize::from(placement.inner.width), &answers(None));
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

        let mut app = crate::app::App::new(crate::preview::sample_state());
        app.confirm_incomplete_mux(false, None);
        let mut preview =
            crate::preview::Preview::from_app(app).layout(crate::layout::Layout::default());
        let tiny_question = preview
            .app()
            .mode()
            .confirming()
            .expect("a confirmation dialog")
            .question()
            .to_owned();
        for width in [0u16, 1, 19, 20] {
            for height in [0u16, 24] {
                let tiny = Rect::new(0, 0, width, height);
                let buffer = preview.render(width, height).buffer;
                assert_eq!(buffer.area, tiny);
                assert_eq!(
                    hit(tiny, &tiny_question, 0, height / 2).is_some(),
                    width > 0 && height > 0
                );
                for y in 0..height {
                    assert_eq!(hit(tiny, &tiny_question, width, y), None);
                }
                for x in 0..=width {
                    assert_eq!(hit(tiny, &tiny_question, x, height), None);
                }
            }
        }
    }
}
