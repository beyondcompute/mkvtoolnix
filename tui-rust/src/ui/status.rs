//! The one row that is never dropped: what the keys do, and what just happened.
//!
//! Hints come from the keymap, and each is dimmed when its action would do
//! nothing right now -- at the last track, "reorder" is greyed rather than
//! offered. A hint that silently does nothing costs more trust than a missing
//! one.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let rows = area.height.max(1) as usize;
    let width = area.width as usize;

    // The output owns the last row. It used to trail off the end of the hints
    // and so was the first thing dropped on a narrow terminal -- which is
    // exactly backwards: it is the one thing you check before pressing the key
    // that writes a file.
    let mut lines: Vec<Line> = Vec::new();

    // A running mux takes the message row. It is the only thing happening, it
    // is minutes long, and the keys that matter while it runs are on the row
    // below.
    let message = if let Some(confirm) = view.mode.confirming() {
        // On the message row, where anything else that just happened would be:
        // it is the newest fact, and the keys that answer it are named in it
        // rather than left to the bar below.
        Some(Line::from(vec![
            Span::styled(format!(" {}", confirm.question()), view.theme.notice()),
            Span::styled("  y / n", view.theme.dim()),
        ]))
    } else if view.state.muxing {
        Some(progress_row(view, area.width))
    } else if view.encoding.running() {
        Some(encoding_row(view, area.width, view.encoding.percent(), view.elapsed_ms))
    } else {
        view.message.as_ref().map(|message| Line::from(Span::styled(format!(" {message}"), view.theme.notice())))
    };

    // The output shares the last row rather than owning it. Owning it cost the
    // hints half their space -- four of them fell off at a hundred columns --
    // and a bar is for both. Its width is reserved before the hints are laid
    // out, so it is never the thing that gets dropped.
    let editing = view.mode.entering_what(crate::app::Editing::Destination);
    let output = destination_row(view, area.width);
    let output_cost = if editing.is_some() { width } else { output.spans.iter().map(|span| span.content.chars().count()).sum() };

    let for_hints = rows;
    let mut row: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1usize;

    let count = view.hints.len();
    let quit_cost = view.hints.last().map(|(hint, label, _)| hint.chars().count() + label.chars().count() + 3).unwrap_or(0);

    for (index, (hint, label, available)) in view.hints.iter().enumerate() {
        let is_last = index + 1 == count;
        let cost = hint.chars().count() + label.chars().count() + 3;
        let last_row = lines.len() + 1 >= for_hints;

        if used + cost > width && !last_row {
            lines.push(Line::from(std::mem::replace(&mut row, vec![Span::raw(" ")])));
            used = 1;
        }

        // Out of rows: drop what does not fit rather than truncating a hint
        // mid-word, and keep the room quit and the output were promised.
        if !is_last && last_row && used + cost + quit_cost + output_cost > width {
            continue;
        }

        let (key_style, label_style) = if *available {
            (view.theme.heading(), view.theme.normal())
        } else {
            // Dimmed, not hidden: the key still exists, it just would not do
            // anything here, and a hint that vanishes and reappears is harder to
            // learn than one that greys out.
            (view.theme.dim(), view.theme.dim())
        };

        row.push(Span::styled(*hint, key_style));
        row.push(Span::styled(format!(" {label}  "), label_style));
        used += cost;
    }

    lines.push(Line::from(row));

    // A message displaces the first row of hints rather than the output: it is
    // the newer fact, and the output is the standing one.
    if let Some(message) = message {
        lines.insert(0, message);
        lines.truncate(for_hints);
    }

    // Padded to the bar's height first. The hints only start a second row when
    // they overflow, so on a wide terminal there was one line in a two-line bar:
    // the output went onto the end of the hints and the row below stayed blank.
    // It belongs on the last row of the bar, not the last row the hints happened
    // to need.
    while lines.len() < rows {
        lines.push(Line::from(Span::raw(" ")));
    }

    // Onto the end of that row, or alone on it when it is being edited -- then
    // it wants the width, and the hints have said what they can.
    if let Some(last) = lines.last_mut() {
        let used: usize = last.spans.iter().map(|span| span.content.chars().count()).sum();

        if editing.is_some() {
            *last = output;
        } else if !output.spans.is_empty() && used + output_cost <= width {
            last.spans.push(Span::raw(" ".repeat(width - used - output_cost)));
            last.spans.extend(output.spans);
        }
    }

    frame.render_widget(Paragraph::new(lines), area);
}

/// A bar for the mux in progress.
///
/// Filled with spaces on the accent rather than drawn with block characters:
/// the blocks tile badly between cells in plenty of fonts, which is the same
/// reason the scrollbar's thumb is a box-drawing character rather than a block.
fn progress_row(view: &View, width: u16) -> Line<'static> {
    let percent = view.progress.unwrap_or(0).min(100);
    let label = format!(" muxing {percent:>3}%  ");

    let room = (width as usize).saturating_sub(label.chars().count() + 14);
    let filled = room * percent as usize / 100;

    Line::from(vec![
        Span::styled(label, view.theme.heading()),
        Span::styled(" ".repeat(filled), Style::default().bg(view.theme.accent)),
        Span::styled(" ".repeat(room.saturating_sub(filled)), Style::default().bg(view.theme.editable_ground)),
        Span::styled("  m stops", view.theme.dim()),
    ])
}

/// The encoder's progress, told apart from the mux's on sight.
///
/// Two things that run in the background, take minutes, and report a
/// percentage. A bar that looked the same for both would need to be read to
/// know which one you were waiting for -- and they can be waited on in the same
/// session, one after the other, which is when the confusion costs something.
///
/// Two differences rather than one, because either alone is a colour: the hue
/// is the destination's, not the frame's, and the bar is stippled rather than
/// solid. The stipple also survives a terminal that renders our two greens
/// alike, which is a thing terminals do.
fn encoding_row(view: &View, width: u16, percent: Option<u8>, elapsed_ms: u128) -> Line<'static> {
    let label = match percent {
        Some(percent) => format!(" encoding {:>3}%  ", percent.min(100)),
        // No fraction rather than a wrong one. ffmpeg does not always know how
        // long a source is, and inventing a number is worse than admitting to
        // the one thing that is certain: it is running.
        None => " encoding       ".to_owned(),
    };

    let room = (width as usize).saturating_sub(label.chars().count() + 14);

    let bar = match percent {
        Some(percent) => {
            let filled = room * (percent.min(100)) as usize / 100;
            vec![
                // U+2593, three-quarter shade. A block rather than a
                // background, so the bar carries its colour in the glyph and
                // reads as woven rather than painted.
                Span::styled("\u{2593}".repeat(filled), Style::default().fg(view.theme.destination)),
                Span::styled("\u{2591}".repeat(room.saturating_sub(filled)), view.theme.read_only()),
            ]
        }
        // A block sliding along an empty track. It says the same thing a
        // fraction says -- something is happening -- without claiming to know
        // how much is left.
        None => {
            const WIDE: usize = 8;
            let travel = room.saturating_sub(WIDE).max(1);
            let at = ((elapsed_ms / 60) as usize) % (travel * 2);
            let at = if at < travel { at } else { travel * 2 - at };

            vec![
                Span::styled("\u{2591}".repeat(at), view.theme.read_only()),
                Span::styled("\u{2593}".repeat(WIDE.min(room)), Style::default().fg(view.theme.destination)),
                Span::styled("\u{2591}".repeat(room.saturating_sub(at + WIDE)), view.theme.read_only()),
            ]
        }
    };

    let mut spans =
        vec![Span::styled(label, Style::default().fg(view.theme.destination).add_modifier(Modifier::BOLD))];
    spans.extend(bar);
    spans.push(Span::styled("  e stops", view.theme.dim()));

    Line::from(spans)
}

/// The output path, and the caret when it is being edited.
///
/// Whole, and elided at the *start* when it does not fit: two outputs in one
/// session differ at the end far more often than at the beginning.
fn destination_row(view: &View, width: u16) -> Line<'static> {
    let editing = view.mode.entering_what(crate::app::Editing::Destination);

    let Some(prompt) = editing else {
        let destination = &view.state.global.destination;
        if destination.is_empty() {
            return Line::from(Span::raw(""));
        }

        return Line::from(vec![
            // An arrow rather than the word. It points at the file that is
            // about to be written, which is all the word was saying, and it
            // buys back six columns on the row that runs out of them first.
            Span::styled(" \u{2192} ", view.theme.dim()),
            // Its own hue, not the frame's: this is what you check before
            // pressing the key that writes a file, and sharing a colour with
            // "which pane am I in" made it read as more of that.
            Span::styled(
                elide_start(destination, (width as usize).saturating_sub(4)),
                Style::default().fg(view.theme.destination),
            ),
        ]);
    };

    let room = (width as usize).saturating_sub(10);
    let characters: Vec<char> = prompt.value().chars().collect();
    let start = (prompt.caret() + 1).saturating_sub(room.max(1));
    let at = prompt.caret() - start;
    let window: Vec<char> = characters[start.min(characters.len())..].iter().copied().take(room).collect();

    let before: String = window.iter().take(at).collect();
    let under = window.get(at).copied().unwrap_or(' ');
    let after: String = window.iter().skip(at + 1).collect();

    Line::from(vec![
        Span::styled(format!(" {}  ", prompt.label()), view.theme.heading()),
        Span::styled(before, Style::default().fg(view.theme.destination)),
        Span::styled(under.to_string(), Style::default().add_modifier(ratatui::style::Modifier::REVERSED)),
        Span::styled(after, Style::default().fg(view.theme.destination)),
    ])
}
