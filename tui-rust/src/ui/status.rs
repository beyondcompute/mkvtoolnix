//! The one row that is never dropped: what the keys do, and what just happened.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, View};

/// Shown when there is nothing more urgent to say. Without this the app is
/// undiscoverable, which is the failure mode of every terminal program that
/// assumes you already know it.
const HINTS: &[(&str, &str)] = &[
    ("↑↓", "move"),
    ("tab", "pane"),
    ("space", "copy"),
    ("⌥↑↓", "reorder"),
    ("enter", "edit"),
    ("q", "quit"),
];

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let line = match &view.message {
        Some(message) => Line::from(Span::styled(
            format!(" {message}"),
            Style::default().fg(Color::Black).bg(Color::Yellow),
        )),

        None => {
            let mut spans = vec![Span::raw(" ")];
            let mut used = 1usize;

            // Fitted rather than truncated. A hint cut mid-word ("q qu") is
            // worse than a missing one, and "quit" is the hint you must never
            // lose -- so it is reserved before anything else is added, and
            // HINTS is ordered least-essential-last.
            let quit = HINTS.last().expect("there is always a quit hint");
            let quit_cost = quit.0.chars().count() + quit.1.chars().count() + 3;

            for (key, what) in &HINTS[..HINTS.len() - 1] {
                let cost = key.chars().count() + what.chars().count() + 3;
                if used + cost + quit_cost > area.width as usize {
                    break;
                }
                spans.push(Span::styled(*key, Style::default().add_modifier(Modifier::BOLD)));
                spans.push(Span::styled(format!(" {what}  "), Style::default().fg(Color::DarkGray)));
                used += cost;
            }

            spans.push(Span::styled(quit.0, Style::default().add_modifier(Modifier::BOLD)));
            spans.push(Span::styled(format!(" {}  ", quit.1), Style::default().fg(Color::DarkGray)));
            used += quit_cost;

            // The destination earns the right-hand end: it is the one thing you
            // want to check before starting a mux.
            let destination = &view.state.global.destination;
            if !destination.is_empty() {
                let room = (area.width as usize).saturating_sub(used + 4);
                if room > 8 {
                    let name = destination.rsplit('/').next().unwrap_or(destination);
                    spans.push(Span::styled(
                        format!("→ {}", elide_start(name, room)),
                        Style::default().fg(Color::Green),
                    ));
                }
            }

            Line::from(spans)
        }
    };

    frame.render_widget(Paragraph::new(line), area);
}
