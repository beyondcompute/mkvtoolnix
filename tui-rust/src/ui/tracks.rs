//! The track table — the surface you live in.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::layout::Column;
use crate::theme::CursorState;

use super::{colour_for_kind, display_width, fit, inner, titled_block, Focus, View};

/// A set flag reads as a tick and an unset one as nothing. A column of "no"s
/// carries no information, and the blank is what makes a set flag stand out.
/// What a held row shows in place of its grip, and again at its right edge.
/// Two of them, at the two ends, because the row is wide and a single mark at
/// the left is easy to lose while looking at the name on the right.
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
pub(super) fn row_for<'a>(
    track: &'a crate::model::Track,
    shown: &[(Column, u16)],
    view: &View,
    cursor: bool,
    // Whether *this* table is the one holding a row. Not "is anything being
    // dragged": the caller answers that against its own pane, because a drag in
    // the files pane used to band a track here too.
    dragging: Option<super::DragFeedback>,
) -> Line<'a> {
    let selected = view.selected.contains(&track.id);
    let reorderable = track.has_a_place_in_the_order();
    let cursor_state = CursorState::for_row(cursor, view.focus == Focus::Tracks);

    // An appended track is indented, so the tree is visible without a
    // separate column claiming space for it.
    // Only a stream has these. A chapters or tags row reaching this branch
    // used to read an empty codec and an empty language and show them as
    // blanks, which says "this track has no language" where the truth is
    // "this is not a track".
    let stream = track.stream();

    let kind = track.kind_cell();

    // Whether this column gives its last cell to the seam, on this row. Asked
    // *before* the value is fitted, which is the fix for a whole class: the cell
    // used to be built to the full width and the bar then replaced its last
    // character, which is harmless for a flag -- one glyph in three columns -- and
    // silently wrong for anything that fills its cell. It turned `pt-BR` into
    // `pt-B┃`, a tag that reads as complete and is not.
    let barred_at = |position: usize, column: Column| {
        column.is_editable_for(track)
            && shown.get(position + 1).is_some_and(|(next, _)| {
                crate::layout::barred_after(column, *next) && next.is_editable_for(track)
            })
    };

    let cells: Vec<String> = shown
        .iter()
        .enumerate()
        .map(|(position, (column, width))| {
            // What the value gets: the column, less the seam if this row draws one.
            let barred = barred_at(position, *column);
            let width = &width.saturating_sub(u16::from(barred));
            let value = match column {
                // Marks a row that can be reordered. Chapters and attachments
                // have no place in the track order, so theirs stays blank --
                // "you can move this" is visible without pressing anything.
                Column::Grip => {
                    if reorderable {
                        "⋮".to_owned()
                    } else {
                        String::new()
                    }
                }
                // A tick, not a checkbox: these are cells the cursor stops on
                // and toggles in place, so they should read as values rather
                // than as widgets.
                Column::Copy => tick(track.copy),
                Column::Glyph => track.glyph().to_owned(),
                Column::Kind => kind.clone(),
                Column::Codec => track.codec_display(),
                // Indented only while both blanks fit. As the value grows it
                // eats the leading blank first and the trailing one second,
                // so `en` sits in air, `und` keeps the air after it, and a
                // tag that fills the column has none.
                // What is being typed, while it is being typed: the cell
                // shows the query rather than the stored value, because the
                // query is what the next keystroke acts on.
                // What is being typed, while it is being typed: the cell
                // shows the query rather than the stored value, because the
                // query is what the next keystroke acts on. With a caret, so
                // an empty field is still visibly a field.
                Column::Language if cursor && view.mode.choosing().is_some() => {
                    let query = view
                        .mode
                        .choosing()
                        .map(|field| field.query())
                        .unwrap_or_default();
                    fit(&format!("{query}▏"), *width as usize)
                }
                Column::Language => match stream.map(|stream| stream.language()) {
                    Some(language)
                        if !language.is_empty()
                            && display_width(language) + 2 <= *width as usize =>
                    {
                        format!(" {language}")
                    }
                    Some(language) => language.to_owned(),
                    None => String::new(),
                },
                // A letter rather than a tick. Two adjacent ticks are two
                // identical marks whose meaning is only their position, so
                // reading a row means going back up to the header; `D` and
                // `F` say it where they stand.
                Column::Default => flag('D', stream.is_some_and(|stream| stream.default())),
                Column::Forced => flag('F', stream.is_some_and(|stream| stream.forced())),
                Column::Enabled => tick(stream.is_some_and(|stream| stream.enabled())),
                // A chapters or tags row has nothing to detail -- no
                // resolution, no channels -- so it shows where it came
                // from, which is the one thing that separates two of them.
                Column::Detail => view.state.detail_of(track),
                // Left, like every other column. Right-aligning was meant to
                // line the numbers up, but the unit suffix defeats it: "1 B"
                // and "562 kB" flushed right put the B under the k, so
                // nothing aligns and the column just looks unlike its
                // neighbours.
                // What the track's tags row says: how many, and whether
                // they are going into the output. Blank when the file wrote
                // none -- an empty cell is "nothing to say", which is true.
                // A count, or the mark that says there is one. Never an elided
                // number: `fit` would turn 517 into `5…` and 4096 into `40…`,
                // and a number you cannot read is not a shortened value, it is a
                // wrong one. The glyph is the one the tags section uses, so it is
                // a word already learned -- and the exact count is a row below,
                // where there is room for it.
                Column::Tags => match view.state.tags_row_for(track) {
                    Some(tags) => {
                        let count = format!("{}", tags.entries().unwrap_or(0));

                        match display_width(&count) <= *width as usize {
                            true => count,
                            false => "\u{2317}".to_owned(),
                        }
                    }
                    None => String::new(),
                },
                Column::Size => track.human_size(),
                Column::Name => track.name_display(),
            };
            match (column.is_centred(), barred) {
                // A tick beside a seam sits against it rather than away from it.
                // Centring the glyph in what the bar leaves puts the odd column on
                // the right, so `F` ended up at the left edge of its cell and the
                // caption above it named the column beside it. Pushed right, the
                // tick is where it was before the seam existed -- under the middle
                // of "frc" -- and the bar is what took the blank.
                (true, true) => format!("{:>1$}", value, *width as usize),
                (true, false) => centred(&value, *width as usize),
                (false, _) => fit(&value, *width as usize),
            }
        })
        .collect();

    // A row with nothing in its codec cell lets its type word run on into
    // it. "chapters" is three columns longer than any word a stream carries,
    // and reserving those on every row to spell out the one row that says it
    // is the trade this avoids -- the space it borrows is space that row was
    // never going to use.
    //
    // The two cells still total what they did, so every column after them
    // stays where it was.
    let mut cells = cells;
    if !track.is_stream() {
        let (kind_at, codec_at) = (
            index_of(shown, Column::Kind),
            index_of(shown, Column::Codec),
        );

        if let (Some(kind_at), Some(codec_at)) = (kind_at, codec_at) {
            let room = shown[codec_at].1 as usize;
            let over = display_width(&kind)
                .saturating_sub(shown[kind_at].1 as usize)
                .min(room);

            cells[kind_at] = fit(&kind, shown[kind_at].1 as usize + over);
            cells[codec_at] = " ".repeat(room - over);
        }
    }

    // A held row says so at both ends. The grip becomes the arrow, since it
    // is the mark the row is being held *by*; the other goes in the last
    // cell's final column, overwriting a character rather than claiming one,
    // because a column reserved for a state that exists only while a button
    // is held would be blank every other moment.
    if let Some(dragging) = dragging.filter(|_| cursor) {
        let mark = dragging.mark();
        if let Some(position) = shown.iter().position(|(column, _)| *column == Column::Grip) {
            cells[position] = fit(&mark.to_string(), shown[position].1 as usize);
        }

        if let Some(last) = cells.last_mut() {
            let mut characters: Vec<char> = last.chars().collect();
            if let Some(end) = characters.last_mut() {
                *end = mark;
                *last = characters.into_iter().collect();
            }
        }
    }

    // An excluded track is still listed, because it can be brought back.
    // The colour saying so is applied per cell, at the end, because
    // everything here overwrites a row-level foreground -- which is what
    // happened to the dim this replaces: it was set, then overwritten by
    // every cell, and nothing noticed because `secondary` and `read_only`
    // are the same grey on both themes.
    // In the hand gets a band of its own. A dragged row is also the cursor
    // row -- the cursor goes with what it carries -- so the cursor's band
    // cannot be what says it is being dragged, and what said it before was
    // two glyphs at the ends of a row that looked like every other one.
    let held = cursor && dragging.is_some();
    let mut row = match held {
        true => view.theme.held_row(),
        false => view.theme.row(cursor_state),
    };
    if selected {
        row = row.add_modifier(Modifier::BOLD);
    }
    // The cursor row is marked whether or not this pane has focus: the
    // properties pane describes whichever row it is, so losing it while
    // reading that pane loses the link between the two. Quieter when the
    // focus is elsewhere -- a band rather than a full reverse -- because two
    // cursors at full strength are two answers to "where am I".
    // The type column carries its own colour, so a mixed list can be scanned
    // for "the audio tracks" by hue rather than by reading each row.
    //
    // Every row is drawn cell by cell, the cursor's included. It used to be
    // collapsed into one span while the pane had focus, because a reverse
    // and a coloured glyph are two emphases fighting -- but the reverse is
    // gone and a band does not fight anything, so the row you are on is
    // written in the same colours as the rest of the table.
    let mut spans: Vec<Span> = Vec::new();
    for (position, ((column, width), cell)) in shown.iter().zip(cells.iter()).enumerate() {
        let mut cell_style = row;

        // Values that cannot be changed are grey. On the cell itself,
        // because it has to be apparent while looking at the value:
        // anything indirect is something to work out rather than
        // something to see.
        // Asked of the row, not of the column alone: a chapters row has no
        // language to tint.
        if column.is_editable_for(track) {
            // A lane you can act on, at whatever level the row is drawn:
            // over the page, over an idle band, or over the focused one.
            // The row the cursor is on is the row whose cells are about to
            // change, so it is the last row that should stop saying which
            // ones can.
            cell_style = cell_style.patch(view.theme.editable_cell(cursor_state));
        } else {
            cell_style = cell_style.patch(view.theme.read_only_cell(cursor_state));
        }

        // Full strength, and after the read-only patch that would
        // otherwise grey it. It was carrying both that grey and DIM on
        // top, which left it almost invisible -- and it is an
        // affordance: "this row can be moved" is worth nothing if you
        // cannot see which rows have it.
        if *column == Column::Grip && cursor_state == CursorState::None {
            cell_style = cell_style.fg(view.theme.text);
        }

        // A set flag is what you scan a list of ticks for, so it is
        // drawn heavier than the blanks and text around it.
        if !cell.trim().is_empty()
            && matches!(
                column,
                Column::Copy | Column::Default | Column::Forced | Column::Enabled
            )
        {
            cell_style = cell_style.add_modifier(Modifier::BOLD);
        }
        // After the read-only patch, deliberately: the type column is
        // read-only and its grey would otherwise take the glyph with it.
        // That is exactly what happened while the two shared a cell.
        if *column == Column::Glyph {
            cell_style = cell_style.fg(colour_for_kind(view.theme, &track.kind));
        }

        // Faint, and last, so that it survives every foreground above --
        // the read-only grey, the editable lane's text colour, the grip,
        // the kind's hue. The row keeps all of them; the terminal renders
        // them faded.
        //
        // A modifier rather than a colour of our own, which is the second
        // thing tried here and the right one. A colour means picking an
        // index out of the 256-cube and checking its luminance against a
        // background we assume but never paint -- the page is
        // `Color::Reset`, the user's own -- and luminance says nothing
        // about how loud a hue reads, which is what made two attempts at a
        // red too shouty for a row you are meant to look past. SGR 2 is the
        // terminal's own answer to "the same text, quieter", on whatever
        // background it happens to be.
        if !track.copy {
            cell_style = cell_style.add_modifier(Modifier::DIM);
        }

        // Edited metadata contributes while its embedded contents are
        // suppressed. Mark the effective count, not the row or its label: this is
        // a changed value, and the same treatment can serve any changed value
        // without inventing a metadata-only symbol.
        let changed = match column {
            Column::Tags => view
                .state
                .tags_row_for(track)
                .is_some_and(crate::model::Track::is_overridden),
            Column::Detail => track.is_overridden() && track.kind != "tags",
            _ => false,
        };
        if changed {
            cell_style = view.theme.changed_value(cell_style, cursor_state);
        }

        // The cell the cursor is on, marked only on the cursor's row and only
        // while the table has focus. Reversed rather than banded: the row
        // already wears a band, and a mark inside it has to be a different
        // device or it reads as a second row.
        //
        // After the fade above, and that is the whole reason it sits here rather
        // than with the other cell decisions. Reversing turns the foreground into
        // the background, so a fade laid over it fades the block instead of the
        // text -- and this used to run first, which left the cursor cell of a
        // dropped row the murkiest thing in the table. `Theme::cursor_cell` takes
        // the fade off, and can only do that if the fade is already on.
        if cursor && view.focus == Focus::Tracks && view.cell == Some(*column) {
            cell_style = view.theme.cursor_cell(cell_style, view.cell_takes_text);
        }

        // The hand wins the whole row. Everything above says which cells can
        // be acted on and which value is which, and none of that is the
        // question while a row is being carried -- one solid band is, and a
        // band with the editable lanes still cut out of it is not solid.
        if held {
            cell_style = view.theme.held_row();
        }

        // A name being typed, in the cell it belongs to. The prompt owns
        // every key while it is open -- the arrows included, because free
        // text needs a caret -- so this is an explicit mode, entered with
        // enter and left with enter or esc. That is the bargain the language
        // cell escapes by being two characters long.
        if *column == Column::Name && cursor {
            if let Some(prompt) = view.mode.entering_what(crate::app::Editing::Name) {
                // Without the cell cursor's reverse. The caret is a reverse
                // of its own, and two of them cancel -- which is exactly what
                // happened: the cell went black and the caret vanished into
                // it. While a prompt is open the caret *is* the cursor.
                spans.extend(typed(
                    prompt,
                    *width as usize,
                    cell_style.remove_modifier(Modifier::REVERSED),
                ));
                continue;
            }
        }

        // The bar sits in the cell's own last column, on the cell's own grey. The
        // value is fitted to what is left, so a column that carries a seam has one
        // fewer column for its content -- which is why `language` is a content
        // width plus a cell for the bar rather than the content width alone.
        //
        // Only where the lane is, on both sides. The bar is the seam between
        // two cells you can act on -- so an audio row's `def` carries none
        // now that forced is not offered beside it, and neither does a
        // chapters row, which has no flags at all. Drawing it as the left
        // cell's own right edge was tried and reverted: a mark against a cell
        // nobody can stop on is a mark saying nothing.
        let barred = barred_at(position, *column);

        if barred {
            // The cell was already built one narrower, so nothing is cut here.
            spans.push(Span::styled(cell.clone(), cell_style));

            // White in every state, including under the cursor -- which
            // means dropping the cursor's reverse for this one column.
            // Reversed, a white foreground becomes a white *background*, so
            // the bar stopped being a bar and became a block beside one.
            spans.push(Span::styled(
                "┃",
                cell_style
                    .remove_modifier(Modifier::REVERSED)
                    .patch(view.theme.divider()),
            ));
        } else {
            spans.push(Span::styled(cell.clone(), cell_style));
        }

        if let Some((next, _)) = shown.get(position + 1) {
            // Which file the row came from, in the blank the table already
            // has after the type glyph. It costs no column and moves nothing:
            // the blank is there either way, and a row from the first file --
            // every row, in the ordinary case of one file -- leaves it blank.
            //
            // Quiet on purpose, and the only thing that says this now. The
            // files pane used to mark the file the cursor's row came from --
            // a pointer in its gutter and the name in the accent, then just
            // the name in bold -- which was one fact told loudly, on a pane
            // you are not working in, and told differently as the cursor
            // moved. A mark per row says it about every row at once, costs no
            // column, and holds still.
            let mark = (*column == Column::Glyph)
                .then(|| view.state.file_number(track).map(crate::model::file_mark))
                .flatten()
                .filter(|mark| !mark.is_empty());

            match mark {
                // On a held row the band wins here too, as it does in the
                // cells: one solid row, not a solid row with a mark cut out.
                Some(mark) if held => spans.push(Span::styled(mark, row)),
                Some(mark) => spans.push(Span::styled(
                    mark,
                    row.patch(view.theme.secondary_cell(cursor_state)),
                )),
                None => {
                    for _ in 0..crate::layout::gap_between(*column, *next) {
                        spans.push(Span::styled(" ", row));
                    }
                }
            }
        }
    }
    Line::from(spans)
}

pub(super) fn captions(shown: &[(Column, u16)], view: &View) -> Line<'static> {
    // The captions are laid out independently of the cells beneath them.
    //
    // That is what lets a tick column be one column wide. Sized to hold their
    // own captions, `cp`, `def` and `force` spent nine columns of every row
    // carrying three words -- for three ticks. Here a caption is centred over
    // its column, leans right into whatever room the column after it is not
    // using, and falls back to a short form when leaning is not enough.
    //
    // The one rule that keeps a caption honest: it must still overlap the column
    // it names. A caption pushed clear of its own cells is a label on the wrong
    // data, so rather than let that happen the caption before it gives up a few
    // characters.
    //
    // The scan spinner sits after the size caption, because sizes are what a scan is
    // filling in. One in the header rather than one per row: the scan is per file, the
    // column is what it produces, and a spinner beside fifty rows is one fact fifty
    // times.
    //
    // In the *blank* after the caption, not part of it. It used to be appended to the
    // caption text, which put it into the placement above -- so "size" grew by two
    // characters when a scan started and every caption on the row shifted to make
    // room, then shifted back when the scan ended. A row of headings that moves while
    // you are reading it is worse than no spinner.
    //
    // Drawn only where the blank after the caption can hold it. Nothing is pushed to
    // make room: a spinner is the least important thing on that row, and it is on
    // screen for seconds.
    let spinner = if view.measuring.is_empty() {
        String::new()
    } else {
        super::spinner_frame(view.elapsed_ms).to_owned()
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut at = 0usize;

    // Where the size caption ended, so the spinner can be put in the blank after it.
    let mut after_the_size: Option<usize> = None;

    for (index, position, caption) in caption_row(shown) {
        if position > at {
            let blank = position - at;

            // The spinner goes one cell past the size caption, with the rest of the
            // blank around it, and only when the blank is wide enough to hold both it
            // and the space that separates it from the word.
            match after_the_size
                .take()
                .filter(|_| !spinner.is_empty() && blank >= 2)
            {
                Some(_) => {
                    spans.push(Span::styled(" ".to_owned(), view.theme.heading()));
                    spans.push(Span::styled(
                        spinner.clone(),
                        ratatui::style::Style::default()
                            .fg(view.theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(" ".repeat(blank - 2), view.theme.heading()));
                }
                None => spans.push(Span::styled(" ".repeat(blank), view.theme.heading())),
            }
        }

        // One weight for every caption. The editable ones used to be bold, to say
        // which columns you can change -- but the row already says it: those cells
        // have the seam between them and the cursor stops on them. Weight on top of
        // that was a third telling of the same fact, and it made the header read as
        // two headers.
        let style = view.theme.heading().remove_modifier(Modifier::BOLD);

        at = position + caption.chars().count();

        // Noted after the caption is placed, so the next blank knows it follows the
        // size column. In the accent rather than the caption's grey: the captions are
        // furniture and this is the one thing on the row currently happening.
        if shown[index].0 == Column::Size {
            after_the_size = Some(at);
        }

        spans.push(Span::styled(caption, style));
    }

    Line::from(spans)
}

/// Every caption and the column it starts at, in display order.
pub(super) fn caption_row(shown: &[(Column, u16)]) -> Vec<(usize, usize, String)> {
    let text = |index: usize, short: &[bool]| {
        let (column, _) = shown[index];
        let (long, brief) = column.caption();

        if short[index] { brief } else { long }.to_owned()
    };

    let mut short = vec![false; shown.len()];

    // Each pass shortens exactly one caption, and a caption is only shortened
    // once, so this cannot run longer than there are captions.
    for _ in 0..=shown.len() {
        match place(shown, &short, &text) {
            Ok(placed) => return placed,
            Err(blocked) => {
                // Whoever is in our way gives up characters first, and of those
                // the one least entitled to the room: the caption hanging
                // furthest past its own cell -- a caption that was already borrowing
                // room is the one with room to give back, and shortening it frees
                // room for everything between it and here, so one pass often
                // settles several captions.
                let earlier = (0..blocked)
                    .filter(|&index| !short[index] && !text(index, &short).is_empty())
                    .max_by_key(|&index| {
                        let (long, brief) = shown[index].0.caption();
                        let overhang = long.chars().count().saturating_sub(shown[index].1 as usize);

                        (
                            overhang,
                            long.chars().count() - brief.chars().count(),
                            index,
                        )
                    });

                match earlier {
                    Some(index) => short[index] = true,
                    None if !short[blocked] => short[blocked] = true,
                    None => break,
                }
            }
        }
    }

    // Everything is as short as it goes and something still does not fit. Drop
    // the captions that cannot be placed rather than place them over the wrong
    // column: a header with a gap in it is honest, and one that lies is not.
    loop {
        match place(shown, &short, &text) {
            Ok(placed) => return placed,
            Err(blocked) => short[blocked] = true,
        }
    }
}

/// Lays the captions out, or reports the index of the first one that could not
/// be placed over its own column.
fn place(
    shown: &[(Column, u16)],
    short: &[bool],
    text: &impl Fn(usize, &[bool]) -> String,
) -> Result<Vec<(usize, usize, String)>, usize> {
    let starts = crate::layout::starts_of(shown);
    let leans = leans_of(shown, short, text, &starts);

    let mut placed = Vec::new();
    let mut at = 0usize;

    for (index, (_, width)) in shown.iter().enumerate() {
        let caption = text(index, short);
        if caption.is_empty() {
            continue;
        }

        let start = starts[index] as usize;
        let width = *width as usize;
        let length = caption.chars().count();

        // Leant left so that the caption sits over the middle of what it names,
        // rather than starting at its left edge and hanging off the right. For a
        // run of flush columns that is the run as a whole: "def force" is nine
        // characters over six columns of cells, and centring the pair is what
        // makes "def" bite one column into the space before it instead of
        // pushing "force" one past its own cell.
        let position = (start as i32 - leans[index]).max(at as i32).max(0) as usize;

        // Past the column's last cell is past the point of naming it.
        if position > start + width.saturating_sub(1) {
            return Err(index);
        }

        at = position + length + 1;
        placed.push((index, position, caption));
    }

    Ok(placed)
}

/// The matches for what is being typed, listed against the cell.
///
/// Beside it rather than in a corner: it is a list of things the next keystroke
/// chooses between, and putting it where you are looking is the difference
/// between a hint and a reference card.
///
/// Below the row when there is room and above it when there is not -- the last
/// row of the table is exactly where a list pinned below has nowhere to go, and
/// a list that vanishes at the bottom of a table is one you cannot trust to be
/// there.
/// How many rows of matches to draw, and which side of the cell.
///
/// Below while it fits, above when it does not -- the last row of the table is
/// exactly where a list pinned below has nowhere to go, and a list that
/// vanishes there is one you cannot trust to be there. When neither side fits
/// the whole list, the roomier one wins and the rest is cut.
pub(crate) fn hint_placement(below: usize, above: usize, wanted: usize) -> (usize, bool) {
    // Above by preference, and below only when there is nothing above -- which is
    // the header's doing on every row but one: the captions sit between the
    // border and the first track, so even the top row has a line over it unless
    // the header is bare.
    //
    // It used to take the roomier side. Above is where the arrows want it: up
    // walks into the list and down leaves the cell for the next track's language,
    // so "down, fi, down, ja" is a sentence. A list that sometimes appears under
    // the cell would reverse that on the rows where it did.
    let downwards = above == 0;

    (wanted.min(if downwards { below } else { above }), downwards)
}

/// The first match to show in a window of `shown` rows. The chosen match must
/// stay in that window: moving the highlight to an entry the popup has clipped
/// makes Enter commit an answer the screen no longer shows.
fn match_window(at: usize, total: usize, shown: usize) -> usize {
    at.saturating_sub(shown.saturating_sub(1))
        .min(total.saturating_sub(shown))
}

/// The screen row occupied by the table cursor, if it is in the visible
/// viewport. Derived from the already-inset body so bordered and borderless
/// layouts use the same arithmetic.
pub(super) fn cursor_screen_row(
    body: Rect,
    header: u16,
    cursor: usize,
    offset: usize,
) -> Option<u16> {
    let visible = cursor.checked_sub(offset)?;
    let rows = body.height.saturating_sub(header) as usize;

    (visible < rows).then(|| body.y + header + visible as u16)
}

pub(super) fn language_hints(frame: &mut Frame, area: Rect, view: &View, row: u16) {
    let Some(field) = view.mode.choosing() else {
        return;
    };
    let body = inner(view.layout, area);

    let shown = view.layout.columns_for(body.width);
    let Some(index) = shown
        .iter()
        .position(|(column, _)| *column == Column::Language)
    else {
        return;
    };

    // Wider than the column: a tag is short but the names beside them are not,
    // and a list of codes with no words is one you have to already know.
    const WIDTH: u16 = 28;
    const MOST: usize = 6;

    let width = WIDTH.min(body.width);

    let left = (body.x + crate::layout::starts_of(&shown)[index])
        .min(body.x + body.width.saturating_sub(width));

    let below = (body.y + body.height).saturating_sub(row + 1) as usize;
    let above = row.saturating_sub(body.y) as usize;

    let (rows, downwards) = hint_placement(below, above, field.matches().len().min(MOST));

    if rows == 0 {
        return;
    }

    let from = match_window(field.at(), field.matches().len(), rows);
    for (index, entry) in field.matches().iter().enumerate().skip(from).take(rows) {
        let offset = index - from;
        // The best match is next to the cell either way, and the rest read away
        // from it: downwards that is the ordinary order, upwards it is reversed.
        // What the eye wants is the answer nearest the thing being answered.
        let y = if downwards {
            row + 1 + offset as u16
        } else {
            row - 1 - offset as u16
        };
        let chosen = index == field.at();

        // What enter would take wears the colour of the cell being typed into,
        // so the answer and the question are marked the same way. The rest sit
        // on the editable lane rather than on a darker tint of their own: a list
        // floating over the table should read as a surface, not as a shadow.
        let style = if chosen {
            view.theme
                .text_entry()
                .remove_modifier(Modifier::UNDERLINED)
        } else {
            view.theme.editable_cell(CursorState::None)
        };

        let text = fit(&format!(" {:<5} {}", entry.tag, entry.name), width as usize);
        frame
            .buffer_mut()
            .set_stringn(left, y, text, width as usize, style);
    }
}

pub(super) fn tick(on: bool) -> String {
    if on {
        "✓".to_owned()
    } else {
        String::new()
    }
}

/// How far left each caption leans, so that its run is centred over the cells
/// the run describes.
///
/// A run is one column, unless the columns are flush against each other -- the
/// toggles are -- in which case the whole run of captions is centred over the
/// whole run of cells and only the first one needs telling where to start.
fn leans_of(
    shown: &[(Column, u16)],
    short: &[bool],
    text: &impl Fn(usize, &[bool]) -> String,
    starts: &[u16],
) -> Vec<i32> {
    let mut leans: Vec<i32> = vec![0; shown.len()];
    let mut group = 0;

    while group < shown.len() {
        let mut end = group + 1;
        while end < shown.len() && crate::layout::gap_between(shown[end - 1].0, shown[end].0) == 0 {
            end += 1;
        }

        let captions: Vec<String> = (group..end)
            .map(|index| text(index, short))
            .filter(|caption| !caption.is_empty())
            .collect();
        let run = captions
            .iter()
            .map(|caption| caption.chars().count())
            .sum::<usize>()
            + captions.len().saturating_sub(1);
        let cells = (starts[end - 1] + shown[end - 1].1 - starts[group]) as usize;

        if let Some(first) = (group..end).find(|index| !text(*index, short).is_empty()) {
            leans[first] = (run.saturating_sub(cells) / 2) as i32;
        }

        for index in group..end {
            leans[index] += shown[index].0.caption_lean();
        }

        group = end;
    }

    leans
}

fn index_of(shown: &[(Column, u16)], wanted: Column) -> Option<usize> {
    shown.iter().position(|(column, _)| *column == wanted)
}

/// A value being typed, windowed so the caret is always on screen.
///
/// A name is longer than its column more often than not, and a caret that walks
/// off the end is a caret you have to guess at. The window follows it.
fn typed(
    prompt: &crate::app::Prompt,
    width: usize,
    style: ratatui::style::Style,
) -> Vec<Span<'static>> {
    super::caret_spans(prompt.value(), prompt.caret(), width, style)
}

/// The screen column a centred cell's value lands in.
///
/// The stacked tags table draws its own rows but shares the copy tick with the
/// table above, and the two have to agree about where that tick is. Derived
/// from the columns rather than written down twice.
pub(super) fn centre_of(shown: &[(Column, u16)], wanted: Column) -> Option<usize> {
    let index = shown.iter().position(|(column, _)| *column == wanted)?;

    Some(
        crate::layout::starts_of(shown)[index] as usize
            + (shown[index].1 as usize).saturating_sub(1) / 2,
    )
}

/// Puts a value in the middle of its cell, so that the highlight the cursor
/// draws has the value at its centre rather than against one edge.
fn centred(value: &str, width: usize) -> String {
    let length = display_width(value);
    if length >= width {
        return fit(value, width);
    }

    let left = (width - length) / 2;
    fit(&format!("{}{value}", " ".repeat(left)), width)
}

/// A set flag names itself; a clear one says nothing at all.
///
/// Not a lowercase letter for the clear case: a column of `d`s and `D`s makes
/// the reader compare shapes to find the one row that differs, where a column
/// that is empty except where it matters makes it the only thing there.
fn flag(letter: char, on: bool) -> String {
    if on {
        letter.to_string()
    } else {
        String::new()
    }
}

mod stacked;

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<super::Bar> {
    if view.layout.tags == crate::layout::TagsTreatment::Stacked {
        return stacked::render(frame, area, view);
    }

    let focused = view.focus == Focus::Tracks;
    let body = inner(view.layout, area);

    // The same list the cursor counts: one implementation of "what is the third
    // row", asked by the renderer here and by App::rows for navigation.
    let listed: Vec<crate::app::Row> = crate::app::rows_of(view.state, view.layout.tags);

    let total = listed.len();
    let rows = body
        .height
        .saturating_sub(view.layout.tracks_header.height()) as usize;
    let offset = view.track_offset.min(total.saturating_sub(rows));

    let block = titled_block(
        view.layout,
        view.theme,
        super::tracks_title(view.theme, view.state.census(), body.width),
        focused,
    );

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
    // colours. The editable captions are told apart by weight instead, which
    // leaves the colour -- and so the underline -- uniform.
    lines.extend(super::header_lines(
        view.layout.tracks_header,
        view.theme,
        focused,
        header,
        body.width,
    ));

    for (index, row) in listed.iter().copied().enumerate().skip(offset).take(rows) {
        let cursor = index == view.row_cursor;

        let Some(at) = row.track() else { continue };
        let Some(track) = view.state.track(at) else {
            continue;
        };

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
            _ => lines.push(row_for(
                track,
                &shown,
                view,
                cursor,
                view.dragging
                    .filter(|drag| drag.pane() == crate::app::Pane::Tracks),
            )),
        }
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "no files yet — press a to add one",
            view.theme.dim(),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
    let bar = super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Tracks,
        area,
        view.layout.tracks_header.height(),
        offset,
        rows,
        total,
    );
    // The up-mark goes on the rule under the captions, not in the top border:
    // that is the line the hidden rows are hidden behind, and the border already
    // has the title on it.
    let rule_row = match view.layout.tracks_header {
        crate::layout::HeaderStyle::Rule => Some(area.y + view.layout.tracks_header.height()),
        _ => None,
    };
    super::overflow_marks(
        frame,
        view.layout,
        area,
        rule_row,
        offset,
        rows,
        total,
        view.dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Tracks),
    );

    // The selector belongs to the language cell in every tags arrangement.
    // Keeping this only in the stacked renderer made --tags=rows and --tags=sub
    // accept typed languages while drawing no matches at all.
    if view.mode.choosing().is_some() {
        if let Some(row) = cursor_screen_row(
            body,
            view.layout.tracks_header.height(),
            view.row_cursor,
            offset,
        ) {
            language_hints(frame, area, view, row);
        }
    }

    bar
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use ratatui::layout::Rect;

    use super::{cursor_screen_row, match_window};

    proptest! {
        /// Whatever size the popup and vocabulary take, the choice Enter would
        /// commit is one of the rows on screen.
        #[test]
        fn the_match_window_always_contains_the_choice(
            (total, at, shown) in (1usize..200).prop_flat_map(|total| {
                (Just(total), 0..total, 1..=total)
            }),
        ) {
            let from = match_window(at, total, shown);

            prop_assert!(from <= at);
            prop_assert!(at < from + shown);
            prop_assert!(from + shown <= total);
        }
    }

    #[test]
    fn the_cursor_row_is_measured_from_the_inset_body() {
        let body = Rect {
            x: 4,
            y: 7,
            width: 40,
            height: 8,
        };

        assert_eq!(cursor_screen_row(body, 1, 12, 10), Some(10));
        assert_eq!(
            cursor_screen_row(body, 1, 9, 10),
            None,
            "above the viewport"
        );
        assert_eq!(
            cursor_screen_row(body, 1, 17, 10),
            None,
            "below the viewport"
        );
    }
}
