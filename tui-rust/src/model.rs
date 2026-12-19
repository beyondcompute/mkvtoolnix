//! Data model for `merge.state` snapshots and display formatting helpers.
//!
//! Pure data and formatting with no merge rules (those belong to `mkvtoolnix-core`).
//! Deserialisation ignores unknown fields so newer core versions do not break older frontends.

use serde::Deserialize;

/// One entry of the language vocabulary returned by `prefs.languages`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Language {
    pub tag: String,
    pub name: String,
    pub common: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Reversible {
    pub can: bool,
    /// Action label to reverse ("copy", "copying", "reorder"), shown beside the undo/redo key hint.
    pub label: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct State {
    #[serde(default)]
    pub global: Global,
    /// File IDs currently being scanned for per-track sizes by the core.
    #[serde(default)]
    pub measuring: Vec<String>,
    /// Whether a mux job is currently running in the core.
    #[serde(default)]
    pub muxing: bool,
    /// Whether a subtitle extraction is currently running in the core.
    #[serde(default)]
    pub extracting: bool,
    #[serde(default)]
    pub undo: Reversible,
    #[serde(default)]
    pub redo: Reversible,
    #[serde(default)]
    pub files: Vec<File>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Global {
    #[serde(default)]
    pub destination: String,
    #[serde(rename = "destinationExists", default)]
    pub destination_exists: bool,
    #[serde(rename = "existingDestination", default)]
    pub existing_destination: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub webm: bool,
    #[serde(rename = "effectiveWebm", default)]
    pub effective_webm: bool,
    #[serde(rename = "webmChapterWarning", default)]
    pub webm_chapter_warning: Option<String>,
    #[serde(default)]
    pub splitting: bool,
    #[serde(rename = "discardsFootage", default)]
    pub discards_footage: bool,
    /// External chapter file path overriding source file chapters, or empty when unset.
    #[serde(default)]
    pub chapters: String,
}

impl Global {
    /// True when the project outputs WebM, either explicitly or via destination extension.
    pub fn is_webm_output(&self) -> bool {
        self.effective_webm || self.webm
    }
}

/// Completeness of a source file on disk as reported by the core.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileCompleteness {
    Complete,
    Short,
    Sparse,
    Missing,
    #[default]
    #[serde(other)]
    Unknown,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize)]
pub struct File {
    pub id: String,
    #[serde(rename = "fileName", default)]
    pub file_name: String,
    #[serde(default)]
    pub container: String,
    #[serde(rename = "containerId", default)]
    pub container_id: String,
    #[serde(default)]
    pub appended: bool,
    #[serde(rename = "appendedTo", default)]
    pub appended_to: Option<String>,
    /// File size in bytes (`None` if missing from disk).
    #[serde(default)]
    pub size: Option<u64>,
    /// Completeness reported by the core: `"complete"`, `"short"`, `"sparse"`, `"missing"`, or `"unknown"`.
    #[serde(default)]
    pub completeness: FileCompleteness,
    #[serde(rename = "declaredSize", default)]
    pub declared_size: Option<u64>,
    #[serde(rename = "allocatedSize", default)]
    pub allocated_size: Option<u64>,
    /// True when the on-disk file's size or mtime changed since identification.
    #[serde(default)]
    pub stale: bool,
    #[serde(rename = "multiPart", default)]
    pub multi_part: bool,
    #[serde(default)]
    pub playlist: bool,
    #[serde(default)]
    pub properties: serde_json::Map<String, serde_json::Value>,
}

impl File {
    pub fn canonical_container(&self) -> &str {
        if self.container_id.is_empty() {
            self.container.as_str()
        } else {
            self.container_id.as_str()
        }
    }

    pub fn is_mpeg_ps(&self) -> bool {
        self.canonical_container()
            .eq_ignore_ascii_case("MPEG program stream")
    }

    pub fn is_mpeg_ts(&self) -> bool {
        self.canonical_container()
            .eq_ignore_ascii_case("MPEG transport stream")
    }

    pub fn requires_stream_identity(&self) -> bool {
        self.is_mpeg_ps() || self.is_mpeg_ts()
    }
}

impl State {
    /// Finds the stream track that a `"tags"` row describes (matched by `(file, track_id)`).
    pub fn tagged_track(&self, tags_row: &Track) -> Option<&Track> {
        if tags_row.kind != "tags" {
            return None;
        }

        let (file, id) = (tags_row.file.as_deref()?, tags_row.track_id()?);

        self.tracks.iter().find(|track| {
            track.file.as_deref() == Some(file)
                && track.track_id() == Some(id)
                && track.stream().is_some()
        })
    }

    /// Formats the detail column cell for `track` (used for both column width fitting and rendering).
    pub fn detail_of(&self, track: &Track) -> String {
        if let Some(owner) = self.tagged_track(track) {
            self.describe_track(owner)
        } else if track.entries().is_some() {
            track.entries_display()
        } else if track.is_chapters() && track.metadata_unread().is_some() {
            "unreadable".to_owned()
        } else {
            track.detail()
        }
    }

    /// Describes `track` unambiguously within its file, appending `#<track_id>` only when
    /// multiple stream tracks in the same file share the same base description.
    pub fn describe_track(&self, track: &Track) -> String {
        let base = track.describe();

        let ambiguous = self
            .tracks
            .iter()
            .filter(|other| {
                other.stream().is_some() && other.file == track.file && other.describe() == base
            })
            .count()
            > 1;

        match (ambiguous, track.track_id()) {
            (true, Some(id)) => format!("{base} #{id}"),
            _ => base,
        }
    }

    /// Looks up a track by its typed [`TrackIndex`] in `self.tracks`.
    pub fn track(&self, at: TrackIndex) -> Option<&Track> {
        self.tracks.get(at.0)
    }

    /// Finds the [`TrackIndex`] of a track by session `id`.
    pub fn position_of(&self, id: &str) -> Option<TrackIndex> {
        self.tracks
            .iter()
            .position(|track| track.id == id)
            .map(TrackIndex)
    }

    /// Classifies a track row into its [`RowKind`].
    pub fn classify<'a>(&'a self, track: &'a Track) -> RowKind<'a> {
        match track.kind.as_str() {
            "tags" => RowKind::TrackTags {
                owner: self.tagged_track(track),
            },
            "global-tags" => RowKind::GlobalTags,
            "chapters" => RowKind::Chapters,
            "attachment" => RowKind::Attachment,
            _ => RowKind::Stream,
        }
    }

    /// Inverse of [`State::tagged_track`]: finds the `"tags"` row associated with `track`.
    pub fn tags_row_for(&self, track: &Track) -> Option<&Track> {
        let (file, id) = (track.file.as_deref()?, track.track_id()?);

        self.tracks.iter().find(|row| {
            row.kind == "tags" && row.file.as_deref() == Some(file) && row.track_id() == Some(id)
        })
    }

    /// Returns the active `(name, value)` tag pairs for `row` (from an active override's
    /// `metadata_values` if present, empty if overridden but unreadable, or from the owning stream).
    pub fn tags_of(&self, row: &Track) -> Vec<(String, String)> {
        if let Some(values) = &row.metadata_values {
            return values.clone();
        }

        if row.is_overridden() {
            return Vec::new();
        }

        if let Some(tags_row) = self.tags_row_for(row) {
            if let Some(values) = &tags_row.metadata_values {
                return values.clone();
            }
            if tags_row.is_overridden() {
                return Vec::new();
            }
            return self.tagged_track(tags_row).unwrap_or(row).all_tags();
        }

        self.tagged_track(row).unwrap_or(row).all_tags()
    }

    /// Counts rows by category (`streams`, `chapters`, `attachments`, `tags`).
    pub fn census(&self) -> Census {
        let mut census = Census::default();

        for track in &self.tracks {
            match self.classify(track) {
                RowKind::Stream => census.streams += 1,
                RowKind::Chapters => census.chapters += 1,
                RowKind::Attachment => census.attachments += 1,
                RowKind::TrackTags { .. } | RowKind::GlobalTags => census.tags += 1,
            }
        }

        census
    }

    /// Estimates output size by summing `size_in_bytes()` across copied streams and attachments.
    ///
    /// Returns [`Projection::Unknown`] when `mkvtoolnix-core` reports `global.discardsFootage`
    /// (such as `parts` / `parts-frames` range cuts, `stop-after-video-ends`, or raw `--split`
    /// additional options), so the bar never displays an inflated `~` estimate or `≥` lower bound.
    pub fn projection(&self) -> Projection {
        if self.global.discards_footage {
            return Projection::Unknown;
        }

        let mut bytes = 0u64;
        let mut missing = 0usize;

        for track in self.tracks.iter().filter(|track| track.copy) {
            if !matches!(self.classify(track), RowKind::Stream | RowKind::Attachment) {
                continue;
            }

            if self
                .source_of(track)
                .is_some_and(|file| file.is_incomplete() || file.is_missing() || file.stale)
            {
                missing += 1;
                continue;
            }

            match track.size_in_bytes() {
                Some(size) => bytes = bytes.saturating_add(size),
                None => missing += 1,
            }
        }

        let Some(bytes) = std::num::NonZeroU64::new(bytes) else {
            return Projection::Unknown;
        };

        match std::num::NonZeroUsize::new(missing) {
            None => Projection::Whole { bytes },
            Some(missing) => Projection::Floor { bytes, missing },
        }
    }

    /// 1-based index of `track`'s source file when it is not the first file (`None` for file 1).
    pub fn file_number(&self, track: &Track) -> Option<usize> {
        let id = track.file.as_deref()?;
        let at = self.files.iter().position(|file| file.id == id)?;

        (at > 0).then_some(at + 1)
    }

    /// ID of the nearest top-level (non-appended) file above `file`.
    pub fn file_above(&self, file: &File) -> Option<String> {
        let at = self.files.iter().position(|other| other.id == file.id)?;

        self.files[..at]
            .iter()
            .rev()
            .find(|other| !other.appended)
            .map(|other| other.id.clone())
    }

    /// True if any file in `self.files` is appended to `file`.
    pub fn has_appended(&self, file: &File) -> bool {
        self.files
            .iter()
            .any(|other| other.appended_to.as_deref() == Some(file.id.as_str()))
    }

    /// Looks up the source [`File`] for `track`.
    pub fn source_of(&self, track: &Track) -> Option<&File> {
        let id = track.file.as_deref()?;
        self.files.iter().find(|file| file.id == id)
    }
}

/// Single-cell superscript mark for a 1-based file number (empty for 0 or 1, `²`..`⁹`, `⁺` for ≥10).
pub fn file_mark(number: usize) -> &'static str {
    match number {
        0 | 1 => "",
        _ => superscript(number),
    }
}

/// Single-cell superscript ordinal (`¹`..`⁹` for 1..=9, `⁺` for ≥10, empty for 0).
pub fn superscript(number: usize) -> &'static str {
    match number {
        1 => "\u{b9}",
        2 => "\u{b2}",
        3 => "\u{b3}",
        4 => "\u{2074}",
        5 => "\u{2075}",
        6 => "\u{2076}",
        7 => "\u{2077}",
        8 => "\u{2078}",
        9 => "\u{2079}",
        0 => "",
        _ => "\u{207a}",
    }
}

/// Typed index into `State::tracks`, distinct from visual table row indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrackIndex(pub usize);

/// Normalized audio codec family used to match a track against FFmpeg encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Opus,
    Flac,
    Aac,
    Mp3,
    Alac,
    Ac3,
    Eac3,
    Vorbis,
    Dts,
    TrueHd,
    Pcm,
}

/// Projected output size across all copied streams and attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    /// No copied streams/attachments have a known size.
    Unknown,
    /// Every copied stream and attachment reported a size.
    Whole { bytes: std::num::NonZeroU64 },
    /// Some copied streams/attachments lack a known size (`missing` counts how many).
    Floor {
        bytes: std::num::NonZeroU64,
        missing: std::num::NonZeroUsize,
    },
}

/// Counts of each row category in `State::tracks`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Census {
    pub streams: usize,
    pub chapters: usize,
    pub attachments: usize,
    pub tags: usize,
}

/// Classification of a row in `State::tracks`.
#[derive(Debug, Clone, Copy)]
pub enum RowKind<'a> {
    Stream,
    TrackTags {
        owner: Option<&'a Track>,
    },
    GlobalTags,
    Chapters,
    Attachment,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct Track {
    pub id: String,
    pub kind: String,
    pub copy: bool,
    pub file: Option<String>,
    pub properties: serde_json::Map<String, serde_json::Value>,
    pub settings: Settings,
    overridden: bool,
    replacement: String,
    metadata_values: Option<Vec<(String, String)>>,
    metadata_unread: Option<String>,
    what: What,
}

/// Broad compression class of an audio track used for re-encode warnings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioQuality {
    Lossy,
    Lossless,
    Unknown,
}

/// Kind-specific fields of a [`Track`], populated once during deserialisation.
#[derive(Debug, Clone, Default)]
enum What {
    Stream(Box<StreamFields>),
    Tags {
        track_id: Option<u64>,
        entries: Option<u64>,
    },
    Counted {
        entries: Option<u64>,
        path: Option<String>,
    },
    Attached {
        name: String,
        original_name: Option<String>,
        content_type: String,
        bytes: Option<u64>,
        path: Option<String>,
    },
    #[default]
    Other,
}

#[derive(Debug, Clone, Default)]
struct StreamFields {
    codec: String,
    language: String,
    name: String,
    enabled: bool,
    default: bool,
    forced: bool,
    appended: bool,
    appended_to: Option<String>,
    track_id: Option<u64>,
    measured_bytes: Option<u64>,
    measured_bitrate: Option<u64>,
    extractable_extension: Option<String>,
    timestamps: String,
}

/// Flat wire representation of a track row as sent by `mkvtoolnix-core`.
#[derive(Deserialize)]
struct Wire {
    id: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    codec: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "originalName", default)]
    original_name: Option<String>,
    #[serde(default)]
    copy: bool,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    default: bool,
    #[serde(default)]
    forced: bool,
    #[serde(default)]
    appended: bool,
    #[serde(rename = "appendedTo", default)]
    appended_to: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    entries: Option<u64>,
    #[serde(default)]
    overridden: bool,
    #[serde(default)]
    replacement: String,
    #[serde(rename = "metadataValues", default)]
    metadata_values: Option<Vec<WireMetadataValue>>,
    #[serde(rename = "metadataUnread", default)]
    metadata_unread: Option<String>,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(default)]
    path: Option<String>,
    #[serde(rename = "trackId", default)]
    track_id: Option<u64>,
    #[serde(rename = "measuredBytes", default)]
    measured_bytes: Option<u64>,
    #[serde(rename = "measuredBitrate", default)]
    measured_bitrate: Option<u64>,
    #[serde(rename = "extractableExtension", default)]
    extractable_extension: Option<String>,
    #[serde(default)]
    properties: serde_json::Map<String, serde_json::Value>,
    #[serde(rename = "hearingImpaired", default)]
    hearing_impaired: bool,
    #[serde(rename = "visualImpaired", default)]
    visual_impaired: bool,
    #[serde(rename = "textDescriptions", default)]
    text_descriptions: bool,
    #[serde(default)]
    original: bool,
    #[serde(default)]
    commentary: bool,
    #[serde(default)]
    compression: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    delay: String,
    #[serde(rename = "stretchBy", default)]
    stretch_by: String,
    #[serde(rename = "characterSet", default)]
    character_set: String,
    #[serde(rename = "defaultDuration", default)]
    default_duration: String,
    #[serde(default)]
    timestamps: String,
}

#[derive(Deserialize)]
struct WireMetadataValue {
    name: String,
    value: String,
}

/// Additional `merge.setTrack` properties kept on [`Track`] (some apply to non-stream
/// rows such as chapters as well as streams; applicability is governed by `merge.trackSchema`).
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub hearing_impaired: bool,
    pub visual_impaired: bool,
    pub text_descriptions: bool,
    pub original: bool,
    pub commentary: bool,
    pub compression: String,
    pub tags: String,
    pub delay: String,
    pub stretch_by: String,
    pub character_set: String,
    pub default_duration: String,
}

impl<'de> Deserialize<'de> for Track {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = Wire::deserialize(deserializer)?;

        let what = match wire.kind.as_str() {
            "video" | "audio" | "subtitles" | "buttons" => What::Stream(Box::new(StreamFields {
                codec: wire.codec,
                language: wire.language,
                name: wire.name,
                enabled: wire.enabled,
                default: wire.default,
                forced: wire.forced,
                appended: wire.appended,
                appended_to: wire.appended_to,
                track_id: wire.track_id,
                measured_bytes: wire.measured_bytes,
                measured_bitrate: wire.measured_bitrate,
                extractable_extension: wire.extractable_extension.filter(|ext| !ext.is_empty()),
                timestamps: wire.timestamps,
            })),
            "tags" => What::Tags {
                track_id: wire.track_id,
                entries: wire.entries,
            },
            "chapters" | "global-tags" => What::Counted {
                entries: wire.entries,
                path: wire.path,
            },
            "attachment" => What::Attached {
                name: wire.name,
                original_name: wire.original_name,
                content_type: wire.codec,
                bytes: wire.bytes,
                path: wire.path,
            },
            _ => What::Other,
        };

        let settings = Settings {
            hearing_impaired: wire.hearing_impaired,
            visual_impaired: wire.visual_impaired,
            text_descriptions: wire.text_descriptions,
            original: wire.original,
            commentary: wire.commentary,
            compression: wire.compression,
            tags: wire.tags,
            delay: wire.delay,
            stretch_by: wire.stretch_by,
            character_set: wire.character_set,
            default_duration: wire.default_duration,
        };

        Ok(Track {
            id: wire.id,
            kind: wire.kind,
            copy: wire.copy,
            file: wire.file,
            properties: wire.properties,
            settings,
            overridden: wire.overridden,
            replacement: wire.replacement,
            metadata_unread: wire.metadata_unread,
            metadata_values: wire.metadata_values.map(|values| {
                values
                    .into_iter()
                    .map(|value| (tag_label(&value.name.to_ascii_lowercase()), value.value))
                    .collect()
            }),
            what,
        })
    }
}

/// Borrowed view of stream-only fields on a [`Track`].
#[derive(Debug, Clone, Copy)]
pub struct Stream<'a>(&'a StreamFields);

impl<'a> Stream<'a> {
    pub fn codec(self) -> &'a str {
        &self.0.codec
    }

    pub fn appended_to(self) -> Option<&'a str> {
        self.0.appended_to.as_deref()
    }

    pub fn measured_bytes(self) -> Option<u64> {
        self.0.measured_bytes
    }

    pub fn measured_bitrate(self) -> Option<u64> {
        self.0.measured_bitrate
    }

    pub fn language(self) -> &'a str {
        &self.0.language
    }

    pub fn name(self) -> &'a str {
        &self.0.name
    }

    pub fn default(self) -> bool {
        self.0.default
    }

    pub fn forced(self) -> bool {
        self.0.forced
    }

    pub fn enabled(self) -> bool {
        self.0.enabled
    }

    pub fn appended(self) -> bool {
        self.0.appended
    }
}

impl File {
    pub fn base_name(&self) -> &str {
        self.file_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.file_name)
    }

    pub fn is_missing(&self) -> bool {
        self.completeness == FileCompleteness::Missing
    }

    pub fn is_incomplete(&self) -> bool {
        matches!(
            self.completeness,
            FileCompleteness::Short | FileCompleteness::Sparse
        )
    }

    /// Returns `(present_size, expected_size)` for the file size cell (`expected_size` is
    /// `Some` only when `completeness` is `Short` or `Sparse`).
    pub fn size_and_expected(&self) -> (String, Option<String>) {
        match self.completeness {
            FileCompleteness::Short => (self.human_size(), self.declared_size.map(human_bytes)),

            FileCompleteness::Sparse => match (self.allocated_size, self.size) {
                (Some(present), Some(whole)) => (human_bytes(present), Some(human_bytes(whole))),
                _ => (self.human_size(), None),
            },

            _ => (self.human_size(), None),
        }
    }

    /// Formatted file size, or empty string when the file is missing on disk.
    pub fn human_size(&self) -> String {
        match self.size {
            None => String::new(),
            Some(bytes) => human_bytes(bytes),
        }
    }
}

impl Track {
    pub fn is_cover_image(&self) -> bool {
        !self.generated_cover() && matches!(&self.what, What::Attached { content_type, .. }
            if matches!(content_type.as_str(), "image/jpeg" | "image/png"))
    }

    pub fn generated_cover(&self) -> bool {
        self.properties.get("generatedCover").and_then(serde_json::Value::as_bool) == Some(true)
    }

    /// Name restored by clearing an attachment's output name.
    pub fn attachment_original_name(&self) -> Option<&str> {
        match &self.what {
            What::Attached { original_name, .. } => original_name.as_deref(),
            _ => None,
        }
    }
    /// Fixed 3-column flag summary (`D` default, `F` forced, `!` disabled).
    pub fn flag_glyphs(&self) -> String {
        format!(
            "{}{}{}",
            if self.stream().is_some_and(|stream| stream.default()) {
                "D"
            } else {
                " "
            },
            if self.stream().is_some_and(|stream| stream.forced()) {
                "F"
            } else {
                " "
            },
            if self.stream().is_none_or(|stream| stream.enabled()) {
                " "
            } else {
                "!"
            },
        )
    }

    /// Comma-separated flag words for the properties pane (`"default, forced, disabled"`).
    pub fn flag_words(&self) -> String {
        let mut flags = Vec::new();
        if self.stream().is_some_and(|stream| stream.default()) {
            flags.push("default");
        }
        if self.stream().is_some_and(|stream| stream.forced()) {
            flags.push("forced");
        }
        if self.stream().is_some_and(|stream| !stream.enabled()) {
            flags.push("disabled");
        }
        flags.join(", ")
    }

    /// True only for known lossless audio codecs where Matroska's `BitDepth` reflects
    /// actual sample word length rather than a lossy decoder's float width.
    fn has_a_real_bit_depth(&self) -> bool {
        let Some(codec_id) = self
            .properties
            .get("codec_id")
            .and_then(serde_json::Value::as_str)
        else {
            return false;
        };

        codec_id.starts_with("A_PCM")
            || matches!(
                codec_id,
                "A_FLAC" | "A_ALAC" | "A_TRUEHD" | "A_MLP" | "A_TTA1" | "A_WAVPACK4"
            )
    }

    /// Classifies an audio track as lossy, lossless, or unknown from `codec_id`
    /// and its display name. Checks lossless cues before `A_DTS` / `dts` so
    /// DTS-HD Master Audio (which still carries `codec_id == "A_DTS"`) is not
    /// misclassified as lossy.
    pub fn audio_quality(&self) -> AudioQuality {
        let codec_id = self
            .properties
            .get("codec_id")
            .and_then(serde_json::Value::as_str);
        let lower = self.codec_display().to_ascii_lowercase();

        // Check lossy PCM/ADPCM names before matching substring "pcm" as lossless.
        if ["adpcm", "a-law", "alaw", "mu-law", "mulaw", "ulaw"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return AudioQuality::Lossy;
        }

        if self.has_a_real_bit_depth()
            || matches!(codec_id, Some("A_APE" | "A_MAC"))
            || [
                "master audio",
                "dts-hd ma",
                "lossless",
                "truehd",
                "mlp",
                "flac",
                "alac",
                "pcm",
                "wavpack",
                "monkey's audio",
                "monkeys audio",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return AudioQuality::Lossless;
        }

        if let Some(id) = codec_id
            && (id.starts_with("A_AAC")
                || id.starts_with("A_REAL/")
                || matches!(
                    id,
                    "A_OPUS"
                        | "A_VORBIS"
                        | "A_AC3"
                        | "A_EAC3"
                        | "A_DTS"
                        | "A_MP2"
                        | "A_MPEG/L1"
                        | "A_MPEG/L2"
                        | "A_MPEG/L3"
                        | "A_QUICKTIME/QDM2"
                        | "A_ATRAC/AT1"
                        | "mp4a"
                ))
        {
            return AudioQuality::Lossy;
        }

        if [
            "aac",
            "ac-3",
            "ac3",
            "e-ac-3",
            "eac3",
            "dolby digital",
            "opus",
            "vorbis",
            "mp3",
            "mp2",
            "mpeg audio",
            "dts",
            "wma",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            return AudioQuality::Lossy;
        }

        AudioQuality::Unknown
    }

    /// Normalizes a track's codec family from `codec_id` or its display string
    /// for matching against FFmpeg encoder names.
    pub fn audio_codec(&self) -> Option<AudioCodec> {
        let codec_id = self
            .properties
            .get("codec_id")
            .and_then(serde_json::Value::as_str);

        if let Some(id) = codec_id {
            if id.starts_with("A_AAC") || id == "mp4a" {
                return Some(AudioCodec::Aac);
            }
            if id.starts_with("A_PCM") {
                return Some(AudioCodec::Pcm);
            }
            match id {
                "A_OPUS" => return Some(AudioCodec::Opus),
                "A_FLAC" => return Some(AudioCodec::Flac),
                "A_MPEG/L3" => return Some(AudioCodec::Mp3),
                "A_ALAC" => return Some(AudioCodec::Alac),
                "A_AC3" => return Some(AudioCodec::Ac3),
                "A_EAC3" => return Some(AudioCodec::Eac3),
                "A_VORBIS" => return Some(AudioCodec::Vorbis),
                "A_DTS" => return Some(AudioCodec::Dts),
                "A_TRUEHD" | "A_MLP" => return Some(AudioCodec::TrueHd),
                _ => {}
            }
        }

        let lower = self.codec_display().to_ascii_lowercase();
        if lower.contains("e-ac-3")
            || lower.contains("eac3")
            || lower.contains("dolby digital plus")
        {
            Some(AudioCodec::Eac3)
        } else if lower.contains("ac-3")
            || lower.contains("ac3")
            || lower.contains("dolby digital")
        {
            Some(AudioCodec::Ac3)
        } else if lower.contains("truehd") || lower.contains("mlp") {
            Some(AudioCodec::TrueHd)
        } else if lower.contains("opus") {
            Some(AudioCodec::Opus)
        } else if lower.contains("flac") {
            Some(AudioCodec::Flac)
        } else if lower.contains("alac") {
            Some(AudioCodec::Alac)
        } else if lower.contains("mp3") {
            Some(AudioCodec::Mp3)
        } else if lower.contains("vorbis") {
            Some(AudioCodec::Vorbis)
        } else if lower.contains("dts") {
            Some(AudioCodec::Dts)
        } else if lower.contains("aac") {
            Some(AudioCodec::Aac)
        } else if lower.contains("pcm") {
            Some(AudioCodec::Pcm)
        } else {
            None
        }
    }

    /// Short description combining track kind with its name or language (or attachment filename).
    pub fn describe(&self) -> String {
        let mut parts = vec![self.kind.clone()];

        if let Some(stream) = self.stream() {
            if !stream.name().is_empty() {
                parts.push(stream.name().to_owned());
            } else if !stream.language().is_empty() && stream.language() != "und" {
                parts.push(stream.language().to_owned());
            }
        } else if let What::Attached { name, .. } = &self.what {
            parts.push(name.clone());
        } else if let Some(path) = self.chapters_path() {
            parts.push(path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned());
        }

        parts.join(" ")
    }

    /// Codec display string (empty for non-stream rows).
    pub fn codec_display(&self) -> String {
        self.stream()
            .map(|stream| stream.codec().to_owned())
            .unwrap_or_default()
    }

    /// Track name, attachment filename, or external chapters filename for the Name column.
    pub fn name_display(&self) -> String {
        match &self.what {
            What::Stream(stream) => stream.name.clone(),
            What::Attached { name, .. } => name.clone(),
            What::Counted {
                path: Some(path), ..
            } => path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned(),
            _ => String::new(),
        }
    }

    /// Formatted entry count (`"1 entry"` / `"N entries"`) for chapters and tags rows.
    pub fn entries_display(&self) -> String {
        match self.entries() {
            Some(1) => "1 entry".to_owned(),
            Some(count) => format!("{count} entries"),
            None => String::new(),
        }
    }

    /// Track or attachment size in bytes (from attachment length, `tag_number_of_bytes`, or `measured_bytes`).
    pub fn size_in_bytes(&self) -> Option<u64> {
        if let What::Attached { bytes, .. } = self.what {
            return bytes;
        }

        let stated = self
            .properties
            .get("tag_number_of_bytes")
            .and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            });

        stated.or_else(|| self.stream().and_then(|stream| stream.measured_bytes()))
    }

    /// Formatted size for display, or empty string when unknown.
    pub fn human_size(&self) -> String {
        self.size_in_bytes().map(human_bytes).unwrap_or_default()
    }

    /// Best known audio bitrate in bps from measured stream info or identification `tag_bps`.
    pub fn known_bitrate_bps(&self) -> Option<u64> {
        self.stream()
            .and_then(|stream| stream.measured_bitrate())
            .filter(|bps| *bps > 0)
            .or_else(|| {
                self.properties
                    .get("tag_bps")
                    .and_then(|value| match value {
                        serde_json::Value::Number(num) => num.as_u64(),
                        serde_json::Value::String(text) => text.trim().parse().ok(),
                        _ => None,
                    })
                    .filter(|bps| *bps > 0)
            })
    }

    /// Best known audio channel count from identification `audio_channels`.
    pub fn known_audio_channels(&self) -> Option<u16> {
        self.properties
            .get("audio_channels")
            .and_then(|value| match value {
                serde_json::Value::Number(num) => num.as_u64().and_then(|n| u16::try_from(n).ok()),
                serde_json::Value::String(text) => text.trim().parse().ok(),
                _ => None,
            })
            .filter(|ch| *ch > 0)
    }

    /// User-facing track tags from identification properties, excluding `_statistics_*`
    /// bookkeeping and facts already shown on dedicated rows (`bps`, `duration`, `number_of_bytes`, `number_of_frames`).
    pub fn tags(&self) -> Vec<(String, String)> {
        self.tags_filtered(true)
    }

    /// Reason why this row's metadata values could not be read, if reported by the core.
    pub fn metadata_unread(&self) -> Option<&str> {
        self.metadata_unread.as_deref()
    }

    /// All tags on this track, including statistics tags, so the list matches the entry count in the tags table.
    pub fn all_tags(&self) -> Vec<(String, String)> {
        self.tags_filtered(false)
    }

    fn tags_filtered(&self, hide_facts: bool) -> Vec<(String, String)> {
        const ALREADY_SHOWN: [&str; 4] = ["bps", "duration", "number_of_bytes", "number_of_frames"];

        let mut tags: Vec<(u8, String, String)> = self
            .properties
            .iter()
            .filter_map(|(key, value)| {
                let name = key.strip_prefix("tag_")?;

                if hide_facts && (name.starts_with('_') || ALREADY_SHOWN.contains(&name)) {
                    return None;
                }

                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };

                let text = if name == "duration" {
                    tidy_duration(&text)
                } else {
                    text
                };

                // Compute sort rank on raw `name` before `tag_label` strips leading `_`.
                let rank = if name == "duration" {
                    2
                } else if name.starts_with('_') || ALREADY_SHOWN.contains(&name) {
                    1
                } else {
                    0
                };

                Some((rank, tag_label(name), text))
            })
            .collect();

        // Sort user tags first, then statistics/facts, with duration last.
        tags.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        tags.into_iter().map(|(_, label, text)| (label, text)).collect()
    }

    /// Single-column glyph identifying the row kind.
    pub fn glyph(&self) -> &'static str {
        match self.kind.as_str() {
            "video" => "▣",
            "audio" => "♪",
            "subtitles" => "¶",
            "buttons" => "◉",
            "chapters" => "§",
            "tags" | "global-tags" => "⌗",
            "attachment" => "@",
            _ => " ",
        }
    }

    /// Formatted type cell for the track table, including the `  ↳` prefix for appended streams.
    pub fn kind_cell(&self) -> String {
        if self.stream().is_some_and(|stream| stream.appended()) {
            format!("  ↳{}", self.kind_label())
        } else {
            self.kind_label().to_owned()
        }
    }

    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "subtitles" => "subs",
            other => other,
        }
    }

    /// Entry count for chapters, tags, and global-tags rows (`None` for streams and attachments).
    pub fn entries(&self) -> Option<u64> {
        match self.what {
            What::Tags { entries, .. } => entries,
            What::Counted { entries, .. } => entries,
            What::Stream(_) | What::Attached { .. } | What::Other => None,
        }
    }

    /// Whether an edited metadata file currently overrides the embedded chapters/tags row.
    pub fn is_overridden(&self) -> bool {
        self.overridden
    }

    /// Path to the active override file, or empty string when using embedded metadata.
    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    /// `mkvmerge`'s track ID within its source file (links `"tags"` rows to their owning stream).
    pub fn track_id(&self) -> Option<u64> {
        match &self.what {
            What::Stream(stream) => stream.track_id,
            What::Tags { track_id, .. } => *track_id,
            What::Counted { .. } | What::Attached { .. } | What::Other => None,
        }
    }

    /// Returns `Some(Stream)` if this row is a playable stream (`video`, `audio`, `subtitles`, `buttons`).
    pub fn stream(&self) -> Option<Stream<'_>> {
        match &self.what {
            What::Stream(fields) => Some(Stream(fields)),
            _ => None,
        }
    }

    pub fn is_stream(&self) -> bool {
        self.stream().is_some()
    }

    pub fn is_tags_row(&self) -> bool {
        matches!(self.kind.as_str(), "tags" | "global-tags")
    }

    pub fn is_attachment(&self) -> bool {
        self.kind == "attachment"
    }

    /// Disk path for an external attachment added from a file (`None` for embedded or generated attachments).
    pub fn attachment_path(&self) -> Option<&str> {
        match &self.what {
            What::Attached { path, .. } => path.as_deref(),
            _ => None,
        }
    }

    /// Whether this row is an external attachment backed by a file on disk (removable with `merge.removeAttachments`).
    pub fn is_external_attachment(&self) -> bool {
        self.attachment_path().is_some()
    }

    pub fn is_chapters(&self) -> bool {
        self.kind == "chapters"
    }

    /// Disk path for standalone external chapters (`global.chapters` without an embedded owner).
    pub fn chapters_path(&self) -> Option<&str> {
        match &self.what {
            What::Counted { path, .. } if self.is_chapters() => path.as_deref(),
            _ => None,
        }
    }

    /// Whether this row represents standalone external chapters backed by a file (`Ctrl+U` removes it).
    pub fn is_external_chapters(&self) -> bool {
        self.chapters_path().is_some()
    }

    /// Whether this track has an external per-packet timestamps file attached.
    pub fn has_custom_timestamps(&self) -> bool {
        matches!(&self.what, What::Stream(stream) if !stream.timestamps.trim().is_empty())
    }

    /// Whether this row participates in track ordering and can be dragged/reordered.
    pub fn has_a_place_in_the_order(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "video" | "audio" | "subtitles" | "buttons"
        )
    }

    /// File extension (`srt`, `ass`, `ssa`, `vtt`, `usf`) reported by `mkvtoolnix-core`
    /// when this row is an extractable text subtitle track; `None` otherwise.
    pub fn extractable_subtitle_extension(&self) -> Option<&str> {
        match &self.what {
            What::Stream(stream) => stream.extractable_extension.as_deref(),
            _ => None,
        }
    }

    /// Accepted output extensions for extracting this subtitle track.
    /// Non-Matroska `SubStationAlpha` tracks may contain either ASS or SSA.
    pub fn extractable_subtitle_extensions(&self) -> Vec<String> {
        let Some(ext) = self.extractable_subtitle_extension() else {
            return Vec::new();
        };
        let codec_id = self
            .properties
            .get("codec_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let is_mkv_ass = matches!(
            codec_id.trim().to_ascii_uppercase().as_str(),
            "S_TEXT/ASS" | "S_ASS"
        );
        if ext.eq_ignore_ascii_case("ass") && self.codec_display() == "SubStationAlpha" && !is_mkv_ass {
            vec!["ass".to_owned(), "ssa".to_owned()]
        } else {
            vec![ext.to_owned()]
        }
    }

    /// Suggested `<stem>.<lang>.<ext>` filename (omitting `.<lang>` when empty or `und`).
    pub fn default_subtitle_filename(&self, files: &[File], ext: &str) -> String {
        let stem = self
            .file
            .as_deref()
            .and_then(|file_id| files.iter().find(|file| file.id == file_id))
            .and_then(|file| std::path::Path::new(&file.file_name).file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("subtitle");
        let lang = self
            .stream()
            .map(|stream| stream.language().trim())
            .filter(|lang| !lang.is_empty() && !lang.eq_ignore_ascii_case("und"));
        match lang {
            Some(lang) => format!("{stem}.{lang}.{ext}"),
            None => format!("{stem}.{ext}"),
        }
    }

    /// Key-value technical facts for the Properties pane.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut facts = Vec::new();

        let text = |key: &str| {
            self.properties
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        let number = |key: &str| self.properties.get(key).and_then(serde_json::Value::as_u64);

        let stored = text("pixel_dimensions");
        if let Some(dimensions) = stored.clone() {
            facts.push(("Resolution", dimensions));
        }

        if let Some(dimensions) = text("display_dimensions")
            && Some(&dimensions) != stored.as_ref()
        {
            facts.push(("Displayed as", dimensions));
        }

        // Prefer SPS `video_bit_depth` over container `color_bits_per_channel`.
        if let Some(bits) = number("video_bit_depth").or_else(|| number("color_bits_per_channel")) {
            facts.push(("Bit depth", format!("{bits}-bit")));
        }

        for (key, label) in [
            ("color_space", "Colour space"),
            ("color_range", "Colour range"),
            ("color_transfer_characteristics", "Transfer"),
            ("color_primaries", "Primaries"),
            ("stereo_mode", "Stereoscopy"),
        ] {
            if let Some(value) = text(key) {
                facts.push((label, value));
            }
        }

        if let Some(channels) = number("audio_channels") {
            facts.push(("Channels", format!("{channels}")));
        }

        if let Some(rate) = number("audio_sampling_frequency") {
            facts.push(("Sample rate", format!("{} kHz", kilohertz(rate))));
        }

        if let Some(bits) = number("audio_bits_per_sample").filter(|_| self.has_a_real_bit_depth())
        {
            facts.push(("Bit depth", format!("{bits}-bit")));
        }

        if let Some(nanoseconds) = number("default_duration")
            && nanoseconds > 0
        {
            let fps = 1_000_000_000.0 / nanoseconds as f64;
            facts.push(("Frame rate", format!("{fps:.3} fps")));
        }

        if let Some(duration) = text("tag_duration") {
            facts.push(("Duration", tidy_duration(&duration)));
        }

        // Only report bitrate for audio/video streams (subtitle bitrates are not meaningful).
        let carries_a_bitrate = matches!(self.kind.as_str(), "audio" | "video");
        if carries_a_bitrate
            && let Some(bps) = text("tag_bps")
                .and_then(|v| v.parse::<u64>().ok())
                .or_else(|| self.stream().and_then(|stream| stream.measured_bitrate()))
        {
            facts.push(("Bitrate", human_bitrate(bps)));
        }

        if let Some(bytes) = self.size_in_bytes() {
            facts.push(("Stream size", human_bytes(bytes)));
        }

        if let Some(frames) = text("tag_number_of_frames").and_then(|v| v.parse::<u64>().ok()) {
            facts.push(("Frames", format!("{frames}")));
        }

        if let Some(codec) = text("codec_id") {
            facts.push(("Codec ID", codec));
        }

        if let Some(delay) = number("codec_delay") {
            facts.push(("Codec delay", format!("{delay} ns")));
        }

        facts
    }

    /// Compact stream summary for the table's detail column (or content type for attachments).
    pub fn detail(&self) -> String {
        if let What::Attached { content_type, .. } = &self.what {
            return content_type.clone();
        }

        let mut parts = Vec::new();

        if let Some(dimensions) = self
            .properties
            .get("pixel_dimensions")
            .and_then(|v| v.as_str())
        {
            parts.push(dimensions.to_owned());
        }

        if let Some(channels) = self
            .properties
            .get("audio_channels")
            .and_then(serde_json::Value::as_u64)
        {
            parts.push(match channels {
                1 => "mono".to_owned(),
                2 => "stereo".to_owned(),
                6 => "5.1".to_owned(),
                8 => "7.1".to_owned(),
                other => format!("{other}ch"),
            });
        }

        if let Some(rate) = self
            .properties
            .get("audio_sampling_frequency")
            .and_then(serde_json::Value::as_u64)
        {
            parts.push(format!("{}k", kilohertz(rate)));
        }

        let bits = self
            .properties
            .get("audio_bits_per_sample")
            .filter(|_| self.has_a_real_bit_depth())
            .or_else(|| self.properties.get("video_bit_depth"))
            .or_else(|| self.properties.get("color_bits_per_channel"))
            .and_then(serde_json::Value::as_u64);

        if let Some(bits) = bits {
            parts.push(format!("{bits}b"));
        }

        parts.join(" ")
    }
}

/// Strips trailing fractional zeros (and a trailing decimal point) from a duration string.
pub fn tidy_duration(raw: &str) -> String {
    let Some((clock, fraction)) = raw.split_once('.') else {
        return raw.to_owned();
    };

    match fraction.trim_end_matches('0') {
        "" => clock.to_owned(),
        kept => format!("{clock}.{kept}"),
    }
}

/// Formats a lowercased snake_case tag name as a sentence-case label, abbreviating
/// `statistics` -> `stats` and `number` -> `num`.
fn tag_label(name: &str) -> String {
    let spaced = name
        .trim_start_matches('_')
        .split('_')
        .map(|word| match word {
            "statistics" => "stats",
            "number" => "num",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" ");

    let mut characters = spaced.chars();

    match characters.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().chain(characters).collect(),
    }
}

/// Formats a sample rate in Hz as kHz without trailing `.0`.
pub fn kilohertz(hertz: u64) -> String {
    if hertz.is_multiple_of(1000) {
        return format!("{}", hertz / 1000);
    }

    format!("{:.3}", hertz as f64 / 1000.0)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Formats a byte count using base-1024 arithmetic with familiar `B`/`kB`/`MB`/`GB`/`TB`
/// labels to 3 significant figures (a deliberate choice over `KiB`/`MiB`/`GiB`).
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;

    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// Formats a bitrate in decimal `kb/s` (or `b/s` below 1000).
pub fn human_bitrate(bps: u64) -> String {
    if bps < 1000 {
        format!("{bps} b/s")
    } else {
        format!("{} kb/s", bps / 1000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track_from(json: &str) -> Track {
        serde_json::from_str(json).expect("the fixture should deserialise")
    }

    #[test]
    fn a_core_that_grows_a_field_does_not_take_the_front_end_with_it() {
        let grown = r#"{"global":{},"files":[],"tracks":[],
                        "undo":{"can":true,"label":"copying","steps":3},
                        "redo":{"can":false,"label":"","steps":0}}"#;

        let state: State =
            serde_json::from_str(grown).expect("a state with an unfamiliar field must still parse");
        assert!(state.undo.can, "and the fields we do know must survive it");
        assert_eq!(state.undo.label, "copying");

        let listed = r#"{"tag":"de","name":"German","common":true,"deprecated":false}"#;
        let language: Language =
            serde_json::from_str(listed).expect("a language with an unfamiliar field");
        assert_eq!(language.tag, "de");
    }

    #[test]
    fn a_state_from_the_core_deserialises() {
        let state: State = serde_json::from_str(
            r#"{
              "global": {"destination":"/tmp/out.mkv","title":"T","webm":false,"splitting":false},
              "files": [{"id":"f0","fileName":"/tmp/a.mkv","container":"Matroska","appended":false,
                         "size":1048576,"properties":{"duration":1000000000}}],
              "tracks": [{"id":"t0","type":"audio","codec":"AC-3","language":"en","name":"Main",
                          "copy":true,"enabled":true,"default":true,"forced":false,"appended":false,
                          "properties":{"audio_channels":6},
                          "somethingTheCoreAddedLater":42}]
            }"#,
        )
        .expect("should deserialise");

        assert_eq!(state.files[0].base_name(), "a.mkv");
        assert_eq!(state.files[0].human_size(), "1.00 MB");
        assert_eq!(state.tracks[0].detail(), "5.1");
    }

    #[test]
    fn a_chapters_row_reports_the_effective_replacement() {
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/media/Show.mkv"}],
                "tracks":[{"id":"c0","type":"chapters","file":"f0","entries":12,"copy":true}]}"#,
        )
        .expect("the fixture should parse");

        assert_eq!(
            state.detail_of(&state.tracks[0]),
            "12 entries",
            "an untouched row should show its count"
        );

        let replaced: State = serde_json::from_str(
            r#"{"global":{"chapters":"/tmp/mtx/f0.chapters.txt"},"files":[{"id":"f0","fileName":"/media/Show.mkv"}],
                "tracks":[{"id":"c0","type":"chapters","file":"f0","entries":3,"copy":true,
                           "overridden":true,"replacement":"/tmp/mtx/f0.chapters.txt"}]}"#,
        )
        .expect("the fixture should parse");

        assert_eq!(
            replaced.detail_of(&replaced.tracks[0]),
            "3 entries",
            "a replaced row should show the effective count"
        );
        assert!(replaced.tracks[0].is_overridden());
        assert_eq!(replaced.tracks[0].replacement(), "/tmp/mtx/f0.chapters.txt");
    }

    #[test]
    fn detail_distinguishes_tracks_a_codec_column_cannot() {
        let surround = track_from(
            r#"{"id":"t0","type":"audio","properties":{"audio_channels":6,"audio_sampling_frequency":48000}}"#,
        );
        let stereo = track_from(
            r#"{"id":"t1","type":"audio","properties":{"audio_channels":2,"audio_sampling_frequency":48000}}"#,
        );

        assert_eq!(surround.detail(), "5.1 48k");
        assert_eq!(stereo.detail(), "stereo 48k");
        assert_ne!(surround.detail(), stereo.detail(), "the whole point");
    }

    #[test]
    fn a_track_size_is_read_from_the_statistics_tags() {
        let numeric =
            track_from(r#"{"id":"t0","type":"audio","properties":{"tag_number_of_bytes":576000}}"#);
        assert_eq!(numeric.size_in_bytes(), Some(576_000));
        assert_eq!(numeric.human_size(), "562 kB");

        let textual = track_from(
            r#"{"id":"t0","type":"audio","properties":{"tag_number_of_bytes":"576000"}}"#,
        );
        assert_eq!(textual.size_in_bytes(), Some(576_000));
    }

    #[test]
    fn a_track_without_statistics_tags_reports_no_size() {
        let track = track_from(r#"{"id":"t0","type":"audio","properties":{"audio_channels":2}}"#);
        assert_eq!(track.size_in_bytes(), None);
        assert_eq!(track.human_size(), "");
    }

    #[test]
    fn projection_excludes_incomplete_missing_and_stale_sources() {
        for (completeness, stale) in [
            ("short", false),
            ("sparse", false),
            ("missing", false),
            ("complete", true),
        ] {
            let alone: State = serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "completeness": completeness, "stale": stale }],
                "tracks": [{
                    "id": "t0", "type": "video", "file": "f0", "copy": true,
                    "properties": { "tag_number_of_bytes": 1000 }
                }]
            }))
            .unwrap();
            assert_eq!(
                alone.projection(),
                Projection::Unknown,
                "completeness={completeness} stale={stale} alone must be Unknown"
            );

            let mixed: State = serde_json::from_value(serde_json::json!({
                "files": [
                    { "id": "f0", "completeness": "complete", "stale": false },
                    { "id": "f1", "completeness": completeness, "stale": stale }
                ],
                "tracks": [
                    {
                        "id": "t0", "type": "video", "file": "f0", "copy": true,
                        "properties": { "tag_number_of_bytes": 2048 }
                    },
                    {
                        "id": "t1", "type": "audio", "file": "f1", "copy": true,
                        "properties": { "tag_number_of_bytes": 4096 }
                    }
                ]
            }))
            .unwrap();
            assert_eq!(
                mixed.projection(),
                Projection::Floor {
                    bytes: std::num::NonZeroU64::new(2048).unwrap(),
                    missing: std::num::NonZeroUsize::new(1).unwrap(),
                },
                "completeness={completeness} stale={stale} mixed must Floor over healthy bytes only"
            );
        }
    }

    #[test]
    fn every_track_type_has_its_own_glyph() {
        let kinds = [
            "video",
            "audio",
            "subtitles",
            "buttons",
            "chapters",
            "tags",
            "attachment",
        ];
        let glyphs: Vec<&str> = kinds
            .iter()
            .map(|kind| track_from(&format!(r#"{{"id":"t0","type":"{kind}"}}"#)).glyph())
            .collect();

        for (index, glyph) in glyphs.iter().enumerate() {
            assert_ne!(*glyph, " ", "{} should have a glyph", kinds[index]);
            assert_eq!(
                glyphs.iter().filter(|other| *other == glyph).count(),
                1,
                "{glyph} is used twice"
            );
        }
    }

    #[test]
    fn a_duration_loses_only_its_trailing_zeros() {
        assert_eq!(
            tidy_duration("00:00:00.999998496"),
            "00:00:00.999998496",
            "no zeros to drop"
        );
        assert_eq!(tidy_duration("01:31:07.123456789"), "01:31:07.123456789");
        assert_eq!(tidy_duration("00:00:05.500000000"), "00:00:05.5");
        assert_eq!(
            tidy_duration("00:01:30.000000000"),
            "00:01:30",
            "an all-zero fraction goes entirely"
        );
    }

    #[test]
    fn a_duration_that_is_not_a_clock_is_left_alone() {
        assert_eq!(tidy_duration("unknown"), "unknown");
    }

    #[test]
    fn a_frame_rate_is_shown_rather_than_nanoseconds_per_frame() {
        let track =
            track_from(r#"{"id":"t0","type":"video","properties":{"default_duration":41708333}}"#);
        assert!(
            track
                .facts()
                .iter()
                .any(|(label, value)| *label == "Frame rate" && value.starts_with("23.976")),
            "got {:?}",
            track.facts()
        );
    }

    #[test]
    fn display_dimensions_are_skipped_when_they_match_the_stored_ones() {
        let square = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"1920x1080","display_dimensions":"1920x1080"}}"#,
        );
        assert!(!square
            .facts()
            .iter()
            .any(|(label, _)| *label == "Displayed as"));

        let anamorphic = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"720x576","display_dimensions":"1024x576"}}"#,
        );
        assert!(anamorphic
            .facts()
            .iter()
            .any(|(label, value)| *label == "Displayed as" && value == "1024x576"));
    }

    #[test]
    fn the_pane_lists_each_fact_on_its_own_row() {
        let track = track_from(
            r#"{"id":"t0","type":"audio","properties":{"audio_channels":6,"audio_sampling_frequency":48000,
                "audio_bits_per_sample":24,"codec_id":"A_FLAC","tag_bps":"4608000","tag_number_of_bytes":576000,"number":2}}"#,
        );

        let facts = track.facts();
        assert!(
            facts.contains(&("Bit depth", "24-bit".to_owned())),
            "got {facts:?}"
        );
        assert!(facts.contains(&("Channels", "6".to_owned())));
        assert!(facts.contains(&("Sample rate", "48 kHz".to_owned())));
        assert!(facts.contains(&("Bitrate", "4608 kb/s".to_owned())));
        assert!(facts.contains(&("Stream size", "562 kB".to_owned())));
    }

    #[test]
    fn a_subtitle_track_is_not_asked_about_its_bitrate() {
        let subtitles = track_from(
            r#"{"id":"t0","type":"subtitles","properties":{"tag_bps":"113","tag_number_of_bytes":"101825"}}"#,
        );
        let facts = subtitles.facts();
        assert!(
            !facts.iter().any(|(label, _)| *label == "Bitrate"),
            "got {facts:?}"
        );
        assert!(
            facts.iter().any(|(label, _)| *label == "Stream size"),
            "got {facts:?}"
        );

        let audio = track_from(r#"{"id":"t0","type":"audio","properties":{"tag_bps":"640"}}"#);
        assert!(
            audio.facts().contains(&("Bitrate", "640 b/s".to_owned())),
            "got {:?}",
            audio.facts()
        );
    }

    #[test]
    fn a_fact_the_file_does_not_report_is_simply_absent() {
        let lossy = track_from(r#"{"id":"t0","type":"audio","properties":{"audio_channels":2}}"#);
        assert!(!lossy.facts().iter().any(|(label, _)| *label == "Bit depth"));
    }

    #[test]
    fn a_video_bit_depth_from_the_sps_beats_the_containers() {
        let both = track_from(
            r#"{"id":"t0","type":"video","properties":{"video_bit_depth":10,"color_bits_per_channel":8}}"#,
        );
        assert!(
            both.facts().contains(&("Bit depth", "10-bit".to_owned())),
            "got {:?}",
            both.facts()
        );
        assert!(
            both.detail().contains("10b"),
            "the table should show it too: {}",
            both.detail()
        );

        let container_only =
            track_from(r#"{"id":"t0","type":"video","properties":{"color_bits_per_channel":8}}"#);
        assert!(container_only
            .facts()
            .contains(&("Bit depth", "8-bit".to_owned())));

        let neither = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"1920x1080"}}"#,
        );
        assert!(
            !neither
                .facts()
                .iter()
                .any(|(label, _)| *label == "Bit depth"),
            "absent, not assumed"
        );
    }

    #[test]
    fn a_lossy_codecs_bit_depth_is_not_reported() {
        let aac = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_AAC","audio_bits_per_sample":32,"audio_channels":2}}"#,
        );
        assert!(
            !aac.facts().iter().any(|(label, _)| *label == "Bit depth"),
            "got {:?}",
            aac.facts()
        );
        assert!(
            !aac.detail().contains("32b"),
            "nor in the table: {}",
            aac.detail()
        );

        let flac = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_FLAC","audio_bits_per_sample":24,"audio_channels":2}}"#,
        );
        assert!(
            flac.facts().contains(&("Bit depth", "24-bit".to_owned())),
            "got {:?}",
            flac.facts()
        );

        let pcm = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_PCM/INT/LIT","audio_bits_per_sample":16}}"#,
        );
        assert!(pcm.facts().contains(&("Bit depth", "16-bit".to_owned())));

        let odd = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_SOMETHING_NEW","audio_bits_per_sample":24}}"#,
        );
        assert!(!odd.facts().iter().any(|(label, _)| *label == "Bit depth"));

        let video = track_from(r#"{"id":"t0","type":"video","properties":{"video_bit_depth":10}}"#);
        assert!(video.facts().contains(&("Bit depth", "10-bit".to_owned())));
    }

    #[test]
    fn a_lossless_track_that_says_nothing_shows_nothing() {
        let quiet = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_FLAC","audio_channels":2}}"#,
        );
        assert!(!quiet.facts().iter().any(|(label, _)| *label == "Bit depth"));
    }

    #[test]
    fn bit_depth_shows_whenever_the_file_reports_it() {
        let master = track_from(
            r#"{"id":"t0","type":"audio","properties":{"audio_channels":2,"audio_bits_per_sample":24,"codec_id":"A_FLAC"}}"#,
        );
        assert_eq!(master.detail(), "stereo 24b");

        let ordinary = track_from(
            r#"{"id":"t0","type":"audio","properties":{"audio_channels":2,"audio_bits_per_sample":16,"codec_id":"A_FLAC"}}"#,
        );
        assert_eq!(ordinary.detail(), "stereo 16b");

        let hdr = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"3840x2160","color_bits_per_channel":10}}"#,
        );
        assert_eq!(hdr.detail(), "3840x2160 10b");

        let quiet = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"1920x1080"}}"#,
        );
        assert_eq!(quiet.detail(), "1920x1080");
    }

    #[test]
    fn video_detail_is_the_resolution() {
        let track = track_from(
            r#"{"id":"t0","type":"video","properties":{"pixel_dimensions":"1920x1080"}}"#,
        );
        assert_eq!(track.detail(), "1920x1080");
    }

    #[test]
    fn a_track_with_no_properties_has_no_detail() {
        assert_eq!(track_from(r#"{"id":"t0","type":"chapters"}"#).detail(), "");
    }

    #[test]
    fn an_unusual_sampling_rate_is_not_rounded_away() {
        let track = track_from(
            r#"{"id":"t0","type":"audio","properties":{"audio_sampling_frequency":44100}}"#,
        );
        assert_eq!(
            track.detail(),
            "44.1k",
            "44.1 kHz must not be rounded to 44k"
        );
    }

    #[test]
    fn flag_glyphs_hold_a_fixed_position_each() {
        assert_eq!(
            track_from(r#"{"id":"t0","type":"video","enabled":true}"#).flag_glyphs(),
            "   "
        );
        assert_eq!(
            track_from(r#"{"id":"t0","type":"video","default":true,"enabled":true}"#).flag_glyphs(),
            "D  "
        );
        assert_eq!(
            track_from(r#"{"id":"t0","type":"video","forced":true,"enabled":true}"#).flag_glyphs(),
            " F "
        );
        assert_eq!(
            track_from(r#"{"id":"t0","type":"video","default":true,"forced":true,"enabled":true}"#)
                .flag_glyphs(),
            "DF "
        );

        assert_eq!(
            track_from(r#"{"id":"t0","type":"video","enabled":false}"#).flag_glyphs(),
            "  !"
        );
    }

    #[test]
    fn glyphs_are_always_three_columns_so_the_column_never_needs_dropping() {
        for json in [
            r#"{"id":"t0"}"#,
            r#"{"id":"t0","type":"video","default":true,"forced":true,"enabled":false}"#,
            r#"{"id":"t0","type":"video","enabled":true}"#,
        ] {
            assert_eq!(
                track_from(json).flag_glyphs().chars().count(),
                3,
                "on {json}"
            );
        }
    }

    #[test]
    fn the_editor_gets_words_where_there_is_room() {
        let track = track_from(
            r#"{"id":"t0","type":"video","default":true,"forced":true,"enabled":false}"#,
        );
        assert_eq!(track.flag_words(), "default, forced, disabled");
    }

    #[test]
    fn a_missing_file_shows_no_size_rather_than_zero() {
        let file: File = serde_json::from_str(r#"{"id":"f0","fileName":"/gone.mkv"}"#).unwrap();
        assert_eq!(
            file.human_size(),
            "",
            "0 B would look like a real, empty file"
        );
    }

    #[test]
    fn sizes_use_familiar_units_even_though_the_maths_is_binary() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(
            human_bytes(1024),
            "1.00 kB",
            "1024 bytes, labelled kB on purpose"
        );
        assert_eq!(human_bytes(1536), "1.50 kB");
        assert_eq!(
            human_bytes(150 * 1024),
            "150 kB",
            "three digits need no decimal"
        );
        assert_eq!(human_bytes(4 * 1024 * 1024 * 1024), "4.00 GB");

        assert_eq!(human_bytes(1_073_741_824), "1.00 GB");
    }

    #[test]
    fn a_tag_label_is_ours_to_shorten() {
        assert_eq!(tag_label("number_of_bytes"), "Num of bytes");
        assert_eq!(tag_label("number_of_frames"), "Num of frames");
        assert_eq!(tag_label("_statistics_writing_app"), "Stats writing app");
        assert_eq!(tag_label("_statistics_tags"), "Stats tags");

        assert_eq!(tag_label("handler_name"), "Handler name");
        assert_eq!(tag_label("bps"), "Bps");
    }

    #[test]
    fn tags_are_the_files_own_metadata_minus_the_bookkeeping() {
        let track = track_from(
            r#"{"id":"t0","type":"audio","properties":{
                 "tag_title":"Surround 5.1","tag_encoder_settings":"aften -b 640",
                 "tag_bps":"640000","tag_number_of_bytes":"402653184","tag_duration":"00:01:00.0",
                 "tag_number_of_frames":"84375",
                 "tag__statistics_tags":"BPS DURATION","tag__statistics_writing_app":"mkvmerge v98.0",
                 "audio_channels":6}}"#,
        );

        assert_eq!(
            track.tags(),
            vec![
                ("Encoder settings".to_owned(), "aften -b 640".to_owned()),
                ("Title".to_owned(), "Surround 5.1".to_owned()),
            ],
            "only the tags a person wrote, sorted"
        );
    }

    #[test]
    fn tags_that_are_already_shown_as_fields_are_not_repeated() {
        let track = track_from(
            r#"{"id":"t0","type":"audio","properties":{"tag_number_of_bytes":"1024","tag_bps":"640000"}}"#,
        );
        assert!(track.tags().is_empty(), "got {:?}", track.tags());
        assert_eq!(
            track.human_size(),
            "1.00 kB",
            "but it is still shown as a size"
        );
    }

    #[test]
    fn a_track_without_tags_has_none_rather_than_an_empty_one() {
        let track = track_from(r#"{"id":"t0","type":"chapters","properties":{}}"#);
        assert!(track.tags().is_empty());
    }

    fn state_from(json: &str) -> State {
        serde_json::from_str(json).expect("the fixture should parse")
    }

    #[test]
    fn a_tags_row_finds_the_track_its_tags_are_about() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/multi.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"properties":{"tag_title":"Track one","tag_artist":"Someone"}},
                 {"id":"t1","type":"audio","file":"f0","trackId":1,"name":"Commentary","properties":{"tag_note":"only one"}},
                 {"id":"t2","type":"tags","file":"f0","trackId":0,"entries":2,"properties":{}},
                 {"id":"t3","type":"tags","file":"f0","trackId":1,"entries":1,"properties":{}}]}"#,
        );

        let first = state
            .tagged_track(&state.tracks[2])
            .expect("t2 should point at t0");
        assert_eq!(first.id, "t0");
        assert_eq!(
            first.tags().len(),
            2,
            "and its tags are where the values are"
        );

        let second = state
            .tagged_track(&state.tracks[3])
            .expect("t3 should point at t1");
        assert_eq!(second.id, "t1");
        assert_eq!(
            state.tags_of(&state.tracks[2]),
            vec![
                ("Artist".to_owned(), "Someone".to_owned()),
                ("Title".to_owned(), "Track one".to_owned()),
            ],
            "an embedded row borrows the source track's values"
        );

        assert!(state.tagged_track(&state.tracks[0]).is_none());

        let edited = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/multi.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"properties":{"tag_title":"Track one"}},
                 {"id":"t2","type":"tags","file":"f0","trackId":0,"entries":2,"copy":false,
                  "overridden":true,"replacement":"/x/edited.xml","metadataValues":[
                    {"name":"TITLE","value":"Edited title"},{"name":"ARTIST","value":"New artist"}]}]}"#,
        );
        assert_eq!(
            edited.tags_of(&edited.tracks[1]),
            vec![
                ("Title".to_owned(), "Edited title".to_owned()),
                ("Artist".to_owned(), "New artist".to_owned()),
            ],
            "an override must not show the source's stale values"
        );
    }

    #[test]
    fn the_table_shortens_only_the_type_that_needs_it() {
        let of = |kind: &str| {
            track_from(&format!(r#"{{"id":"t0","type":"{kind}"}}"#))
                .kind_label()
                .to_owned()
        };

        assert_eq!(of("subtitles"), "subs");
        for kind in [
            "video",
            "audio",
            "buttons",
            "chapters",
            "tags",
            "global-tags",
        ] {
            assert_eq!(of(kind), kind, "{kind} is left alone");
        }
    }

    #[test]
    fn a_file_and_its_tracks_add_up_on_screen() {
        assert_eq!(human_bytes(1_360_286_348), "1.27 GB");
        assert_eq!(human_bytes(1_238_400_947), "1.15 GB");
        assert_eq!(human_bytes(118_278_912), "113 MB");
        assert_eq!(human_bytes(15_500_000_000), "14.4 GB");
        assert_eq!(human_bytes(999), "999 B");
    }

    #[test]
    fn a_row_only_carries_what_its_kind_can_have() {
        let confused = track_from(
            r#"{"id":"x0","type":"tags","trackId":3,"entries":2,"codec":"AC-3","language":"en","default":true}"#,
        );

        assert!(
            confused.stream().is_none(),
            "a tags row is not a stream, whatever else was sent"
        );
        assert_eq!(confused.entries(), Some(2));
        assert_eq!(
            confused.track_id(),
            Some(3),
            "and it still names the track it is about"
        );
        assert_eq!(
            confused.flag_glyphs(),
            "   ",
            "flags it cannot have are shown as nothing"
        );

        let audio = track_from(
            r#"{"id":"t0","type":"audio","codec":"AC-3","language":"en","enabled":true,"entries":9}"#,
        );
        let stream = audio.stream().expect("audio is a stream");
        assert_eq!((stream.codec(), stream.language()), ("AC-3", "en"));
        assert_eq!(audio.entries(), None, "a stream has a codec, not a count");

        let future = track_from(r#"{"id":"z0","type":"holograms","entries":4}"#);
        assert_eq!(future.kind, "holograms");
        assert!(future.stream().is_none());
    }

    #[test]
    fn only_a_stream_answers_for_a_codec_or_a_language() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                 {"id":"t0","type":"audio","file":"f0","trackId":0,"codec":"AC-3","language":"en","properties":{}},
                 {"id":"c0","type":"chapters","file":"f0","entries":12,"properties":{}},
                 {"id":"g0","type":"global-tags","file":"f0","entries":4,"properties":{}},
                 {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":2,"properties":{}}]}"#,
        );

        let audio = state.tracks[0].stream().expect("audio is a stream");
        assert_eq!(audio.codec(), "AC-3");
        assert_eq!(audio.language(), "en");

        for track in &state.tracks[1..4] {
            assert!(track.stream().is_none(), "{} is not a stream", track.kind);
        }
    }

    #[test]
    fn a_file_shows_what_it_should_have_been_only_when_it_falls_short() {
        let file =
            |json: &str| -> File { serde_json::from_str(json).expect("the fixture should parse") };

        let short = file(
            r#"{"id":"f0","fileName":"/x/a.mkv","size":40000000,"declaredSize":1357923772,
                "allocatedSize":40001536,"completeness":"short"}"#,
        );
        assert_eq!(
            short.size_and_expected(),
            ("38.1 MB".to_owned(), Some("1.26 GB".to_owned()))
        );

        let sparse = file(
            r#"{"id":"f1","fileName":"/x/b.mkv","size":1357923772,"declaredSize":1357923772,
                "allocatedSize":40001536,"completeness":"sparse"}"#,
        );
        assert_eq!(
            sparse.size_and_expected(),
            ("38.1 MB".to_owned(), Some("1.26 GB".to_owned()))
        );

        for json in [
            r#"{"id":"f2","fileName":"/x/c.mkv","size":100,"declaredSize":100,"allocatedSize":4096,"completeness":"complete"}"#,
            r#"{"id":"f3","fileName":"/x/live.mkv","size":100,"allocatedSize":4096,"completeness":"unknown"}"#,
            r#"{"id":"f4","fileName":"/x/d.wav","size":100,"allocatedSize":4096,"completeness":"complete"}"#,
            r#"{"id":"f6","fileName":"/x/f.mkv","size":100}"#,
        ] {
            assert_eq!(
                file(json).size_and_expected().1,
                None,
                "nothing missing in {json}"
            );
        }

        let bare = file(r#"{"id":"f5","fileName":"/x/e.mkv","size":100,"completeness":"short"}"#);
        assert_eq!(bare.size_and_expected(), ("100 B".to_owned(), None));
    }

    #[test]
    fn every_kind_of_row_classifies_as_itself() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"properties":{}},
                 {"id":"c0","type":"chapters","file":"f0","entries":12,"properties":{}},
                 {"id":"g0","type":"global-tags","file":"f0","entries":4,"properties":{}},
                 {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":2,"properties":{}}]}"#,
        );

        assert!(matches!(state.classify(&state.tracks[0]), RowKind::Stream));
        assert!(
            matches!(state.classify(&state.tracks[1]), RowKind::Chapters),
            "a count does not make it tags"
        );
        assert!(matches!(
            state.classify(&state.tracks[2]),
            RowKind::GlobalTags
        ));

        let RowKind::TrackTags { owner } = state.classify(&state.tracks[3]) else {
            panic!("a tags row with a trackId is about that track");
        };
        assert_eq!(owner.expect("its owner").id, "t0");
    }

    #[test]
    fn a_row_from_the_first_file_is_the_row_with_no_mark() {
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[{"id":"f0"},{"id":"f1"},{"id":"f2"}],"tracks":[
                 {"id":"t0","type":"audio","file":"f0"},
                 {"id":"t1","type":"audio","file":"f1"},
                 {"id":"t2","type":"audio","file":"f2"},
                 {"id":"t3","type":"audio"}]}"#,
        )
        .expect("the fixture should parse");

        assert_eq!(state.file_number(&state.tracks[0]), None);
        assert_eq!(state.file_number(&state.tracks[1]), Some(2));
        assert_eq!(state.file_number(&state.tracks[2]), Some(3));
        assert_eq!(
            state.file_number(&state.tracks[3]),
            None,
            "a row with no file has nothing to point at"
        );

        for number in 1..=9 {
            assert_eq!(
                super::superscript(number).chars().count(),
                1,
                "{number} is not one character"
            );
        }

        assert_eq!(file_mark(10), file_mark(37));
        assert_eq!(file_mark(10).chars().count(), 1);
        assert_ne!(file_mark(10), file_mark(9));
        assert!(
            file_mark(1).is_empty(),
            "the first file has no mark to draw"
        );
    }

    #[test]
    fn the_census_counts_chapters_as_a_track_and_tags_as_tags() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"properties":{}},
                 {"id":"t1","type":"chapters","file":"f0","entries":12,"properties":{}},
                 {"id":"t2","type":"tags","file":"f0","trackId":0,"entries":2,"properties":{}},
                 {"id":"t3","type":"global-tags","file":"f0","entries":3,"properties":{}}]}"#,
        );

        let census = state.census();
        assert_eq!(census.streams, 1, "the video");
        assert_eq!(census.chapters, 1, "a count does not make it tags");
        assert_eq!(census.tags, 2, "track tags and global tags together");
    }

    #[test]
    fn global_tags_point_at_no_track_at_all() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"properties":{"tag_title":"Not these"}},
                 {"id":"t1","type":"global-tags","file":"f0","entries":3,"properties":{}}]}"#,
        );

        assert!(
            state.tagged_track(&state.tracks[1]).is_none(),
            "global tags belong to no track"
        );
    }

    #[test]
    fn a_track_is_named_by_number_only_when_words_do_not_separate_it() {
        let state = state_from(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                 {"id":"t0","type":"video","file":"f0","trackId":0,"language":"und","properties":{}},
                 {"id":"t1","type":"video","file":"f0","trackId":1,"language":"und","properties":{}},
                 {"id":"t2","type":"subtitles","file":"f0","trackId":2,"language":"pt","name":"Portuguese (Brazil)","properties":{}},
                 {"id":"t3","type":"subtitles","file":"f0","trackId":3,"language":"pt","name":"Portuguese (Europe)","properties":{}}]}"#,
        );

        assert_eq!(state.describe_track(&state.tracks[0]), "video #0");
        assert_eq!(state.describe_track(&state.tracks[1]), "video #1");

        assert_eq!(
            state.describe_track(&state.tracks[2]),
            "subtitles Portuguese (Brazil)"
        );
        assert_eq!(
            state.describe_track(&state.tracks[3]),
            "subtitles Portuguese (Europe)"
        );
    }

    #[test]
    fn a_sample_rate_reads_in_kilohertz() {
        assert_eq!(kilohertz(48_000), "48");
        assert_eq!(
            kilohertz(44_100),
            "44.1",
            "the commonest non-round rate there is"
        );
        assert_eq!(kilohertz(22_050), "22.05");
        assert_eq!(kilohertz(8_000), "8");
        assert_eq!(kilohertz(192_000), "192");
    }

    fn projected_from(rows: &[(&str, bool, Option<u64>)]) -> State {
        let tracks: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(index, (kind, copy, size))| {
                let (properties, bytes) = match (kind, size) {
                    (&"attachment", Some(bytes)) => ("{}".to_owned(), format!(r#","bytes":{bytes}"#)),
                    (_, Some(bytes)) => (format!(r#"{{"tag_number_of_bytes":"{bytes}"}}"#), String::new()),
                    (_, None) => ("{}".to_owned(), String::new()),
                };
                format!(r#"{{"id":"t{index}","type":"{kind}","copy":{copy},"properties":{properties}{bytes}}}"#)
            })
            .collect();

        serde_json::from_str(&format!(
            r#"{{"global":{{}},"files":[],"tracks":[{}]}}"#,
            tracks.join(",")
        ))
        .expect("the fixture should deserialise")
    }

    #[test]
    fn the_projection_counts_what_goes_in_and_says_what_it_could_not_count() {
        let whole = projected_from(&[
            ("video", true, Some(1_000_000_000)),
            ("audio", true, Some(100_000_000)),
            ("audio", false, Some(50_000_000)),
        ]);

        assert_eq!(
            whole.projection(),
            Projection::Whole {
                bytes: std::num::NonZeroU64::new(1_100_000_000).unwrap()
            },
            "an excluded track was counted, or a counted one was not"
        );

        let partial = projected_from(&[
            ("video", true, Some(1_000_000_000)),
            ("subtitles", true, None),
            ("subtitles", true, None),
        ]);

        assert_eq!(
            partial.projection(),
            Projection::Floor {
                bytes: std::num::NonZeroU64::new(1_000_000_000).unwrap(),
                missing: std::num::NonZeroUsize::new(2).unwrap(),
            }
        );
    }

    #[test]
    fn a_projection_of_nothing_is_not_a_projection_of_zero() {
        assert_eq!(projected_from(&[]).projection(), Projection::Unknown);
        assert_eq!(
            projected_from(&[("audio", false, Some(500))]).projection(),
            Projection::Unknown,
            "excluded"
        );
        assert_eq!(
            projected_from(&[("audio", true, None)]).projection(),
            Projection::Unknown,
            "unmeasured"
        );
    }

    #[test]
    fn an_attachment_is_counted_because_its_bytes_are_written() {
        let with_font = projected_from(&[
            ("audio", true, Some(960_000)),
            ("attachment", true, Some(3_000_000)),
        ]);

        assert_eq!(
            with_font.projection(),
            Projection::Whole {
                bytes: std::num::NonZeroU64::new(3_960_000).unwrap()
            },
            "the attachment's bytes are missing from the sum"
        );

        let dropped = projected_from(&[
            ("audio", true, Some(960_000)),
            ("attachment", false, Some(3_000_000)),
        ]);

        assert_eq!(
            dropped.projection(),
            Projection::Whole {
                bytes: std::num::NonZeroU64::new(960_000).unwrap()
            },
            "an excluded attachment was counted"
        );

        let silent = projected_from(&[("audio", true, Some(960_000)), ("attachment", true, None)]);

        assert_eq!(
            silent.projection(),
            Projection::Floor {
                bytes: std::num::NonZeroU64::new(960_000).unwrap(),
                missing: std::num::NonZeroUsize::new(1).unwrap(),
            },
            "an attachment of unknown size passed for one that adds nothing"
        );
    }

    #[test]
    fn the_rows_that_are_not_streams_are_not_sizes() {
        let state = projected_from(&[
            ("audio", true, Some(400_000)),
            ("chapters", true, Some(400_000)),
            ("tags", true, Some(400_000)),
            ("global-tags", true, Some(400_000)),
        ]);

        assert_eq!(
            state.projection(),
            Projection::Whole {
                bytes: std::num::NonZeroU64::new(400_000).unwrap()
            },
            "a row that is not a stream contributed, or made the sum a floor"
        );
    }

    proptest::proptest! {
        #[test]
        fn dropping_a_track_never_raises_the_estimate(
            rows in proptest::collection::vec(
                (
                    proptest::sample::select(vec!["video", "audio", "subtitles", "chapters", "tags", "attachment"]),
                    proptest::bool::ANY,
                    proptest::option::of(1u64..10_000_000_000),
                ),
                0..8,
            ),
            drop_at in 0usize..8,
        ) {
            let rows: Vec<(&str, bool, Option<u64>)> =
                rows.iter().map(|(kind, copy, size)| (*kind, *copy, *size)).collect();

            let bytes_of = |state: &State| match state.projection() {
                Projection::Unknown => 0,
                Projection::Whole { bytes } | Projection::Floor { bytes, .. } => bytes.get(),
            };

            let before = bytes_of(&projected_from(&rows));

            let mut fewer = rows.clone();
            if drop_at < fewer.len() {
                fewer[drop_at].1 = false;
            }

            proptest::prop_assert!(
                bytes_of(&projected_from(&fewer)) <= before,
                "excluding a track raised the estimate"
            );
        }

        #[test]
        fn a_whole_sum_means_every_included_stream_reported(
            rows in proptest::collection::vec(
                (
                    proptest::sample::select(vec!["video", "audio", "subtitles", "chapters", "tags", "attachment"]),
                    proptest::bool::ANY,
                    proptest::option::of(1u64..10_000_000_000),
                ),
                0..8,
            ),
        ) {
            let rows: Vec<(&str, bool, Option<u64>)> =
                rows.iter().map(|(kind, copy, size)| (*kind, *copy, *size)).collect();
            let state = projected_from(&rows);

            let unreported = rows
                .iter()
                .filter(|(kind, copy, size)| *copy && size.is_none() && *kind != "chapters" && *kind != "tags")
                .count();

            match state.projection() {
                Projection::Whole { .. } => proptest::prop_assert_eq!(unreported, 0),
                Projection::Floor { missing, .. } => proptest::prop_assert_eq!(missing.get(), unreported),
                Projection::Unknown => {}
            }
        }

        #[test]
        fn a_kilohertz_reading_is_never_left_untidy(hertz in 1u64..400_000) {
            let text = kilohertz(hertz);
            proptest::prop_assert!(!text.ends_with('0') || !text.contains('.'), "trailing zero: {text:?}");
            proptest::prop_assert!(!text.ends_with('.'), "bare decimal point: {text:?}");
            proptest::prop_assert!(!text.is_empty());
        }

        #[test]
        fn a_tidied_duration_is_a_prefix_of_the_original(
            hours in 0u32..99, minutes in 0u32..60, seconds in 0u32..60, nanoseconds in 0u32..1_000_000_000,
        ) {
            let raw = format!("{hours:02}:{minutes:02}:{seconds:02}.{nanoseconds:09}");
            let tidied = tidy_duration(&raw);

            proptest::prop_assert!(raw.starts_with(&tidied), "{tidied:?} is not a prefix of {raw:?}");
            proptest::prop_assert!(!tidied.contains('.') || !tidied.ends_with('0'), "a zero survived: {tidied:?}");
            proptest::prop_assert!(!tidied.ends_with('.'), "a bare decimal point: {tidied:?}");
        }
    }

    #[test]
    fn video_detail_reports_single_bit_depth_and_non_stream_flag_words_skip_disabled() {
        let video = track_from(
            r#"{"id":"v0","type":"video","properties":{"pixel_dimensions":"1920x1080","video_bit_depth":10,"color_bits_per_channel":8}}"#,
        );
        assert_eq!(video.detail(), "1920x1080 10b");

        let attachment = track_from(r#"{"id":"a0","type":"attachment","copy":true}"#);
        assert!(
            !attachment.flag_words().contains("disabled"),
            "non-stream rows must not report disabled: {:?}",
            attachment.flag_words()
        );
    }

    #[test]
    fn tags_of_stream_falls_back_to_associated_tags_row() {
        let state: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                {"id":"a0","type":"audio","file":"f0","trackId":1,"codec":"FLAC","copy":true,
                 "properties":{"tag_title":"Source Title"}},
                {"id":"x0","type":"tags","file":"f0","trackId":1,"entries":1,"copy":true,
                 "overridden":true,"replacement":"/x/edited.xml",
                 "metadataValues":[{"name":"TITLE","value":"Edited Title"}]}]}"#,
        )
        .expect("state");

        assert_eq!(
            state.tags_of(&state.tracks[0]),
            vec![("Title".to_owned(), "Edited Title".to_owned())]
        );
    }

    #[test]
    fn extractable_subtitle_extension_and_default_filename() {
        let state: State = serde_json::from_str(
            r#"{
                "files":[
                    {"id":"f0","fileName":"/movies/Show (2024).mkv","container":"Matroska"},
                    {"id":"f1","fileName":"/movies/sub.srt","container":"SRT subtitles"},
                    {"id":"f2","fileName":"/movies/Clip.mp4","container":"MP4/QuickTime"}
                ],
                "tracks":[
                    {"id":"s0","type":"subtitles","file":"f0","codec":"SubRip/SRT","language":"en","extractableExtension":"srt"},
                    {"id":"s1","type":"subtitles","file":"f0","codec":"SubStationAlpha","language":"und","extractableExtension":"ssa"},
                    {"id":"s2","type":"subtitles","file":"f0","codec":"HDMV PGS","language":"en"},
                    {"id":"s3","type":"subtitles","file":"f1","codec":"SubRip/SRT","language":"en","extractableExtension":""},
                    {"id":"s4","type":"subtitles","file":"f2","codec":"Timed Text","language":"ja","extractableExtension":"srt"}
                ]
            }"#,
        )
        .expect("state");

        assert_eq!(state.tracks[0].extractable_subtitle_extension(), Some("srt"));
        assert_eq!(state.tracks[0].default_subtitle_filename(&state.files, "srt"), "Show (2024).en.srt");

        assert_eq!(state.tracks[1].extractable_subtitle_extension(), Some("ssa"));
        assert_eq!(state.tracks[1].default_subtitle_filename(&state.files, "ssa"), "Show (2024).ssa");

        assert_eq!(state.tracks[2].extractable_subtitle_extension(), None);
        assert_eq!(state.tracks[3].extractable_subtitle_extension(), None);

        assert_eq!(state.tracks[4].extractable_subtitle_extension(), Some("srt"));
        assert_eq!(state.tracks[4].default_subtitle_filename(&state.files, "srt"), "Clip.ja.srt");
    }

    #[test]
    fn discarding_split_or_stop_modes_suppress_output_projection() {
        let base_json = |extra_global: &str, measured: bool| {
            let prop = if measured { r#"{"tag_number_of_bytes":"1920000"}"# } else { "{}" };
            format!(
                r#"{{"global":{{{extra_global}}},
                    "files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                    "tracks":[{{"id":"t0","type":"audio","file":"f0","copy":true,"properties":{prop}}}]}}"#
            )
        };

        for whole_global in [
            r#""splitting":false,"discardsFootage":false"#,
            r#""splitting":true,"discardsFootage":false"#,
        ] {
            let s: State = serde_json::from_str(&base_json(whole_global, true)).unwrap();
            assert!(
                matches!(s.projection(), Projection::Whole { .. }),
                "expected Whole projection for {whole_global}, got {:?}",
                s.projection()
            );
        }

        for measured in [true, false] {
            let s: State = serde_json::from_str(&base_json(r#""discardsFootage":true"#, measured)).unwrap();
            assert_eq!(
                s.projection(),
                Projection::Unknown,
                "discardsFootage=true (measured={measured}) must suppress projection"
            );
        }
    }

    #[test]
    fn audio_quality_distinguishes_dts_hd_ma_from_lossy_codecs() {
        let track_with = |codec: &str, codec_id: Option<&str>| -> Track {
            let mut props = std::collections::BTreeMap::new();
            if let Some(id) = codec_id {
                props.insert("codec_id".to_owned(), serde_json::json!(id));
            }
            let raw = serde_json::json!({
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "codec": codec,
                "properties": props,
            });
            serde_json::from_value(raw).expect("track")
        };

        assert_eq!(
            track_with("DTS-HD Master Audio", Some("A_DTS")).audio_quality(),
            AudioQuality::Lossless
        );
        assert_eq!(
            track_with("DTS-HD High Resolution Audio", Some("A_DTS")).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("DTS", Some("A_DTS")).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("FLAC", Some("A_FLAC")).audio_quality(),
            AudioQuality::Lossless
        );
        assert_eq!(
            track_with("TrueHD Atmos", Some("A_TRUEHD")).audio_quality(),
            AudioQuality::Lossless
        );
        assert_eq!(
            track_with("Opus", None).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("AAC", Some("A_AAC/MPEG4/LC")).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("Proprietary Audio", Some("A_FUTURE")).audio_quality(),
            AudioQuality::Unknown
        );
        assert_eq!(
            track_with("PCM A-law", None).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("PCM mu-law", None).audio_quality(),
            AudioQuality::Lossy
        );
        assert_eq!(
            track_with("ADPCM", None).audio_quality(),
            AudioQuality::Lossy
        );
    }

    #[test]
    fn audio_codec_identifies_matroska_ids_and_display_fallbacks() {
        let track_with = |codec: &str, codec_id: Option<&str>| -> Track {
            let mut props = std::collections::BTreeMap::new();
            if let Some(id) = codec_id {
                props.insert("codec_id".to_owned(), serde_json::json!(id));
            }
            let raw = serde_json::json!({
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "codec": codec,
                "properties": props,
            });
            serde_json::from_value(raw).expect("track")
        };

        assert_eq!(
            track_with("Opus", Some("A_OPUS")).audio_codec(),
            Some(AudioCodec::Opus)
        );
        assert_eq!(
            track_with("FLAC", Some("A_FLAC")).audio_codec(),
            Some(AudioCodec::Flac)
        );
        assert_eq!(
            track_with("AAC", Some("A_AAC/MPEG4/LC")).audio_codec(),
            Some(AudioCodec::Aac)
        );
        assert_eq!(
            track_with("MP3", Some("A_MPEG/L3")).audio_codec(),
            Some(AudioCodec::Mp3)
        );
        assert_eq!(
            track_with("ALAC", Some("A_ALAC")).audio_codec(),
            Some(AudioCodec::Alac)
        );
        assert_eq!(
            track_with("AC-3", Some("A_AC3")).audio_codec(),
            Some(AudioCodec::Ac3)
        );
        assert_eq!(
            track_with("E-AC-3", Some("A_EAC3")).audio_codec(),
            Some(AudioCodec::Eac3)
        );
        assert_eq!(
            track_with("Vorbis", Some("A_VORBIS")).audio_codec(),
            Some(AudioCodec::Vorbis)
        );
        assert_eq!(
            track_with("DTS-HD Master Audio", Some("A_DTS")).audio_codec(),
            Some(AudioCodec::Dts)
        );
        assert_eq!(
            track_with("TrueHD", Some("A_TRUEHD")).audio_codec(),
            Some(AudioCodec::TrueHd)
        );
        assert_eq!(
            track_with("PCM", Some("A_PCM/INT/LIT")).audio_codec(),
            Some(AudioCodec::Pcm)
        );

        // Display fallbacks (including distinguishing E-AC-3 from AC-3).
        assert_eq!(
            track_with("Dolby Digital Plus", None).audio_codec(),
            Some(AudioCodec::Eac3)
        );
        assert_eq!(
            track_with("Dolby Digital", None).audio_codec(),
            Some(AudioCodec::Ac3)
        );
        assert_eq!(
            track_with("E-AC-3", None).audio_codec(),
            Some(AudioCodec::Eac3)
        );
        assert_eq!(
            track_with("AC-3", None).audio_codec(),
            Some(AudioCodec::Ac3)
        );
        assert_eq!(track_with("Unknown Codec", None).audio_codec(), None);
    }
}
