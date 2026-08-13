//! The source files, with appended ones shown under their parent.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::theme::CursorState;

use super::{display_width, elide_middle, fit, inner, titled_block, Focus, View};

/// Marks a row whose file is not all there, right after its name.
const MARK: &str = "▲";

/// A file that is no longer the one we identified.
///
/// A different shape from the incomplete mark because it says a different
/// thing: "▲" means part of this file is missing, "≠" means what is on screen
/// describes something else. When both are true this one wins -- there is no
/// point reporting how much of a file is present when the file has been
/// replaced.
const CHANGED: &str = "≠";
const MARK_WIDTH: usize = 2;

/// What a held row shows in the column of air at its left.
///
/// The same glyph the track table uses for the same state, and in the same place:
/// the pane's own gutter, which is blank every other moment. Without it a drag here
/// had no sign at all -- the row moves under the pointer, which is feedback of a
/// sort, and a refused move looks identical to no movement.
/// Marks the file the row under the tracks cursor came from.
///
/// In the column of air at the left edge, which is the one position on the row
/// that belongs to no column: the two marks that follow the name are about the
/// file itself, and this is about something on the other side of the screen. It
/// also means the names do not move when it appears, which a mark in front of
/// each name would have cost every row.
///
/// A pointer rather than a triangle. `▲` in this pane is red, bold, after the
/// name, and means something is wrong; nothing here should be able to read as a
/// quieter version of that.
const SOURCE: &str = "▸";

/// Whether a scan is running on this file.
///
/// Drawn in the mark lane after the name, with `≠` and `▲`: what those say is
/// about the file's bytes, and so is this. It takes the lane only when they have
/// nothing to say -- both are red, bold and permanent, and a warning that blinks
/// out for the seconds a scan takes is worse than a spinner that waits.
///
/// One per file rather than one for the pane, unlike the spinner on the size
/// caption in the table: `measuring` is a list of *files*, so this pane is the
/// one place that can say which -- and with several open, "a scan is running" is
/// a much weaker statement than "this file is being read".
fn scanning(view: &View, file: &crate::model::File) -> bool {
    view.measuring.iter().any(|scanning| scanning == &file.id)
}

pub fn render(
    frame: &mut Frame,
    area: Rect,
    view: &View,
) -> (Vec<super::Spot>, Option<super::Bar>) {
    let focused = view.focus == Focus::Files;
    let body = inner(view.layout, area);

    let total = view.state.files.len();
    let rows = body.height as usize;
    let offset = view.file_offset.min(total.saturating_sub(rows));

    let title = super::list_title("Files", offset, rows, total);
    let block = titled_block(view.layout, view.theme, title.clone(), focused);

    // The name flexes, but the container and size stay together at the right
    // edge rather than drifting apart: they are read as a pair, and an earlier
    // version left forty columns of whitespace between them.
    // Wide enough for what is in it. Normally that is one figure and the column
    // is nine; a file that is not all there shows two ("2.47 kB / 7.42 kB") and
    // the column grows to suit, taking the room from the name, which is the
    // flexible one and survives being a few characters shorter.
    //
    // Sized from the whole list rather than per row, so the figures stay in one
    // straight column -- which is the reason they are right-aligned in the
    // first place.
    let size_width = view
        .state
        .files
        .iter()
        .map(|file| match file.size_and_expected() {
            (size, None) => size.chars().count(),
            (size, Some(whole)) => size.chars().count() + 3 + whole.chars().count(),
        })
        .max()
        .unwrap_or(0)
        .max(9);
    let container_width = 10usize;
    // A column of air at the right edge, so a figure does not sit against the
    // frame; two at the left, one for the mark and one so the names clear it.
    // The tracks table's grip lane is the same shape and for the same reason: a
    // mark that comes and goes belongs in a lane of its own, or every name in
    // the list moves when it appears.
    //
    // The captions in the border are drawn against this same geometry below, so
    // each still sits over the column it names.
    const PADDING: usize = 1;
    const GUTTER: usize = 2;
    let content_width = (body.width as usize).saturating_sub(GUTTER + PADDING);
    let name_width = content_width.saturating_sub(size_width + container_width + MARK_WIDTH + 2);

    // Only with more than one file to tell apart. With one, every row in the
    // table came from it and the mark would be permanent decoration -- the same
    // reason, and the same test, as the properties pane's "Source file" row.
    let source = view.source_file.filter(|_| view.state.files.len() > 1);

    let mut lines: Vec<Line> = Vec::new();

    // In the border rather than on a row of their own. "file" is dropped when
    // the pane's own title reaches it, which it does: "Files" over the file
    // names says the same thing.
    let captions = vec![
        (GUTTER as u16, "file".to_owned()),
        (
            (GUTTER + MARK_WIDTH + name_width + 1) as u16,
            "container".to_owned(),
        ),
        // Right-aligned, because the sizes under it are: a caption flush left
        // over figures flush right points at empty space. The padding is what
        // now keeps it one short of flush, so a rule character closes it off
        // rather than the corner running straight into the "e".
        (
            (GUTTER + MARK_WIDTH + name_width + container_width + 2 + size_width - "size".len())
                as u16,
            "size".to_owned(),
        ),
    ];

    for (index, file) in view.state.files.iter().enumerate().skip(offset).take(rows) {
        // "+" marks a file joined onto the one above rather than muxed beside
        // it. Two very different things that otherwise look identical in a list.
        let prefix = if file.appended { " + " } else { "" };

        // The mark is not part of the name and does not take part in the elision.
        // It used to: the label was built first and elided with the name, which
        // could eat the `+` on a narrow terminal. The one thing that says this
        // file is joined onto the one above quietly went missing, and two very
        // different things looked identical again.
        //
        // Unless there is no room for both, where the old behaviour is the only
        // one available and a truncated name is worth more than a mark with
        // nothing after it.
        let room = name_width.saturating_sub(display_width(prefix));
        let shown = match room {
            0 => elide_middle(&format!("{prefix}{}", file.base_name()), name_width),
            room => format!("{prefix}{}", elide_middle(file.base_name(), room)),
        };

        // The size is right-aligned: sizes are compared against each other, and
        // a ragged left edge makes that harder than it needs to be.
        let (size, expected) = file.size_and_expected();

        // Held only where the cursor is: a dragged row keeps the cursor, so there
        // is no second position to carry and no way for the two to disagree.
        let drag = view
            .dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Files);
        let held = drag.filter(|_| index == view.file_cursor);

        // Which file this is, in the blank the gutter already ends with -- the
        // same mark the track table puts beside a row's glyph, so a row and the
        // file it came from carry the same character and matching them is
        // reading rather than counting.
        //
        // One cell, and blank while a single file is open: `file_mark` gives
        // nothing for a list of one, so the ordinary case looks exactly as it
        // did.
        let number = match view.state.files.len() > 1 {
            true => crate::model::file_mark(index + 1),
            false => " ",
        };
        let number = match number.is_empty() {
            true => " ",
            false => number,
        };

        let cursor_state = CursorState::for_row(index == view.file_cursor && focused, focused);
        let mut row = match held.is_some() {
            // In the hand: a band of its own across the whole row, because a
            // dragged row is also the cursor row -- the cursor goes with what it
            // carries -- so the cursor's own band says nothing about the drag. It
            // had two glyphs at the ends of a row that otherwise looked like every
            // other one.
            true => view.theme.held_row(),
            false => view.theme.row(cursor_state),
        };
        if file.appended && held.is_none() {
            row = row.add_modifier(Modifier::DIM);
        }

        // Where the row under the tracks cursor came from. The name takes the
        // hue as well as the gutter taking the glyph, which is what makes it read
        // as one file lifted out of the list rather than as a symbol beside one:
        // on a cursor band the theme gives the band's own text back, so the
        // stronger statement wins without either mark having to know about the
        // other.
        let from_here = source == Some(file.id.as_str());
        let marked = if from_here {
            row.patch(view.theme.source_mark(cursor_state))
        } else {
            row
        };
        // As in the track table: a band rather than a reverse, so the row you
        // are on is written in the same colours as the rows around it. Only
        // while this pane has focus -- unlike the tracks, whose cursor row is
        // what the properties pane is describing and so has to stay visible
        // from elsewhere.
        // The padding is inside the styled span, so the cursor's band covers the
        // whole row rather than stopping short of the frame -- a band with a gap
        // at each end reads as a box, and there is already a box.
        //
        // The shortfall wears the notice colours -- the same pair the status bar
        // uses to interrupt you. Grey was tried first and was the wrong idea as
        // well as too quiet: grey says "you cannot change this", where the thing
        // being said is "this file is not all here". It should be seen without
        // being looked for.
        lines.push(Line::from(vec![
            // One gutter, two marks, and held wins for as long as it lasts: it is
            // what you are doing, where the pointer is about a row in the other
            // pane, and it comes back the moment the button does.
            Span::styled(
                match (held, from_here) {
                    (Some(drag), _) => format!("{}{number}", drag.mark()),
                    (None, true) => format!("{SOURCE}{number}"),
                    (None, false) => format!(" {number}"),
                },
                marked,
            ),
            // Immediately after the name, not at the end of the column and not
            // in a gutter: both were tried, and both put the mark somewhere the
            // eye reads as belonging to a different column.
            //
            // A red triangle: the shape a warning sign has, in the colour a
            // warning has, and nothing behind it. ⚠ was not an option --
            // terminals draw it as an emoji, two columns wide and in a palette
            // of its own.
            //
            // The same hue as the figures it refers to, so the mark and the
            // numbers read as one statement rather than as two decorations.
            Span::styled(shown.clone(), marked),
            match (file.stale, &expected) {
                // Nothing to report about the bytes, so the lane is free for the
                // one thing that is happening to them: a scan reading the file to
                // size its tracks. It goes here rather than in front of the name
                // for the same reason the marks do -- this is the end of the name
                // and the start of what is being said about the file -- and it is
                // the row's own answer to a spinner in the header that cannot say
                // which of three files it means.
                (false, None) if scanning(view, file) => Span::styled(
                    format!(" {}", super::spinner_frame(view.elapsed_ms)),
                    row.patch(view.theme.working_mark(cursor_state)),
                ),
                (false, None) => Span::styled(" ".repeat(MARK_WIDTH), row),
                (true, _) => Span::styled(
                    format!(" {CHANGED}"),
                    row.patch(view.theme.alert_mark(cursor_state))
                        .add_modifier(Modifier::BOLD),
                ),
                (false, Some(_)) => Span::styled(
                    format!(" {MARK}"),
                    row.patch(view.theme.alert_mark(cursor_state))
                        .add_modifier(Modifier::BOLD),
                ),
            },
            Span::styled(
                " ".repeat(name_width.saturating_sub(display_width(&shown))),
                row,
            ),
            Span::styled(format!(" {} ", fit(&file.container, container_width)), row),
            // What is there, and -- when that is not all of it -- what it should
            // have been. In the notice colours, because "this file is not all
            // here" is a thing to be seen rather than looked for, and because
            // the grey it wore first means "you cannot change this".
            match &expected {
                None => Span::styled(format!("{size:>size_width$}"), row),
                Some(whole) => Span::styled(
                    format!(
                        "{:>width$}",
                        format!("{size} / {whole}"),
                        width = size_width
                    ),
                    view.theme.alert_notice(),
                ),
            },
            Span::styled(" ".repeat(PADDING), row),
        ]));
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled("(none)", view.theme.dim())));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
    super::captions_in_border(frame, view.layout, area, &title, &captions);
    let bar = super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Files,
        area,
        0,
        offset,
        rows,
        total,
    );
    // No captions rule of its own -- the captions live in the border -- so an
    // up-mark has nowhere to go but the border it shares with them.
    super::overflow_marks(
        frame,
        view.layout,
        area,
        None,
        offset,
        rows,
        total,
        view.dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Files),
    );
    // No keys in this border. `o open  a append` lived here for a while -- free
    // furniture, and two columns back for the bar -- and were taken out again: the
    // eye does not go to a border for keys, and one list in one place is what the
    // bar is for. See ui::status::arranged.
    (Vec::new(), bar)
}
