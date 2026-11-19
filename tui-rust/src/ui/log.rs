//! A scrollable view of the session diagnostics.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{titled_block, View};
use crate::app::{LogPosition, Severity};

fn appearance(view: &View, severity: Severity) -> (&'static str, Style) {
    let (mark, color) = match severity {
        Severity::Refused => ("·", view.theme.text),
        Severity::Warning => ("!", view.theme.accent),
        Severity::Failed => ("×", view.theme.alert),
    };
    (mark, Style::default().fg(color))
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

/// A caption with a rule trailing off it, which is what makes the pane legible
/// at a glance: a bare word floating on a row reads as another message, a word
/// with a line drawn out of it reads as a divider between two groups.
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
    let title = if position.is_some() {
        format!(" Messages ({count}) · l close · PgUp/PgDn · End latest ")
    } else {
        format!(" Messages ({count}) · l close · PgUp/PgDn ")
    };
    let block = titled_block(view.layout, view.theme, title, false);
    let body = block.inner(area);
    let rows = body.height as usize;
    let width = body.width as usize;
    let through = position.map_or(view.messages.len(), |position| {
        position.through.min(view.messages.len())
    });
    let offset = position.map_or(0, |position| position.offset);
    let messages = &view.messages[..through];

    // Work backwards so following a busy mux wraps only the messages near the viewport.
    let mut lines = messages
        .iter()
        .enumerate()
        .rev()
        .flat_map(|(index, message)| {
            let newest = index + 1 == through;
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

    Page {
        area,
        through,
        rows,
        older_rows,
    }
}
