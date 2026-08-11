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
use crate::theme::CursorState;

use super::super::{
    colour_for_kind, display_width, elide_end, fit, inner, titled_block, Focus, View,
};
use super::tick;

/// Width of the column naming the track a tags row belongs to. Wide enough for
/// "subtitles Portuguese (Brazil)" to be recognisable once elided.
const ABOUT_WIDTH: usize = 18;

/// Width of the column saying what kind of tags row this is.
const KIND_WIDTH: usize = 7;

/// Everything on a tags row that is not the kind, the track or the values: the
/// tick cell and its margins, the ⌗ glyph, and the count.
///
/// One number, because the captions and the rows under them both subtract it to
/// find what is left for the values -- and while they each had their own, both
/// were two too large and every row stopped two columns short of its pane.
/// Everything before the values that is not the kind or the track: the blank
/// before the tick, the tick cell, the run up to the glyph, the glyph, the file
/// mark and the count.
///
/// Derived from where the glyph actually sits rather than written down. It was
/// `12`, which is right only while the table above spends six columns on its grip
/// and copy cells -- it spends four, so every tags row and every caption row came
/// out two cells short of the pane. Visible as a cursor band that stopped before
/// the border while a track's band reached it.
///
/// Nothing said so: the goldens compare text, and a band is a background.
fn fixed(view: &View, width: u16) -> usize {
    // The tick cell is three, the glyph one, the file mark one, the count four,
    // and one is given back by the blank before the tick being `tick_at - 1`.
    glyph_at(view, width) + 6
}

/// Where the keep-or-drop-all tick sits, when the table above has no copy
/// column to line up with.
const TICK_FALLBACK: usize = 2;

/// Lined up with the copy tick of the table above, whose column it is toggling
/// a whole table's worth of. Derived rather than written down, so widening that
/// column does not leave this one behind.
fn tick_at(view: &View, width: u16) -> usize {
    super::centre_of(&view.layout.columns_for(width), crate::layout::Column::Copy)
        .unwrap_or(TICK_FALLBACK)
}

/// Which column the type glyph stands in, from the same arithmetic the table uses.
///
/// Asked rather than counted. This row used to step two spaces past the tick, on a
/// comment explaining that the track table spends six columns before its glyph --
/// and the moment the gap between the copy cell and the glyph was taken out, every
/// column of this table sat two places right of the one above it, superscript
/// included. `starts_of` is where that arithmetic lives; there is no reason for a
/// second copy of it here.
fn glyph_at(view: &View, width: u16) -> usize {
    let columns = view.layout.columns_for(width);
    let index = columns
        .iter()
        .position(|(column, _)| *column == crate::layout::Column::Glyph);

    index
        .map(|index| crate::layout::starts_of(&columns)[index] as usize)
        .unwrap_or(TICK_FALLBACK + 2)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<super::super::Bar> {
    let focused = view.focus == Focus::Tracks;
    let body = inner(view.layout, area);

    // Global tags belong in the tags table too: they are tags, they carry the
    // same one bit, and leaving them above the boundary put a lone "⌗ 4 entries"
    // row among the streams.
    // From the same list the cursor counts, so the captions row is in the same
    // place for both.
    let listed = crate::app::rows_of(view.state, view.layout.tags);
    let tags: Vec<&Track> = view
        .state
        .tracks
        .iter()
        .filter(|track| track.is_tags_row())
        .collect();
    let height = body
        .height
        .saturating_sub(view.layout.tracks_header.height()) as usize;
    let offset = view.track_offset.min(listed.len().saturating_sub(height));

    let shown = view.layout.columns_for(body.width);
    let mut lines: Vec<Line> = Vec::new();

    // The pane's header is whichever table's captions belong at the top. Once
    // the tags captions have scrolled past, they take the header's place rather
    // than leaving the tracks captions standing over rows they do not describe.
    //
    // Asked of the same function the hit test asks, so what looks pressable in
    // the header is what a click on the header presses.
    let scrolled_past = crate::app::tags_captions_stuck(&listed, offset);

    let header = if scrolled_past {
        // The tags table's captions are one span: its columns are its own, and
        // every row under them is the same one bit.
        Line::from(Span::styled(
            tags_captions(body.width, &tags, view),
            view.theme.heading(),
        ))
    } else {
        track_captions(&shown, view)
    };
    lines.extend(super::super::header_lines(
        view.layout.tracks_header,
        view.theme,
        focused,
        header,
        body.width,
    ));

    for (index, row) in listed.iter().copied().enumerate().skip(offset).take(height) {
        let cursor = index == view.row_cursor;

        let line = match row {
            // The arrangement already decided which kind of row this is, so
            // nothing here re-derives it from the track's own fields.
            crate::app::Row::Stream(at) => {
                let Some(track) = view.state.track(at) else {
                    continue;
                };
                super::row_for(
                    track,
                    &shown,
                    view,
                    cursor,
                    view.dragging
                        .filter(|drag| drag.pane() == crate::app::Pane::Tracks),
                )
            }
            crate::app::Row::Tags(at) => {
                let Some(track) = view.state.track(at) else {
                    continue;
                };
                tags_line(track, body.width, view, cursor, true)
            }
            crate::app::Row::TagsCaptions => {
                // Drawn where it falls, as a row, when it has not yet reached
                // the top. The same text either way, so the moment it goes
                // sticky nothing about it changes but its position.
                // Underlined, which is safe here and not in the track table:
                // an underline takes each span's colour, and this row is one
                // span in one colour where that one is many.
                //
                // And banded when the cursor is on it, like any other row. It is
                // a stop -- its tick is how you keep or drop every tag -- and a
                // stop that shows nothing when you reach it reads as a keypress
                // that did nothing, followed by one that moved two rows.
                // No band across the whole row, even when the cursor is on it.
                // The row is captions plus one control, and the control is the
                // only thing the cursor can do anything to -- banding the
                // captions as well said "all of this is selected" about a line
                // that is mostly labels.
                let style = view.theme.dim().add_modifier(Modifier::UNDERLINED);

                // The tick is full strength beside grey captions. It is a
                // control among furniture, and the one thing on the row you can
                // press should not look like another word in its label.
                let text = fit(&tags_captions(body.width, &tags, view), body.width as usize);
                let characters: Vec<char> = text.chars().collect();

                // The whole cell, not just the character in it: this is the same
                // control as the ticks below it, so it wears the same lane.
                let cell = tick_at(view, body.width)
                    .saturating_sub(1)
                    .min(characters.len());
                let after = (cell + 3).min(characters.len());

                let cursor_state = CursorState::for_row(cursor, focused);
                let mut lane = style.patch(view.theme.editable_cell(cursor_state));

                if cursor && focused && view.cell == Some(crate::layout::Column::Copy) {
                    // As above, and through the same function: reverse the
                    // cursor lane's checked pair rather than the grey the
                    // surrounding caption carries.
                    lane = view.theme.cursor_cell(lane, false);
                }

                Line::from(vec![
                    Span::styled(characters[..cell].iter().collect::<String>(), style),
                    Span::styled(
                        characters[cell..after].iter().collect::<String>(),
                        lane.add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(characters[after..].iter().collect::<String>(), style),
                ])
            }
        };

        lines.push(line);
    }

    let block = titled_block(
        view.layout,
        view.theme,
        super::super::tracks_title(view.theme, view.state.census(), body.width),
        focused,
    );
    frame.render_widget(Paragraph::new(lines).block(block), area);

    let header_height = view.layout.tracks_header.height();
    let bar = super::super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Tracks,
        area,
        header_height,
        offset,
        height,
        listed.len(),
    );

    // Both, as the ordinary path does. Leaving these out of one arrangement made
    // a list that silently ended -- which is the failure the marks exist to
    // prevent, reintroduced by drawing the same list a second way.
    let rule_row = match view.layout.tracks_header {
        crate::layout::HeaderStyle::Rule => Some(area.y + header_height),
        _ => None,
    };
    super::super::overflow_marks(
        frame,
        view.layout,
        area,
        rule_row,
        offset,
        height,
        listed.len(),
        view.dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Tracks),
    );

    // Last, over the rows: it is a list of what the next keystroke chooses
    // between, so it has to be readable even where a row would be.
    if view.mode.choosing().is_some() {
        if let Some(row) = super::cursor_screen_row(body, header_height, view.row_cursor, offset) {
            super::language_hints(frame, area, view, row);
        }
    }

    bar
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

    // Built from the same widths tags_line uses, so the captions stand over their
    // own columns. Two places computing one layout is how a caption ends up
    // describing the column beside it -- and the tick and the glyph are asked for
    // rather than counted, for the same reason the row asks: a gap taken out of the
    // table above moved every column of this one and nothing here noticed.
    let about = fit("for track", ABOUT_WIDTH);
    let rest = (width as usize).saturating_sub(KIND_WIDTH + ABOUT_WIDTH + fixed(view, width));

    // The glyph's own column stays blank here: `⌗` is what a row carries there and
    // a caption over it would be labelling a symbol. The type word starts one to
    // its right, where a row's does, because the blank between them is the file
    // mark's.
    let before_the_kind = (glyph_at(view, width) + 2).saturating_sub(tick_at(view, width) + 1);

    format!(
        "{}{all}{}{}{}{:>3} {}",
        " ".repeat(tick_at(view, width)),
        " ".repeat(before_the_kind),
        fit("type", KIND_WIDTH),
        about,
        "qty",
        fit("values", rest)
    )
}

/// One tags row: the track it belongs to, how many it carries, and what they
/// say.
///
/// Names *and* values, run together and cut where the column ends. A tag is a
/// pair and half of one answers nothing -- "Encoder" could be anything, while
/// "Encoder=Lavc59.37.100 libx264" is plainly ffmpeg talking about itself. What
/// does not fit is what you open the properties pane for.
pub(super) fn tags_line<'a>(
    tags_row: &'a Track,
    width: u16,
    view: &View,
    cursor: bool,
    name_the_track: bool,
) -> Line<'a> {
    let owner = view.state.tagged_track(tags_row);

    // What it is, in the same word the type column uses upstairs. Without it the
    // section is a list of ticks and numbers that says nothing about itself once
    // its captions have scrolled away.
    let kind = if tags_row.kind == "global-tags" {
        "global"
    } else {
        "tags"
    };

    // Who it is about. A global tag targets the whole segment rather than any
    // track -- there is no filename in it, only the absence of a TrackUID -- so
    // it is named for what it is rather than given a path to pretend about.
    let about = match owner {
        Some(track) => view.state.describe_track(track),
        None => "the whole file".to_owned(),
    };

    // Which file it came from is a superscript beside the glyph, as it is on every
    // row of the table above. It used to be the file's name, elided to twelve
    // characters and pasted in front of this column -- fifteen columns to say what
    // one says, and `Show.S01E01.part1.mkv` and `…part2.mkv` are told apart by the
    // last digit of an elision either way.
    let mark = view
        .state
        .file_number(tags_row)
        .map(crate::model::file_mark)
        .filter(|mark| !mark.is_empty());

    let cursor_state = CursorState::for_row(cursor, view.focus == Focus::Tracks);
    let mut style = view.theme.row(cursor_state);
    if !tags_row.copy {
        style = style.add_modifier(Modifier::DIM);
    }

    let rest = (width as usize).saturating_sub(KIND_WIDTH + ABOUT_WIDTH + fixed(view, width));

    // Under its own track, the track's name is on the line above; in a section
    // of its own it is the only thing telling two rows apart. Same columns
    // either way, so the two treatments line up and read alike.
    let about = if name_the_track {
        fit(&elide_end(&about, ABOUT_WIDTH), ABOUT_WIDTH)
    } else {
        " ".repeat(ABOUT_WIDTH)
    };

    // The same lane the track table paints on its editable cells, at whatever
    // level this row is drawn.
    let lane = style.patch(view.theme.editable_cell(cursor_state));

    // And the cell cursor, exactly as the table above draws it -- through the
    // same function, so "exactly" is true rather than intended. This tick is the
    // one thing on the row that can be acted on, so it is the cell the cursor is
    // on whenever the cursor is on this row.
    //
    // Reversing swaps foreground and background, so both colours come from the
    // checked cursor-lane pair rather than from whichever span happened to be
    // underneath it -- and the row's fade comes off, or the swap would leave the
    // tick of a dropped tags row faded against its own block. That is the state
    // you are in every time you go to turn one back on.
    let lane = if cursor
        && view.focus == Focus::Tracks
        && view.cell == Some(crate::layout::Column::Copy)
    {
        // Never text: a tick is one bit, and there is nothing to type into it.
        view.theme.cursor_cell(lane, false)
    } else {
        lane
    };

    let mut spans = vec![
        // Through `fit`, because `tick` gives an empty string when the flag is
        // off -- and formatted raw, that shortened the cell by a column and
        // dragged the whole row one place left the moment it was deselected.
        // Six columns before the glyph, which is what the track table spends on
        // its grip and copy cells. Five put every column of this row -- and of
        // the captions that replace the track table's when they stick -- one
        // place left of the columns above them.
        Span::styled(" ".repeat(tick_at(view, width).saturating_sub(1)), style),
        // On the lane, like the copy cell it lines up with. It is the same
        // control -- one bit, whether this goes into the output -- and the tint
        // is what says a cell can be acted on, so leaving it off here made the
        // one editable thing in this table the only one not saying so.
        Span::styled(
            format!(" {} ", fit(&tick(tags_row.copy), 1)),
            lane.add_modifier(Modifier::BOLD),
        ),
        // Up to the column the table's glyph stands in, so the two tables line up
        // whatever the widths and gaps above have settled on.
        Span::styled(
            " ".repeat(glyph_at(view, width).saturating_sub(tick_at(view, width) + 2)),
            style,
        ),
        Span::styled(
            "⌗",
            style.patch(ratatui::style::Style::default().fg(colour_for_kind(view.theme, "tags"))),
        ),
        // In the blank after the glyph, quiet, exactly as the track rows carry it:
        // one cell either way, so the columns after it do not move when a second
        // file is opened.
        Span::styled(
            mark.unwrap_or(" ").to_owned(),
            style.patch(view.theme.secondary_cell(cursor_state)),
        ),
        // Grey, as in the track table: these are read from the file and cannot
        // be changed here. The tick can, and the values will be able to be, so
        // those keep their colours -- the grey is what says which is which.
        Span::styled(
            fit(kind, KIND_WIDTH),
            style.patch(view.theme.read_only_cell(cursor_state)),
        ),
        Span::styled(about, style.patch(view.theme.read_only_cell(cursor_state))),
        Span::styled(format!("{:>3} ", tags_row.entries().unwrap_or(0)), {
            let count = style.patch(view.theme.read_only_cell(cursor_state));
            match tags_row.is_overridden() {
                true => view.theme.changed_value(count, cursor_state),
                false => count,
            }
        }),
    ];

    // Keys and values told apart by colour, as the properties pane does it: the
    // key is a label and the value is the answer, and running them together in
    // one colour made a row of "a=b, c=d" that has to be parsed rather than
    // read.
    let mut room = rest;
    for (index, (name, value)) in view.state.tags_of(tags_row).into_iter().enumerate() {
        if room == 0 {
            break;
        }
        if index > 0 {
            spans.push(Span::styled(fit("  ", room.min(2)), style));
            room = room.saturating_sub(2);
        }

        let key = super::super::elide_end(&format!("{name}: "), room);
        room = room.saturating_sub(display_width(&key));
        spans.push(Span::styled(
            key,
            style.patch(view.theme.secondary_cell(cursor_state)),
        ));

        let said = super::super::elide_end(&value, room);
        room = room.saturating_sub(display_width(&said));
        spans.push(Span::styled(said, style));
    }

    if room > 0 {
        spans.push(Span::styled(" ".repeat(room), style));
    }

    Line::from(spans)
}

/// The track table's captions, unchanged from the ordinary path.
fn track_captions(shown: &[(crate::layout::Column, u16)], view: &View) -> Line<'static> {
    super::captions(shown, view)
}
