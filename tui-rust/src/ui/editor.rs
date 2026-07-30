//! The properties of whatever the cursor is on.
//!
//! The field list is not written here. It comes from merge.trackSchema, so
//! "default duration is video-only" is something the core says rather than
//! something this crate believes -- and a property added to the core shows up
//! here with no Rust change. Until the schema is wired in (M2) this shows the
//! values already present in the state.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{fit, inner, titled_block, View};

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
        let breakable = character == ' ' || (current.chars().count() > 1 && BREAK_AFTER.contains(&character));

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
fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }

    // Trimmed, so the short path agrees with the wrapping path below: a break
    // consumes the space that caused it, and a value that fits should not be the
    // one case that keeps its padding.
    if text.chars().count() <= width {
        return vec![text.trim().to_owned()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for piece in segments(text) {
        // A break swallows the space that caused it, so a continuation line
        // never starts indented.
        let piece = if current.is_empty() { piece.trim_start().to_owned() } else { piece };

        if piece.is_empty() {
            continue;
        }

        if current.chars().count() + piece.chars().count() <= width {
            current.push_str(&piece);
            continue;
        }

        if !current.is_empty() {
            lines.push(current.trim_end().to_owned());
            current.clear();
        }

        // Wider than the column even on its own: split it, since there is
        // nowhere else to break.
        let mut remaining: Vec<char> = piece.trim_start().chars().collect();
        while remaining.len() > width {
            lines.push(remaining[..width].iter().collect());
            remaining = remaining[width..].to_vec();
        }
        // Trimmed, because a hard split can leave the piece's trailing space as
        // the whole remainder, and that would indent the next line.
        current = remaining.into_iter().collect::<String>().trim_start().to_owned();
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

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let block = titled_block(view.layout, view.theme, "Properties", false);
    let body = inner(view.layout, area);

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

    match view.state.tracks.get(view.track_cursor) {
        None => lines.push(Line::from(Span::styled("(no track)", view.theme.dim()))),

        Some(track) => {
            // When several tracks are selected an edit applies to all of them,
            // so say so rather than showing one track's values as if they were
            // the whole story.
            if view.selected.len() > 1 {
                lines.push(Line::from(Span::styled(
                    format!("editing {} tracks", view.selected.len()),
                    Style::default().fg(Color::Yellow),
                )));
                lines.push(Line::from(""));
            }

            let theme = view.theme;
            let header_style = view.layout.header;
            let section = |lines: &mut Vec<Line>, title: &str| {
                // Not padded to the pane width: these caption a short list of
                // fields rather than a table, so an underline running the full
                // width would draw a line across the pane and read as a
                // divider instead of as a heading. Two trailing spaces so the
                // rule overshoots the word slightly, which stops it looking
                // like an accident of the text length.
                lines.extend(super::header_lines(header_style, theme, format!("{title}  "), body.width));
            };

            // Every value at full strength, editable or not. The greying was
            // doing the same job as the "You can change" / "From the file"
            // headings it sits under, and doing it worse: a value you cannot
            // edit is still a value you came here to read. Deliberately unlike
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
                        Span::styled(fit(if index == 0 { label } else { "" }, label_width), theme.dim()),
                        Span::styled(fit(chunk, value_width), style),
                    ]));
                }
            };

            // A tick and a dash rather than "yes" and "no", and the tick bold,
            // exactly as the table draws it: the same fact should not look like
            // two different things depending on which pane you read it in. The
            // dash rather than a blank because this is a labelled row -- an
            // empty value here would read as "not known" instead of "no".
            let flag = |lines: &mut Vec<Line>, label: &str, on: bool| {
                let value = if on {
                    Span::styled("✓", theme.normal().add_modifier(Modifier::BOLD))
                } else {
                    Span::styled("-", theme.normal())
                };

                lines.push(Line::from(vec![
                    Span::styled(fit(label, label_width), theme.dim()),
                    value,
                    Span::styled(" ".repeat(value_width.saturating_sub(1)), theme.normal()),
                ]));
            };

            section(&mut lines, "You can change");
            field(&mut lines, "Language", &track.language);
            field(&mut lines, "Name", &track.name);
            flag(&mut lines, "Copy", track.copy);
            flag(&mut lines, "Default", track.default);
            flag(&mut lines, "Forced", track.forced);
            flag(&mut lines, "Enabled", track.enabled);

            lines.push(Line::from(""));
            // A read-only row with nothing in it is noise: "Codec" against a
            // blank is a question, not an answer, and a chapters track has no
            // codec, no resolution and no sample rate. Editable rows are the
            // opposite -- an empty Name is where you would type one, so it
            // stays.
            let fact = |lines: &mut Vec<Line>, label: &str, value: &str| {
                if !value.is_empty() {
                    field(lines, label, value);
                }
            };

            section(&mut lines, "From the file");
            // The same glyph the table uses, so a glance at either says the same
            // thing. The pane has the room the table's one-character column does
            // not, so it gets both the glyph and the word.
            // Written out rather than passed to `fact`, because the glyph
            // carries its type's colour exactly as the table's does. The pane
            // saying the same thing more quietly than the table would be a
            // difference with no meaning behind it.
            if !track.kind.is_empty() {
                lines.push(Line::from(vec![
                    Span::styled(fit("Type", label_width), theme.dim()),
                    Span::styled(
                        format!("{} ", track.glyph()),
                        Style::default().fg(super::colour_for_kind(&track.kind)),
                    ),
                    Span::styled(fit(&track.kind, value_width.saturating_sub(2)), theme.normal()),
                ]));
            }
            fact(&mut lines, "Codec", &track.codec_display());
            // For every track, not only the ambiguous ones: the Qt GUI gives
            // this a column, and "which file is this from" is a question worth
            // answering before excluding anything.
            if let Some(file) = view.state.source_of(track) {
                fact(&mut lines, "Source file", file.base_name());
            }

            // One row per fact. The table's detail column crams these into one
            // string because it has one column; this pane has room, and a bit
            // depth buried in "5.1 48k 24-bit" is something to hunt for.
            for (label, value) in track.facts() {
                fact(&mut lines, label, &value);
            }

            // The file's own metadata, under its own heading: these are whatever
            // whoever made the file chose to write, not a fixed set, so they
            // cannot be folded in among the fields above.
            let tags = track.tags();
            if !tags.is_empty() {
                lines.push(Line::from(""));
                section(&mut lines, "Tags");
                for (label, value) in &tags {
                    fact(&mut lines, label, value);
                }
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::wrap;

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
        assert_eq!(wrap("Director's commentary track", 14), vec!["Director's", "commentary", "track"]);
    }

    #[test]
    fn no_line_exceeds_the_width() {
        for width in 1..30 {
            for value in ["AVC/H.264/MPEG-4p10", "Director's commentary", "5.1 48k", ""] {
                for line in wrap(value, width) {
                    assert!(line.chars().count() <= width, "{value:?} at {width}: {line:?}");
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
        fn no_wrapped_line_is_wider_than_the_column(text in interesting_text(), width in 1usize..30) {
            for line in wrap(&text, width) {
                prop_assert!(line.chars().count() <= width, "{line:?} exceeds {width}");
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
        fn a_narrower_column_never_needs_fewer_lines(text in interesting_text(), width in 2usize..30) {
            let wide = wrap(&text, width).len();
            let narrow = wrap(&text, width - 1).len();
            prop_assert!(narrow >= wide, "{narrow} lines at {} but {wide} at {width}", width - 1);
        }
    }

    #[test]
    fn wrapping_counts_characters_not_bytes() {
        // Slicing by byte would panic in the middle of a multi-byte character.
        let lines = wrap("日本語音声トラック", 4);
        assert!(lines.iter().all(|line| line.chars().count() <= 4));
        assert_eq!(lines.concat(), "日本語音声トラック");
    }
}
