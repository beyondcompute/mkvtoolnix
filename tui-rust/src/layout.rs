//! Pure pane geometry and track-table column layout.

use unicode_width::UnicodeWidthStr;

use ratatui::layout::{Constraint, Direction, Layout as RatatuiLayout, Rect};

/// Terminal cell width of `text`.
pub(crate) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// How a table's header is set apart from its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderStyle {
    /// Underlined caption (1 row).
    Underline,
    /// Separate line of box-drawing characters (2 rows).
    Rule,
}

impl HeaderStyle {
    /// Rows the header occupies.
    pub fn height(self) -> u16 {
        match self {
            Self::Rule => 2,
            Self::Underline => 1,
        }
    }
}

/// Pane dimensions and track-table column configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Rows for the file list. 0 hides it.
    pub files_height: u16,
    /// Columns for the properties pane when placed on the right.
    pub editor_width: u16,
    /// Maximum rows for the properties pane when stacked at the bottom on narrow terminals.
    pub editor_height: u16,
    /// Rows for the message log. 0 hides it.
    pub log_height: u16,
    /// Track table header style.
    pub tracks_header: HeaderStyle,
    /// Secondary pane header style.
    pub header: HeaderStyle,
    /// Blank rows between stacked panes.
    pub gutter: u16,
    /// Track table column widths. 0 means flexible remaining width.
    pub columns: Columns,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    /// Gutter marking reorderable rows. 0 hides it.
    pub grip: u16,
    pub copy: u16,
    /// Track type glyph column (kept separate from `kind` so read-only greying does not swallow its hue).
    pub glyph: u16,
    /// Track type label width cap, including values below the preferred three cells.
    pub kind: u16,
    pub codec: u16,
    pub language: u16,
    /// Editable flag columns (3 cells: 1-char mark with 1-cell margin each side).
    pub default_flag: u16,
    pub forced_flag: u16,
    pub enabled_flag: u16,
    pub detail: u16,
    /// Track tag count (up to 3 digits; 4+ digits fall back to the tags glyph).
    pub tags: u16,
    /// Track byte size when reported by container statistics.
    pub size: u16,
    /// 0 = flexible, taking remaining width.
    pub name: u16,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            grip: 1,
            copy: 3,
            glyph: 1,
            kind: 8,
            codec: 14,
            language: 4,
            default_flag: 3,
            forced_flag: 3,
            enabled_flag: 3,
            detail: 16,
            tags: 3,
            size: 8,
            name: 0,
        }
    }
}

/// Optional columns in the order they are dropped when the table is narrow.
/// Editable columns (`Copy`, `Default`, `Forced`, `Language`, `Name`) are never dropped.
pub const COLUMN_DROP_ORDER: [Column; 4] =
    [Column::Size, Column::Detail, Column::Tags, Column::Codec];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// Reorder gutter mark.
    Grip,
    Copy,
    /// Track type glyph.
    Glyph,
    Kind,
    Codec,
    Language,
    Default,
    Forced,
    Enabled,
    Detail,
    /// Track tag count.
    Tags,
    Size,
    Name,
}

impl Column {
    /// Full and abbreviated header captions for this column.
    pub fn caption(self) -> (&'static str, &'static str) {
        match self {
            Self::Grip | Self::Glyph => ("", ""),
            Self::Copy => ("cp", "c"),
            Self::Kind => ("type", "typ"),
            Self::Codec => ("codec", "cdc"),
            Self::Language => ("lang", "lg"),
            Self::Default => ("def", "d"),
            Self::Forced => ("frc", "f"),
            Self::Enabled => ("enabled", "en"),
            Self::Detail => ("detail", "det"),
            Self::Tags => ("tag", "tag"),
            Self::Size => ("size", "sz"),
            Self::Name => ("name", "nm"),
        }
    }

    /// Leftward caption offset relative to the column start, clamped so captions stay over their column.
    pub fn caption_lean(self) -> i32 {
        match self {
            Self::Tags | Self::Default | Self::Forced | Self::Language | Self::Name => 1,
            _ => 0,
        }
    }

    /// Whether the cell's value is centred rather than left-aligned.
    pub fn is_centred(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::Default | Self::Forced | Self::Enabled | Self::Tags
        )
    }

    /// Whether the cell has built-in blank margins on both sides of its value.
    pub fn carries_its_own_margins(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::Default | Self::Forced | Self::Enabled
        )
    }

    pub fn is_editable(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::Language | Self::Default | Self::Forced | Self::Enabled | Self::Name
        )
    }

    /// Protocol property key corresponding to this column (`copy` maps to `merge.setCopy`).
    pub fn property(self) -> Option<&'static str> {
        match self {
            Self::Copy => Some("copy"),
            Self::Language => Some("language"),
            Self::Name => Some("name"),
            Self::Default => Some("default"),
            Self::Forced => Some("forced"),
            Self::Enabled => Some("enabled"),
            _ => None,
        }
    }

    /// Whether `track` can be edited in this column.
    pub fn is_editable_for(self, track: &crate::model::Track) -> bool {
        if !self.is_editable() || track.generated_cover() || track.is_external_chapters() {
            return false;
        }

        if !track.is_stream() {
            return self == Self::Copy
                || (self == Self::Name && track.attachment_original_name().is_some());
        }

        if track.stream().is_some_and(|stream| stream.appended()) || track.kind == "buttons" {
            return self == Self::Copy;
        }

        // Offer forced display only on subtitles, or on other streams where it is already set so it can be cleared.
        if self == Self::Forced {
            return (track.kind == "subtitles")
                || track.stream().is_some_and(|stream| stream.forced());
        }

        true
    }
}

impl Layout {
    /// Returns a layout with narrow columns (`language`, `kind`, `tags`, `detail`) sized to `state`.
    pub fn fitted(&self, state: &crate::model::State) -> Self {
        let widest = |measure: fn(&crate::model::Track) -> usize| {
            state
                .tracks
                .iter()
                .map(measure)
                .max()
                .unwrap_or(0)
                .min(u16::MAX as usize) as u16
        };

        let mut columns = self.columns.clone();

        // Include the 1-cell seam bar before clamping so 5-character tags like `pt-BR` are not clipped.
        columns.language = widest(|track| {
            track
                .stream()
                .map_or(0, |stream| display_width(stream.language()))
        })
        .saturating_add(BAR)
        .clamp(MINIMUM_LANGUAGE, MAXIMUM_LANGUAGE);

        // Measure only stream rows; non-stream rows spill their type word into the empty codec cell.
        let in_the_table = |track: &crate::model::Track| !track.is_tags_row();
        columns.kind = state
            .tracks
            .iter()
            .filter(|track| in_the_table(track) && track.is_stream())
            .map(|track| display_width(&track.kind_cell()).min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0)
            .max(3)
            .min(self.columns.kind);

        // Measure only per-track tag rows; reserve 1 cell when `entries` is missing (unreadable),
        // and hide the column (width 0) when no stream track carries a tags row.
        let counted = state
            .tracks
            .iter()
            .filter(|track| track.kind == "tags")
            .map(|track| {
                track
                    .entries()
                    .map_or(1, |entries| entries.to_string().len().min(u16::MAX as usize) as u16)
            })
            .max()
            .unwrap_or(0);

        columns.tags = match counted {
            0 => 0,
            counted => counted.max(MINIMUM_TAGS).min(self.columns.tags),
        };

        // Measure detail only for rows drawn in the upper track table (tags rows appear in the stacked tags table).
        columns.detail = state
            .tracks
            .iter()
            .filter(|track| in_the_table(track))
            .map(|track| display_width(&state.detail_of(track)).min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0)
            .min(self.columns.detail);

        Self {
            columns,
            ..self.clone()
        }
    }

    /// Columns that fit in `width`, in display order (`Name` is always last).
    pub fn columns_for(&self, width: u16) -> Vec<(Column, u16)> {
        columns_for_width(&self.columns, width)
    }
}

const MINIMUM_LANGUAGE: u16 = 4 + BAR;
const MINIMUM_TAGS: u16 = 3;
const MAXIMUM_LANGUAGE: u16 = LONGEST_TAG + BAR;
const LONGEST_TAG: u16 = 5;
const BAR: u16 = 1;

/// Blank columns inserted between adjacent table cells (`before` and `after`).
pub fn gap_between(before: Column, after: Column) -> u16 {
    if barred_after(before, after) {
        return 0;
    }

    if matches!((before, after), (Column::Copy, Column::Glyph)) {
        return 0;
    }

    if matches!(after, Column::Default) {
        return 1;
    }

    if after.carries_its_own_margins() && !before.is_editable() {
        0
    } else {
        1
    }
}

/// Whether `before` draws a vertical seam bar in its last cell before `after`.
pub fn barred_after(before: Column, after: Column) -> bool {
    matches!(
        (before, after),
        (Column::Default, Column::Forced)
            | (Column::Forced, Column::Language)
            | (Column::Language, Column::Name)
    )
}

/// Starting X offsets for each column in `shown`, relative to the table left edge.
pub fn starts_of(shown: &[(Column, u16)]) -> Vec<u16> {
    let mut starts = Vec::with_capacity(shown.len());
    let mut at = 0;

    for (index, (column, width)) in shown.iter().enumerate() {
        if let Some((before, _)) = index.checked_sub(1).map(|previous| shown[previous]) {
            at += gap_between(before, *column);
        }

        starts.push(at);
        at += width;
    }

    starts
}

fn width_of(columns: &Columns, column: Column) -> u16 {
    match column {
        Column::Grip => columns.grip,
        Column::Copy => columns.copy,
        Column::Glyph => columns.glyph,
        Column::Kind => columns.kind,
        Column::Codec => columns.codec,
        Column::Language => columns.language,
        Column::Default => columns.default_flag,
        Column::Forced => columns.forced_flag,
        Column::Enabled => columns.enabled_flag,
        Column::Detail => columns.detail,
        Column::Tags => columns.tags,
        Column::Size => columns.size,
        Column::Name => columns.name,
    }
}

const DISPLAY_ORDER: [Column; 11] = [
    Column::Grip,
    Column::Copy,
    Column::Glyph,
    Column::Kind,
    Column::Codec,
    Column::Detail,
    Column::Size,
    Column::Tags,
    Column::Default,
    Column::Forced,
    Column::Language,
];

fn fixed_total_for(columns: &Columns, shown: &[Column]) -> u16 {
    let result: Vec<(Column, u16)> = DISPLAY_ORDER
        .iter()
        .filter(|column| shown.contains(column))
        .map(|column| (*column, width_of(columns, *column)))
        .collect();

    starts_of(&result).last().copied().unwrap_or(0)
        + result.last().map_or(0, |(_, width)| *width)
        + result
            .last()
            .map_or(0, |(column, _)| gap_between(*column, Column::Name))
}

pub fn columns_for_width(columns: &Columns, width: u16) -> Vec<(Column, u16)> {
    const NAME_MINIMUM: u16 = 6;

    let mut shown = vec![
        Column::Grip,
        Column::Copy,
        Column::Glyph,
        Column::Kind,
        Column::Default,
        Column::Forced,
        Column::Language,
    ];

    // Add optional columns in reverse drop order; stop at the first that does not fit so priority stays strict.
    for candidate in COLUMN_DROP_ORDER.iter().rev() {
        if width_of(columns, *candidate) == 0 {
            continue;
        }

        let mut candidate_shown = shown.clone();
        candidate_shown.push(*candidate);
        let needed = fixed_total_for(columns, &candidate_shown) + NAME_MINIMUM;
        if needed > width {
            break;
        }

        shown.push(*candidate);
    }

    let mut result: Vec<(Column, u16)> = DISPLAY_ORDER
        .iter()
        .filter(|column| shown.contains(column))
        .map(|column| (*column, width_of(columns, *column)))
        .collect();

    let fixed_total: u16 = starts_of(&result).last().copied().unwrap_or(0)
        + result.last().map_or(0, |(_, width)| *width)
        + result
            .last()
            .map_or(0, |(column, _)| gap_between(*column, Column::Name));
    let name_width = if columns.name > 0 {
        columns.name
    } else {
        width.saturating_sub(fixed_total).max(NAME_MINIMUM)
    };
    result.push((Column::Name, name_width));

    result
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            files_height: 5,
            editor_width: 31,
            editor_height: 9,
            log_height: 0,
            tracks_header: HeaderStyle::Rule,
            header: HeaderStyle::Underline,
            gutter: 0,
            columns: Columns::default(),
        }
    }
}

/// Rectangles a frame is drawn into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panes {
    pub files: Option<Rect>,
    pub tracks: Rect,
    pub editor: Option<Rect>,
    pub log: Option<Rect>,
    pub status: Rect,
}

impl Layout {
    /// Divides `area` into panes, preserving the status bar and at least 1 visible track row.
    pub fn split(&self, area: Rect) -> Panes {
        let minimum_tracks_height: u16 = 2 + self.tracks_header.height() + 1;
        let status_height = if area.height >= 12 { 2 } else { 1 };

        let (body, status) = if area.height > status_height {
            let rows = RatatuiLayout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(0), Constraint::Length(status_height)])
                .split(area);
            (rows[0], rows[1])
        } else {
            (Rect { height: 0, ..area }, area)
        };

        let mut remaining = body;

        const MINIMUM_LOG_HEIGHT: u16 = 3;
        let keep =
            minimum_tracks_height + self.with_gutter(self.log_height.min(MINIMUM_LOG_HEIGHT));
        let files = self.take_from_top(&mut remaining, self.files_height, keep);
        let log_height = self.log_height.min(
            remaining
                .height
                .saturating_sub(minimum_tracks_height + self.gutter),
        );
        let log = if log_height >= MINIMUM_LOG_HEIGHT {
            self.take_from_bottom(&mut remaining, log_height, minimum_tracks_height)
        } else {
            None
        };

        let minimum_tracks_width = self.minimum_tracks_width();
        let (tracks, editor) = if remaining.width >= self.editor_width + minimum_tracks_width {
            let columns = RatatuiLayout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Min(0), Constraint::Length(self.editor_width)])
                .split(remaining);
            (columns[0], Some(columns[1]))
        } else {
            // Narrow terminal fallback: stack the editor below the track table.
            const MINIMUM_STACKED_EDITOR_HEIGHT: u16 = 3;
            let stacked = self
                .stacked_editor_height(remaining.height)
                .min(remaining.height.saturating_sub(minimum_tracks_height + self.gutter));
            let editor = if stacked >= MINIMUM_STACKED_EDITOR_HEIGHT {
                self.take_from_bottom(&mut remaining, stacked, minimum_tracks_height)
            } else {
                None
            };
            (remaining, editor)
        };

        Panes {
            files,
            tracks,
            editor,
            log,
            status,
        }
    }

    /// Caps a stacked bottom editor to at most half the vertical space shared with the track table.
    fn stacked_editor_height(&self, shared: u16) -> u16 {
        self.editor_height.min(shared / 2)
    }

    /// Narrowest track table width worth keeping beside a side-by-side editor.
    pub(crate) fn minimum_tracks_width(&self) -> u16 {
        const NAME_MINIMUM: u16 = 6;
        let mandatory_with_codec = [
            Column::Grip,
            Column::Copy,
            Column::Glyph,
            Column::Kind,
            Column::Codec,
            Column::Default,
            Column::Forced,
            Column::Language,
        ];
        fixed_total_for(&self.columns, &mandatory_with_codec) + NAME_MINIMUM + 2
    }

    fn take_from_top(&self, remaining: &mut Rect, height: u16, keep: u16) -> Option<Rect> {
        let height = self.with_gutter(height);
        if height == 0 || remaining.height < height + keep {
            return None;
        }

        let taken = Rect {
            height,
            ..*remaining
        };
        remaining.y += height;
        remaining.height -= height;
        Some(Rect {
            height: height - self.gutter,
            ..taken
        })
    }

    fn take_from_bottom(&self, remaining: &mut Rect, height: u16, keep: u16) -> Option<Rect> {
        let height = self.with_gutter(height);
        if height == 0 || remaining.height < height + keep {
            return None;
        }

        remaining.height -= height;
        Some(Rect {
            y: remaining.y + remaining.height + self.gutter,
            height: height - self.gutter,
            ..*remaining
        })
    }

    fn with_gutter(&self, height: u16) -> u16 {
        if height == 0 {
            0
        } else {
            height + self.gutter
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_column_respects_caps_below_three_cells() {
        let state = serde_json::from_str(r#"{"global":{},"tracks":[{"id":"t0","type":"audio"}]}"#)
            .expect("an audio track");
        let mut layout = Layout::default();
        assert_eq!(layout.fitted(&state).columns.kind, 5);
        assert_eq!(
            layout.fitted(&crate::model::State::default()).columns.kind,
            3
        );

        for cap in [0, 1, 2] {
            layout.columns.kind = cap;
            assert_eq!(layout.fitted(&state).columns.kind, cap);
        }
    }

    #[test]
    fn the_detail_column_is_sized_by_what_this_table_draws() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","properties":{"audio_channels":2}},
                          {"id":"t1","type":"tags","file":"f0","trackId":0,"entries":123456}]}"#,
        )
        .expect("a state");

        assert_eq!(state.detail_of(&state.tracks[0]), "stereo");
        assert_eq!(state.detail_of(&state.tracks[1]), "123456 entries");

        let fitted = Layout::default().fitted(&state);
        assert_eq!(
            fitted.columns.detail, 6,
            "sized for a row drawn in another table"
        );
    }

    #[test]
    fn a_tag_count_is_never_elided() {
        for (count, expected) in [
            (3u64, "3"),
            (42, "42"),
            (517, "517"),
            (4096, "\u{2317}"),
            (123456, "\u{2317}"),
        ] {
            let state: crate::model::State = serde_json::from_str(&format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                    "tracks":[{{"id":"t0","type":"audio","file":"f0","trackId":0,"codec":"AC-3",
                                "properties":{{"audio_channels":2}}}},
                              {{"id":"t1","type":"tags","file":"f0","trackId":0,"entries":{count}}}]}}"#
            ))
            .expect("a state");

            let layout = Layout::default();
            let text = crate::preview::render_to_text(&state, &layout.fitted(&state), 100, 14);
            let row = text
                .lines()
                .find(|line| line.contains("audio") && line.contains('\u{22ee}'))
                .expect("the audio row");

            assert!(
                row.contains(expected),
                "a count of {count} should read {expected:?}:\n{row}"
            );
            assert!(
                !row.contains('\u{2026}'),
                "a count of {count} was elided:\n{row}"
            );

            if expected.chars().count() < 3 {
                let padded = format!(" {expected} ");
                let leaning = format!(" {expected}");

                assert!(
                    row.contains(&padded) || row.contains(&leaning),
                    "a count of {count} is not centred in its column:\n{row}"
                );
            }
        }
    }

    #[test]
    fn a_flag_caption_sits_over_the_tick_it_names() {
        for width in [80u16, 100, 120, 140, 180] {
            let text = crate::preview::render_to_text(
                &crate::preview::sample_state(),
                &Layout::default(),
                width,
                24,
            );
            let lines: Vec<&str> = text.lines().collect();

            let Some(header) = lines.iter().find(|line| line.contains("def")) else {
                continue;
            };
            let row = lines
                .iter()
                .find(|line| line.contains("audio") && (line.contains("5.1 48k") || line.contains(" D ")))
                .expect("the audio row");

            let at = |text: &str, needle: &str| {
                text.chars()
                    .collect::<Vec<_>>()
                    .windows(needle.chars().count())
                    .position(|window| window.iter().collect::<String>() == needle)
            };

            let caption = at(header, "def").expect("a def caption");
            let tick = at(row, "D").expect("a default tick");

            assert!(
                (caption..caption + "def".len()).contains(&tick),
                "at {width} columns the default tick is not under its caption\n{header}\n{row}"
            );
        }
    }

    fn track(kind: &str, forced: bool) -> crate::model::Track {
        serde_json::from_str(&format!(
            r#"{{"id":"t0","type":"{kind}","copy":true,"enabled":true,"forced":{forced},"properties":{{}}}}"#
        ))
        .expect("the fixture should parse")
    }

    #[test]
    fn forced_is_offered_where_it_says_something() {
        assert!(
            Column::Forced.is_editable_for(&track("subtitles", false)),
            "subtitles are what it is for"
        );
        assert!(!Column::Forced.is_editable_for(&track("audio", false)));
        assert!(!Column::Forced.is_editable_for(&track("video", false)));

        assert!(
            Column::Forced.is_editable_for(&track("audio", true)),
            "a set flag must be clearable"
        );
        assert!(Column::Forced.is_editable_for(&track("video", true)));

        assert!(
            !Column::Forced.is_editable_for(&track("audio", false)),
            "a neighbour's flag is not this row's"
        );

        for column in [
            Column::Copy,
            Column::Language,
            Column::Default,
            Column::Name,
        ] {
            assert!(
                column.is_editable_for(&track("audio", false)),
                "{column:?} stopped being editable"
            );
        }

        assert!(Column::Copy.is_editable_for(&track("chapters", false)));
        assert!(!Column::Default.is_editable_for(&track("chapters", false)));
        assert!(
            !Column::Forced.is_editable_for(&track("chapters", true)),
            "a chapters row has no flags to clear"
        );
    }

    fn area(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn editable_columns_are_a_property_of_the_tui_row() {
        let stream: crate::model::Track =
            serde_json::from_str(r#"{"id":"t0","type":"audio"}"#).expect("a stream");
        let chapters: crate::model::Track =
            serde_json::from_str(r#"{"id":"t1","type":"chapters"}"#).expect("chapters");

        assert!(Column::Copy.is_editable_for(&stream));
        assert!(
            Column::Copy.is_editable_for(&chapters),
            "every row has the copy bit"
        );
        assert!(Column::Name.is_editable_for(&stream));
        assert!(
            !Column::Name.is_editable_for(&chapters),
            "chapters have no name to edit"
        );
        assert!(
            !Column::Kind.is_editable_for(&stream),
            "display columns remain inert"
        );
    }

    #[test]
    fn the_status_bar_always_gets_its_row() {
        for height in 2..40 {
            let panes = Layout::default().split(area(80, height));
            let wanted = if height >= 12 { 2 } else { 1 };

            assert_eq!(panes.status.height, wanted, "at height {height}");
        }
    }

    #[test]
    fn panes_do_not_overlap_and_stay_inside_the_area() {
        let full = area(120, 40);
        let panes = Layout::default().split(full);

        let mut rows = vec![];
        for pane in [panes.files, panes.editor, panes.log].into_iter().flatten() {
            rows.push(pane);
        }
        rows.push(panes.tracks);
        rows.push(panes.status);

        for pane in &rows {
            assert!(
                pane.y >= full.y && pane.bottom() <= full.bottom(),
                "{pane:?} escapes {full:?}"
            );
            assert!(
                pane.x >= full.x && pane.right() <= full.right(),
                "{pane:?} escapes {full:?}"
            );
        }

        let mut stacked: Vec<Rect> = rows
            .iter()
            .filter(|r| r.x == full.x && r.width == full.width)
            .copied()
            .collect();
        stacked.sort_by_key(|r| r.y);
        for pair in stacked.windows(2) {
            assert!(
                pair[0].bottom() <= pair[1].y,
                "{:?} overlaps {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn a_narrow_terminal_moves_the_editor_below_instead_of_squashing_it() {
        let layout = Layout {
            editor_width: 40,
            ..Layout::default()
        };

        let wide = layout.split(area(120, 30));
        let editor = wide
            .editor
            .expect("the editor should fit beside the tracks");
        assert_eq!(editor.width, 40, "a wide terminal keeps it on the right");
        assert!(editor.x > wide.tracks.x, "and to the right of the tracks");

        let narrow = layout.split(area(50, 30));
        let editor = narrow.editor.expect("the editor should still appear");
        assert_eq!(
            editor.width, narrow.tracks.width,
            "below, it takes the full width"
        );
        assert!(editor.y > narrow.tracks.y, "and sits under the tracks");
    }

    #[test]
    fn panes_are_dropped_rather_than_rendered_too_small_to_read() {
        let panes = Layout::default().split(area(80, 8));
        assert!(
            panes.tracks.height >= 3,
            "the tracks pane must stay usable: {:?}",
            panes.tracks
        );

        let tiny = Layout::default().split(area(80, 5));
        assert!(
            tiny.files.is_none(),
            "the file list should be dropped at 5 rows, got {:?}",
            tiny.files
        );
    }

    #[test]
    fn a_stacked_editor_never_takes_more_than_half() {
        let layout = Layout::default();

        for height in [15, 20, 30, 50] {
            let panes = layout.split(area(50, height));
            let editor = panes
                .editor
                .unwrap_or_else(|| panic!("the editor should appear at height {height}"));

            assert!(
                panes.tracks.height >= editor.height,
                "at {height} rows the table got {} and the editor {}",
                panes.tracks.height,
                editor.height
            );
        }
    }

    #[test]
    fn a_side_by_side_editor_takes_the_width_it_asked_for() {
        let panes = Layout {
            editor_width: 30,
            ..Layout::default()
        }
        .split(area(140, 30));
        assert_eq!(panes.editor.expect("should fit").width, 30);
    }

    #[test]
    fn zero_height_hides_a_pane() {
        let layout = Layout {
            files_height: 0,
            log_height: 0,
            ..Layout::default()
        };
        let panes = layout.split(area(80, 24));
        assert!(panes.files.is_none());
        assert!(panes.log.is_none());
    }

    #[test]
    fn a_gutter_costs_a_row_per_pane_but_does_not_move_the_status_bar() {
        let tight = Layout {
            gutter: 0,
            ..Layout::default()
        }
        .split(area(80, 24));
        let airy = Layout {
            gutter: 1,
            ..Layout::default()
        }
        .split(area(80, 24));

        assert_eq!(tight.status, airy.status, "the status bar is unaffected");
        assert!(
            airy.tracks.height < tight.tracks.height,
            "the gutter has to come from somewhere: {} vs {}",
            airy.tracks.height,
            tight.tracks.height
        );
    }

    #[test]
    fn the_name_column_survives_every_width() {
        let columns = Columns::default();

        for width in [30, 40, 50, 64, 80, 100, 200] {
            let shown = columns_for_width(&columns, width);
            let (last, name_width) = *shown.last().unwrap();

            assert_eq!(
                last,
                Column::Name,
                "the name column must come last at width {width}"
            );
            assert!(
                name_width >= 6,
                "the name column starved to {name_width} at width {width}"
            );
        }
    }

    #[test]
    fn the_identifying_columns_are_never_dropped() {
        for width in [20, 30, 45, 100] {
            let shown: Vec<Column> = columns_for_width(&Columns::default(), width)
                .into_iter()
                .map(|(c, _)| c)
                .collect();

            for essential in [
                Column::Copy,
                Column::Kind,
                Column::Language,
                Column::Default,
                Column::Name,
            ] {
                assert!(
                    shown.contains(&essential),
                    "{essential:?} dropped at width {width}"
                );
            }
        }
    }

    #[test]
    fn a_narrow_column_never_jumps_the_queue() {
        let columns = Columns::default();

        for width in 40..140 {
            let shown: Vec<Column> = columns_for_width(&columns, width)
                .into_iter()
                .map(|(c, _)| c)
                .collect();
            let optional: Vec<Column> = COLUMN_DROP_ORDER
                .iter()
                .rev()
                .copied()
                .filter(|column| shown.contains(column))
                .collect();

            let expected: Vec<Column> = COLUMN_DROP_ORDER
                .iter()
                .rev()
                .copied()
                .take(optional.len())
                .collect();
            assert_eq!(
                optional, expected,
                "at width {width} the optional columns skipped one"
            );
        }
    }

    #[test]
    fn the_language_column_follows_the_value() {
        let of = |language: &str| {
            let json = format!(
                r#"{{"tracks":[{{"id":"t0","type":"audio","codec":"AC-3","language":"{language}"}}],"files":[]}}"#
            );
            let state: crate::model::State = serde_json::from_str(&json).expect("a state");

            Layout::default().fitted(&state).columns.language
        };

        assert_eq!(of("en"), 4 + 1);
        assert_eq!(of("und"), 4 + 1);
        assert_eq!(of("en-NZ"), 5 + 1);
        assert_eq!(of("zh-Hans-CN"), 5 + 1);
    }

    #[test]
    fn the_columns_fill_the_width_exactly() {
        let columns = Columns::default();

        for width in 60u16..240 {
            let shown = columns_for_width(&columns, width);
            let starts = starts_of(&shown);
            let filled =
                starts.last().copied().unwrap_or(0) + shown.last().map_or(0, |(_, width)| *width);

            assert!(
                filled >= width || shown.last().is_some_and(|(_, name)| *name <= 6),
                "{width} columns leaves {} unused",
                width - filled
            );
            assert!(
                filled <= width || width < 70,
                "{width} columns overflows to {filled}"
            );
        }
    }

    #[test]
    fn a_wide_table_shows_everything_and_a_narrow_one_drops_in_order() {
        let columns = Columns::default();

        let wide: Vec<Column> = columns_for_width(&columns, 200)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert!(
            wide.contains(&Column::Codec)
                && wide.contains(&Column::Detail)
                && wide.contains(&Column::Size)
        );
        assert!(
            !wide.contains(&Column::Enabled),
            "enabled is hidden for now, at any width"
        );

        let narrowest = (30..200)
            .map(|width| (width, columns_for_width(&columns, width)))
            .find(|(_, shown)| shown.iter().any(|(column, _)| *column == Column::Codec))
            .map(|(width, _)| width)
            .expect("the codec column should fit at some width");

        let narrow: Vec<Column> = columns_for_width(&columns, narrowest)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert!(
            narrow.contains(&Column::Codec),
            "codec survives longest: {narrow:?}"
        );
        assert!(
            narrow.contains(&Column::Default),
            "the editable tick columns always fit: {narrow:?}"
        );
        assert!(
            narrow.contains(&Column::Forced),
            "the editable tick columns always fit: {narrow:?}"
        );
    }

    #[test]
    fn tags_column_does_not_carry_margins_and_has_gap_after_size() {
        assert!(!Column::Tags.carries_its_own_margins());
        assert_eq!(
            gap_between(Column::Size, Column::Tags),
            1,
            "size and 3-digit tag count must have a gap separating them"
        );
    }

    #[test]
    fn minimum_tracks_width_uses_display_order_gaps() {
        let layout = Layout::default();
        let expected = fixed_total_for(
            &layout.columns,
            &[
                Column::Grip,
                Column::Copy,
                Column::Glyph,
                Column::Kind,
                Column::Codec,
                Column::Default,
                Column::Forced,
                Column::Language,
            ],
        ) + 6 + 2;
        assert_eq!(layout.minimum_tracks_width(), expected);
    }

    #[test]
    fn splitting_is_pure() {
        let layout = Layout::default();
        assert_eq!(layout.split(area(100, 30)), layout.split(area(100, 30)));
    }

    #[test]
    fn short_terminals_keep_at_least_one_visible_track_row_before_optional_panes() {
        let layout = Layout::default();
        for (w, h) in [(100, 9), (70, 13), (100, 17)] {
            let mut l = layout.clone();
            if h == 17 {
                l.log_height = 12;
            }
            let panes = l.split(area(w, h));
            let visible_rows = panes
                .tracks
                .height
                .saturating_sub(2)
                .saturating_sub(l.tracks_header.height());
            assert!(
                visible_rows >= 1,
                "at {w}x{h}, tracks pane had 0 visible track rows (panes={panes:?})"
            );
        }
    }

    #[test]
    fn appended_streams_and_buttons_only_allow_copy_column() {
        let appended: crate::model::Track = serde_json::from_str(
            r#"{"id":"t1","type":"audio","file":"f1","appended":true,"copy":true,"language":"en"}"#,
        )
        .expect("appended audio");
        let buttons: crate::model::Track = serde_json::from_str(
            r#"{"id":"t2","type":"buttons","file":"f0","copy":true}"#,
        )
        .expect("buttons track");

        for track in [&appended, &buttons] {
            assert!(Column::Copy.is_editable_for(track));
            for col in [
                Column::Default,
                Column::Forced,
                Column::Enabled,
                Column::Language,
                Column::Name,
            ] {
                assert!(
                    !col.is_editable_for(track),
                    "{col:?} must not be editable for {:?}",
                    track.kind
                );
            }
        }
    }
}
