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
//!
//! # How it is worked
//!
//! `up` and `down` walk the codec list and stop at its ends. `left` and `right`
//! set the rate of whichever codec that lands on. `enter` starts and `esc`
//! cancels. There is no third key and nowhere else to be. The rules behind that
//! are `S1`-`S5` in `keys.rs`; the keys are `app::ENCODE_KEYS`, which is also
//! where this box's footer comes from.
//!
//! What it replaced, so the reasons are not lost: two "fields" toggled by four
//! keys that agreed with nothing else in the program, an `enter` that meant
//! "advance" on one row and "start" on another, a bitrate walked with `up` and
//! `down` through a list that was never drawn -- so `up` meant *fewer* kilobits
//! -- and a "copy, no re-encoding" row at the top of a box you open in order to
//! re-encode something, which is what `esc` means and which the cursor started
//! on, so every use of the box began with a keystroke to get off it.
//!
//! Two wrong turns on the way, kept because both are tempting. The bitrate was
//! briefly the row *after* the last codec, reached with `down`: that drags the
//! codec along with it, because the cursor is the answer, and quietly starts the
//! job with the last encoder in the list. Then it was reached with `tab`, which
//! is correct and still one key too many -- the rate is not a place, it is a
//! property of the row you are on.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use crate::app::Encode;

use super::{display_width, elide_end, fit, View};

/// How many encoders are listed at once, at most.
///
/// Raised from six, which was chosen when nothing said the list went on. Six is
/// fewer than ffmpeg offers even on the shortlist, so the box asked you to choose
/// from a list while hiding a third of it and saying nothing -- on a terminal
/// with twenty rows to spare. What is actually listed is this or what the
/// terminal has room for, whichever is smaller: see `most_in`.
///
/// A cap and not the height itself, because this is a question rather than a
/// pane. The same number the open box settled on, for the same reason.
const MOST: usize = 14;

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
    const FURNITURE: u16 = 8;

    (area.height.saturating_sub(FURNITURE) as usize).clamp(1, MOST)
}

/// Each choice as the box says it: the name column, and the description with any
/// repeat of that name taken off the front.
///
/// ffmpeg writes a description that begins with the encoder's own name --
/// `libopus Opus (codec opus)`, `libmp3lame MP3 (MPEG audio layer 3)` -- and the
/// name is already in the column to its left. Printing both spent eight to
/// eleven columns saying a word the eye had just read, in the one place on this
/// surface where columns are scarce. Case-insensitive, because ffmpeg is not
/// consistent about it: `aac` is described as `AAC (Advanced Audio Coding)`.
///
/// Only a whole leading word is taken, so a description that merely starts with
/// the same letters keeps all of itself.
fn said(name: &str, description: &str) -> String {
    let Some(rest) = description
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix(' '))
    else {
        return description.to_owned();
    };

    // What is left has to still read as a description. `flac` is described as
    // `FLAC (Free Lossless Audio Codec)` and `aac` as `AAC (Advanced Audio
    // Coding)`: matching those case-insensitively left `(Free Lossless Audio
    // Codec)`, a bare parenthetical about nothing. So the match is exact --
    // ffmpeg repeats the *encoder's* name verbatim, `libopus Opus (codec opus)`
    // -- and a remainder that opens with a bracket is one the name was carrying,
    // not repeating.
    match rest.starts_with('(') || rest.is_empty() {
        true => description.to_owned(),
        false => rest.to_owned(),
    }
}

/// The name and description of the choices on screen, in order.
fn choices(setup: &Encode) -> Vec<(String, String)> {
    setup
        .choices()
        .iter()
        .map(|choice| match &choice.name {
            Some(name) => (name.clone(), said(name, &choice.description)),
            None => (String::new(), choice.description.clone()),
        })
        .collect()
}

/// Every choice the box could ever list, for measuring against.
fn all_choices(setup: &Encode) -> Vec<(String, String)> {
    setup
        .every()
        .iter()
        .map(|choice| match &choice.name {
            Some(name) => (name.clone(), said(name, &choice.description)),
            None => (String::new(), choice.description.clone()),
        })
        .collect()
}

/// How wide the column of encoder names is: the longest of them, and a gap.
///
/// Measured rather than fixed at fourteen. Nothing here is fourteen wide, so four
/// columns stood empty on every row; and an encoder whose name was longer would
/// have pushed every description right and cut it.
fn name_column(setup: &Encode) -> usize {
    const GAP: usize = 2;

    setup
        .every()
        .iter()
        .filter_map(|choice| choice.name.as_deref())
        .map(display_width)
        .max()
        .map(|widest| widest + GAP)
        .unwrap_or(0)
}

/// The narrowest the box is allowed to be, and the widest.
///
/// A floor because a box narrower than this stops being readable whatever is in
/// it; a ceiling because this is a form with two fields in it, and one stretched
/// across a wide terminal reads as a pane rather than as a question.
const NARROWEST: u16 = 46;
const WIDEST: u16 = 78;

/// Everything on a choice row that is not the name or the description: the
/// marker's two columns and the blank each side of the pair.
const CHOICE_FURNITURE: usize = 4;

/// How wide the box wants to be, from the widest it could ever need to be.
///
/// It was a flat 46 in every terminal, and three separate rows were cut by it:
/// the descriptions, the note beside the bitrate, and the row naming the keys --
/// which lost `esc cancel` entirely, in a box that owns the keyboard.
///
/// Measured against every state the box can be in rather than the one it is in,
/// which is the whole difficulty. Walking the list changes whether there is a
/// bitrate, which changes both the row under the list and the keys under that;
/// `a` changes how many encoders are listed; stepping the rate changes the note.
/// Sized from any of those, the frame would breathe as you arrowed through it --
/// and this box already refuses that elsewhere, in the comment explaining why the
/// bitrate field is drawn even when it does nothing: "a field that appears and
/// disappears as the list is walked is one that moves under the hand".
///
/// So: every encoder, not the shortlist; the longest the keys row can get, not
/// the current one; the widest rung's note, not the chosen rung's.
fn wanted(setup: &Encode, area: Rect) -> u16 {
    let names = name_column(setup);

    let rows = all_choices(setup)
        .into_iter()
        .map(|(name, description)| match name.is_empty() {
            true => display_width(&description),
            false => names + display_width(&description),
        })
        .chain(std::iter::once(display_width(&widest_bitrate_row(setup))))
        .chain(std::iter::once(display_width(&widest_keys(setup))))
        .max()
        .unwrap_or(0);

    ((rows + CHOICE_FURNITURE) as u16)
        .clamp(NARROWEST, WIDEST)
        .min(area.width)
}

/// Centred, and clamped to what there is. A box that runs off a small terminal
/// is a box you cannot answer, and this one owns the keyboard while it is open.
fn placed(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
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

    // The blank rows are the first thing to go. What the box gives up as the
    // screen shrinks is choices, and what it must never give up is the row
    // naming its keys -- so between those two there is the air, which is the
    // cheapest thing on screen and the only part that says nothing.
    //
    // Below this the box would clip its own footer, which is exactly what it did
    // for as long as it existed and what `a_box_keeps_its_keys_on_a_short_terminal`
    // exists to catch.
    let air = area.height >= listed as u16 + 8;

    // Sized from the lines it actually built, the way the open box is: two
    // counts of one thing is how a box comes to clip the last of them.
    let lines = body(
        setup,
        view,
        wanted(setup, area).saturating_sub(2),
        most,
        air,
    );
    let box_area = placed(area, wanted(setup, area), lines.len() as u16 + 2);

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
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
        )),
        box_area,
    );

    // Beside the list, in the frame, and only when the list runs past what is
    // shown. The box caps at `MOST` and the terminal caps it again, so a long
    // shortlist is quietly cut -- and a list that silently ends is the thing the
    // panes grew marks and bars to stop.
    //
    // Its own rows rather than the box's: the label above the list is a header,
    // exactly as a pane's captions are, and a thumb beside it would point at a
    // row that is not one of the choices. `scroll_track` rather than `scrollbar`
    // because there is no pane here for a pointer to drag.
    super::scroll_track(
        frame,
        view.layout,
        view.theme,
        box_area,
        1,
        window(setup.at(), setup.choices().len(), most),
        listed,
        setup.choices().len(),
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

fn body(setup: &Encode, view: &View, width: u16, most: usize, air: bool) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    let listed = choices(setup);
    let from = window(setup.at(), listed.len(), most);
    let names = name_column(setup);

    // The label on its own row, above what it labels.
    //
    // It used to sit beside the first choice, which gave it a column eight wide
    // running the height of the box -- eight columns of blank on every row but
    // one, taken from the descriptions, which were the thing being cut. A label
    // belongs to the field under it and only needs saying once.
    lines.push(Line::from(Span::styled(" codec", view.theme.dim())));

    for (offset, (name, description)) in listed.iter().enumerate().skip(from).take(most) {
        let chosen = offset == setup.at();

        // A band, as every other surface marks where you are. This box used to
        // be the only one in the program that said it with a pointer glyph and
        // a change of ink; everything else changes the ground. `text_entry` is
        // the one the other two pickers use -- the open box and the language
        // field -- so the three surfaces that ask a question mark their answer
        // alike, and none of them rebuilds the colours by hand.
        let style = match chosen {
            true => view
                .theme
                .text_entry()
                .remove_modifier(Modifier::UNDERLINED),
            false => view.theme.dim(),
        };

        let text = match name.is_empty() {
            true => description.clone(),
            false => format!(
                "{name}{}{description}",
                " ".repeat(names.saturating_sub(display_width(name)))
            ),
        };

        // Elided, not cut. The box had a `fit` of its own that took characters
        // off the end and said nothing -- `FLAC (Free Lossles` reads as a
        // broken frame where `FLAC (Free Lossle…` reads as "there is more of
        // this". The crate's own elides, and measures in terminal cells rather
        // than in `char`s, which is what every other surface here counts.
        //
        // The band runs the width of the box rather than the width of the words,
        // so a row is the same shape whatever is written on it.
        lines.push(Line::from(Span::styled(
            fit(&format!("  {text}"), width as usize),
            style,
        )));
    }

    if air {
        lines.push(Line::from(""));
    }

    // Shown even when it does nothing, greyed. A field that appears and
    // disappears as the list is walked is one that moves under the hand; this
    // way the box is the same shape for every choice, and "copy takes no
    // bitrate" is visible rather than inferred.
    lines.push(Line::from(Span::styled(" bitrate", view.theme.dim())));
    lines.push(bitrate_row(setup, view, width));

    if air {
        lines.push(Line::from(""));
    }

    lines.push(Line::from(Span::styled(
        elide_end(
            &format!(" {}", crate::app::encode_keys_row(setup)),
            width as usize,
        ),
        view.theme.dim(),
    )));

    lines
}

/// The rungs to draw, or `None` when this codec has no rate to set.
///
/// One question asked once, so the row and the measurement cannot disagree about
/// whether there is a ladder at all.
fn ladder(setup: &Encode) -> Option<&[u32]> {
    setup.takes_bitrate().then(|| setup.rungs())
}

/// The ladder, drawn whole: every rung on the line, the chosen one marked.
///
/// A single value with arrows either side was the other candidate and is worse
/// in three ways. The rungs are what make `left`/`right` legible -- they move
/// along something on screen rather than through a list nobody drew. The ladder
/// is capped at the source's own bitrate, so showing where it stops answers "why
/// can I not go higher" without a word. And whether 384k is generous or miserly
/// is readable from where it sits among its neighbours.
///
/// There are at most six rungs (`Source::ladder`) and sometimes one, so this
/// cannot grow unmanageable.
///
/// The marker takes a cell either side of every rung, chosen or not, so that the
/// rungs stand in the same columns whichever one is marked. Widening only the
/// marked rung would shuffle its neighbours sideways on every keypress, which is
/// the frame-breathing defect one scale down.
fn bitrate_row(setup: &Encode, view: &View, width: u16) -> Line<'static> {
    let Some(rungs) = ladder(setup) else {
        // An em dash, and it says something true: a lossless encoder keeps every
        // bit it had, so there is no rate to choose. The row stays where it is,
        // greyed, rather than appearing and disappearing as the list is walked.
        return Line::from(Span::styled(
            fit("  \u{2014}", width as usize),
            view.theme.read_only(),
        ));
    };

    // No band, and nothing here is ever "selected". The cursor lives in the
    // codec list and only there; the rate is a property of whatever that cursor
    // is on, set with keys the list does not use. Giving this row a highlight
    // would be marking a place that cannot be gone to.
    let mut text = String::from(" ");
    for (at, rung) in rungs.iter().enumerate() {
        let marked = at == setup.rung_at();
        text.push_str(&match marked {
            true => format!("\u{2039}{rung}\u{203a}"),
            false => format!(" {rung} "),
        });
    }

    // What the number means. "256k" alone does not say whether it is generous or
    // miserly, and the bitrate that prompted all of this was typed by someone
    // with no way to tell.
    let note = format!("   {}", setup.bitrate_note());
    let room = (width as usize).saturating_sub(display_width(&text));

    Line::from(vec![
        Span::styled(text, view.theme.normal()),
        Span::styled(elide_end(&note, room), view.theme.dim()),
    ])
}

/// The bitrate row at its longest: the whole ladder, marked, beside whichever
/// rung's note says the most.
///
/// The ribbon's width does not change as the marker moves -- every rung gets a
/// cell either side -- but the *note* does, so the widest is taken over the
/// rungs. Sized from the current one, the frame would breathe as the ladder was
/// walked.
fn widest_bitrate_row(setup: &Encode) -> String {
    let Some(rungs) = ladder_of(setup) else {
        return " bitrate  \u{2014}".to_owned();
    };

    let ribbon: String = rungs
        .iter()
        .map(|rung| format!(" {rung} "))
        .collect::<Vec<_>>()
        .join("");

    let note = rungs
        .iter()
        .map(|rung| setup.note_for(*rung))
        .max_by_key(|note| display_width(note))
        .unwrap_or_default();

    format!(" {ribbon}   {note}")
}

/// The rungs the box could ever show, whatever codec is chosen.
///
/// Not `ladder`, which answers for the codec under the cursor: the row must be
/// measured against the widest state the box can reach, or choosing a lossless
/// encoder and choosing a lossy one would want different widths.
fn ladder_of(setup: &Encode) -> Option<&[u32]> {
    match setup.rungs().is_empty() {
        true => None,
        false => Some(setup.rungs()),
    }
}

/// The keys row with every key it can ever carry, at its longest wording.
///
/// Built from the same list `keys` builds, so a key added there cannot be left
/// out of the measurement -- which is how a footer comes to be one word too wide
/// for the frame that was sized without it.
fn widest_keys(_setup: &Encode) -> String {
    crate::app::widest_encode_keys_row()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_loses_only_a_repeat_of_the_name_beside_it() {
        // ffmpeg writes `<encoder> <Codec description>` for some and just the
        // description for others, and the name is already in the column to the
        // left. These are the real strings.
        assert_eq!(
            said("libopus", "libopus Opus (codec opus)"),
            "Opus (codec opus)"
        );
        assert_eq!(
            said("libmp3lame", "libmp3lame MP3 (MPEG audio layer 3)"),
            "MP3 (MPEG audio layer 3)"
        );

        // Not a repeat: the description opens with the *format's* name, which is
        // the encoder's spelled differently. Matching these case-insensitively
        // was tried and left `(Free Lossless Audio Codec)` -- a parenthetical
        // about nothing, on the row for `flac`.
        assert_eq!(
            said("flac", "FLAC (Free Lossless Audio Codec)"),
            "FLAC (Free Lossless Audio Codec)"
        );
        assert_eq!(
            said("aac", "AAC (Advanced Audio Coding)"),
            "AAC (Advanced Audio Coding)"
        );

        // A different encoder for the same codec keeps every word: `aac_at` is
        // not what `aac` says.
        assert_eq!(
            said("aac_at", "aac (AudioToolbox) (codec aac)"),
            "aac (AudioToolbox) (codec aac)"
        );

        // Stripping must not leave a bracket at the front, and must not leave
        // nothing at all.
        assert_eq!(said("opus", "opus (native)"), "opus (native)");
        assert_eq!(said("opus", "opus"), "opus");

        // A description that merely starts with the same letters is untouched:
        // only a whole leading word counts.
        assert_eq!(said("aac", "aacplus something"), "aacplus something");
    }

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
