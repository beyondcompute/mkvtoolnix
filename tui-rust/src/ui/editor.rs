//! The properties of whatever the cursor is on.
//!
//! The field list is not written here. It comes from merge.trackSchema, so
//! "default duration is video-only" is something the core says rather than
//! something this crate believes -- and a property added to the core shows up
//! here with no Rust change. Until the schema is wired in (M2) this shows the
//! values already present in the state.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{fit, inner, titled_block, View};

/// Splits a value into lines of at most `width`, breaking at a space where
/// there is one and mid-word where there is not -- a codec name like
/// "AVC/H.264/MPEG-4p10" has no spaces to break at, and is exactly what this
/// pane is for.
fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }

    if text.chars().count() <= width {
        return vec![text.to_owned()];
    }

    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split(' ') {
        let candidate = if current.is_empty() { word.chars().count() } else { current.chars().count() + 1 + word.chars().count() };

        if candidate <= width {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
            continue;
        }

        if !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }

        // A single word wider than the column: split it, since there is nowhere
        // else to break.
        let mut remaining: Vec<char> = word.chars().collect();
        while remaining.len() > width {
            lines.push(remaining[..width].iter().collect());
            remaining = remaining[width..].to_vec();
        }
        current = remaining.into_iter().collect();
    }

    if !current.is_empty() {
        lines.push(current);
    }

    lines
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let block = titled_block(view.layout, view.theme, "Properties", false);
    let body = inner(view.layout, area);

    // Wide enough for the longest label plus a gap: "Sample rate" and "Track
    // number" are twelve, and at exactly twelve the value would touch the label.
    let label_width = 13usize;
    let value_width = (body.width as usize).saturating_sub(label_width + 1);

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

            // Grouped *and* greyed: the heading says why a value cannot be
            // changed, the grey says which ones without reading the heading.
            // A value too long for the column wraps rather than being cut. This
            // pane exists to show the whole value -- the table already shows an
            // elided one -- so truncating here would leave nowhere to read a
            // long codec name in full.
            let field = |lines: &mut Vec<Line>, label: &str, value: &str, editable: bool| {
                let style = if editable { theme.normal() } else { theme.read_only() };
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

            section(&mut lines, "You can change");
            field(&mut lines, "Language", &track.language, true);
            field(&mut lines, "Name", &track.name, true);
            field(&mut lines, "Copy", if track.copy { "yes" } else { "no" }, true);
            field(&mut lines, "Default", if track.default { "yes" } else { "no" }, true);
            field(&mut lines, "Forced", if track.forced { "yes" } else { "no" }, true);
            field(&mut lines, "Enabled", if track.enabled { "yes" } else { "no" }, true);

            lines.push(Line::from(""));
            section(&mut lines, "From the file");
            field(&mut lines, "Type", &track.kind, false);
            field(&mut lines, "Codec", &track.codec, false);

            // One row per fact. The table's detail column crams these into one
            // string because it has one column; this pane has room, and a bit
            // depth buried in "5.1 48k 24-bit" is something to hunt for.
            for (label, value) in track.facts() {
                field(&mut lines, label, &value, false);
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn a_short_value_stays_on_one_line() {
        assert_eq!(wrap("AC-3", 20), vec!["AC-3"]);
    }

    #[test]
    fn a_long_codec_name_breaks_mid_word_because_there_is_nowhere_else() {
        // The case this exists for: no spaces to break at, and the table shows
        // an elided version, so this pane has to be able to show it whole.
        let lines = wrap("AVC/H.264/MPEG-4p10", 12);

        assert_eq!(lines, vec!["AVC/H.264/MP", "EG-4p10"]);
        assert_eq!(lines.concat(), "AVC/H.264/MPEG-4p10", "nothing may be lost");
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

    #[test]
    fn wrapping_counts_characters_not_bytes() {
        // Slicing by byte would panic in the middle of a multi-byte character.
        let lines = wrap("日本語音声トラック", 4);
        assert!(lines.iter().all(|line| line.chars().count() <= 4));
        assert_eq!(lines.concat(), "日本語音声トラック");
    }
}
