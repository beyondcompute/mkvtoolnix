//! The path field, and what it could become.
//!
//! A box rather than a status line, because the completions are the field: a
//! path you type blind is a path you get wrong, and the list is what makes
//! as-you-type worth having over a tab key.
//!
//! It says which of the two acts it is doing in its own title. Adding a file
//! puts it *beside* what is open; appending concatenates it *onto* a named
//! file, and a box that did not say which would be a box you have to remember
//! the key for.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use crate::app::{Opening, Opens};

use super::View;

/// How many candidates are listed at once.
const MOST: usize = 8;

/// How wide the box is, which does not depend on how tall it is -- so the height
/// can be worked out from the lines after the width is known.
fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 72)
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
fn window(at: usize, total: usize) -> usize {
    let listed = total.min(MOST);
    at.saturating_sub(listed.saturating_sub(1)).min(total.saturating_sub(listed))
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.opening() else { return };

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
    let lines = body(field, view, box_width(area).saturating_sub(2));
    let box_area = placed(area, lines.len() as u16 + 2);

    // What it will do, named. For an append that includes the file it will be
    // joined onto, because the target is the whole difference between the two
    // acts and it is chosen by where the cursor happened to be.
    let title = match field.what() {
        Opens::Beside => " open ".to_owned(),
        Opens::After(id) => {
            let onto = view
                .state
                .files
                .iter()
                .find(|file| file.id == *id)
                .map(|file| file.file_name.rsplit('/').next().unwrap_or(&file.file_name).to_owned())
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

fn body(field: &Opening, view: &View, width: u16) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();

    // The typed path, with a caret. Elided at the start when it does not fit:
    // what is being typed is at the end, and that is the part that has to stay
    // on screen.
    let room = (width as usize).saturating_sub(3);
    let typed: String = match field.query().chars().count() > room {
        true => field.query().chars().skip(field.query().chars().count() - room).collect(),
        false => field.query().to_owned(),
    };

    lines.push(Line::from(vec![
        Span::styled(" ", view.theme.dim()),
        Span::styled(typed, Style::default().fg(view.theme.destination)),
        Span::styled(" ", Style::default().add_modifier(Modifier::REVERSED)),
    ]));

    lines.push(Line::from(""));

    if field.matches().is_empty() {
        // Said rather than left blank. An empty box under a path reads as a
        // list that has not loaded, and this one has: there is nothing there.
        lines.push(Line::from(Span::styled(" nothing here by that name", view.theme.read_only())));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(" enter opens what is typed  esc cancels", view.theme.dim())));

        return lines;
    }

    let from = window(field.at(), field.matches().len());

    for (offset, entry) in field.matches().iter().enumerate().skip(from).take(MOST) {
        let chosen = offset == field.at();

        let style = match (chosen, entry.directory) {
            // The theme's own "this is what enter would take", shared with the
            // language field so the two pickers mark their answer alike.
            (true, _) => view.theme.text_entry(),
            // Directories are the ones you pass through rather than pick, so
            // they are quieter than the files they lead to.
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
        let shown = super::elide_middle(&entry.shown(), room);

        lines.push(Line::from(Span::styled(format!(" {shown}"), style)));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        match field.chosen().is_some_and(|entry| entry.directory) {
            true => " enter goes in  tab completes  esc cancels",
            false => " enter opens  tab completes  esc cancels",
        },
        view.theme.dim(),
    )));

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_choice() {
        for total in 1..25usize {
            for at in 0..total {
                let from = window(at, total);
                let listed = total.min(MOST);
                assert!(at >= from, "choice {at} of {total} is above the window at {from}");
                assert!(at < from + listed, "choice {at} of {total} is below the window at {from}");
            }
        }
    }
}
