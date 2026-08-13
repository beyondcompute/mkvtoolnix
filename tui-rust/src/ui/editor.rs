//! The properties of whatever the cursor is on.
//!
//! What is shown comes from the state, which is what identification reported.
//! The applicability rules are not written here either: an edit is sent and
//! `merge.setTrack` answers with what it declined and why, so "default duration
//! is video-only" stays something the core says. `merge.trackSchema` describes
//! the same rules as data, for when a field list is rendered from it rather
//! than from what a track happens to have.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::Layout;
use crate::model::State;
use crate::theme::Theme;

use super::{display_width, fit, inner, prefix_within, titled_block, Focus, View};

/// Characters after which a value may be broken across lines.
///
/// The values in this pane are frequently one long word with no space in it, and
/// breaking those by character count lands mid-token: "V_MPEG4/ISO/AVC" in a
/// narrow column came out as "V_MPEG4/ISO/AV" and "C". A separator is a better
/// place, and the break goes *after* it -- "V_MPEG4/ISO/" then "AVC" -- which is
/// the convention browsers use for long URLs. A trailing separator reads as
/// "this continues below"; a leading one reads as the start of something new.
///
/// A full stop is deliberately absent: it would break "H.264" into "H." and
/// "264", which is worse than not breaking there at all.
const BREAK_AFTER: [char; 3] = ['/', '-', '_'];

/// Cuts a value at its break opportunities, each piece keeping the separator
/// that ends it.
fn segments(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut current = String::new();

    for (index, &character) in characters.iter().enumerate() {
        current.push(character);

        // A separator with nothing before it on this piece is not an
        // opportunity, or "-100 ms" would break into "-" and "100 ms".
        let breakable =
            character == ' ' || (current.chars().count() > 1 && BREAK_AFTER.contains(&character));

        if breakable && index + 1 < characters.len() {
            pieces.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() {
        pieces.push(current);
    }

    pieces
}

/// Splits a value into lines of at most `width`, breaking at a space or a
/// separator where there is one and mid-token only when a single piece is wider
/// than the column.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }

    // Trimmed, so the short path agrees with the wrapping path below: a break
    // consumes the space that caused it, and a value that fits should not be the
    // one case that keeps its padding.
    if display_width(text) <= width {
        return vec![text.trim().to_owned()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for piece in segments(text) {
        // A break swallows the space that caused it, so a continuation line
        // never starts indented.
        let piece = if current.is_empty() {
            piece.trim_start().to_owned()
        } else {
            piece
        };

        if piece.is_empty() {
            continue;
        }

        if display_width(&current) + display_width(&piece) <= width {
            current.push_str(&piece);
            continue;
        }

        if !current.is_empty() {
            lines.push(current.trim_end().to_owned());
            current.clear();
        }

        // Wider than the column even on its own: split it, since there is
        // nowhere else to break.
        let mut remaining = piece.trim_start();
        while display_width(remaining) > width {
            let fitting = prefix_within(remaining, width);
            if fitting.is_empty() {
                // No exact fit exists when one grapheme is wider than the whole
                // column. Keep it intact on a line of its own rather than loop
                // forever or split a user-visible character.
                let grapheme = remaining
                    .graphemes(true)
                    .next()
                    .expect("a non-empty remainder");
                lines.push(grapheme.to_owned());
                remaining = &remaining[grapheme.len()..];
            } else {
                lines.push(fitting.to_owned());
                remaining = &remaining[fitting.len()..];
            }
        }
        // Trimmed, because a hard split can leave the piece's trailing space as
        // the whole remainder, and that would indent the next line.
        current = remaining.trim_start().to_owned();
    }

    if !current.trim_end().is_empty() {
        lines.push(current.trim_end().to_owned());
    }

    // A value always gets at least one line, even when every piece of it was
    // whitespace that the breaks consumed. Returning nothing would drop the
    // row entirely -- and with it the label, and for an editable field the
    // place you would type.
    if lines.is_empty() {
        lines.push(String::new());
    }

    lines
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<super::Bar> {
    let focused = view.focus == Focus::Properties;
    let body = inner(view.layout, area);

    // Resolved through the arrangement, because the cursor is a position in the
    // *list on screen* and this pane wants the track that position names. Both
    // are `usize`, so nothing stopped the pane indexing state.tracks with a row
    // number and describing a different track than the one highlighted -- which
    // is exactly what it did once the tags section put a captions row between
    // the two numbering schemes.
    let on = crate::app::rows_of(view.state, view.layout.tags)
        .get(view.row_cursor)
        .and_then(|row| row.track())
        .and_then(|at| view.state.track(at));

    let pane = lines_for(
        view.state,
        view.schema,
        view.layout,
        view.theme,
        on,
        view.selected.len(),
        body.width,
        focused,
    );
    let rows = body.height as usize;
    let offset = view
        .properties_offset
        .min(pane.lines.len().saturating_sub(rows));

    let block = titled_block(view.layout, view.theme, "Properties", focused);
    let visible: Vec<Line> = pane
        .lines
        .iter()
        .enumerate()
        .skip(offset)
        .take(rows)
        .map(|(index, line)| {
            let mut line = line.clone();
            let property = pane
                .properties
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, key)| key.as_str());
            if focused && index == view.properties_cursor {
                if let Some(prompt) = view
                    .mode
                    .entering_what(crate::app::Editing::Property)
                    .filter(|prompt| prompt.property() == property)
                {
                    line = editing_value(line, prompt, view.theme);
                } else if property.is_some() {
                    line = cursor_on_value(line, view.theme);
                }
            }
            line
        })
        .collect();

    frame.render_widget(Paragraph::new(visible).block(block), area);
    // No header rows to skip past: this pane's content starts at its border.
    let bar = super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Properties,
        area,
        0,
        offset,
        rows,
        pane.lines.len(),
    );
    super::overflow_marks(
        frame,
        view.layout,
        area,
        None,
        offset,
        rows,
        pane.lines.len(),
        None,
    );
    tee_headings(frame, view, area, &pane.headings, offset, rows);

    bar
}

/// Joins a section heading to the frame with a ├ in the left border.
///
/// The heading is a word among words otherwise; the tee is what makes the row it
/// is on read as a division of the pane rather than as another value. Drawn into
/// the border, so it costs no column -- the same trick the overflow marks use.
fn tee_headings(
    frame: &mut Frame,
    view: &View,
    area: Rect,
    headings: &[usize],
    offset: usize,
    rows: usize,
) {
    use crate::layout::BorderStyle;

    if view.layout.borders == BorderStyle::None {
        return;
    }

    // The border's own colour, both ways round: it is cut into the frame and
    // joins onto it, so anything else made the tee a mark sitting on the border
    // rather than part of it -- `dim` is for text, and an idle frame is quieter
    // than text.
    //
    // Which is not asked for here. `stamp` changes the character in the border
    // and leaves the styling where it is, so "the border's own colour" is what
    // happens rather than what this remembered to say. It used to say it, in its
    // own copy of the focused/idle choice, and matched only because the two
    // copies had not yet drifted.
    for line in headings
        .iter()
        .filter(|&&line| line >= offset && line < offset + rows)
    {
        let y = area.y + 1 + (line - offset) as u16;
        if y < area.y + area.height {
            super::stamp(frame, area.x, y, "├");
        }
    }
}

/// Marks the controlled value, never the label that names it.
fn cursor_on_value(mut line: Line<'static>, theme: &Theme) -> Line<'static> {
    if let Some(value) = line.spans.last_mut() {
        value.style = theme.cursor_cell(value.style, false);
    }
    line
}

/// Draws free text in the value it belongs to, using the same caret treatment
/// as the table's in-place name editor.
fn editing_value(
    mut line: Line<'static>,
    prompt: &crate::app::Prompt,
    theme: &Theme,
) -> Line<'static> {
    let Some(value) = line.spans.pop() else {
        return line;
    };
    let room = display_width(&value.content);
    line.spans.extend(super::caret_spans(
        prompt.value(),
        prompt.caret(),
        room,
        value.style.patch(theme.text_entry()),
    ));
    line
}

/// The whole pane as lines, before any of it is clipped.
///
/// Separate from drawing because the caller has to know how many lines there
/// are to decide how far the pane may scroll, and counting them any other way
/// would mean a second implementation that could disagree with this one.
/// Takes the pieces it reads rather than a whole `View`, so the caller can
/// measure the pane before it has built one -- the extent has to be known before
/// the offset, and the offset is what a `View` carries.
pub struct Body {
    pub lines: Vec<Line<'static>>,
    /// Which of those lines are section headings.
    ///
    /// Carried out rather than recognised on the way back in: the alternative
    /// is for the renderer to spot a heading by its colour, which makes styling
    /// load-bearing and breaks silently the day two things share a colour.
    pub headings: Vec<usize>,
    /// `(line, merge.setTrack key)` for the controls among those lines.
    pub properties: Vec<(usize, String)>,
}

pub fn lines_for(
    state: &State,
    schema: &[crate::wire::Property],
    _layout: &Layout,
    theme: &Theme,
    track: Option<&crate::model::Track>,
    selected: usize,
    width: u16,
    focused: bool,
) -> Body {
    let body = Rect {
        x: 0,
        y: 0,
        width,
        height: 0,
    };

    // Wide enough for the longest label plus a gap: "Sample rate" and "Track
    // number" are twelve, and at exactly twelve the value would touch the label.
    let label_width = 13usize;
    // Not label_width + 1. The gap between a label and its value is already
    // inside label_width -- the longest label is twelve characters padded to
    // thirteen -- so reserving another column reserved it twice, leaving one
    // column of the pane permanently blank and wrapping the last character of
    // any value that would otherwise have fitted exactly.
    let value_width = (body.width as usize).saturating_sub(label_width);

    let mut lines: Vec<Line> = Vec::new();
    let mut headings: Vec<usize> = Vec::new();
    let mut properties: Vec<(usize, String)> = Vec::new();

    match track {
        None => lines.push(Line::from(Span::styled("(no track)", theme.dim()))),

        Some(track) => {
            // When several tracks are selected an edit applies to all of them,
            // so say so rather than showing one track's values as if they were
            // the whole story.
            if selected > 1 {
                lines.push(Line::from(Span::styled(
                    format!("editing {selected} tracks"),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(""));
            }

            // A heading on its own row with no blank above it. It is the only
            // heading left in the pane, and the rows it separates are short
            // enough that a word is separation enough.
            let section = |lines: &mut Vec<Line>, headings: &mut Vec<usize>, title: &str| {
                headings.push(lines.len());
                // A word and a colon: the label of everything under it. Not a
                // word set into a rule, which drew a line across a pane whose
                // every other row is a label and a value -- so the one thing
                // that was not a label was also the loudest thing on screen.
                //
                // The grey the labels wear, because that is what it is: a
                // label, for the rows under it rather than the row beside it.
                // The tee in the border is what makes it a heading, and once
                // something says that once, saying it again in bold or with an
                // underline is another thing to keep in step -- both were tried
                // and dropped.
                // Lit when the pane has focus, like the frame and the tee that
                // joins this row to it. The heading is the pane's own furniture,
                // so it should say what the pane says: dim when you are working
                // elsewhere, awake when you are here.
                let style = if focused {
                    Style::default().fg(theme.accent)
                } else {
                    theme.dim()
                };

                lines.push(Line::from(vec![
                    // A space, not a rule character. The tee is the mark; a
                    // second one continuing it made a short line pointing at the
                    // word, and the word does not need pointing at.
                    Span::raw(" "),
                    Span::styled(format!("{title}:"), style),
                ]));
            };

            // Every value at full strength, editable or not. The greying was
            // doing the same job as the headings it sat under, and doing it
            // worse: a value you cannot edit is still a value you came here to
            // read. Deliberately unlike
            // the table, which has no headings to group by and so needs the
            // grey to carry that meaning on its own.
            //
            // A value too long for the column wraps rather than being cut. This
            // pane exists to show the whole value -- the table already shows an
            // elided one -- so truncating here would leave nowhere to read a
            // long codec name in full.
            let field = |lines: &mut Vec<Line>, label: &str, value: &str| {
                let style = theme.normal();
                let chunks = wrap(value, value_width);

                for (index, chunk) in chunks.iter().enumerate() {
                    lines.push(Line::from(vec![
                        // The label appears once; continuation lines are blank
                        // there, so the value reads as one block.
                        Span::styled(
                            fit(if index == 0 { label } else { "" }, label_width),
                            theme.dim(),
                        ),
                        Span::styled(fit(chunk, value_width), style),
                    ]));
                }
            };

            // A row with nothing in it is noise: "Codec" against a blank is a
            // question, not an answer, and a chapters track has no codec, no
            // resolution and no sample rate. Everything in this pane is read
            // from the file, so this applies to all of it -- there is no longer
            // an editable row whose blank would be the place to type.
            let fact = |lines: &mut Vec<Line>, label: &str, value: &str| {
                if !value.is_empty() {
                    field(lines, label, value);
                }
            };

            // No heading over these. Everything editable lives in the table,
            // where it is edited in place, so "From the file" came to describe
            // the whole pane except the tags -- and a heading everything sits
            // under separates nothing. Tags keep theirs, being the part it does
            // distinguish.
            //
            // The same glyph the table uses, so a glance at either says the same
            // thing. The pane has the room the table's one-character column does
            // not, so it gets both the glyph and the word.
            // Written out rather than passed to `fact`, because the glyph
            // carries its type's colour exactly as the table's does. The pane
            // saying the same thing more quietly than the table would be a
            // difference with no meaning behind it.
            // It sits at the right edge of the label column, one space clear of
            // the value, rather than in front of the word. Every other row in
            // this pane starts its value at the same column; a glyph indenting
            // this one made "Type" the row that did not line up, for a mark that
            // belongs with the label it qualifies rather than with the answer.
            if !track.kind.is_empty() {
                lines.push(Line::from(vec![
                    Span::styled(fit("Type", label_width.saturating_sub(2)), theme.dim()),
                    Span::styled(
                        track.glyph(),
                        Style::default().fg(super::colour_for_kind(theme, &track.kind)),
                    ),
                    Span::raw(" "),
                    Span::styled(fit(&track.kind, value_width), theme.normal()),
                ]));
            }
            // A count is not a codec. The table writes it in the codec column
            // because it has one column and mkvtoolnix does the same; this pane
            // has room for the right word, and "Codec: 12 entries" reads as a
            // codec named "12 entries".
            // Above the codec, because it is the one line here that someone
            // wrote: a name is what tells two tracks of the same type and codec
            // apart, and the codec is what they have in common.
            //
            // It is in the table too, in the column that takes whatever width is
            // left after every other has had its share -- a dozen characters of
            // a forty-character name, on a narrow terminal. Here it has the
            // pane's width and wraps rather than eliding.
            if let Some(name) = track
                .stream()
                .map(|stream| stream.name())
                .filter(|name| !name.is_empty())
            {
                fact(&mut lines, "Name", name);
            }

            // A count is not a codec. The table writes it in the detail column
            // because that is where a chapters row's particulars go; this pane
            // has room for the right word, and "Codec: 12 entries" reads as a
            // codec named "12 entries".
            match track.entries() {
                Some(count) => fact(&mut lines, "Entries", &count.to_string()),
                None => fact(&mut lines, "Codec", &track.codec_display()),
            }

            // Only when there is more than one file. With a single file every
            // row came from it, so the answer is on the screen already and this
            // spent seven wrapped rows repeating it -- release names are long
            // and the pane is narrow.
            //
            // Elided in the middle rather than wrapped: the title is at the
            // front and the extension at the back, and the forty characters of
            // codec inventory between them are what nobody is reading.
            if state.files.len() > 1 {
                if let Some(file) = state.source_of(track) {
                    let room = (body.width as usize).saturating_sub(label_width);
                    fact(
                        &mut lines,
                        "Source file",
                        &super::elide_middle(file.base_name(), room),
                    );
                }
            }

            // One row per fact. The table's detail column crams these into one
            // string because it has one column; this pane has room, and a bit
            // depth buried in "5.1 48k 24-bit" is something to hunt for.
            for (label, value) in track.facts() {
                fact(&mut lines, label, &value);
            }

            // The fields that do not fit sensibly in the track table. The core's
            // schema decides applicability; this pane only chooses their order
            // and deliberately leaves the tags-file path and character-set
            // vocabulary to controls that can represent them honestly.
            let table = ["name", "language", "default", "forced", "enabled", "tags"];
            let order = |key: &str| match key {
                "delay" => 0,
                "stretchBy" => 1,
                "defaultDuration" => 2,
                "compression" => 3,
                "original" => 4,
                "commentary" => 5,
                "hearingImpaired" => 6,
                "visualImpaired" => 7,
                "textDescriptions" => 8,
                _ => usize::MAX,
            };
            let appended = track.stream().is_some_and(|stream| stream.appended());
            let mut options: Vec<_> = schema
                .iter()
                .filter(|property| {
                    property.applies_to(&track.kind)
                        && !table.contains(&property.key.as_str())
                        && !(appended && property.skip_when_appended)
                        && order(&property.key) != usize::MAX
                })
                .collect();
            options.sort_by_key(|property| order(&property.key));

            if !options.is_empty() {
                section(&mut lines, &mut headings, "Options");
                let option_label = (body.width as usize).saturating_sub(8).min(18);
                let option_value = (body.width as usize).saturating_sub(option_label);

                for property in options {
                    let mut value = crate::document::current(track, &property.key);
                    if value.is_empty() {
                        value = "—".to_owned();
                    }
                    let line = lines.len();
                    lines.push(Line::from(vec![
                        Span::styled(fit(&property.label, option_label), theme.dim()),
                        Span::styled(
                            fit(&value, option_value),
                            theme.normal().patch(theme.editable_background()),
                        ),
                    ]));
                    properties.push((line, property.key.clone()));
                }
            }

            // The file's own metadata, under its own heading: these are whatever
            // whoever made the file chose to write, not a fixed set, so they
            // cannot be folded in among the fields above.
            //
            // A tags row has none of its own -- mkvmerge flattens a track's tags
            // into that track's properties and reports only a count with the row
            // -- so it borrows them from the track it is about. Without this the
            // pane could say "4 entries" and never say what they were.
            // Exhaustive, so a fifth kind of row cannot quietly fall into
            // whichever branch was written last.
            let kind = state.classify(track);
            let owner = match kind {
                crate::model::RowKind::TrackTags { owner } => owner,
                _ => None,
            };
            if let Some(owner) = owner {
                fact(&mut lines, "Tags for", &state.describe_track(owner));
            }

            // Everything the file says, on every row. The facts above are a
            // formatted view of four of these -- duration, bitrate, size, frames
            // -- and hiding them here meant the section listed fewer tags than
            // the file has, differently depending on which row you were on: a
            // track showed one, its own tags row showed two, and the table
            // counted two. One rule now, and the count always matches the list.
            let tags = state.tags_of(track);
            if !tags.is_empty() {
                section(&mut lines, &mut headings, "Tags");
                for (label, value) in &tags {
                    fact(&mut lines, label, value);
                }
            } else if matches!(
                kind,
                crate::model::RowKind::GlobalTags | crate::model::RowKind::TrackTags { .. }
            ) {
                // A tags row whose values could not be read. Saying so is the
                // honest degraded state, and better than a heading over empty
                // space that looks like a rendering failure.
                //
                // Gated on being a tags row, not on carrying a count: chapters
                // carry one too, and this said "Tags:" over a sentence about
                // tags on a row that has none and never could.
                section(&mut lines, &mut headings, "Tags");
                // Why, when the core said why. It counts the tags of every
                // container it understands and reads the values back with a
                // Matroska parser, so an MP4 reports a number and yields
                // nothing -- and "unavailable" alone reads as a fault in that
                // file rather than a limit on the whole container.
                let reason = track
                    .metadata_unread()
                    .unwrap_or("tag values are unavailable");

                // Through `wrap`, like every other value: pushed as one line it
                // was cut at the pane's edge and read as a truncated error.
                for chunk in wrap(reason, body.width as usize) {
                    lines.push(Line::from(Span::styled(chunk, theme.dim())));
                }
            }
        }
    }

    Body {
        lines,
        headings,
        properties,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span};

    use super::{display_width, wrap};

    #[test]
    fn the_form_cursor_marks_the_value_and_not_its_label() {
        let label = Style::default().add_modifier(Modifier::DIM);
        let value = Style::default();
        let line = Line::from(vec![
            Span::styled("Delay             ", label),
            Span::styled("-150 ms ", value),
        ]);

        let marked = super::cursor_on_value(line, &crate::theme::Theme::dark());
        assert_eq!(marked.spans[0].style, label, "the label became the control");
        assert!(
            marked.spans[1]
                .style
                .add_modifier
                .contains(Modifier::REVERSED),
            "the value did not receive the cursor"
        );
    }

    #[test]
    fn options_follow_the_useful_order_and_leave_out_the_tags_file() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"global":{},"tracks":[{"id":"t0","type":"video","copy":true,
                 "delay":"-150","commentary":true,"compression":"none","tags":"track.xml"}]}"#,
        )
        .expect("the state fixture");
        let schema: Vec<crate::wire::Property> = serde_json::from_str(
            r#"[{"key":"commentary","label":"Commentary","kind":"bool","appliesTo":["video"]},
                {"key":"tags","label":"Tags file","kind":"path","appliesTo":["video"]},
                {"key":"compression","label":"Compression","kind":"enum","choices":["default","none","zlib"],"appliesTo":["video"]},
                {"key":"delay","label":"Delay (ms)","kind":"string","appliesTo":["video"]}]"#,
        )
        .expect("the schema fixture");

        let body = super::lines_for(
            &state,
            &schema,
            &crate::layout::Layout::default(),
            &crate::theme::Theme::dark(),
            state.tracks.first(),
            1,
            32,
            false,
        );
        let keys: Vec<&str> = body
            .properties
            .iter()
            .map(|(_, key)| key.as_str())
            .collect();

        assert_eq!(keys, ["delay", "compression", "commentary"]);
        assert!(!keys.contains(&"tags"));
    }

    #[test]
    fn chapters_offer_their_direct_timing_options() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"global":{},"tracks":[{"id":"c0","type":"chapters","copy":true}]}"#,
        )
        .expect("the chapters fixture");
        let schema: Vec<crate::wire::Property> = serde_json::from_str(
            r#"[{"key":"commentary","label":"Commentary","kind":"bool","appliesTo":["audio","video","subtitles"]},
                {"key":"characterSet","label":"Character set","kind":"string","appliesTo":["subtitles","chapters"]},
                {"key":"defaultDuration","label":"Default duration","kind":"string","appliesTo":["video"]},
                {"key":"stretchBy","label":"Stretch by","kind":"string","appliesTo":["audio","video","subtitles","chapters"]},
                {"key":"delay","label":"Delay (ms)","kind":"string","appliesTo":["audio","video","subtitles","chapters"]}]"#,
        )
        .expect("the schema fixture");

        let body = super::lines_for(
            &state,
            &schema,
            &crate::layout::Layout::default(),
            &crate::theme::Theme::dark(),
            state.tracks.first(),
            1,
            32,
            false,
        );
        let keys: Vec<&str> = body
            .properties
            .iter()
            .map(|(_, key)| key.as_str())
            .collect();

        assert_eq!(keys, ["delay", "stretchBy"]);
    }

    #[test]
    fn a_value_of_nothing_but_spaces_still_gets_a_row() {
        // Found by the "a narrower column never needs fewer lines" property:
        // at width 2 this returned one blank line and at width 1 it returned no
        // lines at all, which would take the label away with them.
        assert_eq!(wrap("  ", 1), vec![""]);
        assert_eq!(wrap("  ", 2), vec![""]);
        assert_eq!(wrap("", 10), vec![""]);
    }

    #[test]
    fn a_short_value_stays_on_one_line() {
        assert_eq!(wrap("AC-3", 20), vec!["AC-3"]);
    }

    #[test]
    fn a_long_codec_name_breaks_after_a_separator() {
        // The case this exists for: no spaces to break at, and the table shows
        // an elided version, so this pane has to be able to show it whole.
        let lines = wrap("AVC/H.264/MPEG-4p10", 12);

        assert_eq!(lines, vec!["AVC/H.264/", "MPEG-4p10"]);
        assert_eq!(lines.concat(), "AVC/H.264/MPEG-4p10", "nothing may be lost");

        // The codec id that prompted this. Breaking by character count put the
        // break inside "AVC".
        assert_eq!(wrap("V_MPEG4/ISO/AVC", 14), vec!["V_MPEG4/ISO/", "AVC"]);
    }

    #[test]
    fn a_leading_separator_is_not_a_break_opportunity() {
        // Otherwise a negative delay breaks into "-" and the number.
        assert_eq!(wrap("-100 ms", 4), vec!["-100", "ms"]);
    }

    #[test]
    fn a_full_stop_is_not_a_break_opportunity() {
        // "H." on its own line is worse than not breaking there, so the break
        // goes at the space instead even though the stop comes earlier.
        assert_eq!(wrap("H.264 High@L4.0", 10), vec!["H.264", "High@L4.0"]);
    }

    #[test]
    fn a_piece_wider_than_the_column_still_splits() {
        // No separator, no space, nothing to do but cut it.
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn a_value_with_spaces_breaks_at_them() {
        assert_eq!(
            wrap("Director's commentary track", 14),
            vec!["Director's", "commentary", "track"]
        );
    }

    #[test]
    fn no_line_exceeds_the_width() {
        for width in 1..30 {
            for value in [
                "AVC/H.264/MPEG-4p10",
                "Director's commentary",
                "5.1 48k",
                "",
            ] {
                for line in wrap(value, width) {
                    assert!(
                        display_width(&line) <= width,
                        "{value:?} at {width}: {line:?}"
                    );
                }
            }
        }
    }

    /// A source of the characters that actually turn up in these values: ASCII,
    /// the separators the algorithm cares about, spaces, and multi-byte
    /// characters, which are what a byte-based implementation panics on.
    fn interesting_text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                4 => proptest::char::range('a', 'z'),
                2 => Just(' '),
                3 => prop_oneof![Just('/'), Just('-'), Just('_'), Just('.'), Just('@')],
                1 => prop_oneof![Just('日'), Just('é'), Just('→')],
            ],
            0..40usize,
        )
        .prop_map(|characters| characters.into_iter().collect())
    }

    proptest! {
        /// The invariant the pane depends on: a line wider than its column
        /// overflows into the next one and corrupts the layout.
        #[test]
        fn no_wrapped_line_is_wider_than_the_column(text in interesting_text(), width in 2usize..30) {
            for line in wrap(&text, width) {
                prop_assert!(display_width(&line) <= width, "{line:?} exceeds {width}");
            }
        }

        /// Nothing may be lost. Spaces are excepted because a break consumes the
        /// space that caused it; everything else must survive, in order.
        #[test]
        fn wrapping_loses_nothing_but_spaces(text in interesting_text(), width in 1usize..30) {
            let kept: String = wrap(&text, width).concat().chars().filter(|c| *c != ' ').collect();
            let original: String = text.chars().filter(|c| *c != ' ').collect();
            prop_assert_eq!(kept, original);
        }

        /// This is the property that would have caught the hard-split bug by
        /// construction rather than by a lucky example: a remainder of one space
        /// became a line starting with a space.
        #[test]
        fn no_wrapped_line_is_padded_or_empty(text in interesting_text(), width in 1usize..30) {
            let lines = wrap(&text, width);

            for line in &lines {
                prop_assert_eq!(line.trim(), line, "a line carries whitespace at an edge");
                // A blank line is only ever the whole result -- a field with no
                // value still needs a row to put its label on.
                prop_assert!(!line.is_empty() || lines.len() == 1, "an empty line inside a value");
            }
        }

        /// Wrapping is greedy, so a narrower column never needs fewer lines.
        #[test]
        fn a_narrower_column_never_needs_fewer_lines(text in interesting_text(), width in 3usize..30) {
            let wide = wrap(&text, width).len();
            let narrow = wrap(&text, width - 1).len();
            prop_assert!(narrow >= wide, "{narrow} lines at {} but {wide} at {width}", width - 1);
        }
    }

    #[test]
    fn wrapping_counts_display_cells_not_bytes_or_characters() {
        // Slicing by byte would panic; counting each ideograph as one character
        // would put eight terminal cells onto a four-cell line.
        let lines = wrap("日本語音声トラック", 4);
        assert!(lines.iter().all(|line| display_width(line) <= 4));
        assert_eq!(lines.concat(), "日本語音声トラック");
    }
}
