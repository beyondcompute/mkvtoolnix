//! Track properties pane.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::Layout;
use crate::model::State;
use crate::theme::{CursorState, Theme};

use super::{Focus, View, display_width, fit, inner, prefix_within, titled_block};

/// Separators after which a long token (e.g. `V_MPEG4/ISO/AVC`) may wrap.
const BREAK_AFTER: [char; 3] = ['/', '-', '_'];

fn segments(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut current = String::new();

    for (index, &character) in characters.iter().enumerate() {
        current.push(character);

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

/// Wraps `text` into lines of at most `width` display cells, preferring spaces and token separators.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    if !text.contains('\n') {
        return wrap_line(text, width);
    }
    text.split('\n')
        .flat_map(|line| wrap_line(line, width))
        .collect()
}

fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }

    if display_width(text) <= width {
        return vec![text.trim().to_owned()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for piece in segments(text) {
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

        let mut remaining = piece.trim_start();
        while display_width(remaining) > width {
            let fitting = prefix_within(remaining, width);
            if fitting.is_empty() {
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
        current = remaining.trim_start().to_owned();
    }

    if !current.trim_end().is_empty() {
        lines.push(current.trim_end().to_owned());
    }

    if lines.is_empty() {
        lines.push(String::new());
    }

    lines
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> (Option<super::Bar>, super::PaneBox) {
    let focused = view.focus == Focus::Properties;
    let body = inner(view.layout, area);

    let on = crate::app::rows_of(view.state)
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
        focused,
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
    tee_headings(frame, area, &pane.headings, offset, rows);

    (
        bar,
        super::PaneBox {
            area,
            body,
            header: 0,
            offset,
            total: pane.lines.len(),
        },
    )
}

/// Stamps `├` into the left border beside visible section headings.
fn tee_headings(frame: &mut Frame, area: Rect, headings: &[usize], offset: usize, rows: usize) {
    if area.width < 2 {
        return;
    }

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

fn cursor_on_value(mut line: Line<'static>, theme: &Theme) -> Line<'static> {
    if let Some(value) = line.spans.last_mut() {
        value.style = theme.cursor_cell(value.style, false);
    }
    line
}

fn editing_value(
    mut line: Line<'static>,
    prompt: &crate::app::Prompt,
    theme: &Theme,
) -> Line<'static> {
    let Some(value) = line.spans.pop() else {
        return line;
    };
    let room = display_width(&value.content);
    let style = value
        .style
        .patch(theme.text_entry())
        .remove_modifier(Modifier::REVERSED);
    line.spans
        .extend(super::caret_spans(prompt.value(), prompt.caret(), room, style));
    line
}

/// Unclipped lines, heading indices, and editable property line mappings for the properties pane.
pub struct Body {
    pub lines: Vec<Line<'static>>,
    pub headings: Vec<usize>,
    /// `(line_index, merge.setTrack key)` for editable option controls.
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

    let label_width = 13usize;
    let value_width = (body.width as usize).saturating_sub(label_width);

    let mut lines: Vec<Line> = Vec::new();
    let mut headings: Vec<usize> = Vec::new();
    let mut properties: Vec<(usize, String)> = Vec::new();

    match track {
        None => lines.push(Line::from(Span::styled("(no track)", theme.dim()))),

        Some(track) => {
            if selected > 1 {
                lines.push(Line::from(Span::styled(
                    format!("editing {selected} tracks"),
                    theme.accent().add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(""));
            }

            let section = |lines: &mut Vec<Line>, headings: &mut Vec<usize>, title: &str| {
                headings.push(lines.len());
                let style = if focused { theme.accent() } else { theme.dim() };

                lines.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(format!("{title}:"), style),
                ]));
            };

            let field = |lines: &mut Vec<Line>, label: &str, value: &str| {
                let style = theme.normal();
                let chunks = wrap(value, value_width);

                for (index, chunk) in chunks.iter().enumerate() {
                    lines.push(Line::from(vec![
                        Span::styled(
                            fit(if index == 0 { label } else { "" }, label_width),
                            theme.dim(),
                        ),
                        Span::styled(fit(chunk, value_width), style),
                    ]));
                }
            };

            let fact = |lines: &mut Vec<Line>, label: &str, value: &str| {
                if !value.is_empty() {
                    field(lines, label, value);
                }
            };

            if !track.kind.is_empty() {
                lines.push(Line::from(vec![
                    Span::styled(fit("Type", label_width.saturating_sub(2)), theme.dim()),
                    Span::styled(
                        track.glyph(),
                        theme.track_kind(&track.kind, CursorState::None),
                    ),
                    Span::raw(" "),
                    Span::styled(fit(&track.kind, value_width), theme.normal()),
                ]));
            }

            let name = track.name_display();
            if !name.is_empty() {
                fact(&mut lines, "Name", &name);
            }

            if let Some(count) = track.entries() {
                fact(&mut lines, "Entries", &count.to_string());
            } else if track.kind == "attachment" {
                fact(&mut lines, "MIME type", &track.detail());
                if track.generated_cover() {
                    fact(&mut lines, "Cover art", "Generated cover");
                }
            } else {
                fact(&mut lines, "Codec", &track.codec_display());
            }

            if let Some(path) = track.attachment_path().or_else(|| track.chapters_path()) {
                fact(&mut lines, "File", path);
            } else if state.files.len() > 1
                && let Some(file) = state.source_of(track)
            {
                let room = (body.width as usize).saturating_sub(label_width);
                fact(
                    &mut lines,
                    "Source file",
                    &super::elide_middle(file.base_name(), room),
                );
            }

            if track.is_overridden() {
                let replacement = track.replacement();
                if replacement.is_empty() {
                    fact(&mut lines, "Override", "replaced");
                } else {
                    let room = (body.width as usize).saturating_sub(label_width);
                    fact(
                        &mut lines,
                        "Override",
                        &super::elide_middle(replacement, room),
                    );
                }
            }

            if track.is_external_chapters()
                && let Some(warning) = &state.global.webm_chapter_warning
            {
                section(&mut lines, &mut headings, "Warning");
                for chunk in wrap(warning, body.width as usize) {
                    lines.push(Line::from(Span::styled(chunk, theme.normal())));
                }
            }

            if track.is_chapters()
                && let Some(reason) = track.metadata_unread()
            {
                fact(&mut lines, "Error", reason);
            }

            for (label, value) in track.facts() {
                fact(&mut lines, label, &value);
            }

            let table = ["name", "language", "default", "forced", "tags"];
            let order = |key: &str| match key {
                "delay" => 0,
                "stretchBy" => 1,
                "defaultDuration" => 2,
                "compression" => 3,
                "enabled" => 4,
                "original" => 5,
                "commentary" => 6,
                "hearingImpaired" => 7,
                "visualImpaired" => 8,
                "textDescriptions" => 9,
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

            if !options.is_empty() && !track.is_external_chapters() {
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
                            theme.editable_cell(CursorState::None),
                        ),
                    ]));
                    properties.push((line, property.key.clone()));
                }
            }

            let kind = state.classify(track);
            let owner = match kind {
                crate::model::RowKind::TrackTags { owner } => owner,
                _ => None,
            };
            if let Some(owner) = owner {
                fact(&mut lines, "Tags for", &state.describe_track(owner));
            }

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
                section(&mut lines, &mut headings, "Tags");
                let reason = track
                    .metadata_unread()
                    .unwrap_or("tag values are unavailable");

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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span};

    use super::{display_width, wrap};

    #[test]
    fn a_section_heading_needs_room_in_the_pane() {
        for width in [0, 1] {
            let mut terminal = Terminal::new(TestBackend::new(width, 5)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    super::tee_headings(frame, area, &[0], 0, 3);
                })
                .unwrap();

            let buffer = terminal.backend().buffer();
            assert!(buffer.content.iter().all(|cell| cell.symbol() != "├"));
        }
    }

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
        let lines = wrap("AVC/H.264/MPEG-4p10", 12);

        assert_eq!(lines, vec!["AVC/H.264/", "MPEG-4p10"]);
        assert_eq!(lines.concat(), "AVC/H.264/MPEG-4p10", "nothing may be lost");

        assert_eq!(wrap("V_MPEG4/ISO/AVC", 14), vec!["V_MPEG4/ISO/", "AVC"]);
    }

    #[test]
    fn a_leading_separator_is_not_a_break_opportunity() {
        assert_eq!(wrap("-100 ms", 4), vec!["-100", "ms"]);
    }

    #[test]
    fn a_full_stop_is_not_a_break_opportunity() {
        assert_eq!(wrap("H.264 High@L4.0", 10), vec!["H.264", "High@L4.0"]);
    }

    #[test]
    fn a_piece_wider_than_the_column_still_splits() {
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn a_value_with_spaces_breaks_at_them() {
        assert_eq!(
            wrap("Director's commentary track", 14),
            vec!["Director's", "commentary", "track"]
        );
    }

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
        #[test]
        fn no_wrapped_line_is_wider_than_the_column(text in interesting_text(), width in 1usize..30) {
            for line in wrap(&text, width) {
                prop_assert!(
                    display_width(&line) <= width || (width == 1 && line.chars().count() == 1),
                    "{line:?} exceeds {width}"
                );
            }
        }

        #[test]
        fn wrapping_loses_nothing_but_spaces(text in interesting_text(), width in 1usize..30) {
            let kept: String = wrap(&text, width).concat().chars().filter(|c| *c != ' ').collect();
            let original: String = text.chars().filter(|c| *c != ' ').collect();
            prop_assert_eq!(kept, original);
        }

        #[test]
        fn no_wrapped_line_is_padded_or_empty(text in interesting_text(), width in 1usize..30) {
            let lines = wrap(&text, width);

            for line in &lines {
                prop_assert_eq!(line.trim(), line, "a line carries whitespace at an edge");
                prop_assert!(!line.is_empty() || lines.len() == 1, "an empty line inside a value");
            }
        }

        #[test]
        fn a_narrower_column_never_needs_fewer_lines(text in interesting_text(), width in 3usize..30) {
            let wide = wrap(&text, width).len();
            let narrow = wrap(&text, width - 1).len();
            prop_assert!(narrow >= wide, "{narrow} lines at {} but {wide} at {width}", width - 1);
        }
    }

    #[test]
    fn wrapping_counts_display_cells_not_bytes_or_characters() {
        let lines = wrap("日本語音声トラック", 4);
        assert!(lines.iter().all(|line| display_width(line) <= 4));
        assert_eq!(lines.concat(), "日本語音声トラック");
    }

    #[test]
    fn external_attachments_show_their_disk_path_in_properties() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/movie.mkv"}],"tracks":[
                {"id":"t0","type":"attachment","file":"f0","codec":"image/png","name":"embedded.png","copy":true,"bytes":128},
                {"id":"a0","type":"attachment","codec":"image/heic","name":"photo.heic","copy":true,"bytes":256,"path":"/photos/trip/photo.heic"}
            ]}"#,
        )
        .expect("attachment state");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();

        let render_text = |track| {
            super::lines_for(&state, &[], &layout, &theme, Some(track), 1, 60, false)
                .lines
                .into_iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };

        let embedded = render_text(&state.tracks[0]);
        assert!(
            !embedded.contains("File "),
            "embedded attachment should not claim a standalone disk File: {embedded}"
        );

        let external = render_text(&state.tracks[1]);
        assert!(
            external.contains("File") && external.contains("/photos/trip/photo.heic"),
            "external attachment did not display its disk path: {external}"
        );
    }

    #[test]
    fn editable_option_cells_use_editable_cell_theme_contrast() {
        use crate::theme::CursorState;
        let state: crate::model::State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/movie.mkv"}],"tracks":[
                {"id":"t0","type":"video","file":"f0","codec":"V_MPEG4/ISO/AVC","name":"Main","copy":true}
            ]}"#,
        )
        .expect("state");
        let schema: Vec<crate::wire::Property> = serde_json::from_str(
            r#"[{"key":"compression","label":"Compression","kind":"enum","choices":["default","none","zlib"],"appliesTo":["video"]}]"#,
        )
        .expect("schema");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();

        let body = super::lines_for(&state, &schema, &layout, &theme, Some(&state.tracks[0]), 1, 60, false);
        let editable_line = body
            .properties
            .iter()
            .find_map(|(idx, _)| body.lines.get(*idx))
            .expect("at least one editable property line");

        let expected_style = theme.editable_cell(CursorState::None);
        let value_span = editable_line
            .spans
            .get(1)
            .expect("second span is the editable value");
        assert_eq!(value_span.style, expected_style);
    }

    #[test]
    fn editing_value_in_plain_mode_keeps_caret_distinct_from_text() {
        let theme = crate::theme::Theme::plain();
        let line = Line::from(vec![
            Span::raw("Label  "),
            Span::styled("value     ", theme.active_control()),
        ]);
        let mut prompt = crate::app::Prompt::default();
        for ch in "abc".chars() {
            prompt.insert(ch);
        }
        let edited = super::editing_value(line, &prompt, &theme);
        let value_spans = &edited.spans[1..];
        let reversed_count = value_spans
            .iter()
            .filter(|s| s.style.add_modifier.contains(Modifier::REVERSED))
            .count();
        assert_eq!(
            reversed_count, 1,
            "only the caret cell should carry REVERSED in plain mode: {value_spans:?}"
        );
    }
}
