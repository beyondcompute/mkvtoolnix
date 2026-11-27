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
    let older_rows = lines.take(rows).count();
    shown.resize_with(rows, Line::default);
    shown.reverse();

    frame.render_widget(Paragraph::new(shown).block(block), area);

    let top_mark = usize::from(older_rows > 0);
    let bottom_mark = usize::from(offset > 0 || hidden_newer > 0);
    if top_mark > 0 || bottom_mark > 0 {
        super::overflow_marks(
            frame,
            view.layout,
            area,
            None,
            top_mark,
            1,
            1 + top_mark + bottom_mark,
            None,
        );
    }

    Page {
        area,
        through,
        rows,
        older_rows,
    }
}
