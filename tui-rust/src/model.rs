//! The shape of what the core sends back.
//!
//! Plain data with no behaviour beyond formatting for display. In particular
//! there is nothing here that *decides* anything about a configuration — no
//! "can this track be copied", no "what should the destination be". Those are
//! merge rules and they live in the core; see the crate README.
//!
//! Deserialisation is permissive on purpose: unknown fields are ignored so that
//! a core which grows a field does not break an older front-end. The tests pin
//! the fields this crate actually reads.

use serde::Deserialize;

/// One entry of the language vocabulary, as `prefs.languages` answers it.
///
/// The tag is what would be stored, not the code the list is keyed by: the core
/// round-trips each through `language_c` on the way out, so choosing an entry
/// cannot make the cell say something other than what was offered.
/// Unknown fields ignored, as everything here is: `deny_unknown_fields` sat on
/// this struct and on `Reversible` against the rule at the top of this module, and
/// on `Reversible` it was one core release from taking the whole application down
/// -- `undo` is part of every `merge.state`, a field whose *value* fails to parse
/// fails the reply that contains it, and `#[serde(default)]` does not save it
/// because the key was present. Strictness belongs on the fields this crate needs
/// to be there, not on the ones it has never heard of.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Language {
    pub tag: String,
    pub name: String,
    /// One of the handful the core puts first. Marked, not sorted here -- the
    /// order it arrives in is the order it is shown.
    pub common: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Reversible {
    pub can: bool,
    /// What it would reverse: "copy", "copying", "reorder". Shown beside the
    /// key, so the hint says what the key does rather than that it exists.
    pub label: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct State {
    #[serde(default)]
    pub global: Global,
    /// Which files the core is scanning for per-track sizes, right now.
    ///
    /// The core's answer, not ours. The front-end used to keep this itself,
    /// learned from merge.measure's reply and forgotten on a merge.measured
    /// notification -- so a dropped notification left a spinner turning forever
    /// and the core had to promise to send one even when the scan failed. Now
    /// the next state anyone asks for is the correction.
    #[serde(default)]
    pub measuring: Vec<String>,
    /// Whether a mux is running. The core's answer, like `measuring`: a
    /// front-end that remembered what `merge.run` replied would show a progress
    /// bar for ever if the finishing notification were ever missed.
    #[serde(default)]
    pub muxing: bool,
    /// What can be taken back, and what putting it back would restore.
    ///
    /// The core's answer, like `measuring`. Counting our own edits would be a
    /// second copy of a fact only the core can be right about: it knows which
    /// edits changed anything, and an edit that changed nothing is not on the
    /// stack.
    #[serde(default)]
    pub undo: Reversible,
    #[serde(default)]
    pub redo: Reversible,
    #[serde(default)]
    pub files: Vec<File>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

// These structs mirror what the core sends. Completeness is the point -- a
// field is here because the protocol has it, not because a pane reads it yet --
// so unread fields are expected until the panes that want them exist.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Global {
    #[serde(default)]
    pub destination: String,
    /// Whether something is already there. The core's answer, like a source
    /// file's size: the front-end was given a path rather than resolving one,
    /// and stat-ing it here would be answering a question about a string.
    #[serde(rename = "destinationExists", default)]
    pub destination_exists: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub webm: bool,
    #[serde(default)]
    pub splitting: bool,
    /// A chapter file the output takes its chapters from, instead of the ones a
    /// source file carries. Empty when there is none.
    ///
    /// Reported by the core with every other global. It was one of ten that could
    /// be written and not read, which is how editing a file's chapters could set
    /// this and leave nothing on screen to say so.
    #[serde(default)]
    pub chapters: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize)]
pub struct File {
    pub id: String,
    #[serde(rename = "fileName", default)]
    pub file_name: String,
    #[serde(default)]
    pub container: String,
    #[serde(default)]
    pub appended: bool,
    /// Which file this one is appended to, when it is. The same pair a track
    /// carries, and both are needed: the flag says how to draw the row, and the
    /// parent says what an operation on it would reach -- removing a file removes
    /// everything appended to it.
    #[serde(rename = "appendedTo", default)]
    pub appended_to: Option<String>,
    /// Absent when the file is gone from disk, so this is an Option rather than
    /// a 0 that would render as a real size.
    #[serde(default)]
    pub size: Option<u64>,
    /// How much of the file is actually there, as the core reads it: "complete",
    /// "short", "sparse", or "unknown". A word rather than a number, so this
    /// reads as what it means.
    #[serde(default)]
    pub completeness: String,
    /// What the container says its length should be, when it says.
    #[serde(rename = "declaredSize", default)]
    pub declared_size: Option<u64>,
    /// How much of that length has blocks behind it.
    #[serde(rename = "allocatedSize", default)]
    pub allocated_size: Option<u64>,
    /// Whether the file on disk is still the one we identified.
    ///
    /// Everything else here -- the container, the size, and every track in the
    /// state -- came from the identification done when the file was added. The
    /// core compares the length and mtime it saw then against the file now, and
    /// stays quiet about a file that is merely still arriving, which has its own
    /// report in `completeness`.
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub properties: serde_json::Map<String, serde_json::Value>,
}

impl State {
    /// The track a tags row is about.
    ///
    /// A file can carry several tags rows -- one per track -- and they are
    /// otherwise identical: same file, same empty codec, same empty name. This
    /// is what tells them apart, and it is also where their contents are, since
    /// mkvmerge flattens a track's tags into that track's properties rather than
    /// reporting them with the row that counts them.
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

    /// A phrase naming a track unambiguously *within its file*.
    ///
    /// `Track::describe` alone is enough when a name or a language separates the
    /// tracks, which is the usual case -- "subtitles Portuguese (Brazil) (CC)"
    /// needs no help. Two unnamed tracks of one type in one language do not, and
    /// then mkvmerge's own id is added, which is the number you would pass to
    /// `--tags 0:file` and which the pane shows as "Track ID".
    ///
    /// Only when needed, because a number on every row would be noise on all the
    /// rows that were already clear.
    /// What the detail column says about a row.
    ///
    /// One function, because the width of that column is fitted to the widest
    /// of these and the renderer draws them: measuring one thing and drawing
    /// another is how a column comes to be exactly wrong.
    pub fn detail_of(&self, track: &Track) -> String {
        if let Some(owner) = self.tagged_track(track) {
            // Several tags rows can come from one file, one per track, so naming
            // the file separates nothing. What separates them is the track they
            // are about.
            self.describe_track(owner)
        } else if track.entries().is_some() {
            // What the row is: a count. The codec column carried it because the
            // table has one column per fact and mkvtoolnix does the same, but a
            // count is not a codec.
            track.entries_display()
        } else {
            track.detail()
        }
    }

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

    /// The track at a position in `tracks`.
    ///
    /// The only way to reach one by number. `state.tracks.get(n)` is still legal
    /// Rust, of course, but nothing outside this module does it -- so a row
    /// number cannot be spent as a track number without saying `TrackIndex`
    /// out loud, and saying it out loud is the review.
    pub fn track(&self, at: TrackIndex) -> Option<&Track> {
        self.tracks.get(at.0)
    }

    /// Where a track sits in `tracks`, by id.
    pub fn position_of(&self, id: &str) -> Option<TrackIndex> {
        self.tracks
            .iter()
            .position(|track| track.id == id)
            .map(TrackIndex)
    }

    /// What a row *is*, decided once.
    ///
    /// Every bug in this pane and this table came from deciding it again at each
    /// site, from `entries.is_some()` or a string compare: chapters were told
    /// about tags because they carry a count; the global-tags row was dropped
    /// from one arrangement and left out of "drop all tags" in another; a count
    /// was labelled Codec. Those sites match on this now, exhaustively, so the
    /// compiler answers "did you handle chapters?" instead of a reader.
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

    /// The tags row describing a track, if the file has one.
    ///
    /// The inverse of `tagged_track`. What it finds is one bit -- mkvmerge
    /// offers `--track-tags` and `--no-track-tags` and nothing finer -- plus a
    /// count, which is all a tags row ever carries.
    pub fn tags_row_for(&self, track: &Track) -> Option<&Track> {
        let (file, id) = (track.file.as_deref()?, track.track_id()?);

        self.tracks.iter().find(|row| {
            row.kind == "tags" && row.file.as_deref() == Some(file) && row.track_id() == Some(id)
        })
    }

    /// The tag values this row currently contributes.
    ///
    /// Identification flattens embedded track tags onto their owning stream,
    /// while an edited replacement is parsed by the core and attached to the
    /// tags row itself. This is the one place that storage difference is
    /// resolved, so every tags table and details pane follows the active source.
    pub fn tags_of(&self, row: &Track) -> Vec<(String, String)> {
        if let Some(values) = &row.metadata_values {
            return values.clone();
        }

        // A replacement that became unreadable must not make the source's tags
        // look active again. The core will reject the missing path at mux time;
        // showing no parsed values is the honest degraded state meanwhile.
        if row.is_overridden() {
            return Vec::new();
        }

        self.tagged_track(row).unwrap_or(row).all_tags()
    }

    /// How many of each kind of row the file holds.
    ///
    /// Four counts rather than two, because mkvmerge returns four lists --
    /// tracks, chapters, global tags, track tags -- and attachments are a fifth.
    /// Folding them into "tracks" made the word wrong by one already, and wrong
    /// by more with every kind that arrives.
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

    /// How big the output would be, as far as the state can say.
    ///
    /// The bytes of the streams that go in, and nothing else. What that leaves
    /// out is named rather than folded in, because it is exactly what someone
    /// comparing this with `ls -l` afterwards is looking at: writing a container
    /// costs something -- 3.1 MB on a 1.36 GB file, 0.24%, measured -- and
    /// chapters, tags and attachments report no size at all. So the file on disk
    /// is always a little larger than this, never smaller.
    ///
    /// Which rows go in is read from `copy`, never re-derived. That is the rule
    /// the whole crate is built on and it earns its keep here: excluding a track
    /// excludes what was appended to it, and that rule lives in the core -- an
    /// adopted state arrives with it already applied.
    pub fn projection(&self) -> Projection {
        let mut bytes = 0u64;
        let mut missing = 0usize;

        for track in self.tracks.iter().filter(|track| track.copy) {
            // Streams and attachments, by kind rather than by whether a size
            // turned up. `size_in_bytes` reads a property bag every row has, and
            // `tag_number_of_bytes` on anything but a stream would be some other
            // track's size: mkvmerge flattens a track's tags onto that track, so
            // a core that ever sent a tags row its subject's properties -- which
            // is what the properties pane already borrows -- would have this
            // adding the audio twice.
            //
            // An attachment counts because its bytes are written into the output
            // like a stream's, and it is if anything the surer of the two: a
            // stream is re-framed on the way in, an attachment is copied. Leaving
            // it out understated a file with a font pack by tens of megabytes --
            // and worse, silently, since a row skipped by kind is not a row whose
            // size is unknown, so the sum still wore `~`.
            if !matches!(self.classify(track), RowKind::Stream | RowKind::Attachment) {
                continue;
            }

            match track.size_in_bytes() {
                Some(size) => bytes = bytes.saturating_add(size),
                None => missing += 1,
            }
        }

        // Nothing included, or nothing included that says how big it is. Both
        // arrive here as a sum of zero and both mean the same thing on screen:
        // there is nothing to say. A `0 B` would read as a real, empty file --
        // the same trap `File::human_size` already avoids.
        let Some(bytes) = std::num::NonZeroU64::new(bytes) else {
            return Projection::Unknown;
        };

        match std::num::NonZeroUsize::new(missing) {
            None => Projection::Whole { bytes },
            Some(missing) => Projection::Floor { bytes, missing },
        }
    }

    /// Which file a row came from, counting from one, when it is not the first.
    ///
    /// `None` for the first file and for a row whose file the core did not name,
    /// which is what keeps the mark off the common case entirely: one file, or
    /// every row from the file at the top, and the table says nothing.
    ///
    /// A position rather than an id, because the mark is read against the files
    /// pane above it and that pane is a list. It moves when the list is
    /// reordered, which is correct: it names a place in the list, and the list is
    /// what it points at.
    pub fn file_number(&self, track: &Track) -> Option<usize> {
        let id = track.file.as_deref()?;
        let at = self.files.iter().position(|file| file.id == id)?;

        (at > 0).then_some(at + 1)
    }

    /// The nearest top-level file above this one -- what appending it would join.
    ///
    /// Top-level, because a relationship here has one level: appending onto an
    /// appended file is not something the core offers, and the parent is where a
    /// second one would land anyway.
    pub fn file_above(&self, file: &File) -> Option<String> {
        let at = self.files.iter().position(|other| other.id == file.id)?;

        self.files[..at]
            .iter()
            .rev()
            .find(|other| !other.appended)
            .map(|other| other.id.clone())
    }

    /// Whether anything is appended to this file.
    ///
    /// Asked of the parent ids rather than of the order of the list. The order does
    /// group children under their parent, and reading it that way would be an
    /// inference where the core is offering a fact -- and the fact decides whether
    /// an operation would take other files with it.
    pub fn has_appended(&self, file: &File) -> bool {
        self.files
            .iter()
            .any(|other| other.appended_to.as_deref() == Some(file.id.as_str()))
    }

    /// The file a track came from.
    pub fn source_of(&self, track: &Track) -> Option<&File> {
        let id = track.file.as_deref()?;
        self.files.iter().find(|file| file.id == id)
    }
}

/// Which file a row came from, as one character beside its type glyph.
///
/// Superscript digits rather than ordinary ones: an ordinary `2` in a table of
/// counts, channels and sample rates reads as data, and this is a reference --
/// small, high, and shaped like the footnote it is.
///
/// One cell, because it goes in the blank each list already has -- between the
/// glyph and the type word in the track table, and between the gutter and the
/// name in the files pane -- so it costs no column and moves nothing in either.
/// That is also why the tenth file and beyond share `⁺`: two digits would not
/// fit, and the
/// alternatives were worse -- a truncated number is a wrong number, and widening
/// every row for a case that arrives with twenty appended parts is paying for it
/// on every file that has two. The properties pane names the file exactly, which
/// is one keypress from the row.
pub fn file_mark(number: usize) -> &'static str {
    match number {
        // The first file carries no mark, so that a table drawn from one file
        // has none at all -- `file_number` never offers 1. This is where the two
        // uses of `superscript` differ: the open box counts its marks from one
        // and shows every one of them, because there the first is a position in
        // a set the reader is building rather than the default everything came
        // from.
        0 | 1 => "",
        _ => superscript(number),
    }
}

/// A small raised ordinal, in one cell.
///
/// Shared by the two places that number a list without spending a column on it:
/// which file a track came from, and the order files were marked in the open
/// box. The same shape means the same kind of thing in both -- a reference to a
/// position, not a value -- and the ceiling at nine is the same trade in both:
/// two digits do not fit in one cell.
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
        // Nothing to point at: `file_number` gives nothing for the first file,
        // whose rows carry no mark, nor for a row whose file the core did not
        // name. The open box counts from one and never asks for this.
        0 => "",
        _ => "\u{207a}",
    }
}

/// A position in `State::tracks`.
///
/// A newtype because the other position in this application -- a row of the
/// track pane, which `App::rows` produces -- is also a `usize`, and passing one
/// where the other belongs compiled. It cost three bugs: the cursor jumping on
/// every toggle, the properties pane describing a different track than the
/// highlighted row, and two tests quietly asserting against the wrong row. Each
/// was fixed where it was found; this is the fix that makes the next one a
/// compile error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrackIndex(pub usize);

/// What can be said about the size of the file that would be written.
///
/// Three cases rather than a `u64` and a flag beside it. A sum on its own cannot
/// say whether it covers everything that goes in, and that is the difference
/// between a figure worth reading and one that could be short by most of a video
/// track -- so the two are one value, and a renderer has to answer for both.
///
/// The zeroes are gone from the representation rather than checked for: a sum of
/// no bytes is not a size, and a floor with nothing missing is a whole sum. Both
/// were expressible and both would have rendered as something untrue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    /// Nothing goes in, or nothing that goes in says how big it is.
    Unknown,
    /// Every stream that goes in states or has been measured. Short of the file
    /// on disk only by what a container costs to write.
    Whole { bytes: std::num::NonZeroU64 },
    /// Some do not, so this is a floor and `missing` says how many streams
    /// contributed nothing to it.
    Floor {
        bytes: std::num::NonZeroU64,
        missing: std::num::NonZeroUsize,
    },
}

/// How many rows of each kind a file holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Census {
    /// Video, audio, subtitles, buttons -- the things the track table is about.
    pub streams: usize,
    pub chapters: usize,
    pub attachments: usize,
    /// Track tags and global tags together: both are one bit and both live in
    /// the same section.
    pub tags: usize,
}

/// What identification reported a row as.
///
/// mkvmerge sends four different things in one list -- streams, a chapters
/// entry, tags per track, tags for the segment -- and the JSON tells them apart
/// by a string. This is that string, read once, with the tags row's owner
/// already found because every caller that cares wanted it.
#[derive(Debug, Clone, Copy)]
pub enum RowKind<'a> {
    /// Something the file plays: video, audio, subtitles, buttons.
    Stream,
    /// Tags describing one track, whose contents live on that track.
    TrackTags {
        owner: Option<&'a Track>,
    },
    /// Tags describing the segment. No owner; the core reads their values from
    /// the source because identification reports only how many there are.
    GlobalTags,
    /// The file's chapters. Carries a count, and is not tags.
    Chapters,
    Attachment,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct Track {
    pub id: String,
    /// The word identification used: "video", "tags", "chapters". Kept as the
    /// word rather than folded into `what`, because it is what the glyph, the
    /// type column and `classify` are written against -- and because a core
    /// that grows a sixth kind should show it rather than be rejected.
    pub kind: String,
    pub copy: bool,
    /// The file this row came from. Chapters, tags and global tags carry no
    /// codec and no name, so two of them from two files are the same row twice
    /// -- this is the only thing that tells them apart.
    pub file: Option<String>,
    /// The identification output verbatim: pixel_dimensions, audio_channels,
    /// tag_* and so on. Sent raw by the core precisely so each front-end can
    /// format it to fit; see `detail()`. Every kind of row has one, empty for
    /// most of them.
    pub properties: serde_json::Map<String, serde_json::Value>,
    /// The eleven `merge.setTrack` writes that are not a stream's five. See
    /// [`Settings`] for why they are here and not behind `stream()`.
    pub settings: Settings,
    /// Whether an edited metadata file supersedes this embedded chapters/tags
    /// row. Deliberately separate from `copy`: the edit can be active, parked or
    /// explicitly restored, and toggling inclusion must not erase it.
    overridden: bool,
    /// The edited file currently supplying this row's contents.
    replacement: String,
    /// Parsed name/value pairs from an active tags replacement. `None` means
    /// use the source's identified properties; `Some(empty)` is an edited file
    /// that truly contains no string-valued tags.
    metadata_values: Option<Vec<(String, String)>>,
    /// Why this row's values could not be read, when the core could not read
    /// them.
    ///
    /// The count and the values come from different places: mkvmerge counts the
    /// tags of every container it understands, while the values are read back
    /// with a Matroska parser. So an MP4 reports a count and yields nothing, and
    /// without this the row cannot tell that from tags that are genuinely empty.
    metadata_unread: Option<String>,
    what: What,
}

/// What a row is, and what it therefore has.
///
/// The fields used to sit side by side on one struct, so "a tags row with a
/// codec and a language" was a value anyone could write and serde would happily
/// build from a core that sent one. Reading a codec off a chapters row returned
/// an empty string, which the table drew as a blank cell -- saying "this track
/// has no codec" where the truth is "this is not a track". Now the fields exist
/// only where they mean something.
#[derive(Debug, Clone, Default)]
enum What {
    /// Something the file plays.
    Stream(Box<StreamFields>),
    /// Tags describing one track, named by mkvmerge's id for that track.
    Tags { track_id: Option<u64>, entries: u64 },
    /// Chapters, or tags describing the segment: a count and nothing else.
    Counted { entries: u64 },
    /// A file carried inside a source file: a font, cover art. Not a stream --
    /// it has no language, no duration and no place in the track order -- but
    /// unlike chapters and tags it has a size, and that size goes into the
    /// output whole.
    ///
    /// `Option` on the bytes, because an older core sends none at all, and the
    /// difference between "nothing to add" and "a number nobody told us" is the
    /// difference between `~` and `≥` on the projected size.
    ///
    /// The name and the content type are what identify the row -- `subs.ttf`,
    /// `font/ttf`. Without them an attachment is an anonymous few megabytes in a
    /// list, which is what it was on the first pass through this.
    Attached {
        name: String,
        content_type: String,
        bytes: Option<u64>,
    },
    /// A kind this front-end does not know. Deliberately not an error: a core
    /// that grows a kind should leave an older front-end showing a row it
    /// cannot detail, rather than refusing to start.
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
    /// mkvmerge's id for this track within its file -- not `id`, which
    /// identifies an object in this session.
    track_id: Option<u64>,
    /// What a scan of the file found, when one has run. Kept apart from the
    /// tag_* properties, which are what the file says about itself: these are
    /// what reading it showed, and a front-end that could not tell them apart
    /// could not explain where a number came from.
    measured_bytes: Option<u64>,
    measured_bitrate: Option<u64>,
}

/// The wire shape, flat as the core sends it.
///
/// Deserialising through this rather than by hand: serde fills in a flat struct,
/// and one `match` on the type sorts the fields into the variant that should
/// have them. The sorting is the whole point -- it happens once, here, instead
/// of at every site that reads a field.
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
    /// An attachment's size. Its own field rather than `entries`, because
    /// mkvmerge keeps both in one member and they mean different things: three
    /// million bytes is not three million tag entries.
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(rename = "trackId", default)]
    track_id: Option<u64>,
    #[serde(rename = "measuredBytes", default)]
    measured_bytes: Option<u64>,
    #[serde(rename = "measuredBitrate", default)]
    measured_bitrate: Option<u64>,
    #[serde(default)]
    properties: serde_json::Map<String, serde_json::Value>,

    // The eleven the core reports beside the five above. Flat here because the
    // wire is flat; sorted into `Settings` below.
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
}

#[derive(Deserialize)]
struct WireMetadataValue {
    name: String,
    value: String,
}

/// The track properties that are not a stream's.
///
/// On `Track` rather than on `StreamFields`, which is where the five older ones
/// live, because three of these belong to rows that are not streams:
/// `characterSet` applies to chapters as well as subtitles, and `delay` and
/// `stretchBy` to chapters too. Put behind `stream()` they would be unreachable
/// exactly where mkvmerge accepts them.
///
/// Which of them apply to a given row is `merge.trackSchema`'s answer, not one
/// kept here -- see `Column::is_editable_for` for the same rule about columns.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub hearing_impaired: bool,
    pub visual_impaired: bool,
    pub text_descriptions: bool,
    pub original: bool,
    pub commentary: bool,
    /// One of the words `merge.trackSchema` offers: `default`, `none`, `zlib`.
    pub compression: String,
    /// A path to a tags file, not the tags themselves.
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
            })),
            "tags" => What::Tags {
                track_id: wire.track_id,
                entries: wire.entries.unwrap_or_default(),
            },
            "chapters" | "global-tags" => What::Counted {
                entries: wire.entries.unwrap_or_default(),
            },
            // mkvmerge's `content_type` arrives in `codec`, which is where the
            // core puts it and where the Qt GUI reads it from.
            "attachment" => What::Attached {
                name: wire.name,
                content_type: wire.codec,
                bytes: wire.bytes,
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

/// The parts of a row that only a stream has.
///
/// A borrowed view rather than a field group, because the fields are what serde
/// fills in and moving them would mean writing the deserialiser by hand. What
/// it buys is the same thing: `track.codec` cannot be read outside this module,
/// and `track.stream()` gives nothing on a row that has no codec to give -- a
/// tags row, chapters, global tags. Every one of those returned an empty string
/// before, silently.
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
        self.file_name.rsplit('/').next().unwrap_or(&self.file_name)
    }

    /// The size to show, and what it should have been.
    ///
    /// One cell rather than a sentence beside the name. The row already has a
    /// column that owns the idea of size, and what is being said is that the
    /// number in it is not the whole story -- so it is said there, as
    /// "2.47 kB / 7.42 kB". Saying it anywhere else meant printing the same
    /// number twice on one row, and on a preallocated file it left the
    /// misleading number in the column and the true one in a note.
    ///
    /// `None` for the second element when nothing is missing: a finished file,
    /// a container that declines to state its length, or one we cannot ask.
    /// Marking those would teach a reader to ignore the mark.
    pub fn size_and_expected(&self) -> (String, Option<String>) {
        match self.completeness.as_str() {
            // Shorter than it claims. What is there over what there should be.
            "short" => (self.human_size(), self.declared_size.map(human_bytes)),

            // The right length with a hole in it. Here the on-disk size is the
            // misleading number, so the cell leads with what is actually
            // present and the length is what it should be.
            "sparse" => match (self.allocated_size, self.size) {
                (Some(present), Some(whole)) => (human_bytes(present), Some(human_bytes(whole))),
                _ => (self.human_size(), None),
            },

            _ => (self.human_size(), None),
        }
    }

    /// A size, or an empty string when the file is not on disk.
    pub fn human_size(&self) -> String {
        match self.size {
            None => String::new(),
            Some(bytes) => human_bytes(bytes),
        }
    }
}

impl Track {
    /// Flags as three fixed positions: default, forced, and disabled.
    ///
    /// Written as glyphs rather than words because "default,forced" needs
    /// fourteen columns, which is enough that a narrow table drops the column
    /// entirely -- and then a disabled track becomes invisible. Three columns
    /// always fit, so this information is never the thing that gets cut.
    ///
    /// Positions are fixed and absent flags are blank, so the letters line up
    /// down the column and can be read without checking each row.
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
            // The odd one out: it is *absence* that matters, because a disabled
            // track is unusual and easy to miss.
            if self.stream().is_none_or(|stream| stream.enabled()) {
                " "
            } else {
                "!"
            },
        )
    }

    /// The same flags spelled out, for the editor, where there is room and no
    /// legend to remember.
    pub fn flag_words(&self) -> String {
        let mut flags = Vec::new();
        if self.stream().is_some_and(|stream| stream.default()) {
            flags.push("default");
        }
        if self.stream().is_some_and(|stream| stream.forced()) {
            flags.push("forced");
        }
        if !self.stream().is_some_and(|stream| stream.enabled()) {
            flags.push("disabled");
        }
        flags.join(", ")
    }

    /// Whether this track's stated bit depth means anything.
    ///
    /// Matroska's BitDepth describes the samples in the file, which for a
    /// lossless codec is the source's word length -- 16 or 24 bit FLAC, and the
    /// reason anyone looks. For a lossy codec there is no word length: the
    /// samples are coefficients, and what a muxer writes there is whatever its
    /// decoder happened to output. ffmpeg writes 32, its float width, so an AAC
    /// track claims to be 32 bit and no AAC track is.
    ///
    /// An allowlist rather than a list of lossy codecs, so a codec nobody
    /// thought of is treated as lossy and says nothing, instead of repeating a
    /// number that might be meaningless.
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

    /// A short phrase naming this track, for pointing at it from elsewhere.
    ///
    /// Type first because it is what separates the rows at a glance, then
    /// whatever else the file gave: a name if there is one, otherwise the
    /// language, which for a subtitle track is usually the only difference.
    pub fn describe(&self) -> String {
        let mut parts = vec![self.kind.clone()];

        if let Some(stream) = self.stream() {
            if !stream.name().is_empty() {
                parts.push(stream.name().to_owned());
            } else if !stream.language().is_empty() && stream.language() != "und" {
                parts.push(stream.language().to_owned());
            }
        } else if let What::Attached { name, .. } = &self.what {
            // Its file name, for the same reason a stream's name is used: it is
            // what distinguishes this row from the next one of the same kind, and
            // two fonts are otherwise "attachment" twice.
            parts.push(name.clone());
        }

        parts.join(" ")
    }

    /// What to show where a codec would go.
    ///
    /// Chapters, tags and global tags have no codec; mkvmerge counts their
    /// entries instead, and the Qt GUI puts that count in its codec column
    /// (TrackModel::setItemsFromTrack). Following it, so the same file described
    /// by either front-end reads the same way.
    pub fn codec_display(&self) -> String {
        self.stream()
            .map(|stream| stream.codec().to_owned())
            .unwrap_or_default()
    }

    /// The name to show in the name column.
    ///
    /// A stream's name is the one the file gives it; an attachment's is its file
    /// name, which is the only thing telling two fonts apart. Both are "what this
    /// row is called", so both belong in the column called name.
    pub fn name_display(&self) -> String {
        match &self.what {
            What::Stream(stream) => stream.name.clone(),
            What::Attached { name, .. } => name.clone(),
            _ => String::new(),
        }
    }

    /// How many chapters, or how many tags. The count a counted row is.
    ///
    /// It used to be written in the codec column, because the table has one
    /// column per fact and mkvtoolnix does the same -- but a count is not a
    /// codec, and "Codec: 12 entries" reads as a codec named "12 entries". It
    /// belongs where the other per-row particulars go.
    pub fn entries_display(&self) -> String {
        match self.entries() {
            Some(1) => "1 entry".to_owned(),
            Some(count) => format!("{count} entries"),
            None => String::new(),
        }
    }

    /// This track's size in bytes, when it can be known without reading the file.
    ///
    /// mkvmerge reports no per-track size of its own. What it does report is the
    /// statistics tags a file may carry -- mkvmerge writes them into everything
    /// it produces, but an arbitrary file may have none, and then this is
    /// rightly empty rather than guessed at. `mkvinfo --track-info` computes the
    /// real figure by scanning, which costs a pass over the file and so belongs
    /// behind an explicit request rather than in every identification.
    ///
    /// An attachment is the one row that knows its size without any of that:
    /// identification reports it, because an attached file's length is a fact
    /// about the file rather than something to be counted through it.
    pub fn size_in_bytes(&self) -> Option<u64> {
        if let What::Attached { bytes, .. } = self.what {
            return bytes;
        }

        // The file's own claim first, a measurement second. The tag was written
        // by whoever muxed the file and costs nothing to read; the measurement
        // cost a pass over the whole file, and where both exist they agree.
        let stated = self
            .properties
            .get("tag_number_of_bytes")
            .and_then(|value| {
                // Statistics tags are strings in the Matroska file, but the
                // identifier may hand them over already converted. Accept either.
                value
                    .as_u64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            });

        stated.or_else(|| self.stream().and_then(|stream| stream.measured_bytes()))
    }

    /// The size for display, or nothing when the file does not say.
    pub fn human_size(&self) -> String {
        self.size_in_bytes().map(human_bytes).unwrap_or_default()
    }

    /// The track's own tags, as the file carries them.
    ///
    /// mkvmerge flattens every SimpleTag targeting a track into a property named
    /// `tag_<lowercased name>`, so these arrive with the rest of identification
    /// and cost no extra call. Note what is *not* available this way: the tags on
    /// the file as a whole come back as a bare count, so a global tag's content
    /// would need `mkvextract` and a new method on the core.
    ///
    /// Two groups are left out. The `_statistics_*` ones say who wrote the
    /// statistics rather than anything about the track, and the four figures they
    /// describe are already shown as size, duration, bitrate and frames -- twice
    /// is not clearer than once.
    pub fn tags(&self) -> Vec<(String, String)> {
        self.tags_filtered(true)
    }

    /// Every tag, including the ones the properties pane shows as facts.
    ///
    /// The tags table needs this and the pane does not, and the difference is
    /// what each is for: the pane describes a track, where "Duration" is a fact
    /// and saying it twice helps nobody; the table describes the tags, where
    /// leaving one out makes the count disagree with the list. mkvmerge counts
    /// every SimpleTag (`count_simple`, common/tags/tags.cpp:220), so a filtered
    /// list beside that number is a subtraction the reader has to guess at.
    /// Why this row's values are missing, when the core said why.
    ///
    /// `None` covers both "they were read" and "there was nothing to read": a
    /// reason exists only when reading was attempted and failed.
    pub fn metadata_unread(&self) -> Option<&str> {
        self.metadata_unread.as_deref()
    }

    pub fn all_tags(&self) -> Vec<(String, String)> {
        self.tags_filtered(false)
    }

    fn tags_filtered(&self, hide_facts: bool) -> Vec<(String, String)> {
        const ALREADY_SHOWN: [&str; 4] = ["bps", "duration", "number_of_bytes", "number_of_frames"];

        let mut tags: Vec<(String, String)> = self
            .properties
            .iter()
            .filter_map(|(key, value)| {
                let name = key.strip_prefix("tag_")?;

                // "_statistics_tags" and friends. A leading underscore is how
                // Matroska marks a tag as bookkeeping.
                if hide_facts && (name.starts_with('_') || ALREADY_SHOWN.contains(&name)) {
                    return None;
                }

                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };

                // The one value worth tidying here: a tag duration arrives as
                // "02:01:17.999000000", nine digits of which six are zero.
                // Trailing zeros only -- the milliseconds are information.
                let text = if name == "duration" {
                    tidy_duration(&text)
                } else {
                    text
                };

                Some((tag_label(name), text))
            })
            .collect();

        // Sorted, because a JSON object has no order worth showing and an
        // arbitrary one would shuffle between refreshes -- but the facts go
        // last. They are the longest and the least distinguishing thing a track
        // carries, and alphabetical order put "Duration: 02:01:17.999000000"
        // in front of the one tag that says who made the file.
        // Three ranks. Duration is last of all: it is the longest value a track
        // carries and the one that says least about it -- every track in a file
        // has the same one.
        tags.sort_by_key(|(name, _)| {
            let rank = if *name == tag_label("duration") {
                2
            } else if ALREADY_SHOWN.iter().any(|shown| tag_label(shown) == *name)
                || name.starts_with('_')
            {
                1
            } else {
                0
            };
            (rank, name.clone())
        });
        tags
    }

    /// A glyph for the track type.
    ///
    /// Colour alone was not carrying enough: it distinguishes types only if you
    /// can see it, and it is the first thing lost to a monochrome terminal, a
    /// screenshot, or a colour-blind reader. A shape works in all of those and
    /// costs one column.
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

    /// The word the table shows for this row's type.
    ///
    /// Short where the full word is long and says nothing extra: "subtitles" is
    /// nine columns of which four carry the meaning, and a column sized for it
    /// pushed the name column that much narrower on every row of the file. The
    /// properties pane keeps the full word, having room for it.
    /// The type word as the table draws it, indent and all.
    ///
    /// One function rather than a format string in the renderer and a length in
    /// the layout: the column is sized to the widest of these, and an appended
    /// track's arrow is three columns the sizing has to know about.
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

    /// How many chapters, tags or global tags this row counts. `None` on a
    /// stream, which has a codec instead.
    pub fn entries(&self) -> Option<u64> {
        match self.what {
            What::Tags { entries, .. } | What::Counted { entries } => Some(entries),
            // An attachment has a size, not a count, and it is reported as one:
            // the codec cell shows its content type and the size cell its bytes.
            What::Stream(_) | What::Attached { .. } | What::Other => None,
        }
    }

    /// Whether edited contents replace the metadata embedded in the source.
    pub fn is_overridden(&self) -> bool {
        self.overridden
    }

    /// The edited file supplying this row, or an empty string for the embedded
    /// contents. Exposed so editing an override again starts from the active
    /// version instead of silently starting over from the source.
    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    /// mkvmerge's id for the track this row is or is about. A tags row carries
    /// the id of the track its tags describe, which is the only thing linking
    /// the two.
    pub fn track_id(&self) -> Option<u64> {
        match &self.what {
            What::Stream(stream) => stream.track_id,
            What::Tags { track_id, .. } => *track_id,
            // An attachment does carry mkvmerge's id -- `--attachments 1` is how
            // one is selected -- but nothing here needs it: the front-end names
            // rows by their session id, and only tags rows use this to find the
            // track they are about.
            What::Counted { .. } | What::Attached { .. } | What::Other => None,
        }
    }

    /// This row as a stream, if it is one.
    ///
    /// Chapters, tags, global tags and attachments are not: they carry a count
    /// and a bit, and asking them for a codec or a language got an empty string
    /// that read as "this track has no language" rather than as "this is not a
    /// track".
    pub fn stream(&self) -> Option<Stream<'_>> {
        match &self.what {
            What::Stream(fields) => Some(Stream(fields)),
            _ => None,
        }
    }

    /// Whether this row is tags rather than a stream.
    ///
    /// Global tags count: they are tags, and they carry the same single bit
    /// (`--no-global-tags` against `--no-track-tags`). Written once because
    /// three copies of it lost the global-tags row from one arrangement and left
    /// it out of "drop all tags" in another -- both found by the same test.
    /// Whether this row carries a track's worth of settable properties, or just
    /// the one bit.
    ///
    /// A chapters row and a tags row are one bit each -- whether they go into
    /// the output. mkvmerge has nothing else to say about them: the id joins
    /// `enabledTrackIds` and the rest of the option builder returns early
    /// (merge/track.cpp:570). They have no language, no name and no flags, so a
    /// cursor stopping on those cells is a cursor offering to edit something
    /// that does not exist.
    pub fn is_stream(&self) -> bool {
        self.stream().is_some()
    }

    pub fn is_tags_row(&self) -> bool {
        matches!(self.kind.as_str(), "tags" | "global-tags")
    }

    /// An attachment row: a file carried inside a file. The state reports its
    /// name, declared type and size; `merge.viewAttachment` reads its bytes,
    /// which is what looking at one means.
    pub fn is_attachment(&self) -> bool {
        self.kind == "attachment"
    }

    /// A chapters row: one bit in the table, and a list of chapters inside the
    /// file it came from. The state reports the count; `merge.chaptersOf` reads
    /// the chapters themselves, which is what editing one means.
    pub fn is_chapters(&self) -> bool {
        self.kind == "chapters"
    }

    /// Whether this row has a place in the track order.
    ///
    /// Presentation, not a merge rule: it decides whether the row shows a grip
    /// and whether the pointer can pick it up. The core still decides every
    /// actual move and declines regardless of what this said -- which is why one
    /// wrong answer here is a cosmetic bug rather than a corrupted mux.
    pub fn has_a_place_in_the_order(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "video" | "audio" | "subtitles" | "buttons"
        )
    }

    /// Everything identification reported, one fact per row, for a pane with
    /// room to show it.
    ///
    /// Separate from `detail()`, which crams the same facts into a single table
    /// column. A merged string is right where there is one column and wrong
    /// where there is space: "5.1 48k 24-bit" makes you parse a sentence to
    /// find the bit depth.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut facts = Vec::new();

        let text = |key: &str| {
            self.properties
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        let number = |key: &str| self.properties.get(key).and_then(serde_json::Value::as_u64);

        // How many pixels are stored, and how big it should be shown. They
        // differ only for anamorphic video -- a DVD stores 720x576 and displays
        // as 1024x576 -- so the second is listed only when it says something
        // the first does not.
        let stored = text("pixel_dimensions");
        if let Some(dimensions) = stored.clone() {
            facts.push(("Resolution", dimensions));
        }

        if let Some(dimensions) = text("display_dimensions") {
            if Some(&dimensions) != stored.as_ref() {
                facts.push(("Displayed as", dimensions));
            }
        }

        // video_bit_depth comes from the SPS, color_bits_per_channel from the
        // container. The SPS wins: it was written by whoever encoded the video,
        // and the container field by whoever muxed it -- and few muxers write it
        // at all, which is why the SPS is read in the first place.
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

        // default_duration is nanoseconds per frame, which is a frame rate
        // turned inside out. Video people think in frames per second.
        if let Some(nanoseconds) = number("default_duration") {
            if nanoseconds > 0 {
                let fps = 1_000_000_000.0 / nanoseconds as f64;
                facts.push(("Frame rate", format!("{fps:.3} fps")));
            }
        }

        if let Some(duration) = text("tag_duration") {
            facts.push(("Duration", tidy_duration(&duration)));
        }

        // Only where it is a property of the stream. A subtitle track has a
        // bitrate arithmetically -- bytes over duration, and ours are honest --
        // but it is not a thing anyone chose, tunes, or compares: it is a few
        // hundred bits per second that says nothing except that the film has
        // dialogue in it. The stream size below carries what is worth knowing.
        let carries_a_bitrate = matches!(self.kind.as_str(), "audio" | "video");
        if carries_a_bitrate {
            if let Some(bps) = text("tag_bps")
                .and_then(|v| v.parse::<u64>().ok())
                .or_else(|| self.stream().and_then(|stream| stream.measured_bitrate()))
            {
                facts.push(("Bitrate", human_bitrate(bps)));
            }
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

        // Not shown: mkvmerge's track id, and Matroska's TrackNumber. The
        // second is an internal index nothing takes as input. The first is real
        // -- it is what goes in "--tags 0:file" -- but the pane is for reading a
        // track, not for driving the command line, and it is still doing its
        // other job either way: linking a tags row to the track it describes,
        // and disambiguating two rows that words cannot separate.

        facts
    }

    /// What distinguishes this track from another of the same type and codec.
    ///
    /// Formatted here rather than by the core, which sends raw numbers. The
    /// GUI renders the same values as "48000 Hz, 6 channels"; a terminal column
    /// cannot spare the width, so this is terser. That difference is exactly
    /// why the core does not decide it.
    pub fn detail(&self) -> String {
        // An attachment has no properties worth a column -- identification gives
        // it a uid and nothing else -- and what it does have is a content type.
        // It goes here rather than in the codec cell for the same reason a
        // chapters row's count does: that cell is given up so the type word can
        // run into it, "attachment" being longer than any word a stream carries.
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

        // Shown whenever the file reports it. An earlier version hid the
        // common values -- 8-bit video, 16-bit audio -- on the grounds that
        // they say nothing, which meant bit depth was invisible on almost every
        // file and looked like it had not been implemented. A value that
        // appears only sometimes is worse than one that is occasionally
        // unsurprising.
        if let Some(bits) = self
            .properties
            .get("color_bits_per_channel")
            .and_then(serde_json::Value::as_u64)
        {
            parts.push(format!("{bits}b"));
        }

        if let Some(channels) = self
            .properties
            .get("audio_channels")
            .and_then(serde_json::Value::as_u64)
        {
            // 6 channels is "5.1" to anyone who works with video, and two
            // characters shorter.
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

        // "16b" rather than "16-bit": this is the table's cramped column, and
        // three characters is the difference between fitting and being elided.
        // The properties pane spells it out.
        let bits = self
            .properties
            .get("audio_bits_per_sample")
            .filter(|_| self.has_a_real_bit_depth())
            .or_else(|| self.properties.get("video_bit_depth"))
            .and_then(serde_json::Value::as_u64);

        if let Some(bits) = bits {
            parts.push(format!("{bits}b"));
        }

        parts.join(" ")
    }
}

/// Drops the trailing zeros from a duration.
///
/// mkvmerge writes nanoseconds, so a round duration arrives as
/// "00:01:30.000000000". Only the zeros go -- every digit that carries
/// information stays, so "00:00:00.999998496" is unchanged. A fraction that was
/// nothing but zeros takes the decimal point with it.
pub fn tidy_duration(raw: &str) -> String {
    let Some((clock, fraction)) = raw.split_once('.') else {
        return raw.to_owned();
    };

    match fraction.trim_end_matches('0') {
        "" => clock.to_owned(),
        kept => format!("{clock}.{kept}"),
    }
}

/// "encoder_settings" as "Encoder settings" -- a tag name is SCREAMING_SNAKE in
/// the file and lowercased by the identifier, and neither is how a label reads.
fn tag_label(name: &str) -> String {
    // A leading underscore is how Matroska marks a tag as bookkeeping --
    // "_STATISTICS_WRITING_APP" -- and turning it into a space gave a label that
    // began with one, which elides to " statistics …" and sorts before
    // everything. The mark is worth keeping; the indent is not.
    // Abbreviated word by word. The label is ours -- mkvmerge lowercases the
    // file's own tag name and prefixes it (generic_reader.cpp:491), and this
    // turns that back into something readable -- so shortening it costs nothing
    // the file said. It buys room in a narrow pane, where "Statistics writing
    // app" elides to "Statistics w…" and says less than the tag it names.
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

/// A sampling frequency in kilohertz, without a trailing ".0".
///
/// 44100 Hz is what the file says and "44.1" is what anyone reading it thinks,
/// including the people who write "48 kHz" on a spec sheet. Rates that are not
/// a round number of kilohertz keep their decimals -- 22050 becomes 22.05 --
/// because rounding a sample rate makes two different rates look like one.
pub fn kilohertz(hertz: u64) -> String {
    if hertz.is_multiple_of(1000) {
        return format!("{}", hertz / 1000);
    }

    format!("{:.3}", hertz as f64 / 1000.0)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Sizes for people, not for arithmetic.
///
/// **A deliberate divergence from the rest of mkvtoolnix**, which says KiB, MiB
/// and GiB -- `format_file_size` in `src/common/strings/formatting.cpp`. This
/// says kB, MB and GB while still dividing by 1024, which is the Windows and
/// consumer convention rather than the strictly correct one.
///
/// So the label understates by about 2.4% at GB, and that is known and
/// accepted: the audience for a terminal front-end to a video tool is better
/// served by a unit they read without pausing than by one that is defensible in
/// a standards document. Please do not "fix" this back without asking -- it is a
/// choice, not an oversight, and the divergence from the GUI is the price of it.
pub fn human_bytes(bytes: u64) -> String {
    // A lowercase k, as the SI prefix is written -- the capital belongs to
    // kelvin. M, G and T are capitals in their own right.
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;

    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{bytes} B")
    // Three significant figures, so a file and its tracks add up on screen.
    // 1.3 GB over 1.2 GB and 113 MB reads as 100 MB unaccounted for; 1.27 over
    // 1.15 and 113 MB does not, and of that apparent 100 MB, 97 was these
    // roundings going opposite ways and 3 was container overhead.
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

pub fn human_bitrate(bps: u64) -> String {
    // kb/s for everything a person would look at, five digits and all, because
    // that is how this field writes video bitrates -- and unlike byte counts
    // these are decimal thousands, not 1024s. The b/s branch is there so that a
    // very small number stays a number: "0 kb/s" does not read as small, it
    // reads as a measurement that failed.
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
        // Found by asking a third time whether the seam was really safe. Two
        // structs carried `deny_unknown_fields`, and one of them -- `Reversible`,
        // which is `undo` and `redo` on every state -- meant that a core adding a
        // field there would fail *the whole reply*: a field whose value will not
        // parse fails its parent, and `#[serde(default)]` does not help, because
        // the key was present. The app would have stopped adopting any state at
        // all, one release after somebody added a counter beside a label.
        let grown = r#"{"global":{},"files":[],"tracks":[],
                        "undo":{"can":true,"label":"copying","steps":3},
                        "redo":{"can":false,"label":"","steps":0}}"#;

        let state: State =
            serde_json::from_str(grown).expect("a state with an unfamiliar field must still parse");
        assert!(state.undo.can, "and the fields we do know must survive it");
        assert_eq!(state.undo.label, "copying");

        // The same for a language entry, which arrives inside a list: one
        // unfamiliar field there used to lose the entire vocabulary.
        let listed = r#"{"tag":"de","name":"German","common":true,"deprecated":false}"#;
        let language: Language =
            serde_json::from_str(listed).expect("a language with an unfamiliar field");
        assert_eq!(language.tag, "de");
    }

    #[test]
    fn a_state_from_the_core_deserialises() {
        // Shaped exactly as merge.state replies, including fields this crate
        // does not read, which must be ignored rather than rejected.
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
        // The defect this fixes: editing a file's chapters changed an internal
        // embedded-copy bit and left the source's old count on screen. The
        // replacement is explicit now, and `entries` is the effective value.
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
        // The case this exists for: two English AC-3 tracks.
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
        // mkvmerge writes these into everything it produces.
        let numeric =
            track_from(r#"{"id":"t0","type":"audio","properties":{"tag_number_of_bytes":576000}}"#);
        assert_eq!(numeric.size_in_bytes(), Some(576_000));
        assert_eq!(numeric.human_size(), "562 kB");

        // The same value as a string, which is how it sits in the file.
        let textual = track_from(
            r#"{"id":"t0","type":"audio","properties":{"tag_number_of_bytes":"576000"}}"#,
        );
        assert_eq!(textual.size_in_bytes(), Some(576_000));
    }

    #[test]
    fn a_track_without_statistics_tags_reports_no_size() {
        // Not zero, and not a guess: an arbitrary file may carry no statistics,
        // and the honest answer is that this is unknown without reading it.
        let track = track_from(r#"{"id":"t0","type":"audio","properties":{"audio_channels":2}}"#);
        assert_eq!(track.size_in_bytes(), None);
        assert_eq!(track.human_size(), "");
    }

    #[test]
    fn every_track_type_has_its_own_glyph() {
        // Distinctness is the point, so no two may collide.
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
        // default_duration is a frame rate turned inside out.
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
        // 113 bits per second, measured off a real file: 1739 cues over two
        // hours. Arithmetically true, and of no interest to anybody -- while the
        // size it comes from is worth showing.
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

        // Audio and video keep theirs, and a small one stays a number.
        let audio = track_from(r#"{"id":"t0","type":"audio","properties":{"tag_bps":"640"}}"#);
        assert!(
            audio.facts().contains(&("Bitrate", "640 b/s".to_owned())),
            "got {:?}",
            audio.facts()
        );
    }

    #[test]
    fn a_fact_the_file_does_not_report_is_simply_absent() {
        // Matroska records BitDepth only for lossless audio, so an AC-3 or AAC
        // track genuinely has none and none is invented.
        let lossy = track_from(r#"{"id":"t0","type":"audio","properties":{"audio_channels":2}}"#);
        assert!(!lossy.facts().iter().any(|(label, _)| *label == "Bit depth"));
    }

    #[test]
    fn a_video_bit_depth_from_the_sps_beats_the_containers() {
        // The container field is usually absent; when both are there the SPS is
        // the one written by the encoder.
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
        // ffmpeg writes its decoder's float width into Matroska's BitDepth, so
        // a real AAC track claims 32 bit. There is no word length in a lossy
        // stream to report.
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

        // Lossless is where it means something, and is the reason anyone looks.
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

        // An unknown codec says nothing rather than repeating a number that may
        // mean nothing.
        let odd = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_SOMETHING_NEW","audio_bits_per_sample":24}}"#,
        );
        assert!(!odd.facts().iter().any(|(label, _)| *label == "Bit depth"));

        // Video is unaffected: its depth comes from the SPS, not the container.
        let video = track_from(r#"{"id":"t0","type":"video","properties":{"video_bit_depth":10}}"#);
        assert!(video.facts().contains(&("Bit depth", "10-bit".to_owned())));
    }

    #[test]
    fn a_lossless_track_that_says_nothing_shows_nothing() {
        // The container may simply not carry it, even for FLAC.
        let quiet = track_from(
            r#"{"id":"t0","type":"audio","properties":{"codec_id":"A_FLAC","audio_channels":2}}"#,
        );
        assert!(!quiet.facts().iter().any(|(label, _)| *label == "Bit depth"));
    }

    #[test]
    fn bit_depth_shows_whenever_the_file_reports_it() {
        // Including the common values. Hiding 16-bit audio and 8-bit video made
        // the field invisible on almost every file, which reads as missing
        // rather than as unremarkable.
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

        // And nothing at all when the file does not say, which is common for
        // video: not every container records it.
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
        // Chapters and tags carry none, and an empty column is correct there.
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
        // Fixed positions are what make a column of these scannable: the letter
        // for "default" is always in the first slot.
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

        // Disabled is marked by presence of "!", since absence is the surprise.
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

        // The divergence, stated as an assertion so nobody has to guess whether
        // it was intended: mkvtoolnix itself would call this 1.0 GiB.
        assert_eq!(human_bytes(1_073_741_824), "1.00 GB");
    }

    #[test]
    fn a_tag_label_is_ours_to_shorten() {
        // The file states the name; the label is a rendering of it. mkvmerge
        // lowercases whatever the SimpleTag says and prefixes `tag_`
        // (generic_reader.cpp:491), so nothing here is a fixed vocabulary --
        // which is also why the shortening is per word rather than a lookup of
        // the four names mkvmerge happens to write.
        assert_eq!(tag_label("number_of_bytes"), "Num of bytes");
        assert_eq!(tag_label("number_of_frames"), "Num of frames");
        assert_eq!(tag_label("_statistics_writing_app"), "Stats writing app");
        assert_eq!(tag_label("_statistics_tags"), "Stats tags");

        // A name nobody standardised, from a file that wrote what it liked.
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
        // Size, duration, bitrate and frame count each have a row of their own.
        // Listing them again under Tags would be the same number twice.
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
        // Several tags rows can come from one file -- one per track -- and they
        // are otherwise identical. mkvmerge reports only a count with each row
        // and puts the tags themselves on the track they describe.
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

        // A real track is not a tags row and points at nothing.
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
        // "subtitles" is nine columns of which four carry the meaning, and the
        // column is sized for the longest word on any row. Everything else is
        // already short enough to leave alone.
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
        // Two decimals were tried, because a 1.3 GB file over a 1.2 GB video and
        // 113 MB of audio reads as 100 MB unaccounted for. It is not: 97 MB of
        // that is these two roundings going opposite ways and 3 MB is container
        // overhead. Two decimals do make them add up -- and still require
        // converting MB into GB to see it, which is the actual obstacle.
        assert_eq!(human_bytes(1_360_286_348), "1.27 GB");
        assert_eq!(human_bytes(1_238_400_947), "1.15 GB");
        assert_eq!(human_bytes(118_278_912), "113 MB");
        assert_eq!(human_bytes(15_500_000_000), "14.4 GB");
        assert_eq!(human_bytes(999), "999 B");
    }

    #[test]
    fn a_row_only_carries_what_its_kind_can_have() {
        // The core sending a codec on a tags row does not produce a tags row
        // with a codec: the deserialiser sorts the wire's flat fields into the
        // variant the kind allows, and there is nowhere to put it.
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
        // Blank, not "!": a row with no enabled flag is not a disabled row.
        assert_eq!(
            confused.flag_glyphs(),
            "   ",
            "flags it cannot have are shown as nothing"
        );

        // A stream keeps everything, and counts nothing.
        let audio = track_from(
            r#"{"id":"t0","type":"audio","codec":"AC-3","language":"en","enabled":true,"entries":9}"#,
        );
        let stream = audio.stream().expect("audio is a stream");
        assert_eq!((stream.codec(), stream.language()), ("AC-3", "en"));
        assert_eq!(audio.entries(), None, "a stream has a codec, not a count");

        // A kind this front-end has never heard of is shown, not refused.
        let future = track_from(r#"{"id":"z0","type":"holograms","entries":4}"#);
        assert_eq!(future.kind, "holograms");
        assert!(future.stream().is_none());
    }

    #[test]
    fn only_a_stream_answers_for_a_codec_or_a_language() {
        // A chapters or tags row has none, and returned an empty string when
        // asked -- which the table drew as a blank cell, saying "this track has
        // no language" where the truth is "this is not a track".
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

        for at in 1..4 {
            assert!(
                state.tracks[at].stream().is_none(),
                "{} is not a stream",
                state.tracks[at].kind
            );
        }
    }

    #[test]
    fn a_file_shows_what_it_should_have_been_only_when_it_falls_short() {
        let file =
            |json: &str| -> File { serde_json::from_str(json).expect("the fixture should parse") };

        // Shorter than it claims: what is there, over what there should be.
        let short = file(
            r#"{"id":"f0","fileName":"/x/a.mkv","size":40000000,"declaredSize":1357923772,
                "allocatedSize":40001536,"completeness":"short"}"#,
        );
        assert_eq!(
            short.size_and_expected(),
            ("38.1 MB".to_owned(), Some("1.26 GB".to_owned()))
        );

        // The right length with a hole in it. The on-disk length is real and
        // useless, so the cell leads with what has blocks behind it.
        let sparse = file(
            r#"{"id":"f1","fileName":"/x/b.mkv","size":1357923772,"declaredSize":1357923772,
                "allocatedSize":40001536,"completeness":"sparse"}"#,
        );
        assert_eq!(
            sparse.size_and_expected(),
            ("38.1 MB".to_owned(), Some("1.26 GB".to_owned()))
        );

        // Nothing to say, four ways: a finished file, a container that declines
        // to state its length, one we cannot ask, and a core that has never
        // heard of any of this. Marking those would teach a reader to ignore
        // the mark.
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

        // A core that says "short" without saying how short shows the size it
        // has rather than inventing the other number.
        let bare = file(r#"{"id":"f5","fileName":"/x/e.mkv","size":100,"completeness":"short"}"#);
        assert_eq!(bare.size_and_expected(), ("100 B".to_owned(), None));
    }

    #[test]
    fn every_kind_of_row_classifies_as_itself() {
        // The distinctions that were re-derived at each site, pinned in one
        // place: chapters carry a count and are not tags; global tags are tags
        // with no owner; a track tags row knows the track it is about.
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

        // Nothing for the first file, which is what keeps the table quiet when
        // there is one -- and nothing for a row whose file the core did not name.
        assert_eq!(state.file_number(&state.tracks[0]), None);
        assert_eq!(state.file_number(&state.tracks[1]), Some(2));
        assert_eq!(state.file_number(&state.tracks[2]), Some(3));
        assert_eq!(
            state.file_number(&state.tracks[3]),
            None,
            "a row with no file has nothing to point at"
        );

        // One cell each, because the mark goes in a blank the table already has.
        // Asked of `superscript`, which is the shape both users share -- the
        // open box numbers its marks from one, where `file_mark` starts at two.
        for number in 1..=9 {
            assert_eq!(
                super::superscript(number).chars().count(),
                1,
                "{number} is not one character"
            );
        }

        // And the tenth onwards share one, since two digits would not fit and a
        // truncated number would be a wrong one. The properties pane names the
        // file exactly.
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
        // A chapters row carries an entry count exactly as a tags row does, so
        // counting by `entries` would file it under tags. It is not metadata
        // about a stream; it is something the file plays.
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
        // They belong to the file, not to a track, so the core sends no trackId
        // and a default of 0 must not be invented -- that would link them to
        // whichever track happened to be first.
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

        // Two unnamed video tracks in one language need the number.
        assert_eq!(state.describe_track(&state.tracks[0]), "video #0");
        assert_eq!(state.describe_track(&state.tracks[1]), "video #1");

        // Named ones do not, and a number on them would be noise.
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

    /// A state built from `(kind, copy, size)`, which is all the projection reads.
    fn projected_from(rows: &[(&str, bool, Option<u64>)]) -> State {
        let tracks: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(index, (kind, copy, size))| {
                // An attachment's size arrives in a field of its own, because
                // identification reports it rather than the file's tags stating
                // it. Putting it where a stream's goes would test nothing: the
                // projection reads each from where the core actually sends it.
                let (properties, bytes) = match (kind, size) {
                    (&"attachment", Some(bytes)) => ("{}".to_owned(), format!(r#","bytes":{bytes}"#)),
                    // As the file carries it: a string, since statistics tags are
                    // strings in Matroska.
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

        // The realistic case: subtitles from a text file carry no statistics
        // tags, so nothing says how big they will be.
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
        // Three ways to have nothing to say, all of which used to be a sum of
        // zero -- and "0 B" beside the destination reads as a file that will be
        // written empty rather than as a number nobody has.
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
        // A font pack for a subtitle track is tens of megabytes, and it is copied
        // in whole -- it is if anything a surer number than a stream's, which is
        // re-framed on the way in. Leaving it out understated the sum by all of
        // it, and did so wearing `~`: a row skipped by kind is not a row whose
        // size is unknown.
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

        // And excluding it takes them out again -- the same flag mkvmerge's
        // `--attachments` is built from, so this cannot disagree with the mux.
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

        // An older core sends no `bytes` at all. That is a number nobody told us,
        // not an attachment of no size, so the sum becomes a floor and says so --
        // the same treatment a stream with no statistics tags gets.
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
        // Chapters and tags go into the output and cost bytes, but neither
        // reports any -- and a tags row's properties are its *track's*. Counting
        // either would be counting something twice or inventing it.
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
        /// Excluding a track can only make the output smaller, and including one
        /// can only make it larger. Obvious, and the thing that breaks: a
        /// `copy` read the wrong way round, or a row counted by index rather than
        /// by kind, both produce a number that moves the wrong way.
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

        /// A floor is a floor because something is missing, and a whole sum is
        /// whole because nothing is. The type says so; this checks that the code
        /// building it agrees, since both facts are counted in the same loop.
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
                // Chapters and tags carry no size and are not counted as
                // lacking one; a stream and an attachment both are.
                .filter(|(kind, copy, size)| *copy && size.is_none() && *kind != "chapters" && *kind != "tags")
                .count();

            match state.projection() {
                Projection::Whole { .. } => proptest::prop_assert_eq!(unreported, 0),
                Projection::Floor { missing, .. } => proptest::prop_assert_eq!(missing.get(), unreported),
                // Nothing counted, which says nothing either way about what was
                // missing: a state with one unmeasured stream and no measured
                // ones lands here.
                Projection::Unknown => {}
            }
        }

        /// Never a trailing zero and never a bare point, at any rate a file
        /// might carry -- the two ways a formatted number looks unfinished.
        #[test]
        fn a_kilohertz_reading_is_never_left_untidy(hertz in 1u64..400_000) {
            let text = kilohertz(hertz);
            proptest::prop_assert!(!text.ends_with('0') || !text.contains('.'), "trailing zero: {text:?}");
            proptest::prop_assert!(!text.ends_with('.'), "bare decimal point: {text:?}");
            proptest::prop_assert!(!text.is_empty());
        }

        /// Trimming only ever removes from the end, so the result is a prefix of
        /// what mkvmerge wrote. This is the whole claim: no digit is rewritten,
        /// rounded or reordered, which is what went wrong when it truncated to
        /// milliseconds as well.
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
}
