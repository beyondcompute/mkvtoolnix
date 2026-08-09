//! The re-encode settings, over the panes.
//!
//! The only surface in the program that is a box rather than a line, because it
//! is the only one with two fields. Everything else the front-end asks for is
//! one value -- a name, a language, a path, yes or no -- and a line in the
//! status bar was enough.
//!
//! Two fields is also the whole of it. The sidecar takes a codec and a bitrate
//! and nothing else, so this box is not a subset of the settings: it is all of
//! them.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use crate::app::{Encode, Setting};

use super::View;

/// How many encoders are listed at once. ffmpeg reports dozens; a box that
/// covered the table would be answering a different question from the one it
/// asked.
const MOST: usize = 6;

/// How many fit in a terminal this tall.
///
/// The furniture is the frame, the blank under the list, the bitrate row, the
/// blank under that and the keys: six rows whatever the list does. Without this
/// the box asks for more rows than the screen has, `placed` clamps the frame, and
/// the paragraph clips its last line -- which is the line naming the keys, in a
/// box that owns the keyboard while it is open.
///
/// The open box learned this the same way and has the same function. Two boxes,
/// one rule, and this one was left out of it.
fn most_in(area: Rect) -> usize {
    const FURNITURE: u16 = 6;

    (area.height.saturating_sub(FURNITURE) as usize).clamp(1, MOST)
}

const WIDTH: u16 = 46;

/// Centred, and clamped to what there is. A box that runs off a small terminal
/// is a box you cannot answer, and this one owns the keyboard while it is open.
fn placed(area: Rect, height: u16) -> Rect {
    let width = WIDTH.min(area.width);
    let height = height.min(area.height);

    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(setup) = view.mode.encoding() else {
        return;
    };

    let most = most_in(area);
    let listed = setup.choices().len().min(most);
    // Two field labels, a blank between them, the footer, and the frame.
    let box_area = placed(area, listed as u16 + 6);

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        Paragraph::new(body(setup, view, box_area.width.saturating_sub(2), most)).block(
            super::titled_block(
                view.layout,
                view.theme,
                Line::from(vec![
                    Span::styled(" re-encode ", view.theme.heading()),
                    Span::styled(
                        setup.subject().to_owned(),
                        Style::default().fg(view.theme.text),
                    ),
                    Span::raw(" "),
                ]),
                true,
            ),
        ),
        box_area,
    );
}

/// Which slice of the list is shown, so that the choice under the cursor is
/// always one of them.
///
/// Not a scroll offset kept somewhere: the box is opened, answered and closed,
/// so there is no history to keep and nothing that could disagree with `at`.
fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

fn body(setup: &Encode, view: &View, width: u16, most: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    let choices = setup.choices();
    let from = window(setup.at(), choices.len(), most);

    for (offset, choice) in choices.iter().enumerate().skip(from).take(most) {
        let chosen = offset == setup.at();

        // The label sits beside the first row rather than above the list, so
        // that the two fields read as two rows of one form.
        let label = match offset == from {
            true => " codec  ",
            false => "        ",
        };

        // A pointer rather than a highlight bar. The choice is one line of a
        // list that is already indented under a label, and a full-width band
        // would make the list look like the box's main event when the bitrate
        // beneath it is half the answer.
        let mark = if chosen { "\u{203a} " } else { "  " };
        let text = match &choice.name {
            Some(name) => format!("{name:<14}{}", choice.description),
            None => choice.description.clone(),
        };

        let style = match (chosen, setup.field() == Setting::Codec) {
            (true, true) => Style::default()
                .fg(view.theme.accent)
                .add_modifier(Modifier::BOLD),
            (true, false) => Style::default()
                .fg(view.theme.text)
                .add_modifier(Modifier::BOLD),
            (false, _) => Style::default().fg(view.theme.secondary),
        };

        lines.push(Line::from(vec![
            Span::styled(label, view.theme.dim()),
            Span::styled(mark, style),
            Span::styled(fit(&text, (width as usize).saturating_sub(12)), style),
        ]));
    }

    lines.push(Line::from(""));

    // Shown even when it does nothing, greyed. A field that appears and
    // disappears as the list is walked is one that moves under the hand; this
    // way the box is the same shape for every choice, and "copy takes no
    // bitrate" is visible rather than inferred.
    let live = setup.takes_bitrate();
    let focused = live && (setup.field() == Setting::Bitrate);
    let value = match live {
        true => format!("{}k", setup.bitrate()),
        // An em dash, and it says something true: a lossless encoder and a
        // copied stream both keep every bit they had, so there is no rate to
        // choose. The field used to be offered for FLAC, where ffmpeg ignores
        // it entirely.
        false => "\u{2014}".to_owned(),
    };

    lines.push(Line::from(vec![
        Span::styled(
            " bitrate  ",
            if live {
                view.theme.dim()
            } else {
                view.theme.read_only()
            },
        ),
        Span::styled(
            value,
            match focused {
                true => Style::default()
                    .fg(view.theme.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                false if live => Style::default().fg(view.theme.text),
                false => view.theme.read_only(),
            },
        ),
        // What the number means. "256k" alone does not say whether it is
        // generous or miserly, and the bitrate that prompted all of this was
        // typed by someone with no way to tell.
        Span::styled(
            match live {
                true => format!("   {}", setup.bitrate_note()),
                false => String::new(),
            },
            view.theme.dim(),
        ),
    ]));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        {
            // Only where it would do something, which for the widening key
            // means only while the sidecar is holding something back.
            let mut keys = vec!["arrows choose"];
            if live {
                keys.push("tab field");
            }
            if setup.has_more() {
                keys.push(match setup.showing_all() {
                    true => "a shortlist",
                    false => "a all",
                });
            }
            // Named for what it does *here*: on the codec with a bitrate still
            // to ask, enter is not the key that starts anything.
            keys.push(match live && (setup.field() == Setting::Codec) {
                true => "enter bitrate",
                false => "enter start",
            });
            keys.push("esc cancel");
            format!(" {}", keys.join("  "))
        },
        view.theme.dim(),
    )));

    lines
}

/// Cut to a width, without splitting a character across the edge.
fn fit(text: &str, width: usize) -> String {
    match text.chars().count() > width {
        true => text.chars().take(width).collect(),
        false => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_choice() {
        // The list scrolls by being sliced rather than by keeping an offset, so
        // this is the one property that makes that safe: whatever `at` is, the
        // shown range covers it.
        //
        // At every cap, because the cap is the terminal's: a short screen lists
        // fewer, and the choice still has to be one of them.
        for most in [1usize, 2, 4, MOST] {
            for total in 1..20usize {
                for at in 0..total {
                    let from = window(at, total, most);
                    let listed = total.min(most);
                    assert!(
                        at >= from,
                        "choice {at} of {total} is above the window at {from}"
                    );
                    assert!(
                        at < from + listed,
                        "choice {at} of {total} is below the window at {from}"
                    );
                }
            }
        }
    }
}
