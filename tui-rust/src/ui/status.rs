//! The one row that is never dropped: what the keys do, and what just happened.
//!
//! Hints come from the keymap, and each is dimmed when its action would do
//! nothing right now -- at the last track, "reorder" is greyed rather than
//! offered. A hint that silently does nothing costs more trust than a missing
//! one.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let lines = match &view.message {
        // A message takes the first row and leaves the second to the hints, so
        // saying something does not also take the keys away.
        Some(message) => vec![Line::from(Span::styled(format!(" {message}"), view.theme.notice()))],

        None => {
            // Wrapped across the rows rather than dropped off the end. Which
            // keys existed used to depend on how wide the terminal was, and a
            // bar that hides the key you are hunting for is worse than one row
            // of screen.
            let mut rows: Vec<Vec<Span>> = vec![vec![Span::raw(" ")]];
            let mut used = 1usize;

            let room = area.width as usize;
            let available_rows = area.height.max(1) as usize;
            let count = view.hints.len();

            // "quit" is reserved before anything else is fitted: it is the one
            // hint you must never lose. It only bites on the last row -- until
            // then there is somewhere else to put things.
            let quit_cost = view.hints.last().map(|(hint, label, _)| hint.chars().count() + label.chars().count() + 3).unwrap_or(0);

            for (index, (hint, label, available)) in view.hints.iter().enumerate() {
                let is_last = index + 1 == count;
                let cost = hint.chars().count() + label.chars().count() + 3;
                let last_row = rows.len() >= available_rows;

                if used + cost > room && !last_row {
                    rows.push(vec![Span::raw(" ")]);
                    used = 1;
                }

                // Out of rows: drop what does not fit rather than truncating a
                // hint mid-word, and keep the room quit was promised.
                if !is_last && last_row && used + cost + quit_cost > room {
                    continue;
                }

                let (key_style, label_style) = if *available {
                    (view.theme.heading(), view.theme.normal())
                } else {
                    // Dimmed, not hidden: the key still exists, it just would not
                    // do anything here, and a hint that vanishes and reappears is
                    // harder to learn than one that greys out.
                    (view.theme.dim(), view.theme.dim())
                };

                let row = rows.last_mut().expect("a row");
                row.push(Span::styled(*hint, key_style));
                row.push(Span::styled(format!(" {label}  "), label_style));
                used += cost;
            }

            // The destination earns the right-hand end: it is the one thing you
            // check before starting a mux.
            let destination = &view.state.global.destination;
            if !destination.is_empty() {
                let room = (area.width as usize).saturating_sub(used + 4);
                if room > 8 {
                    let name = destination.rsplit('/').next().unwrap_or(destination);
                    // Its own hue, not the frame's: this is what you check
                    // before pressing the key that writes a file, and sharing a
                    // colour with "which pane am I in" made it read as more of
                    // that.
                    let row = rows.last_mut().expect("a row");
                    row.push(Span::styled("→ ", view.theme.dim()));
                    row.push(Span::styled(elide_start(name, room), Style::default().fg(view.theme.destination)));
                }
            }

            rows.into_iter().map(Line::from).collect()
        }
    };

    frame.render_widget(Paragraph::new(lines), area);
}
