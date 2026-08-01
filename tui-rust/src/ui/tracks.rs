//! The track table — the surface you live in.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::layout::Column;

use super::{colour_for_kind, elide_start, fit, inner, titled_block, Focus, View};

/// A set flag reads as a tick and an unset one as nothing. A column of "no"s
/// carries no information, and the blank is what makes a set flag stand out.
/// What a held row shows in place of its grip, and again at its right edge.
/// Two of them, at the two ends, because the row is wide and a single mark at
/// the left is easy to lose while looking at the name on the right.
const HELD: &str = "↕";
const HELD_END: char = '↕';

/// The captions of the track table, joined and ready to draw.
///
/// Extracted so the stacked treatment draws exactly the same header as the
/// ordinary one -- a variant that differs by accident is a variant that cannot
/// be compared with anything.
/// One row of the track table, drawn cell by cell.
///
/// Extracted so the stacked treatment renders track rows through exactly this
/// code. A variant that differs from the default by accident cannot be compared
/// with it, and the whole point of having variants is the comparison.
pub(super) fn row_for<'a>(track: &'a crate::model::Track, shown: &[(Column, u16)], view: &View, cursor: bool, dragging: bool) -> Line<'a> {
        let selected = view.selected.contains(&track.id);
        let reorderable = track.has_a_place_in_the_order();

        // An appended track is indented, so the tree is visible without a
        // separate column claiming space for it.
        // Only a stream has these. A chapters or tags row reaching this branch
        // used to read an empty codec and an empty language and show them as
        // blanks, which says "this track has no language" where the truth is
        // "this is not a track".
        let stream = track.stream();

        let kind = if stream.is_some_and(|stream| stream.appended()) {
            format!("  ↳{}", track.kind_label())
        } else {
            track.kind_label().to_owned()
        };

        let cells: Vec<String> = shown
            .iter()
            .map(|(column, width)| {
                let value = match column {
                    // Marks a row that can be reordered. Chapters and attachments
                    // have no place in the track order, so theirs stays blank --
                    // "you can move this" is visible without pressing anything.
                    Column::Grip => if reorderable { "⋮".to_owned() } else { String::new() },
                    // A tick, not a checkbox: these are cells the cursor stops on
                    // and toggles in place, so they should read as values rather
                    // than as widgets.
                    Column::Copy => tick(track.copy),
                    Column::Glyph => track.glyph().to_owned(),
                    Column::Kind => kind.clone(),
                    Column::Codec => track.codec_display(),
                    Column::Language => stream.map(|stream| stream.language().to_owned()).unwrap_or_default(),
                    Column::Default => tick(stream.is_some_and(|stream| stream.default())),
                    Column::Forced => tick(stream.is_some_and(|stream| stream.forced())),
                    Column::Enabled => tick(stream.is_some_and(|stream| stream.enabled())),
                    // A chapters or tags row has nothing to detail -- no
                    // resolution, no channels -- so it shows where it came
                    // from, which is the one thing that separates two of them.
                    Column::Detail => {
                        if let Some(owner) = view.state.tagged_track(track) {
                            // Several tags rows can come from one file, one per
                            // track, so naming the file separates nothing. What
                            // separates them is the track they are about.
                            view.state.describe_track(owner)
                        } else if track.entries().is_some() {
                            // Cut from the front, not the back: file names in one
                            // job differ at the end far more often than at the
                            // start, and this column is the only thing separating
                            // two tag rows. `fit` below would cut the other way.
                            view.state
                                .source_of(track)
                                .map(|file| elide_start(file.base_name(), *width as usize))
                                .unwrap_or_default()
                        } else {
                            track.detail()
                        }
                    }
                    // Left, like every other column. Right-aligning was meant to
                    // line the numbers up, but the unit suffix defeats it: "1 B"
                    // and "562 kB" flushed right put the B under the k, so
                    // nothing aligns and the column just looks unlike its
                    // neighbours.
                    // What the track's tags row says: how many, and whether
                    // they are going into the output. Blank when the file wrote
                    // none -- an empty cell is "nothing to say", which is true.
                    Column::Tags => match view.state.tags_row_for(track) {
                        Some(tags) => format!("{}", tags.entries().unwrap_or(0)),
                        None => String::new(),
                    },
                    Column::Size => track.human_size(),
                    Column::Name => stream.map(|stream| stream.name().to_owned()).unwrap_or_default(),
                };
                fit(&value, *width as usize)
            })
            .collect();

        // A held row says so at both ends. The grip becomes the arrow, since it
        // is the mark the row is being held *by*; the other goes in the last
        // cell's final column, overwriting a character rather than claiming one,
        // because a column reserved for a state that exists only while a button
        // is held would be blank every other moment.
        let mut cells = cells;
        if cursor && dragging {
            if let Some(position) = shown.iter().position(|(column, _)| *column == Column::Grip) {
                cells[position] = fit(HELD, shown[position].1 as usize);
            }

            if let Some(last) = cells.last_mut() {
                let mut characters: Vec<char> = last.chars().collect();
                if let Some(end) = characters.last_mut() {
                    *end = HELD_END;
                    *last = characters.into_iter().collect();
                }
            }
        }

        // An excluded track is still listed, because it can be brought back;
        // dimming the whole row says "not going into the output" without hiding
        // it.
        let mut row = if track.copy { view.theme.normal() } else { view.theme.dim() };
        if selected {
            row = row.add_modifier(Modifier::BOLD);
        }
        // The cursor row is marked whether or not this pane has focus: the
        // properties pane describes whichever row it is, so losing it while
        // reading that pane loses the link between the two. Quieter when the
        // focus is elsewhere -- a band rather than a full reverse -- because two
        // cursors at full strength are two answers to "where am I".
        if cursor {
            row = row.bg(if view.focus == Focus::Tracks { view.theme.cursor_focused } else { view.theme.cursor_idle });
        }

        // The type column carries its own colour, so a mixed list can be scanned
        // for "the audio tracks" by hue rather than by reading each row.
        //
        // Every row is drawn cell by cell, the cursor's included. It used to be
        // collapsed into one span while the pane had focus, because a reverse
        // and a coloured glyph are two emphases fighting -- but the reverse is
        // gone and a band does not fight anything, so the row you are on is
        // written in the same colours as the rest of the table.
        let mut spans: Vec<Span> = Vec::new();
        for (position, ((column, _), cell)) in shown.iter().zip(cells.iter()).enumerate() {
            let mut cell_style = row;

            // Values that cannot be changed are grey. On the cell itself,
            // because it has to be apparent while looking at the value:
            // anything indirect is something to work out rather than
            // something to see.
            if column.is_editable() {
                // A lane you can act on, at whatever level the row is drawn:
                // over the page, over an idle band, or over the focused one.
                // The row the cursor is on is the row whose cells are about to
                // change, so it is the last row that should stop saying which
                // ones can.
                cell_style = cell_style.bg(match (cursor, view.focus == Focus::Tracks) {
                    (true, true) => view.theme.cursor_focused_lane,
                    (true, false) => view.theme.cursor_idle_lane,
                    (false, _) => view.theme.editable_ground,
                });
            } else {
                cell_style = cell_style.patch(view.theme.read_only());
            }

            // Full strength, and after the read-only patch that would
            // otherwise grey it. It was carrying both that grey and DIM on
            // top, which left it almost invisible -- and it is an
            // affordance: "this row can be moved" is worth nothing if you
            // cannot see which rows have it.
            if *column == Column::Grip {
                cell_style = cell_style.fg(view.theme.text);
            }

            // The cell the cursor is on, marked only on the cursor's row and only
            // while the table has focus. Reversed rather than banded: the row
            // already wears a band, and a mark inside it has to be a different
            // device or it reads as a second row.
            if cursor && view.focus == Focus::Tracks && view.cell == Some(*column) {
                cell_style = cell_style.add_modifier(Modifier::REVERSED);
            }

            // A set flag is what you scan a list of ticks for, so it is
            // drawn heavier than the blanks and text around it.
            if !cell.trim().is_empty() && matches!(column, Column::Copy | Column::Default | Column::Forced | Column::Enabled) {
                cell_style = cell_style.add_modifier(Modifier::BOLD);
            }
            // After the read-only patch, deliberately: the type column is
            // read-only and its grey would otherwise take the glyph with it.
            // That is exactly what happened while the two shared a cell.
            if *column == Column::Glyph {
                cell_style = cell_style.fg(colour_for_kind(&track.kind));
            }

            spans.push(Span::styled(cell.clone(), cell_style));

            if position + 1 < cells.len() {
                spans.push(Span::styled(" ", row));
            }
        }
    Line::from(spans)
}

pub(super) fn captions(shown: &[(Column, u16)], view: &View) -> String {
    let spinning_size = if view.measuring.is_empty() {
        "size".to_owned()
    } else {
        format!("size {}", super::spinner_frame(view.elapsed_ms))
    };

    let header: Vec<String> = shown
        .iter()
        .map(|(column, width)| {
            let title = match column {
                Column::Grip => "",
                Column::Copy => "cp",
                Column::Glyph => "",
                Column::Kind => "type",
                Column::Codec => "codec",
                Column::Language => "lang",
                Column::Default => "def",
                Column::Forced => "force",
                Column::Enabled => "enabled",
                Column::Detail => "detail",
                // "tag" rather than "#": a bare hash over a bare number is a
                // puzzle, and three columns is all a count needs until one
                // track carries a thousand tags.
                Column::Tags => "tag",
                // The spinner rides the size caption, because sizes are what a
                // scan is filling in. One in the header rather than one per
                // row: the scan is per file, the column is what it produces,
                // and a spinner beside fifty rows is one fact fifty times.
                Column::Size => spinning_size.as_str(),
                Column::Name => "name",
            };
            fit(title, *width as usize)
        })
        .collect();

    header.join(" ")
}

pub(super) fn tick(on: bool) -> String {
    if on { "✓".to_owned() } else { String::new() }
}

mod stacked;

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    if view.layout.tags == crate::layout::TagsTreatment::Stacked {
        return stacked::render(frame, area, view);
    }



    let focused = view.focus == Focus::Tracks;
    let body = inner(view.layout, area);

    // The same list the cursor counts: one implementation of "what is the third
    // row", asked by the renderer here and by App::rows for navigation.
    let listed: Vec<crate::app::Row> = crate::app::rows_of(view.state, view.layout.tags);

    let total = listed.len();
    let rows = body.height.saturating_sub(view.layout.tracks_header.height()) as usize;
    let offset = view.track_offset.min(total.saturating_sub(rows));

    let block = titled_block(view.layout, view.theme, super::tracks_title(view.theme, view.state.census(), body.width), focused);

    // Which columns fit is decided by the layout, not here: dropping the codec
    // at 60 columns is a layout decision and belongs with the other ones.
    let shown = view.layout.columns_for(body.width);

    let mut lines: Vec<Line> = Vec::new();

    // A caption row. Without it the glyph columns are a puzzle -- "D" and "F"
    // mean nothing until something names them, and the detail column looks like
    // stray text rather than a field.
    let header = captions(&shown, view);

    // One colour, whichever style is in force: an underline takes the colour of
    // the text it sits under, so a header in two colours gives a line in two
    // colours. The editable/read-only distinction is carried by the cells,
    // where it is greyed -- saying it in the header too was a second copy of
    // the same signal.
    lines.extend(super::header_lines(view.layout.tracks_header, view.theme, header, body.width));

    for (index, row) in listed.iter().copied().enumerate().skip(offset).take(rows) {
        let cursor = index == view.row_cursor;

        let Some(at) = row.track() else { continue };
        let Some(track) = view.state.track(at) else { continue };

        // Which kind of row this is was decided when the list was arranged, so
        // nothing here asks the track about itself -- a tags row drawn with the
        // track columns is nine empty cells, and that is what happened while the
        // two shared a variant.
        match row {
            // Drawn by the same function the stacked treatment uses, so the two
            // cannot drift apart in colour or spacing. The only difference is
            // that here the row sits under its own track, so naming that track
            // again would be saying it twice.
            crate::app::Row::Tags(_) if view.layout.tags.in_a_cell() => {
                lines.push(stacked::tags_line(track, body.width, view, cursor, false));
            }
            _ => lines.push(row_for(track, &shown, view, cursor, view.dragging)),
        }
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "no files yet — press a to add one",
            view.theme.dim(),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
    super::scrollbar(frame, view.layout, view.theme, focused, area, view.layout.tracks_header.height(), offset, rows, total);
    // The up-mark goes on the rule under the captions, not in the top border:
    // that is the line the hidden rows are hidden behind, and the border already
    // has the title on it.
    let rule_row = match view.layout.tracks_header {
        crate::layout::HeaderStyle::Rule => Some(area.y + view.layout.tracks_header.height()),
        _ => None,
    };
    super::overflow_marks(frame, view.layout, view.theme, focused, area, rule_row, offset, rows, total);
}
