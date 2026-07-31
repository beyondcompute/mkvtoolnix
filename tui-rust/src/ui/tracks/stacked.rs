//! Two tables in one pane: the tracks, then their tags, sharing one scroll.
//!
//! The tags table has its own columns because a tag is not a track — one set of
//! columns cannot mean both, and the version that tried listed twenty-five rows
//! using one column and leaving nine blank.
//!
//! Every row of the second table is exactly one thing you can toggle. That is
//! not a layout accident: mkvmerge's control over tags is one bit per track
//! (`--track-tags` / `--no-track-tags`), so a row per bit is a table whose rows
//! mean something. Its header carries the tick that toggles all of them, which
//! is why the header goes sticky rather than scrolling away.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::model::Track;

use super::super::{colour_for_kind, elide_end, fit, inner, titled_block, Focus, View};
use super::tick;

/// Width of the column naming the track a tags row belongs to. Wide enough for
/// "subtitles Portuguese (Brazil)" to be recognisable once elided.
const ABOUT_WIDTH: usize = 18;

/// What occupies one row of the combined list.
enum Row<'a> {
    Track(&'a Track),
    /// The tags table's captions. A row of the list rather than furniture, so
    /// the shared scroll has something to count and the cursor something to
    /// stop on — it holds the toggle-all tick.
    Captions,
    Tags(&'a Track),
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let focused = view.focus == Focus::Tracks;
    let body = inner(view.layout, area);

    // Global tags belong in the tags table too: they are tags, they carry the
    // same one bit, and leaving them above the boundary put a lone "⌗ 4 entries"
    // row among the streams.
    let (streams, tags): (Vec<&Track>, Vec<&Track>) =
        view.state.tracks.iter().partition(|track| !matches!(track.kind.as_str(), "tags" | "global-tags"));

    let mut rows: Vec<Row> = streams.iter().map(|track| Row::Track(track)).collect();
    if !tags.is_empty() {
        rows.push(Row::Captions);
        rows.extend(tags.iter().map(|track| Row::Tags(track)));
    }

    let height = body.height.saturating_sub(view.layout.tracks_header.height()) as usize;
    let offset = view.track_offset.min(rows.len().saturating_sub(height));

    let shown = view.layout.columns_for(body.width);
    let mut lines: Vec<Line> = Vec::new();

    // The pane's header is whichever table's captions belong at the top. Once
    // the tags captions have scrolled past, they take the header's place rather
    // than leaving the tracks captions standing over rows they do not describe.
    let captions_index = streams.len();
    let scrolled_past = offset > captions_index;

    let header = if scrolled_past {
        tags_captions(body.width, &tags, view)
    } else {
        track_captions(&shown, view)
    };
    lines.extend(super::super::header_lines(view.layout.tracks_header, view.theme, header, body.width));

    // By identity, not by position: this list has a captions row in it that
    // `state.tracks` does not, so every row after the boundary sits one place
    // further down than its index there. Comparing ids cannot drift.
    let on = view.state.tracks.get(view.track_cursor).map(|track| track.id.as_str());

    for (index, row) in rows.iter().enumerate().skip(offset).take(height) {
        let cursor = match row {
            Row::Track(track) | Row::Tags(track) => Some(track.id.as_str()) == on,
            Row::Captions => false,
        };
        let _ = index;

        let line = match row {
            Row::Track(track) => super::row_for(track, &shown, view, cursor, false),
            Row::Captions => {
                // Drawn where it falls, as a row, when it has not yet reached
                // the top. The same text either way, so the moment it goes
                // sticky nothing about it changes but its position.
                // Underlined, which is safe here and not in the track table:
                // an underline takes each span's colour, and this row is one
                // span in one colour where that one is many.
                Line::from(Span::styled(
                    fit(&tags_captions(body.width, &tags, view), body.width as usize),
                    view.theme.dim().add_modifier(Modifier::UNDERLINED),
                ))
            }
            Row::Tags(tags_row) => tags_line(tags_row, body.width, view, cursor),
        };

        lines.push(line);
    }

    let block = titled_block(view.layout, view.theme, super::super::tracks_title(view.theme, streams.len(), tags.len()), focused);
    frame.render_widget(Paragraph::new(lines).block(block), area);

    super::super::scrollbar(
        frame,
        view.layout,
        view.theme,
        focused,
        area,
        view.layout.tracks_header.height(),
        offset,
        height,
        rows.len(),
    );
}

/// The tags table's captions, including the tick that keeps or drops the lot.
///
/// Three states, because "some" is a real answer and rendering it as either of
/// the other two would be a lie about what the mux will do.
fn tags_captions(width: u16, tags: &[&Track], view: &View) -> String {
    let kept = tags.iter().filter(|track| track.copy).count();
    let all = match (kept, tags.len()) {
        (0, _) => " ",
        (kept, total) if kept == total => "✓",
        _ => "–",
    };

    // Built from the same widths tags_line uses, so the captions stand over
    // their own columns. Two places computing one layout is how a caption ends
    // up describing the column beside it.
    let _ = view;
    let about = fit("for track", ABOUT_WIDTH);
    let rest = (width as usize).saturating_sub(ABOUT_WIDTH + 12);
    format!("  {all}  {}{}{:>3} {}", fit("", 2), about, "qty", fit("values", rest))
}

/// One tags row: the track it belongs to, how many it carries, and what they
/// say.
///
/// Names *and* values, run together and cut where the column ends. A tag is a
/// pair and half of one answers nothing -- "Encoder" could be anything, while
/// "Encoder=Lavc59.37.100 libx264" is plainly ffmpeg talking about itself. What
/// does not fit is what you open the properties pane for.
fn tags_line<'a>(tags_row: &'a Track, width: u16, view: &View, cursor: bool) -> Line<'a> {
    let owner = view.state.tagged_track(tags_row);
    let about = owner.map(|track| view.state.describe_track(track)).unwrap_or_else(|| "the file".to_owned());
    let said: Vec<String> = owner
        .map(|track| track.tags().into_iter().map(|(name, value)| format!("{name}={value}")).collect())
        .unwrap_or_default();

    let mut style = if tags_row.copy { view.theme.normal() } else { view.theme.dim() };
    if cursor {
        style = style.bg(if view.focus == Focus::Tracks { view.theme.cursor_focused } else { view.theme.cursor_idle });
    }

    let rest = (width as usize).saturating_sub(ABOUT_WIDTH + 12);

    Line::from(vec![
        Span::styled(format!("  {}  ", tick(tags_row.copy)), style.add_modifier(Modifier::BOLD)),
        Span::styled("⌗ ", style.fg(colour_for_kind("tags"))),
        Span::styled(fit(&elide_end(&about, ABOUT_WIDTH), ABOUT_WIDTH), style),
        Span::styled(format!("{:>3} ", tags_row.entries.unwrap_or(0)), style),
        Span::styled(fit(&elide_end(&said.join(", "), rest), rest), style),
    ])
}

/// The track table's captions, unchanged from the ordinary path.
fn track_captions(shown: &[(crate::layout::Column, u16)], view: &View) -> String {
    super::captions(shown, view)
}
