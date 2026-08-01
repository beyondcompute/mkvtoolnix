//! The source files, with appended ones shown under their parent.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{elide_start, fit, inner, titled_block, Focus, View};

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
    let size_width = 9usize;
    let container_width = 10usize;
    // A column of air at each edge, so a file name does not start against the
    // frame. The captions in the border are drawn against the same geometry
    // below, so each still sits over the column it names.
    const PADDING: usize = 1;
    let content_width = (body.width as usize).saturating_sub(PADDING * 2);
    let name_width = content_width.saturating_sub(size_width + container_width + 2);

    let mut lines: Vec<Line> = Vec::new();

    // In the border rather than on a row of their own. "file" is dropped when
    // the pane's own title reaches it, which it does: "Files" over the file
    // names says the same thing.
    let captions = vec![
        (PADDING as u16, "file".to_owned()),
        ((PADDING + name_width + 1) as u16, "container".to_owned()),
        // Right-aligned, because the sizes under it are: a caption flush left
        // over figures flush right points at empty space. The padding is what
        // now keeps it one short of flush, so a rule character closes it off
        // rather than the corner running straight into the "e".
        ((PADDING + name_width + container_width + 2 + size_width - "size".len()) as u16, "size".to_owned()),
    ];

    for (index, file) in view.state.files.iter().enumerate().skip(offset).take(rows) {
        // "+" marks a file joined onto the one above rather than muxed beside
        // it. Two very different things that otherwise look identical in a list.
        let prefix = if file.appended { "  + " } else { "" };
        let label = format!("{prefix}{}", file.base_name());

        // What is missing, next to the name rather than in the size column: the
        // size column says what is on disk, which stays true, and this says what
        // that means. Nothing is refused -- salvaging a partial download is a
        // thing people do, and mkvmerge is good at it -- but nothing said the
        // source was short either.
        let shortfall = file.shortfall();

        // The size is right-aligned: sizes are compared against each other, and
        // a ragged left edge makes that harder than it needs to be.
        let size = file.human_size();

        // The name gives up room for it rather than the container column, since
        // the name is the flexible one and a name elided by a few characters
        // still reads.
        let note = shortfall.as_deref().unwrap_or("");
        let note_width = if note.is_empty() { 0 } else { note.chars().count() + 2 };
        let named_width = name_width.saturating_sub(note_width);


        let mut row = if file.appended { view.theme.dim() } else { view.theme.normal() };
        // As in the track table: a band rather than a reverse, so the row you
        // are on is written in the same colours as the rows around it. Only
        // while this pane has focus -- unlike the tracks, whose cursor row is
        // what the properties pane is describing and so has to stay visible
        // from elsewhere.
        if index == view.file_cursor && focused {
            row = row.bg(view.theme.cursor_focused);
        }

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
            Span::styled(fit(&elide_start(&label, named_width), named_width), row),
            Span::styled(fit(&if note.is_empty() { String::new() } else { format!("  {note}") }, note_width), Style::default().fg(view.theme.notice_text).bg(view.theme.notice_background)),
            Span::styled(format!(" {} {:>width$}{:pad$}", fit(&file.container, container_width), size, "", width = size_width, pad = PADDING), row),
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
