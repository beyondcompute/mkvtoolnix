//! The one row that is never dropped: what the keys do, and what just happened.
//!
//! Hints come from the keymap, and each is dimmed when its action would do
//! nothing right now -- at the last track, "reorder" is greyed rather than
//! offered. A hint that silently does nothing costs more trust than a missing
//! one.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, style, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let line = match &view.message {
        // The one place an absolute foreground is defensible: a yellow
        // background is light in every palette, so black on it reads on either
        // theme. Reversing would be theme-safe too but would lose the yellow,
        // which is what makes a message look like a message.
        Some(message) => Line::from(Span::styled(
            format!(" {message}"),
            Style::default().fg(Color::Black).bg(Color::Yellow),
        )),

        None => {
            let mut spans = vec![Span::raw(" ")];
            let mut used = 1usize;

            // "quit" is reserved before anything else is fitted: it is the one
            // hint you must never lose, and dropping hints beats truncating one
            // mid-word.
            let quit_cost = view
                .hints
                .last()
                .map(|(hint, _, _)| hint.chars().count() + 7)
                .unwrap_or(0);

            let count = view.hints.len();

            for (index, (hint, label, available)) in view.hints.iter().enumerate() {
                let is_last = index + 1 == count;
                let cost = hint.chars().count() + label.chars().count() + 3;

                if !is_last && used + cost + quit_cost > area.width as usize {
                    continue;
                }

                let (key_style, label_style) = if *available {
                    (style::normal().add_modifier(Modifier::BOLD), style::normal())
                } else {
                    // Dimmed, not hidden: the key still exists, it just would not
                    // do anything here, and a hint that vanishes and reappears is
                    // harder to learn than one that greys out.
                    (style::dim(), style::dim())
                };

                spans.push(Span::styled(*hint, key_style));
                spans.push(Span::styled(format!(" {label}  "), label_style));
                used += cost;
            }

            // The destination earns the right-hand end: it is the one thing you
            // check before starting a mux.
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
