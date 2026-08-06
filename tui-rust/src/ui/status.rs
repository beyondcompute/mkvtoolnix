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

use super::{caret_window, display_width, elide_start, View};

/// Which hints are shown, and in which order.
///
/// Contextual hints that would do nothing are gone rather than greyed. The two
/// kinds earn different treatment: a global key is part of the program --
/// quitting, opening, moving between panes -- so it stays and greys, because
/// its absence would read as a capability having disappeared. A contextual key
/// is about the row under the cursor, and on a row it does not apply to there
/// is nothing to say, so it leaves.
///
/// On a chapters row that is the difference between three bright entries and
/// eleven with eight of them dim, which is a bar that has stopped being read.
///
/// Global first, contextual last, and that order is the reason the split works
/// at all. The global set is the same on every row, so anchoring it at the front
/// means it never moves: `q` is where `q` was, and the eye learns the row once.
/// The contextual set changes as the cursor does, and everything after a thing
/// that comes and goes moves with it -- so it goes at the end, where there is
/// nothing after it to shift.
///
/// Contextual-first was tried and is worse for exactly that reason: the stable
/// keys were pushed around by the unstable ones, which is the opposite of what
/// having two kinds is for. Each group keeps the keymap's order within itself.
pub(crate) fn arranged(hints: &[crate::ui::Hint]) -> Vec<&crate::ui::Hint> {
    use crate::app::Scope;

    hints
        .iter()
        .filter(|hint| hint.scope == Scope::Global)
        .chain(hints.iter().filter(|hint| (hint.scope == Scope::Contextual) && hint.available))
        .collect()
}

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
    let output_cost = if editing.is_some() { width } else { output.spans.iter().map(|span| display_width(&span.content)).sum() };

    let for_hints = rows;
    let mut row: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1usize;

    let shown = arranged(&view.hints);

    // Room kept for the hint that must survive, found rather than assumed to be
    // last. It was `shown.last()`, which was quit only because the keymap
    // happened to end with it -- putting the global keys first silently stopped
    // reserving anything, and quit fell off a narrow terminal.
    let quit_cost = shown
        .iter()
        .find(|hint| hint.essential)
        .map(|hint| hint.key.chars().count() + hint.label.chars().count() + 3)
        .unwrap_or(0);

    for entry in shown.iter() {
        let (hint, label, available) = (&entry.key, entry.label, entry.available);
        let cost = hint.chars().count() + label.chars().count() + 3;
        let last_row = lines.len() + 1 >= for_hints;

        if used + cost > width && !last_row {
            lines.push(Line::from(std::mem::replace(&mut row, vec![Span::raw(" ")])));
            used = 1;
        }

        // Out of rows: drop what does not fit rather than truncating a hint
        // mid-word, and keep the room quit and the output were promised.
        if !entry.essential && last_row && used + cost + quit_cost + output_cost > width {
            continue;
        }

        let (key_style, label_style) = if available {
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
        let used: usize = last.spans.iter().map(|span| display_width(&span.content)).sum();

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

    let left = view.mux_pace.and_then(|pace| pace.remaining(view.progress));
    let estimate = written_estimate(left);

    // The bar gives up the room rather than the estimate being squeezed in
    // after it: a bar is a shape and reads at any width, where a time that has
    // been elided is a time you cannot use.
    let room = (width as usize).saturating_sub(label.chars().count() + 14 + estimate.chars().count());
    let filled = room * percent as usize / 100;

    Line::from(vec![
        Span::styled(label, view.theme.heading()),
        Span::styled(" ".repeat(filled), Style::default().bg(view.theme.accent)),
        Span::styled(" ".repeat(room.saturating_sub(filled)), view.theme.editable_background()),
        Span::styled(estimate, view.theme.dim()),
        Span::styled("  m stops", view.theme.dim()),
    ])
}

/// The estimate as it is written beside a bar, or nothing at all.
///
/// Empty rather than a placeholder when there is no estimate: a bar with a gap
/// where a time will appear is a bar that looks broken until it does.
fn written_estimate(left: Option<std::time::Duration>) -> String {
    match left {
        Some(left) => format!("  {} left", crate::pace::written(left)),
        None => String::new(),
    }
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

    let estimate = written_estimate(view.encoding.remaining());
    let room = (width as usize).saturating_sub(label.chars().count() + 14 + estimate.chars().count());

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
    spans.push(Span::styled(estimate, view.theme.dim()));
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
    let (before, under, after, padding) = caret_window(prompt.value(), prompt.caret(), room);

    Line::from(vec![
        Span::styled(format!(" {}  ", prompt.label()), view.theme.heading()),
        Span::styled(before, Style::default().fg(view.theme.destination)),
        Span::styled(under, Style::default().add_modifier(ratatui::style::Modifier::REVERSED)),
        Span::styled(after, Style::default().fg(view.theme.destination)),
        Span::styled(padding, Style::default().fg(view.theme.destination)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Scope;
    use crate::ui::Hint;

    fn hint(key: &'static str, scope: Scope, available: bool) -> Hint {
        Hint { key, label: "does", available, scope, essential: key == "q" }
    }

    #[test]
    fn a_contextual_hint_leaves_and_a_global_one_greys() {
        let hints = vec![
            hint("space", Scope::Contextual, false),
            hint("enter", Scope::Contextual, true),
            hint("u", Scope::Global, false),
            hint("q", Scope::Global, true),
        ];

        let shown: Vec<&str> = arranged(&hints).iter().map(|hint| hint.key).collect();

        assert_eq!(shown, vec!["u", "q", "enter"], "the wrong ones survived, or in the wrong order");
        assert!(!shown.contains(&"space"), "an unavailable contextual hint stayed");
        assert!(shown.contains(&"u"), "an unavailable global hint left");
    }

    #[test]
    fn the_two_kinds_are_not_interleaved() {
        // The keymap orders them by binding, which puts contextual and global
        // keys next to each other -- so a contextual key appearing shifts every
        // global key after it. Sorting them apart, global first, is what keeps
        // the stable half stable.
        let hints = vec![
            hint("g1", Scope::Global, true),
            hint("c1", Scope::Contextual, true),
            hint("g2", Scope::Global, true),
            hint("c2", Scope::Contextual, true),
        ];

        let shown: Vec<&str> = arranged(&hints).iter().map(|hint| hint.key).collect();
        assert_eq!(shown, vec!["g1", "g2", "c1", "c2"]);
    }

    #[test]
    fn a_row_with_nothing_to_offer_shows_only_the_program() {
        // A chapters row: no copy, no name, no language, nothing to encode. The
        // bar should be short rather than mostly grey.
        let hints = vec![
            hint("space", Scope::Contextual, false),
            hint("enter", Scope::Contextual, false),
            hint("e", Scope::Contextual, false),
            hint("q", Scope::Global, true),
        ];

        assert_eq!(arranged(&hints).len(), 1, "the dead keys are still there");
    }
}
