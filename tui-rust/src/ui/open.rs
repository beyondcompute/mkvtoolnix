//! The path field, and what it could become.
//!
//! A box rather than a status line, because the completions are the field: a
//! path you type blind is a path you get wrong, and the list is what makes
//! as-you-type worth having over a tab key.
//!
//! It says which act it is doing in its own title. Adding a file puts it
//! *beside* what is open; appending concatenates it *onto* a named file; saving
//! writes the configuration. A box that did not say which would be a box you
//! have to remember the key for.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use crate::app::{Opening, Opens};

use super::{fit, View};

/// How many candidates are listed at once, at most.
///
/// Raised from eight: the box exists to let you pick without typing, and a media
/// directory holds more than eight things. What actually gets listed is this or
/// what the terminal has room for, whichever is smaller -- see [`most_in`].
const MOST: usize = 14;

/// How many can be listed in a terminal this tall.
///
/// The furniture is the frame, the typed path, the blanks around the list and the
/// footer: six rows that are there whatever the list does. Bounding the list by this is
/// what stops the box asking for more rows than the screen has -- `placed` would
/// clamp the frame and the paragraph would clip its last line, which is the footer,
/// and a box that does not say what enter does is the bug this had before.
fn most_in(area: Rect) -> usize {
    const FURNITURE: u16 = 6;

    (area.height.saturating_sub(FURNITURE) as usize).clamp(1, MOST)
}

/// How wide the box is, which does not depend on how tall it is -- so the height
/// can be worked out from the lines after the width is known.
fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 72)
}

/// How many entries the list shows, which is what both the body and the hit test
/// count in.
fn shown_in(field: &Opening, area: Rect) -> usize {
    field.matches().len().min(most_in(area))
}

/// How many lines the body comes to, without building it.
///
/// The hit test needs the box's height and cannot ask for a `View`. Kept honest
/// by `the_box_is_as_tall_as_what_is_in_it`, which builds the body and compares:
/// two counts of one thing is how this box clipped its own footer once already.
fn lines_in(field: &Opening, area: Rect) -> usize {
    const AROUND: usize = 2;

    match field.matches().is_empty() {
        // The path, a blank, "nothing here by that name", the footer.
        true => 4,
        false => AROUND + shown_in(field, area) + AROUND,
    }
}

/// The rows before the first entry, inside the frame: the typed path and the
/// blank under it.
const BEFORE_THE_LIST: u16 = 2;

/// Which entry of the list is under a screen position, and whether the position
/// is inside the box at all.
///
/// `None` outside it -- which the caller needs as its own answer, because a click
/// beside a box is not a click on the box's first entry, and it is not a click on
/// the table behind it either.
pub fn hit(area: Rect, field: &Opening, x: u16, y: u16) -> Option<Option<usize>> {
    let box_area = placed(area, lines_in(field, area) as u16 + 2);
    let inside = x >= box_area.x
        && x < box_area.x + box_area.width
        && y >= box_area.y
        && y < box_area.y + box_area.height;

    if !inside {
        return None;
    }

    if field.matches().is_empty() {
        return Some(None);
    }

    let first = box_area.y + 1 + BEFORE_THE_LIST;
    let shown = shown_in(field, area) as u16;
    let from = window(field.at(), field.matches().len(), most_in(area));

    Some(((y >= first) && (y < first + shown)).then(|| from + (y - first) as usize))
}

fn placed(area: Rect, height: u16) -> Rect {
    let width = box_width(area);
    let height = height.min(area.height);

    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

/// Which slice is shown, so the highlighted entry is always one of them.
fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.opening() else {
        return;
    };

    // Tall enough for what is in it, counted from the lines themselves.
    //
    // It was `listed + 5` here and a push per line in `body`: two counts of one
    // thing, and they disagreed by one. The frame clipped the last line, which is
    // the footer, so the box ended on the blank above it -- an empty row at the
    // bottom and no keys named anywhere in a box whose whole job is to say what
    // enter will do. Worse in the empty case, where the body is five lines
    // whatever `listed` says.
    //
    // The width does not depend on the height, so this asks for the lines first
    // and sizes the box around them. Now there is one count.
    let lines = body(
        field,
        view,
        box_width(area).saturating_sub(2),
        most_in(area),
    );
    let box_area = placed(area, lines.len() as u16 + 2);
    debug_assert_eq!(
        lines.len(),
        lines_in(field, area),
        "the hit test and the body disagree about the height"
    );

    // What it will do, named. For an append that includes the file it will be
    // joined onto, because the target is the whole difference between the two
    // acts and it is chosen by where the cursor happened to be.
    let title = match field.what() {
        Opens::Beside => " open ".to_owned(),
        Opens::Save => " save configuration ".to_owned(),
        Opens::After(id) => {
            let onto = view
                .state
                .files
                .iter()
                .find(|file| file.id == *id)
                .map(|file| {
                    file.file_name
                        .rsplit('/')
                        .next()
                        .unwrap_or(&file.file_name)
                        .to_owned()
                })
                .unwrap_or_else(|| "a file".to_owned());

            format!(" append to {onto} ")
        }
    };

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(title, view.theme.heading())),
            true,
        )),
        box_area,
    );
}

fn body(field: &Opening, view: &View, width: u16, most: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();

    // The typed path, with a caret. Elided at the start when it does not fit:
    // what is being typed is at the end, and that is the part that has to stay
    // on screen.
    let room = (width as usize).saturating_sub(3);
    let typed: String = match field.query().chars().count() > room {
        true => field
            .query()
            .chars()
            .skip(field.query().chars().count() - room)
            .collect(),
        false => field.query().to_owned(),
    };

    // The query's own colour, the caret included. This field has no caret to
    // move -- typing always appends -- so the block sits after the text rather
    // than on a character, but it is the same caret and wears the same colours.
    // Reversing `Style::default()` gave the terminal's pair instead of this
    // field's, which is the difference the status bar's prompt showed as a
    // character changing hue when the caret passed over it.
    let path = Style::default().fg(view.theme.destination);

    lines.push(Line::from(vec![
        Span::styled(" ", view.theme.dim()),
        Span::styled(typed, path),
        Span::styled(" ", path.add_modifier(Modifier::REVERSED)),
    ]));

    // A blank under the path and another above the keys, so the list is a block
    // with air around it rather than three things touching.
    //
    // Both were taken out while the footer was a dim line on the page: a gap above
    // a line you could barely see read as the box ending early, which is what an
    // "empty row at the bottom" was. The footer wears a band now, so the gap is
    // plainly a gap.
    lines.push(Line::from(""));

    if field.matches().is_empty() {
        // Said rather than left blank. An empty box under a path reads as a
        // list that has not loaded, and this one has: there is nothing there.
        lines.push(Line::from(Span::styled(
            " nothing here by that name",
            view.theme.read_only(),
        )));
        lines.push(footer(
            match field.saves() {
                true => " enter saves what is typed  esc cancels",
                false => " enter opens what is typed  esc cancels",
            },
            width,
            view,
        ));

        return lines;
    }

    let from = window(field.at(), field.matches().len(), most);

    for (offset, entry) in field.matches().iter().enumerate().skip(from).take(most) {
        let chosen = offset == field.at();

        let style = match (chosen, field.dims(entry)) {
            // The theme's own "this is what enter would take", shared with the
            // language field so the two pickers mark their answer alike.
            (true, _) => view.theme.text_entry(),
            // Quieter: a directory is passed through rather than picked, and a
            // file the core does not read is not what you came for. One grey for
            // both, and no colour of its own -- the box should not become a
            // paintbox, and a directory is told from a text file by its slash
            // rather than by its shade.
            //
            // Dimmed, never hidden, and never filtered: what a front-end thinks
            // mkvmerge reads is a hint, and the core is what refuses. A file
            // wrongly dimmed still opens by being typed or chosen.
            (false, true) => view.theme.dim(),
            (false, false) => Style::default().fg(view.theme.text),
        };

        // Elided in the middle, so the extension survives. Cut at the end -- which
        // is what this did -- a release name loses the one part of it that says
        // what the file *is*: `Show.S01E01.2160p.WEB-DL.DDP5.1.HDR.x2` could be a
        // video, a subtitle track or a directory. The properties pane made the
        // same choice for the same reason.
        //
        // Cells rather than characters, too: `chars().take(room)` counts a CJK
        // name at half its width and overflows the box.
        // A tick in a lane of its own, so the names stay in one column whether
        // anything is marked or not -- the same reason the tracks table gives its
        // grip a column rather than a prefix.
        let mark = match field.is_marked(entry) {
            true => "\u{2713}",
            false => " ",
        };

        let shown = super::elide_middle(&entry.shown(), room.saturating_sub(2));

        lines.push(Line::from(vec![
            Span::styled(format!(" {mark} "), style),
            Span::styled(shown, style),
        ]));
    }

    lines.push(Line::from(""));
    // One wording for both acts. "goes in" and "opens" were two ways of saying
    // that enter takes what is highlighted, and which of them was on screen
    // depended on what the cursor happened to be sitting on -- a line that
    // rewrites itself as you move is a line you re-read.
    //
    // It does change when something is marked, and that is a different thing: the
    // count is the only place the box says how many enter would take, and esc
    // means something else while they exist.
    lines.push(footer(
        &if field.saves() {
            " enter saves  ctrl+u up  tab completes  esc cancels".to_owned()
        } else {
            match field.marked() {
                0 => " enter opens  space marks  ctrl+u up  tab completes  esc cancels".to_owned(),
                1 => " 1 marked  enter opens it  space unmarks  esc clears".to_owned(),
                many => format!(" {many} marked  enter opens them  space marks  esc clears"),
            }
        },
        width,
        view,
    ));

    lines
}

/// The keys, on a band of their own across the whole box.
///
/// `fit` rather than padding, because it does both halves: a band that stops where
/// the words do is a highlight on a sentence rather than a bar, and a line longer
/// than the box runs under the frame -- which is what happened the moment the
/// wording grew a fourth key.
fn footer(keys: &str, width: u16, view: &View) -> Line<'static> {
    Line::from(Span::styled(fit(keys, width as usize), view.theme.footer()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_choice() {
        // At every cap, because the cap is the terminal's now: a short screen lists
        // fewer, and the choice still has to be one of them.
        for most in [1usize, 3, 8, MOST] {
            for total in 1..25usize {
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
