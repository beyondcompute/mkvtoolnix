//! Scrollable session diagnostics log pane.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{View, titled_block};
use crate::app::{LogPosition, Severity};

fn appearance(view: &View, severity: Severity) -> (&'static str, Style) {
    let mark = match severity {
        Severity::Refused => "·",
        Severity::Warning => "!",
        Severity::Failed => "×",
    };
    (mark, view.theme.severity(severity))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Age {
    Now,
    Earlier,
    Older,
}

impl Age {
    fn of(at: u128, now: u128) -> Self {
        match now.saturating_sub(at) {
            age if age < 60 * 60 * 1_000 => Self::Now,
            age if age < 24 * 60 * 60 * 1_000 => Self::Earlier,
            _ => Self::Older,
        }
    }

    fn caption(self) -> &'static str {
        match self {
            Self::Now => "just now",
            Self::Earlier => "earlier",
            Self::Older => "older",
        }
    }
}

fn rule(view: &View, label: &str, width: usize) -> Line<'static> {
    let caption = format!(" {label} ");
    let trailing = width.saturating_sub(caption.chars().count() + 1);
    Line::from(vec![
        Span::styled(caption, view.theme.dim().add_modifier(Modifier::ITALIC)),
        Span::styled("─".repeat(trailing), view.theme.dim()),
    ])
}

#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub area: Rect,
    pub through: usize,
    pub rows: usize,
    pub older_rows: usize,
}

pub fn render(frame: &mut Frame, area: Rect, view: &View, position: Option<LogPosition>) -> Page {
    let count = view.messages.len();
    let through = position.map_or(view.messages.len(), |position| {
        position.through.min(view.messages.len())
    });
    let offset = position.map_or(0, |position| position.offset);
    let hidden_newer = view.messages.len().saturating_sub(through);
    let newer = if hidden_newer > 0 {
        format!(" · +{hidden_newer} newer")
    } else {
        String::new()
    };
    let paging = if view.focus == super::Focus::Properties {
        ""
    } else {
        " · PgUp/PgDn"
    };
    let tail = if position.is_some() {
        " · End latest"
    } else {
        ""
    };
    let title = format!(" Messages ({count}){newer} · l close{paging}{tail} ");
    let block = titled_block(view.layout, view.theme, title, false);
    let body = block.inner(area);
    let rows = body.height as usize;
    let width = body.width as usize;
    let messages = &view.messages[..through];

    // Walk backwards so following a busy mux wraps only messages near the viewport.
    let mut lines = messages
        .iter()
        .enumerate()
        .rev()
        .flat_map(|(index, message)| {
            let newest = index + 1 == view.messages.len();
            let age = Age::of(message.at, view.now_ms);
            let mut lines = Vec::new();
            if newest {
                lines.push(rule(view, "newest", width));
            } else if index == 0 || Age::of(messages[index - 1].at, view.now_ms) != age {
                lines.push(rule(view, age.caption(), width));
            }

            let (mark, mut style) = appearance(view, message.severity);
            if newest {
                style = style.add_modifier(Modifier::BOLD);
            }

            let chunks = message
                .text
                .split('\n')
                .flat_map(|line| super::editor::wrap(line, width.saturating_sub(3)));
            lines.extend(chunks.enumerate().map(|(row, chunk)| {
                let gutter = if row == 0 {
                    format!(" {mark} ")
                } else {
                    "   ".to_owned()
                };
                Line::from(vec![
                    Span::styled(gutter, style),
                    Span::styled(chunk, style),
                ])
            }));
            lines.into_iter().rev()
        })
        .skip(offset);

    let mut shown: Vec<_> = lines.by_ref().take(rows).collect();
    let shown_len = shown.len();
    let older_extra = lines.take(rows.saturating_mul(16).max(1)).count();
    let older_rows = older_extra.min(rows);
    shown.resize_with(rows, Line::default);
    shown.reverse();

    frame.render_widget(Paragraph::new(shown).block(block), area);

    let below = offset.saturating_add(hidden_newer);
    let total = older_extra + shown_len + below;
    if rows > 0 && total > rows {
        super::scroll_track(
            frame,
            view.layout,
            view.theme,
            area,
            0,
            older_extra,
            rows,
            total,
            false,
        );
    }

    Page {
        area,
        through,
        rows,
        older_rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn message_log_draws_scrollbar_thumb_aligned_with_oldest_at_top_and_latest_at_bottom() {
        let render_bar = |messages: &[crate::app::Message], position: Option<LogPosition>| {
            let state = crate::model::State::default();
            let facts = crate::app::Facts::of(&state);
            let layout = crate::layout::Layout::default();
            let theme = crate::theme::Theme::dark();
            let mode = crate::app::Mode::Browsing;
            let view = View {
                messages,
                now_ms: 1_000,
                ..View::test_default(&state, &facts, &layout, &theme, &mode)
            };
            let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
            let mut page = None;
            terminal
                .draw(|frame| {
                    page = Some(render(frame, frame.area(), &view, position));
                })
                .unwrap();
            let bar: Vec<String> = (1..7)
                .map(|y| terminal.backend().buffer()[(59, y)].symbol().to_owned())
                .collect();
            (bar, page.expect("page"))
        };

        // Few messages fit cleanly without a scrollbar.
        let short = vec![crate::app::Message {
            text: "one warning".into(),
            severity: Severity::Warning,
            at: 900,
        }];
        assert!(!render_bar(&short, None).0.iter().any(|s| s == "\u{2551}"));

        // Overflowing log at latest (`None`): thumb rests at bottom, not top.
        let many: Vec<_> = (0..12)
            .map(|n| crate::app::Message {
                text: format!("entry {n}"),
                severity: Severity::Warning,
                at: 900,
            })
            .collect();
        let (latest, mut page) = render_bar(&many, None);
        assert_ne!(latest[0], "\u{2551}", "{latest:?}");
        assert_eq!(latest[5], "\u{2551}", "{latest:?}");

        // Page up to the oldest entry using `page.older_rows`: thumb rests at top, not bottom.
        let mut step_offset = 0usize;
        let mut oldest = latest;
        while page.older_rows > 0 {
            step_offset += page.older_rows;
            let next = render_bar(
                &many,
                Some(LogPosition {
                    through: many.len(),
                    offset: step_offset,
                }),
            );
            oldest = next.0;
            page = next.1;
        }
        assert_eq!(oldest[0], "\u{2551}", "{oldest:?}");
        assert_ne!(oldest[5], "\u{2551}", "{oldest:?}");
    }
}
