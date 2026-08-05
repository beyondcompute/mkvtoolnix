//! The source files, with appended ones shown under their parent.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::theme::CursorState;

use super::{display_width, elide_start, fit, inner, titled_block, Focus, View};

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

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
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
    // A column of air at each edge, so a file name does not start against the
    // frame. The captions in the border are drawn against the same geometry
    // below, so each still sits over the column it names.
    const PADDING: usize = 1;
    let content_width = (body.width as usize).saturating_sub(PADDING * 2);
    let name_width = content_width.saturating_sub(size_width + container_width + MARK_WIDTH + 2);

    let mut lines: Vec<Line> = Vec::new();

    // In the border rather than on a row of their own. "file" is dropped when
    // the pane's own title reaches it, which it does: "Files" over the file
    // names says the same thing.
    let captions = vec![
        (PADDING as u16, "file".to_owned()),
        ((PADDING + MARK_WIDTH + name_width + 1) as u16, "container".to_owned()),
        // Right-aligned, because the sizes under it are: a caption flush left
        // over figures flush right points at empty space. The padding is what
        // now keeps it one short of flush, so a rule character closes it off
        // rather than the corner running straight into the "e".
        ((PADDING + MARK_WIDTH + name_width + container_width + 2 + size_width - "size".len()) as u16, "size".to_owned()),
    ];

    for (index, file) in view.state.files.iter().enumerate().skip(offset).take(rows) {
        // "+" marks a file joined onto the one above rather than muxed beside
        // it. Two very different things that otherwise look identical in a list.
        let prefix = if file.appended { "  + " } else { "" };
        let label = format!("{prefix}{}", file.base_name());

        let shown = elide_start(&label, name_width);

        // The size is right-aligned: sizes are compared against each other, and
        // a ragged left edge makes that harder than it needs to be.
        let (size, expected) = file.size_and_expected();


        let cursor_state = CursorState::for_row(index == view.file_cursor && focused, focused);
        let mut row = view.theme.row(cursor_state);
        if file.appended {
            row = row.add_modifier(Modifier::DIM);
        }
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
            Span::styled(" ".repeat(PADDING), row),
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
            Span::styled(shown.clone(), row),
            match (file.stale, &expected) {
                (false, None) => Span::styled(" ".repeat(MARK_WIDTH), row),
                (true, _) => Span::styled(
                    format!(" {CHANGED}"),
                    row.patch(view.theme.alert_mark(cursor_state)).add_modifier(Modifier::BOLD),
                ),
                (false, Some(_)) => Span::styled(
                    format!(" {MARK}"),
                    row.patch(view.theme.alert_mark(cursor_state)).add_modifier(Modifier::BOLD),
                ),
            },
            Span::styled(" ".repeat(name_width.saturating_sub(display_width(&shown))), row),
            Span::styled(format!(" {} ", fit(&file.container, container_width)), row),
            // What is there, and -- when that is not all of it -- what it should
            // have been. In the notice colours, because "this file is not all
            // here" is a thing to be seen rather than looked for, and because
            // the grey it wore first means "you cannot change this".
            match &expected {
                None => Span::styled(format!("{size:>size_width$}"), row),
                Some(whole) => Span::styled(
                    format!("{:>width$}", format!("{size} / {whole}"), width = size_width),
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
    super::scrollbar(frame, view.layout, view.theme, focused, area, 0, offset, rows, total);
    // No captions rule of its own -- the captions live in the border -- so an
    // up-mark has nowhere to go but the border it shares with them.
    super::overflow_marks(frame, view.layout, view.theme, focused, area, None, offset, rows, total);
}
