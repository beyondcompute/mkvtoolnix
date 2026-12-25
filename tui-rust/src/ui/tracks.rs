//! Track table and stacked tags section renderer.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::layout::Column;
use crate::model::Track;
use crate::theme::CursorState;

use super::{Focus, View, display_width, elide_end, fit, inner, prefix_within, titled_block};

/// Caption for the column naming the track a tags row belongs to.
const ABOUT_CAPTION: &str = "for track";
/// Trailing blank cells keeping `for track` separate from the `qty` column.
const ABOUT_GAP: usize = 2;
/// Maximum width of the `for track` column, including `ABOUT_GAP`.
const ABOUT_MAX_WIDTH: usize = 18;
/// Width of the column saying what kind of tags row this is (`tags` or `global`).
const KIND_WIDTH: usize = 7;
/// Fallback column for the keep-or-drop-all tick when the table above has no copy column.
const TICK_FALLBACK: usize = 2;

/// Keeps the trailing characters of a language query and its caret `▏` visible in a narrow column.
fn tail_with_caret(query: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if width == 0 {
        return String::new();
    }
    let budget = width.saturating_sub(1);
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0usize;
    for grapheme in query.graphemes(true).rev() {
        let cells = display_width(grapheme);
        if used + cells > budget {
            break;
        }
        used += cells;
        kept.push(grapheme);
    }
    kept.reverse();
    let mut shown: String = kept.into_iter().collect();
    shown.push('▏');
    shown
}

/// Renders one stream/chapters/attachment row cell by cell.
fn row_for<'a>(
    track: &'a Track,
    shown: &[(Column, u16)],
    body_width: u16,
    view: &View,
    cursor: bool,
    dragging: Option<super::DragFeedback>,
) -> Line<'a> {
    let selected = view.selected.contains(&track.id);
    let reorderable = track.has_a_place_in_the_order();
    let cursor_state = CursorState::for_row(cursor, view.focus == Focus::Tracks);
    let stream = track.stream();
    let kind = track.kind_cell();
    let starts = crate::layout::starts_of(shown);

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
            let barred = barred_at(position, *column);
            let width = &width.saturating_sub(u16::from(barred));
            let value = match column {
                Column::Grip => {
                    if reorderable {
                        "⋮".to_owned()
                    } else {
                        String::new()
                    }
                }
                Column::Copy => tick(track.copy),
                Column::Glyph => track.glyph().to_owned(),
                Column::Kind => kind.clone(),
                Column::Codec => track.codec_display(),
                Column::Language if cursor && view.mode.choosing().is_some() => {
                    let query = view
                        .mode
                        .choosing()
                        .map(|field| field.query())
                        .unwrap_or_default();
                    let visible = (*width as usize)
                        .min((body_width as usize).saturating_sub(starts[position] as usize));
                    tail_with_caret(query, visible)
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
                Column::Default => flag('D', stream.is_some_and(|stream| stream.default())),
                Column::Forced => flag('F', stream.is_some_and(|stream| stream.forced())),
                Column::Enabled => tick(stream.is_some_and(|stream| stream.enabled())),
                Column::Detail => view.state.detail_of(track),
                // Draw the tags glyph instead of eliding a 4+ digit tag count; show `?` when unread.
                Column::Tags => match view.state.tags_row_for(track) {
                    Some(tags) => match tags.entries() {
                        Some(n) => {
                            let count = format!("{n}");
                            match display_width(&count) <= *width as usize {
                                true => count,
                                false => "\u{2317}".to_owned(),
                            }
                        }
                        None => "?".to_owned(),
                    },
                    None => String::new(),
                },
                Column::Size => track.human_size(),
                Column::Name => track.name_display(),
            };
            match (column.is_centred(), barred) {
                (true, true) => format!("{:>1$}", value, *width as usize),
                (true, false) => centred(&value, *width as usize),
                (false, _) => fit(&value, *width as usize),
            }
        })
        .collect();

    // Non-stream rows (e.g. `chapters`, `attachment`) have an empty codec cell; let their longer type word spill into it.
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

    // Mark a held row at both ends (replacing the grip and the last cell's trailing character).
    if let Some(dragging) = dragging.filter(|_| cursor) {
        let mark = dragging.mark();
        if let Some(position) = shown.iter().position(|(column, _)| *column == Column::Grip) {
            cells[position] = fit(&mark.to_string(), shown[position].1 as usize);
        }

        if let Some(last) = cells.last_mut() {
            let target_width = shown
                .last()
                .map(|(_, width)| *width as usize)
                .unwrap_or_else(|| display_width(last));
            let mark_str = mark.to_string();
            let mark_width = display_width(&mark_str);
            if target_width >= mark_width {
                let prefix = prefix_within(last, target_width - mark_width);
                let prefix_width = display_width(prefix);
                let pad = target_width - prefix_width - mark_width;
                *last = format!("{prefix}{}{mark_str}", " ".repeat(pad));
            } else {
                *last = fit(&mark_str, target_width);
            }
        }
    }

    let held = cursor && dragging.is_some();
    let mut row = match held {
        true => view.theme.held_row(),
        false => view.theme.row(cursor_state),
    };
    if selected {
        row = row.add_modifier(Modifier::BOLD);
    }

    let mut spans: Vec<Span> = Vec::new();
    for (position, ((column, width), cell)) in shown.iter().zip(cells.iter()).enumerate() {
        let mut cell_style = row;
        let is_unset_lang = *column == Column::Language
            && !(cursor && view.mode.choosing().is_some())
            && stream.is_some_and(|s| s.language().eq_ignore_ascii_case("und"));

        if column.is_editable_for(track) {
            let editable = if is_unset_lang {
                view.theme.empty_editable_cell(cursor_state)
            } else {
                view.theme.editable_cell(cursor_state)
            };
            cell_style = cell_style.patch(editable);
        } else {
            cell_style = cell_style.patch(view.theme.read_only_cell(cursor_state));
        }

        if *column == Column::Grip && cursor_state == CursorState::None {
            cell_style = cell_style.patch(view.theme.normal());
        }

        if !cell.trim().is_empty()
            && matches!(
                column,
                Column::Copy | Column::Default | Column::Forced | Column::Enabled
            )
        {
            cell_style = cell_style.add_modifier(Modifier::BOLD);
        }

        if *column == Column::Glyph {
            cell_style = cell_style.patch(view.theme.track_kind(&track.kind, cursor_state));
        }

        if !track.copy {
            cell_style = view.theme.excluded_cell(cell_style, cursor_state);
        }

        if *column == Column::Detail && track.is_chapters() && track.metadata_unread().is_some() {
            cell_style = view.theme.alert_mark(cursor_state);
        } else {
            let changed = match column {
                Column::Tags => view
                    .state
                    .tags_row_for(track)
                    .is_some_and(Track::is_overridden),
                Column::Detail => track.is_overridden() && track.kind != "tags",
                _ => false,
            };
            if changed {
                cell_style = view.theme.changed_value(cell_style, cursor_state);
            }
        }

        // Apply `cursor_cell` after `DIM` so `cursor_cell` can clear `DIM` before reversing.
        let mut divider_base = cell_style;
        if cursor && view.focus == Focus::Tracks && view.cell == Some(*column) {
            cell_style = if is_unset_lang && view.cell_takes_text {
                view.theme.empty_cursor_text_cell(cell_style)
            } else {
                view.theme.cursor_cell(cell_style, view.cell_takes_text)
            };
        }

        if held {
            cell_style = view.theme.held_row();
            divider_base = cell_style;
        }

        if *column == Column::Name
            && cursor
            && let Some(prompt) = view.mode.entering_what(crate::app::Editing::Name)
        {
            let visible = (*width as usize)
                .min((body_width as usize).saturating_sub(starts[position] as usize));
            spans.extend(typed(
                prompt,
                visible,
                cell_style.remove_modifier(Modifier::REVERSED),
            ));
            continue;
        }

        let barred = barred_at(position, *column);

        if barred {
            spans.push(Span::styled(cell.clone(), cell_style));
            spans.push(Span::styled(
                "┃",
                divider_base
                    .remove_modifier(Modifier::REVERSED)
                    .patch(view.theme.divider()),
            ));
        } else {
            spans.push(Span::styled(cell.clone(), cell_style));
        }

        if let Some((next, _)) = shown.get(position + 1) {
            if *column == Column::Glyph
                && (track.is_external_attachment() || track.is_external_chapters())
            {
                let style = if held || cursor_state != CursorState::None {
                    row
                } else {
                    row.patch(view.theme.accent()).add_modifier(Modifier::BOLD)
                };
                spans.push(Span::styled("+", style));
            } else {
                let mark = (*column == Column::Glyph)
                    .then(|| view.state.file_number(track).map(crate::model::file_mark))
                    .flatten()
                    .filter(|mark| !mark.is_empty());

                match mark {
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
    }
    Line::from(spans)
}

fn captions(shown: &[(Column, u16)], view: &View) -> Line<'static> {
    let spinner = if view.measuring.is_empty() {
        String::new()
    } else {
        super::spinner_frame(view.elapsed_ms).to_owned()
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut at = 0usize;
    let mut after_the_size: Option<usize> = None;

    for (index, position, caption) in caption_row(shown) {
        if position > at {
            let blank = position - at;

            // Place the scan spinner in the existing blank after `size` so captions never shift when a scan starts.
            match after_the_size
                .take()
                .filter(|_| !spinner.is_empty() && blank >= 2)
            {
                Some(_) => {
                    spans.push(Span::styled(" ".to_owned(), view.theme.heading()));
                    spans.push(Span::styled(
                        spinner.clone(),
                        view.theme.accent().add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(" ".repeat(blank - 2), view.theme.heading()));
                }
                None => spans.push(Span::styled(" ".repeat(blank), view.theme.heading())),
            }
        }

        let style = view.theme.dim();
        at = position + caption.chars().count();

        if shown[index].0 == Column::Size {
            after_the_size = Some(at);
        }

        spans.push(Span::styled(caption, style));
    }

    Line::from(spans)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptionForm {
    Full,
    Brief,
    Omitted,
}

impl CaptionForm {
    fn text(self, column: Column) -> &'static str {
        let (full, brief) = column.caption();

        match self {
            Self::Full => full,
            Self::Brief => brief,
            Self::Omitted => "",
        }
    }
}

/// Each caption's column index, horizontal offset, and text in display order.
fn caption_row(shown: &[(Column, u16)]) -> Vec<(usize, usize, &'static str)> {
    let mut forms = vec![CaptionForm::Full; shown.len()];

    for _ in 0..=shown.len() {
        match place(shown, &forms) {
            Ok(placed) => return placed,
            Err(blocked) => {
                let earlier = (0..blocked)
                    .filter(|&index| {
                        forms[index] == CaptionForm::Full
                            && !forms[index].text(shown[index].0).is_empty()
                    })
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
                    Some(index) => forms[index] = CaptionForm::Brief,
                    None if forms[blocked] == CaptionForm::Full => {
                        forms[blocked] = CaptionForm::Brief
                    }
                    None => break,
                }
            }
        }
    }

    // Placement skips omitted captions, so every retry removes a candidate.
    loop {
        match place(shown, &forms) {
            Ok(placed) => return placed,
            Err(blocked) => forms[blocked] = CaptionForm::Omitted,
        }
    }
}

fn place(
    shown: &[(Column, u16)],
    forms: &[CaptionForm],
) -> Result<Vec<(usize, usize, &'static str)>, usize> {
    let starts = crate::layout::starts_of(shown);
    let leans = leans_of(shown, forms, &starts);

    let mut placed = Vec::new();
    let mut at = 0usize;

    for (index, (column, width)) in shown.iter().enumerate() {
        let caption = forms[index].text(*column);
        if caption.is_empty() {
            continue;
        }

        let start = starts[index] as usize;
        let width = *width as usize;
        let length = caption.chars().count();

        let position = (start as i32 - leans[index]).max(at as i32).max(0) as usize;

        if position > start + width.saturating_sub(1) {
            return Err(index);
        }

        at = position + length + 1;
        placed.push((index, position, caption));
    }

    Ok(placed)
}

/// Returns `(rows_to_draw, place_downwards)` for the language match popup, preferring placement above the cell.
fn hint_placement(below: usize, above: usize, wanted: usize) -> (usize, bool) {
    let downwards = above == 0;

    (wanted.min(if downwards { below } else { above }), downwards)
}

fn match_window(at: usize, total: usize, shown: usize) -> usize {
    at.saturating_sub(shown.saturating_sub(1))
        .min(total.saturating_sub(shown))
}

fn cursor_screen_row(body: Rect, header: u16, cursor: usize, offset: usize) -> Option<u16> {
    let visible = cursor.checked_sub(offset)?;
    let rows = body.height.saturating_sub(header) as usize;

    (visible < rows).then(|| body.y + header + visible as u16)
}

/// Screen geometry and visible match indices of the inline language dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguagePopup {
    pub area: Rect,
    pub rows: Vec<(u16, usize)>,
}

impl LanguagePopup {
    pub fn hit(&self, x: u16, y: u16) -> Option<usize> {
        self.area
            .contains((x, y).into())
            .then(|| {
                self.rows
                    .iter()
                    .find_map(|&(row_y, index)| (row_y == y).then_some(index))
            })
            .flatten()
    }
}

fn language_hints(
    frame: &mut Frame,
    area: Rect,
    view: &View,
    row: u16,
    header: u16,
) -> Option<LanguagePopup> {
    let field = view.mode.choosing()?;
    let body = inner(view.layout, area);

    let shown = view.layout.columns_for(body.width);
    let index = shown
        .iter()
        .position(|(column, _)| *column == Column::Language)?;

    const WIDTH: u16 = 28;
    const MOST: usize = 6;

    let width = WIDTH.min(body.width);

    let left = (body.x + crate::layout::starts_of(&shown)[index])
        .min(body.x + body.width.saturating_sub(width));

    let below = (body.y + body.height).saturating_sub(row + 1) as usize;
    let above = row.saturating_sub(body.y + header) as usize;

    let (rows, downwards) = hint_placement(below, above, field.matches().len().min(MOST));

    if rows == 0 {
        return None;
    }

    let from = match_window(field.at(), field.matches().len(), rows);
    let mut drawn_rows = Vec::with_capacity(rows);
    for (index, entry) in field.matches().iter().enumerate().skip(from).take(rows) {
        let offset = index - from;
        let y = if downwards {
            row + 1 + offset as u16
        } else {
            row - 1 - offset as u16
        };
        drawn_rows.push((y, index));
        let chosen = index == field.at();

        let style = if chosen {
            view.theme.active_control()
        } else {
            view.theme.editable_cell(CursorState::None)
        };

        let text = fit(&format!(" {:<5} {}", entry.tag, entry.name), width as usize);
        frame
            .buffer_mut()
            .set_stringn(left, y, text, width as usize, style);
    }

    let top = if downwards {
        row + 1
    } else {
        row.saturating_sub(rows as u16)
    };
    Some(LanguagePopup {
        area: Rect::new(left, top, width, rows as u16),
        rows: drawn_rows,
    })
}

fn tick(on: bool) -> String {
    if on { "✓".to_owned() } else { String::new() }
}

fn leans_of(shown: &[(Column, u16)], forms: &[CaptionForm], starts: &[u16]) -> Vec<i32> {
    let mut leans: Vec<i32> = vec![0; shown.len()];
    let mut group = 0;

    while group < shown.len() {
        let mut end = group + 1;
        while end < shown.len() && crate::layout::gap_between(shown[end - 1].0, shown[end].0) == 0 {
            end += 1;
        }

        let captions: Vec<_> = (group..end)
            .map(|index| (index, forms[index].text(shown[index].0)))
            .filter(|(_, caption)| !caption.is_empty())
            .collect();
        let run = captions
            .iter()
            .map(|(_, caption)| caption.chars().count())
            .sum::<usize>()
            + captions.len().saturating_sub(1);
        let cells = (starts[end - 1] + shown[end - 1].1 - starts[group]) as usize;

        if let Some(&(first, _)) = captions.first() {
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

fn typed(
    prompt: &crate::app::Prompt,
    width: usize,
    style: ratatui::style::Style,
) -> Vec<Span<'static>> {
    super::caret_spans(prompt.value(), prompt.caret(), width, style)
}

/// Screen column where a centred cell's 1-cell value lands.
fn centre_of(shown: &[(Column, u16)], wanted: Column) -> Option<usize> {
    let index = shown.iter().position(|(column, _)| *column == wanted)?;

    Some(
        crate::layout::starts_of(shown)[index] as usize
            + (shown[index].1 as usize).saturating_sub(1) / 2,
    )
}

fn centred(value: &str, width: usize) -> String {
    let length = display_width(value);
    if length >= width {
        return fit(value, width);
    }

    let left = (width - length) / 2;
    fit(&format!("{}{value}", " ".repeat(left)), width)
}

fn flag(letter: char, on: bool) -> String {
    if on {
        letter.to_string()
    } else {
        String::new()
    }
}

/// Fixed cell overhead on a stacked tags row before `values` (derived from `glyph_at`).
fn fixed(view: &View, width: u16) -> usize {
    glyph_at(view, width) + 6
}

fn tick_at(view: &View, width: u16) -> usize {
    centre_of(&view.layout.columns_for(width), Column::Copy).unwrap_or(TICK_FALLBACK)
}

fn glyph_at(view: &View, width: u16) -> usize {
    let columns = view.layout.columns_for(width);
    let index = columns
        .iter()
        .position(|(column, _)| *column == Column::Glyph);

    index
        .map(|index| crate::layout::starts_of(&columns)[index] as usize)
        .unwrap_or(TICK_FALLBACK + 2)
}

pub fn render(
    frame: &mut Frame,
    area: Rect,
    view: &View,
) -> (Option<super::Bar>, super::TracksDrawn, Option<LanguagePopup>) {
    let focused = view.focus == Focus::Tracks;
    let body = inner(view.layout, area);

    let listed = crate::app::rows_of(view.state);
    let tags: Vec<&Track> = view
        .state
        .tracks
        .iter()
        .filter(|track| track.is_tags_row())
        .collect();
    let about_width = tags_about_width(&tags, view.state);
    let height = body
        .height
        .saturating_sub(view.layout.tracks_header.height()) as usize;
    let offset = view.track_offset.min(listed.len().saturating_sub(height));

    let shown = view.layout.columns_for(body.width);
    let mut lines: Vec<Line> = Vec::new();

    // Once the tags captions have scrolled past the top, stick them in the pane header.
    let scrolled_past = crate::app::tags_captions_stuck(&listed, offset);

    let header = if scrolled_past {
        let text = tags_captions(body.width, &tags, about_width, view);
        let characters: Vec<char> = text.chars().collect();
        let cell = tick_at(view, body.width)
            .saturating_sub(1)
            .min(characters.len());
        let after = (cell + 3).min(characters.len());
        let head = view.theme.heading();
        let lane = head.patch(view.theme.editable_cell(CursorState::None));
        Line::from(vec![
            Span::styled(characters[..cell].iter().collect::<String>(), head),
            Span::styled(
                characters[cell..after].iter().collect::<String>(),
                lane.add_modifier(Modifier::BOLD),
            ),
            Span::styled(characters[after..].iter().collect::<String>(), head),
        ])
    } else {
        captions(&shown, view)
    };
    lines.extend(super::header_lines(
        view.layout.tracks_header,
        view.theme,
        focused,
        header,
        body.width,
    ));

    for (index, row) in listed.iter().copied().enumerate().skip(offset).take(height) {
        let cursor = index == view.row_cursor;

        let line = match row {
            crate::app::Row::Stream(at) => {
                let Some(track) = view.state.track(at) else {
                    continue;
                };
                row_for(
                    track,
                    &shown,
                    body.width,
                    view,
                    cursor,
                    view.dragging
                        .filter(|drag| drag.pane() == crate::app::Pane::Tracks),
                )
            }
            crate::app::Row::AttachmentsRule => {
                let width = body.width as usize;
                if width >= 15 {
                    Line::from(vec![
                        Span::styled("──", view.theme.border(false)),
                        Span::styled(" attachments ", view.theme.dim()),
                        Span::styled("─".repeat(width - 15), view.theme.border(false)),
                    ])
                } else {
                    Line::from(vec![
                        Span::styled("─".repeat(width), view.theme.border(false)),
                    ])
                }
            }
            crate::app::Row::Tags(at) => {
                let Some(track) = view.state.track(at) else {
                    continue;
                };
                tags_line(track, body.width, about_width, view, cursor)
            }
            crate::app::Row::TagsCaptions => {
                let cursor_state = CursorState::for_row(cursor, focused);
                let style = view
                    .theme
                    .row(cursor_state)
                    .patch(view.theme.dim().add_modifier(Modifier::UNDERLINED));
                let text = fit(
                    &tags_captions(body.width, &tags, about_width, view),
                    body.width as usize,
                );
                let characters: Vec<char> = text.chars().collect();

                let cell = tick_at(view, body.width)
                    .saturating_sub(1)
                    .min(characters.len());
                let after = (cell + 3).min(characters.len());

                let mut lane = style.patch(view.theme.editable_cell(cursor_state));

                if cursor && focused && view.cell == Some(Column::Copy) {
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
        super::tracks_title(view.theme, view.state.census(), body.width),
        focused,
    );
    frame.render_widget(Paragraph::new(lines).block(block), area);

    let header_height = view.layout.tracks_header.height();
    let bar = super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Tracks,
        area,
        header_height,
        offset,
        height,
        listed.len(),
        focused,
    );

    let rule_row = match view.layout.tracks_header {
        crate::layout::HeaderStyle::Rule => Some(area.y + header_height),
        crate::layout::HeaderStyle::Underline => None,
    };
    super::drag_edge_marks(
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

    let language_popup = if view.mode.choosing().is_some()
        && let Some(row) = cursor_screen_row(body, header_height, view.row_cursor, offset)
    {
        language_hints(frame, area, view, row, header_height)
    } else {
        None
    };

    let columns = crate::layout::starts_of(&shown)
        .into_iter()
        .zip(shown.iter())
        .map(|(start, &(column, width))| (body.x.saturating_add(start), width, column))
        .collect();

    (
        bar,
        super::TracksDrawn {
            pane: super::PaneBox {
                area,
                body,
                header: header_height,
                offset,
                total: listed.len(),
            },
            columns,
            sticky_tags: scrolled_past,
        },
        language_popup,
    )
}

fn tags_about(state: &crate::model::State, tags_row: &Track) -> String {
    match state.tagged_track(tags_row) {
        Some(track) => state.describe_track(track),
        None => "the whole file".to_owned(),
    }
}

/// Fits the `for track` column to the widest tags row (min caption + gap, capped at `ABOUT_MAX_WIDTH`).
fn tags_about_width(tags: &[&Track], state: &crate::model::State) -> usize {
    let widest = tags
        .iter()
        .map(|track| display_width(&super::single_line(&tags_about(state, track))))
        .max()
        .unwrap_or(0);

    widest
        .max(display_width(ABOUT_CAPTION))
        .saturating_add(ABOUT_GAP)
        .min(ABOUT_MAX_WIDTH)
}

/// Captions for the stacked tags table, including the tri-state toggle-all tick (`✓`, `–`, or ` `).
fn tags_captions(width: u16, tags: &[&Track], about_width: usize, view: &View) -> String {
    let kept = tags.iter().filter(|track| track.copy).count();
    let all = match (kept, tags.len()) {
        (0, _) => " ",
        (kept, total) if kept == total => "✓",
        _ => "–",
    };

    let about = fit(ABOUT_CAPTION, about_width);
    let rest = (width as usize).saturating_sub(KIND_WIDTH + about_width + fixed(view, width));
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

/// Renders one row in the stacked tags table.
fn tags_line<'a>(
    tags_row: &'a Track,
    width: u16,
    about_width: usize,
    view: &View,
    cursor: bool,
) -> Line<'a> {
    let kind = if tags_row.kind == "global-tags" {
        "global"
    } else {
        "tags"
    };

    let about = tags_about(view.state, tags_row);

    let mark = view
        .state
        .file_number(tags_row)
        .map(crate::model::file_mark)
        .filter(|mark| !mark.is_empty());

    let cursor_state = CursorState::for_row(cursor, view.focus == Focus::Tracks);
    let row = view.theme.row(cursor_state);
    let finalize = |style: ratatui::style::Style| -> ratatui::style::Style {
        if tags_row.copy {
            style
        } else {
            view.theme.excluded_cell(style, cursor_state)
        }
    };
    let row_style = finalize(row);

    let rest = (width as usize).saturating_sub(KIND_WIDTH + about_width + fixed(view, width));
    let about = fit(
        &elide_end(&about, about_width.saturating_sub(ABOUT_GAP)),
        about_width,
    );

    let lane = finalize(row.patch(view.theme.editable_cell(cursor_state)));
    let lane = if cursor && view.focus == Focus::Tracks && view.cell == Some(Column::Copy) {
        view.theme.cursor_cell(lane, false)
    } else {
        lane
    };

    let tick_pos = tick_at(view, width);
    let glyph_pos = glyph_at(view, width);

    let (before_tick, tick_str, after_tick) = if tick_pos == 0 {
        (
            String::new(),
            format!("{} ", fit(&tick(tags_row.copy), 1)),
            " ".repeat(glyph_pos.saturating_sub(2)),
        )
    } else {
        (
            " ".repeat(tick_pos.saturating_sub(1)),
            format!(" {} ", fit(&tick(tags_row.copy), 1)),
            " ".repeat(glyph_pos.saturating_sub(tick_pos + 2)),
        )
    };

    let mut spans = vec![
        Span::styled(before_tick, row_style),
        Span::styled(
            tick_str,
            lane.add_modifier(Modifier::BOLD),
        ),
        Span::styled(after_tick, row_style),
        Span::styled(
            "⌗",
            finalize(row.patch(view.theme.track_kind("tags", cursor_state))),
        ),
        Span::styled(
            mark.unwrap_or(" ").to_owned(),
            finalize(row.patch(view.theme.secondary_cell(cursor_state))),
        ),
        Span::styled(
            fit(kind, KIND_WIDTH),
            finalize(row.patch(view.theme.read_only_cell(cursor_state))),
        ),
        Span::styled(
            about,
            finalize(row.patch(view.theme.read_only_cell(cursor_state))),
        ),
        Span::styled({
            let count = match tags_row.entries() {
                Some(n) if n > 999 => "\u{2317}".to_string(),
                Some(n) => format!("{n}"),
                None => "?".to_string(),
            };
            format!("{:>3} ", count)
        }, {
            let count = finalize(row.patch(view.theme.read_only_cell(cursor_state)));
            match tags_row.is_overridden() {
                true => view.theme.changed_value(count, cursor_state),
                false => count,
            }
        }),
    ];

    let mut room = rest;
    for (index, (name, value)) in view.state.tags_of(tags_row).into_iter().enumerate() {
        if room == 0 {
            break;
        }
        if index > 0 {
            spans.push(Span::styled(fit("  ", room.min(2)), row_style));
            room = room.saturating_sub(2);
        }

        let key = elide_end(&format!("{name}: "), room);
        room = room.saturating_sub(display_width(&key));
        spans.push(Span::styled(
            key,
            finalize(row.patch(view.theme.secondary_cell(cursor_state))),
        ));

        let said = elide_end(&value, room);
        room = room.saturating_sub(display_width(&said));
        spans.push(Span::styled(said, row_style));
    }

    if room > 0 {
        spans.push(Span::styled(" ".repeat(room), row_style));
    }

    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use ratatui::layout::Rect;

    use super::{Column, caption_row, cursor_screen_row, match_window};

    #[test]
    fn caption_row_omits_an_unplaceable_caption_and_keeps_later_ones() {
        let shown = [
            (Column::Default, 1),
            (Column::Forced, 1),
            (Column::Language, 5),
            (Column::Name, 6),
        ];

        assert_eq!(
            caption_row(&shown),
            [(0, 0, "d"), (2, 2, "lang"), (3, 7, "name")]
        );
    }

    proptest! {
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

    #[test]
    fn drag_mark_preserves_row_width_with_cjk_and_combining_chars() {
        let state: crate::model::State = serde_json::from_str(&format!(
            r#"{{"tracks":[{{"id":"t0","type":"video","name":"日本語テスト{}","codec":"V_MPEG4/ISO/AVC"}}],"files":[]}}"#,
            "\u{0301}"
        ))
        .expect("state");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let track = &state.tracks[0];
        let shown = layout.columns_for(60);

        let drag = crate::ui::DragFeedback::Held(crate::app::Pane::Tracks);

        let facts = crate::app::Facts::of(&state);
        let browsing = crate::app::Mode::Browsing;
        let view = super::super::View {
            dragging: Some(drag),
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };

        let line = super::row_for(track, &shown, 60, &view, true, Some(drag));
        let total_width: usize = line.spans.iter().map(|s| super::display_width(&s.content)).sum();
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered.ends_with(drag.mark()), "must end with drag mark: {rendered}");
        // Check exact width against a non-dragged row
        let regular_line = super::row_for(track, &shown, 60, &view, false, None);
        let regular_width: usize = regular_line.spans.iter().map(|s| super::display_width(&s.content)).sum();
        assert_eq!(total_width, regular_width, "drag row width must match regular row width exactly");
    }

    #[test]
    fn stacked_tags_large_count_and_tick_at_zero() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"tracks":[{"id":"t0","type":"tags","kind":"tags","entries":1234,"copy":true}],"files":[]}"#,
        )
        .expect("state");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let tags_row = &state.tracks[0];
        let facts = crate::app::Facts::of(&state);
        let browsing = crate::app::Mode::Browsing;
        let view = super::super::View::test_default(&state, &facts, &layout, &theme, &browsing);

        let about_width = super::tags_about_width(&[tags_row], &state);
        let line = super::tags_line(tags_row, 60, about_width, &view, false);
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            rendered.contains("⌗"),
            "4+ digit tag count should display tags glyph instead of overflowing: {rendered}"
        );
        let total_width: usize = line.spans.iter().map(|s| super::display_width(&s.content)).sum();
        assert!(total_width <= 60, "must not overflow 60 columns: got {total_width}");
    }

    #[test]
    fn language_query_keeps_tail_and_caret_visible_in_narrow_column() {
        assert_eq!(super::tail_with_caret("french", 5), "ench▏");
        assert_eq!(super::tail_with_caret("fre", 5), "fre▏");
        assert_eq!(super::tail_with_caret("", 4), "▏");
    }

    #[test]
    fn inline_name_and_language_carets_stay_visible_when_column_clips_right() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"tracks":[{"id":"t0","type":"video","language":"eng","name":"Main Feature Film","codec":"AVC","copy":true,"enabled":true,"default":true,"forced":false,"trackId":0,"file":"f0"}],"files":[{"id":"f0","fileName":"/tmp/a.mkv","container":"Matroska"}]}"#,
        )
        .expect("state");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let track = &state.tracks[0];
        let facts = crate::app::Facts::of(&state);

        // Name column overflows past body_width = 28 (`Column::Name` starts around 26 with width >= 6).
        let shown = layout.columns_for(28);
        let name_pos = shown
            .iter()
            .position(|(col, _)| *col == Column::Name)
            .expect("Name column shown at 28");
        let name_start = crate::layout::starts_of(&shown)[name_pos] as usize;
        assert!(
            name_start + (shown[name_pos].1 as usize) > 28,
            "expected Column::Name to overflow body_width=28 (start={name_start}, width={})",
            shown[name_pos].1
        );

        let editable: Vec<Column> = shown
            .iter()
            .filter(|(c, _)| c.is_editable_for(track))
            .map(|(c, _)| *c)
            .collect();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(40, 40, 40, 40);
        app.set_editable_columns(editable.clone());
        app.act(crate::app::Action::Focus(crate::app::Pane::Tracks));
        for _ in 0..10 {
            if app.cell().map(|cell| cell.column()) == Some(Column::Name) {
                break;
            }
            app.act(crate::app::Action::CrossPane(crate::app::Side::Right));
        }
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Column::Name));
        app.act(crate::app::Action::Edit);
        assert!(app.mode().entering_what(crate::app::Editing::Name).is_some());

        let view = super::super::View {
            cell_takes_text: true,
            cell: Some(Column::Name),
            ..super::super::View::test_default(&state, &facts, &layout, &theme, app.mode())
        };

        let line = super::row_for(track, &shown, 28, &view, true, None);
        let mut x = 0usize;
        let mut rev_in_visible = false;
        for span in &line.spans {
            let w = super::display_width(&span.content);
            if span.style.add_modifier.contains(super::Modifier::REVERSED) && x < 28 {
                rev_in_visible = true;
            }
            x += w;
        }
        assert!(
            rev_in_visible,
            "REVERSED caret in Column::Name must land within body_width=28: {:?}",
            line.spans
        );

        // Now force Language column overflow past a narrow body_width so only part of Language fits.
        let lang_pos = shown
            .iter()
            .position(|(col, _)| *col == Column::Language)
            .expect("Language column shown");
        let lang_start = crate::layout::starts_of(&shown)[lang_pos] as usize;
        let narrow_body = (lang_start + 2) as u16;
        let mut app_lang = crate::app::App::new(state.clone());
        app_lang.set_viewport(40, 40, 40, 40);
        app_lang.set_editable_columns(editable);
        app_lang.act(crate::app::Action::Focus(crate::app::Pane::Tracks));
        for _ in 0..10 {
            if app_lang.cell().map(|cell| cell.column()) == Some(Column::Language) {
                break;
            }
            app_lang.act(crate::app::Action::CrossPane(crate::app::Side::Right));
        }
        assert_eq!(app_lang.cell().map(|cell| cell.column()), Some(Column::Language));
        app_lang.type_into_cell(
            "fre".to_owned(),
            vec![crate::model::Language {
                tag: "fre".to_owned(),
                name: "French".to_owned(),
                common: true,
            }],
        );
        app_lang.act(crate::app::Action::Edit);
        let view_lang = super::super::View {
            cell: Some(Column::Language),
            mode: app_lang.mode(),
            ..view
        };
        let lang_line = super::row_for(track, &shown, narrow_body, &view_lang, true, None);
        let mut visible_prefix = String::new();
        let mut used = 0usize;
        for span in &lang_line.spans {
            for ch in span.content.chars() {
                if used >= narrow_body as usize {
                    break;
                }
                let mut buf = [0u8; 4];
                used += super::display_width(ch.encode_utf8(&mut buf));
                visible_prefix.push(ch);
            }
        }
        assert!(
            visible_prefix.contains('▏'),
            "Language caret '▏' must stay within narrow body_width={narrow_body}: {visible_prefix:?}"
        );
    }

    #[test]
    fn the_match_list_is_drawn_above_the_cell_it_answers() {
        assert_eq!(super::hint_placement(10, 8, 6), (6, false));
        assert_eq!(
            super::hint_placement(10, 3, 6),
            (3, false),
            "as much of it as fits above"
        );
        assert_eq!(super::hint_placement(0, 8, 6), (6, false));
        assert_eq!(super::hint_placement(4, 0, 6), (4, true));
        assert_eq!(super::hint_placement(0, 0, 6).0, 0);
    }

    #[test]
    fn language_popup_hit_matches_drawn_rows_and_respects_header_height() {
        let tracks_json: Vec<String> = (0..8)
            .map(|i| format!(r#"{{"id":"t{i}","type":"audio","language":"und","file":"f0"}}"#))
            .collect();
        let state: crate::model::State = serde_json::from_str(&format!(
            r#"{{"files":[{{"id":"f0","fileName":"/tmp/a.mka"}}],"tracks":[{}]}}"#,
            tracks_json.join(",")
        ))
        .expect("state");

        let layout = crate::layout::Layout::default();
        let header = layout.tracks_header.height();
        assert_eq!(header, 2, "test requires the 2-row ruled tracks header");
        let theme = crate::theme::Theme::dark();
        let facts = crate::app::Facts::of(&state);
        let area = Rect::new(0, 0, 80, 12);
        let body = super::inner(&layout, area);
        assert_eq!(body.height - header, 8);

        let mut app = crate::app::App::new(state.clone());
        let matches = ["eng", "deu", "fra"]
            .into_iter()
            .map(|tag| crate::model::Language {
                tag: tag.to_owned(),
                name: format!("Lang {tag}"),
                common: true,
            })
            .collect();
        assert!(app.type_into_cell("e".to_owned(), matches));

        // Case A: cursor at row 0 (immediately under the 2-row header) -> flips downwards.
        let view_top = super::super::View {
            cell: Some(Column::Language),
            row_cursor: 0,
            ..super::super::View::test_default(&state, &facts, &layout, &theme, app.mode())
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
        let mut popup_top = None;
        term.draw(|frame| {
            (_, _, popup_top) = super::render(frame, area, &view_top);
        })
        .unwrap();
        let popup_top = popup_top.expect("popup drawn below row 0");
        assert_eq!(popup_top.rows.len(), 3);
        for &(y, idx) in &popup_top.rows {
            assert!(
                y > body.y + header,
                "popup row y={y} must flip downwards below row 0 (header={header}, body.y={})",
                body.y
            );
            assert_eq!(popup_top.hit(popup_top.area.x, y), Some(idx));
            assert_eq!(popup_top.hit(popup_top.area.x.saturating_sub(1), y), None);
        }
        assert_eq!(popup_top.hit(popup_top.area.x, body.y), None);
        assert_eq!(popup_top.hit(popup_top.area.x, body.y + 1), None);

        // Case B: cursor at bottom visible row (7) -> opens upwards without entering the header.
        let view_bottom = super::super::View {
            cell: Some(Column::Language),
            row_cursor: 7,
            ..super::super::View::test_default(&state, &facts, &layout, &theme, app.mode())
        };
        let mut popup_bottom = None;
        term.draw(|frame| {
            (_, _, popup_bottom) = super::render(frame, area, &view_bottom);
        })
        .unwrap();
        let popup_bottom = popup_bottom.expect("popup drawn above bottom row");
        assert_eq!(popup_bottom.rows.len(), 3);
        let cursor_y = body.y + header + 7;
        for &(y, idx) in &popup_bottom.rows {
            assert!(
                y >= body.y + header && y < cursor_y,
                "upward popup row y={y} must stay below header ({}) and above cursor ({cursor_y})",
                body.y + header
            );
            assert_eq!(popup_bottom.hit(popup_bottom.area.x, y), Some(idx));
        }
    }

    #[test]
    fn unreadable_and_zero_tag_counts_render_distinctly_at_120x26() {
        let render_case = |tags_json: &str| {
            let doc = format!(
                r#"{{"files":[{{"id":"f0","fileName":"/tmp/clip.mka","container":"Matroska"}}],"tracks":[{{"id":"t0","type":"audio","codec":"PCM","language":"eng","copy":true,"enabled":true,"trackId":0,"file":"f0"}}{tags_json}]}}"#
            );
            let state: crate::model::State = serde_json::from_str(&doc).expect("state");
            let layout = crate::layout::Layout::default().fitted(&state);
            let theme = crate::theme::Theme::dark();
            let facts = crate::app::Facts::of(&state);
            let mode = crate::app::Mode::Browsing;
            let view = super::super::View::test_default(&state, &facts, &layout, &theme, &mode);
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 26)).unwrap();
            term.draw(|frame| {
                super::super::render(frame, &view);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let rows: Vec<String> = (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect();
            (layout, rows)
        };

        // Extract the Tags column cell text from the audio row line and the stacked tags row line.
        let extract_row_tags = |layout: &crate::layout::Layout, rows: &[String]| -> (String, String) {
            let area = Rect::new(0, 0, 120, 26);
            let tracks_area = layout.split(area).tracks;
            let body = super::inner(layout, tracks_area);
            let shown = layout.columns_for(body.width);
            let starts = crate::layout::starts_of(&shown);
            let tags_pos = shown
                .iter()
                .position(|(col, _)| *col == Column::Tags)
                .expect("Column::Tags visible");
            let tag_x = body.x as usize + starts[tags_pos] as usize;
            let tag_w = shown[tags_pos].1 as usize;

            let audio_line = rows
                .iter()
                .find(|line| line.contains("PCM") && line.contains("eng"))
                .expect("rendered audio row");
            let tag_cell: String = audio_line.chars().skip(tag_x).take(tag_w).collect();

            let stacked_line = rows
                .iter()
                .find(|line| line.contains("⌗") && line.contains("tags"))
                .expect("rendered stacked tags row");
            let stacked_inner: String = stacked_line
                .chars()
                .skip(body.x as usize)
                .take(body.width as usize)
                .collect();
            let stacked_after_about = stacked_inner
                .split("eng")
                .nth(1)
                .expect("after about text on stacked tags row");
            let count_token = stacked_after_about
                .split_whitespace()
                .next()
                .expect("count token on stacked tags row")
                .to_owned();
            (tag_cell.trim().to_owned(), count_token)
        };

        let (layout_pos, rows_pos) =
            render_case(r#",{"id":"t1","type":"tags","entries":1,"trackId":0,"file":"f0","copy":true}"#);
        assert_eq!(
            extract_row_tags(&layout_pos, &rows_pos),
            ("1".to_owned(), "1".to_owned()),
            "known positive tag count must render as 1 in both cells"
        );

        let (layout_zero, rows_zero) =
            render_case(r#",{"id":"t1","type":"tags","entries":0,"trackId":0,"file":"f0","copy":true}"#);
        assert_eq!(
            extract_row_tags(&layout_zero, &rows_zero),
            ("0".to_owned(), "0".to_owned()),
            "known zero tag count must render as 0 in both cells"
        );

        let (layout_unread, rows_unread) = render_case(
            r#",{"id":"t1","type":"tags","trackId":0,"file":"f0","copy":true,"overridden":true,"metadataUnread":"no such file"}"#,
        );
        let body_unread =
            super::inner(&layout_unread, layout_unread.split(Rect::new(0, 0, 120, 26)).tracks);
        assert!(
            layout_unread
                .columns_for(body_unread.width)
                .iter()
                .any(|(col, _)| *col == Column::Tags),
            "Column::Tags must stay visible when the only tags row has missing entries"
        );
        assert_eq!(
            extract_row_tags(&layout_unread, &rows_unread),
            ("?".to_owned(), "?".to_owned()),
            "missing entries with metadataUnread must render as ? in both cells, not 0"
        );

        let (layout_none, _) = render_case("");
        let body_none =
            super::inner(&layout_none, layout_none.split(Rect::new(0, 0, 120, 26)).tracks);
        assert!(
            layout_none
                .columns_for(body_none.width)
                .iter()
                .all(|(col, _)| *col != Column::Tags),
            "Column::Tags must remain hidden when there are no tags rows"
        );
    }

    #[test]
    fn unset_und_language_renders_subdued_italic_across_themes_while_real_langs_and_dividers_stay_upright() {
        use ratatui::style::Modifier;
        use ratatui::text::Line;
        use crate::theme::CursorState;

        let json = r#"{
            "files":[{"id":"f0","fileName":"/tmp/movie.mkv"}],
            "tracks":[
                {"id":"t0","type":"audio","file":"f0","trackId":1,"codec":"AAC","language":"und","copy":true},
                {"id":"t1","type":"audio","file":"f0","trackId":2,"codec":"AC-3","language":"en","copy":true}
            ]
        }"#;
        let state: crate::model::State = serde_json::from_str(json).expect("fixture");
        let facts = crate::app::Facts::of(&state);
        let layout = crate::layout::Layout::default().fitted(&state);
        let body = super::inner(&layout, layout.split(Rect::new(0, 0, 100, 20)).tracks);
        let shown = layout.columns_for(body.width);
        let track_und = state.track(crate::model::TrackIndex(0)).expect("und track");
        let track_en = state.track(crate::model::TrackIndex(1)).expect("en track");
        let lang_span_of = |line: &Line<'_>| {
            line.spans
                .iter()
                .position(|span| {
                    let t = span.content.trim();
                    t == "und" || t == "en" || t.contains('\u{258f}')
                })
                .expect("language span")
        };

        for theme in [
            crate::theme::Theme::dark(),
            crate::theme::Theme::light(),
            crate::theme::Theme::plain(),
        ] {
            let browsing = crate::app::Mode::Browsing;
            let view = super::super::View::test_default(&state, &facts, &layout, &theme, &browsing);

            // Off-cursor: `und` uses empty_editable_cell (italic, muted/dim), `en` uses upright editable_cell.
            let und_off = super::row_for(track_und, &shown, body.width, &view, false, None);
            let und_span = &und_off.spans[lang_span_of(&und_off)];
            assert_eq!(
                und_span.style.fg,
                theme.empty_editable_cell(CursorState::None).fg
            );
            assert!(und_span.style.add_modifier.contains(Modifier::ITALIC));
            if theme.mode() == crate::theme::Mode::Plain {
                assert!(und_span.style.add_modifier.contains(Modifier::DIM));
            }

            let en_off = super::row_for(track_en, &shown, body.width, &view, false, None);
            let en_span = &en_off.spans[lang_span_of(&en_off)];
            assert_eq!(
                en_span.style.fg,
                theme.editable_cell(CursorState::None).fg
            );
            assert!(!en_span.style.add_modifier.contains(Modifier::ITALIC));

            // Focused text-entry cursor on `und`: italic muted text-entry, while trailing `┃` stays upright.
            let focused_view = super::super::View {
                cell: Some(Column::Language),
                cell_takes_text: true,
                ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
            };
            let und_cur = super::row_for(track_und, &shown, body.width, &focused_view, true, None);
            let idx = lang_span_of(&und_cur);
            let cur_span = &und_cur.spans[idx];
            assert!(cur_span.style.add_modifier.contains(Modifier::ITALIC));
            if theme.mode() != crate::theme::Mode::Plain {
                assert_eq!(
                    cur_span.style.fg,
                    theme
                        .empty_cursor_text_cell(theme.empty_editable_cell(CursorState::Focused))
                        .fg
                );
            }
            let div_span = und_cur.spans[idx + 1..]
                .iter()
                .find(|s| s.content.as_ref() == "┃")
                .expect("trailing divider");
            assert!(!div_span.style.add_modifier.contains(Modifier::ITALIC));

            // Active typing query (`choosing`) drops italic on the live query text.
            let mut app = crate::app::App::new(state.clone());
            app.set_viewport(40, 40, 40, 40);
            app.set_editable_columns(vec![Column::Copy, Column::Language, Column::Default]);
            app.act(crate::app::Action::Focus(crate::app::Pane::Tracks));
            app.act(crate::app::Action::CrossPane(crate::app::Side::Right));
            app.type_into_cell(
                "fr".to_owned(),
                vec![crate::model::Language {
                    tag: "fre".to_owned(),
                    name: "French".to_owned(),
                    common: true,
                }],
            );
            let typing_view = super::super::View {
                cell: Some(Column::Language),
                cell_takes_text: true,
                ..super::super::View::test_default(&state, &facts, &layout, &theme, app.mode())
            };
            let typing = super::row_for(track_und, &shown, body.width, &typing_view, true, None);
            let query_span = &typing.spans[lang_span_of(&typing)];
            assert!(query_span.content.contains("fr\u{258f}"));
            assert!(!query_span.style.add_modifier.contains(Modifier::ITALIC));
        }
    }

    #[test]
    fn tags_about_column_fits_widest_tags_row_within_floor_and_cap() {
        let state_from = |tracks: serde_json::Value| -> crate::model::State {
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.mkv"}],
                "tracks": tracks
            }))
            .expect("state")
        };

        let line_text = |line: &ratatui::text::Line<'_>| -> String {
            line.spans.iter().map(|s| s.content.as_ref()).collect()
        };

        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let mode = crate::app::Mode::Browsing;

        // Short row (`audio`, 5 cells) clamps to floor = `"for track"` (9) + gap (2) = 11.
        let short_state = state_from(serde_json::json!([
            {"id": "a0", "type": "audio", "file": "f0", "trackId": 0, "codec": "AAC", "copy": true},
            {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true,
             "metadataValues": [{"name": "ARTIST", "value": "Blender Foundation"}]},
            // Long stream without a tags row must not widen the tags subtable.
            {"id": "s0", "type": "subtitles", "file": "f0", "trackId": 1, "name": "Very long unused subtitle name", "copy": true}
        ]));
        let short_tags: Vec<&crate::model::Track> = short_state
            .tracks
            .iter()
            .filter(|t| t.is_tags_row())
            .collect();
        let short_width = super::tags_about_width(&short_tags, &short_state);
        assert_eq!(short_width, 11);

        let short_facts = crate::app::Facts::of(&short_state);
        let short_view =
            super::super::View::test_default(&short_state, &short_facts, &layout, &theme, &mode);
        let short_header = super::tags_captions(80, &short_tags, short_width, &short_view);
        let short_row = line_text(&super::tags_line(short_tags[0], 80, short_width, &short_view, false));
        assert!(short_header.contains("for track  qty values"), "{short_header:?}");
        assert!(short_row.contains("audio      123 "), "{short_row:?}");
        assert_eq!(
            short_header.find("qty").map(|i| super::display_width(&short_header[..i])),
            short_row.find("123").map(|i| super::display_width(&short_row[..i])),
        );

        // Mid-width rows fit unelided with a 2-cell gap before 3-digit `qty`.
        for (tracks, expected_about, expected_width) in [
            (
                serde_json::json!([
                    {"id": "s0", "type": "subtitles", "file": "f0", "trackId": 0, "language": "en", "copy": true},
                    {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true}
                ]),
                "subtitles en",
                14,
            ),
            (
                serde_json::json!([
                    {"id": "x0", "type": "global-tags", "file": "f0", "entries": 123, "copy": true}
                ]),
                "the whole file",
                16,
            ),
            (
                serde_json::json!([
                    {"id": "s0", "type": "subtitles", "file": "f0", "trackId": 0, "name": "Forced", "copy": true},
                    {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true}
                ]),
                "subtitles Forced",
                18,
            ),
            // Control character `\t` expands to a single space via `single_line`.
            (
                serde_json::json!([
                    {"id": "a0", "type": "audio", "file": "f0", "trackId": 0, "name": "\tfoo", "copy": true},
                    {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true}
                ]),
                "audio  foo",
                12,
            ),
        ] {
            let state = state_from(tracks);
            let tags: Vec<&crate::model::Track> =
                state.tracks.iter().filter(|t| t.is_tags_row()).collect();
            let about_width = super::tags_about_width(&tags, &state);
            assert_eq!(about_width, expected_width, "case {expected_about:?}");
            let facts = crate::app::Facts::of(&state);
            let view = super::super::View::test_default(&state, &facts, &layout, &theme, &mode);
            let header = super::tags_captions(80, &tags, about_width, &view);
            let row = line_text(&super::tags_line(tags[0], 80, about_width, &view, false));
            assert!(
                row.contains(&format!("{expected_about}  123 ")),
                "expected unelided {expected_about:?} + 2-cell gap in {row:?}"
            );
            assert!(!row.contains('…'), "unexpected elision in {row:?}");
            assert_eq!(
                header.find("qty").map(|i| super::display_width(&header[..i])),
                row.find("123").map(|i| super::display_width(&row[..i])),
            );
        }

        // Long ASCII, wide CJK, and long control-char descriptions cap at 18, keep 2 spaces before `qty`,
        // elide cleanly, stay within target width, and leave fewer value cells than the floor width.
        let mut long_values = String::new();
        for long_name in [
            "Director's commentary",
            "日本語テスト解説",
            "Long\tname\twith\ttabs",
        ] {
            let state = state_from(serde_json::json!([
                {"id": "a0", "type": "audio", "file": "f0", "trackId": 0, "name": long_name, "copy": true},
                {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true,
                 "metadataValues": [{"name": "ARTIST", "value": "Blender Foundation"}]}
            ]));
            let tags: Vec<&crate::model::Track> =
                state.tracks.iter().filter(|t| t.is_tags_row()).collect();
            let about_width = super::tags_about_width(&tags, &state);
            assert_eq!(about_width, 18, "case {long_name:?}");
            let facts = crate::app::Facts::of(&state);
            let view = super::super::View::test_default(&state, &facts, &layout, &theme, &mode);
            let header = super::tags_captions(80, &tags, about_width, &view);
            let row = line_text(&super::tags_line(tags[0], 80, about_width, &view, false));
            assert!(super::display_width(&row) <= 80, "overflowed 80 cells: {row:?}");
            let ellipsis_end = row
                .find('…')
                .map(|i| super::display_width(&row[..i]) + super::display_width("…"))
                .expect("expected elision");
            let qty_x = row
                .find("123")
                .map(|i| super::display_width(&row[..i]))
                .expect("expected 123");
            assert!(
                qty_x >= ellipsis_end + 2,
                "expected at least a 2-cell gap between '…' and qty in {row:?}"
            );
            assert_eq!(
                header.find("qty").map(|i| super::display_width(&header[..i])),
                row.find("123").map(|i| super::display_width(&row[..i])),
            );
            assert_eq!(
                header.find("values").map(|i| super::display_width(&header[..i])),
                row.find("Artist:").map(|i| super::display_width(&row[..i])),
            );
            long_values = row;
        }
        let short_val_x = short_row
            .find("Artist:")
            .map(|i| super::display_width(&short_row[..i]))
            .expect("Artist in short row");
        let long_val_x = long_values
            .find("Artist:")
            .map(|i| super::display_width(&long_values[..i]))
            .expect("Artist in long row");
        assert_eq!(long_val_x - short_val_x, 7);
    }
}
