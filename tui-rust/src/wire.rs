//! Typed RPC requests, replies, and notifications matching
//! [`../../doc/frontend-decoupling/protocol.md`](../../doc/frontend-decoupling/protocol.md).
//!
//! Distinct from [`crate::command::Request`]: `Request` represents application
//! intentions, while these types define the exact wire payloads for `mkvtoolnix-core`
//! and `mtx-encode`.

use serde::{Deserialize, Serialize};

use crate::core::client::{CallError, Notification};
use crate::model::{Language, State};

/// A typed JSON-RPC request method and its expected reply type.
pub trait Method: Serialize {
    const NAME: &'static str;
    type Reply: serde::de::DeserializeOwned;

    fn decode_reply(value: serde_json::Value) -> Result<Self::Reply, CallError> {
        serde_json::from_value(value).map_err(misshapen)
    }
}

/// A typed JSON-RPC notification payload and its method name.
pub trait Note: serde::de::DeserializeOwned {
    const NAME: &'static str;
}

/// Empty reply matcher for methods whose return payload is unused by the caller.
#[derive(Debug, Deserialize)]
pub struct Acknowledged {}

/// Parses a notification's payload, returning `None` if it does not match `N`.
pub fn payload<N: Note>(note: &Notification) -> Option<N> {
    serde_json::from_value(note.params.clone()).ok()
}

/// Direction for file and track move requests.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
}

// ---------------------------------------------------------------------------
// The core
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Hello {
    #[serde(rename = "checkMkvmerge")]
    pub check_mkvmerge: bool,
}

#[derive(Serialize)]
pub struct Shutdown {}

pub const CORE_PROTOCOL_VERSION: i64 = 2;

#[derive(Debug, Deserialize)]
pub struct Greeting {
    pub protocol: i64,
    pub version: String,
    pub capabilities: Vec<String>,
}

impl Greeting {
    pub fn check_core(&self, executable: &std::path::Path) -> Result<(), String> {
        if self.protocol != CORE_PROTOCOL_VERSION {
            return Err(format!(
                "mkvtoolnix-core at {} speaks protocol {}, but this mkvtui requires protocol {CORE_PROTOCOL_VERSION}; rebuild both binaries (`just build-core` and `cargo build -p mkvtui`, or `just install`)",
                executable.display(),
                self.protocol
            ));
        }
        Ok(())
    }
}

fn decode_state(value: serde_json::Value) -> Result<State, CallError> {
    state_from_wire(value).map_err(CallError::Protocol)
}

#[derive(Debug, Deserialize)]
pub struct AddedState {
    pub state: State,
    #[serde(default)]
    pub notices: Vec<String>,
}

fn decode_added_state(value: serde_json::Value) -> Result<AddedState, CallError> {
    let notices = value
        .get("notices")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let state = decode_state(value)?;
    Ok(AddedState { state, notices })
}

fn state_from_wire(value: serde_json::Value) -> Result<State, String> {
    let object = value.as_object().ok_or("merge state must be an object")?;
    for field in ["global", "files", "tracks", "measuring", "muxing", "undo", "redo"] {
        if !object.contains_key(field) {
            return Err(format!("merge state is missing {field}"));
        }
    }
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn deserialize_state<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<State, D::Error> {
    state_from_wire(serde_json::Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

/// Fetches the full merge configuration (`merge.state`).
#[derive(Serialize)]
pub struct WholeState {}

#[derive(Serialize)]
pub struct AddFiles {
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

/// Extracts a text subtitle, embedded attachment, or embedded chapters XML to `path` (`merge.extract`).
#[derive(Serialize)]
pub struct Extract {
    pub track: String,
    pub path: String,
    pub overwrite: bool,
}

/// Stops an active extraction (`merge.abortExtract`).
#[derive(Serialize)]
pub struct AbortExtract {}

/// Verifies a regular Matroska track still matches its saved container binding (`merge.verifyTrack`).
#[derive(Serialize)]
pub struct VerifyTrack<'a> {
    pub track: &'a str,
}

/// Reply from `merge.verifyTrack`.
#[derive(Debug, Deserialize)]
pub struct TrackVerified {
    pub ok: bool,
}

#[derive(Serialize)]
pub struct InstallEncodedTrack<'a> {
    pub track: &'a str,
    pub path: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct Replacement {
    pub track: String,
}

#[derive(Debug, Deserialize)]
pub struct StateReply<Details = Acknowledged> {
    #[serde(deserialize_with = "deserialize_state")]
    pub state: State,
    #[serde(flatten)]
    pub details: Details,
}

/// Resets the configuration and undo stack, optionally starting from `paths` (`merge.new`).
#[derive(Serialize)]
pub struct NewConfig {
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct AppendFiles {
    pub paths: Vec<String>,
    pub target: String,
}

/// Appends already-open `files` onto `target` (`merge.appendFiles` with `files` instead of `paths`).
#[derive(Serialize)]
pub struct AppendOpenFiles {
    pub files: Vec<String>,
    pub target: String,
}

/// Detaches appended `files` to top-level in place (`merge.unappendFiles`).
#[derive(Serialize)]
pub struct UnappendFiles {
    pub files: Vec<String>,
}

#[derive(Serialize)]
pub struct RemoveFiles {
    pub files: Vec<String>,
}

#[derive(Serialize)]
pub struct OpenConfig {
    pub path: String,
}

#[derive(Serialize)]
pub struct SaveConfig {
    pub path: String,
    #[serde(rename = "persistMetadata")]
    pub persist_metadata: bool,
}

#[derive(Serialize)]
pub struct AddAttachments {
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct RemoveAttachments {
    pub attachments: Vec<String>,
}

#[derive(Serialize)]
pub struct MoveFiles {
    pub files: Vec<String>,
    pub direction: Direction,
    #[serde(rename = "afterMove", skip_serializing_if = "Option::is_none")]
    pub after_move: Option<MoveCheckpoint>,
}

#[derive(Serialize)]
pub struct MoveTracks {
    pub tracks: Vec<String>,
    pub direction: Direction,
    #[serde(rename = "afterMove", skip_serializing_if = "Option::is_none")]
    pub after_move: Option<MoveCheckpoint>,
}

/// Identifies the undo history immediately after a successful move for drag coalescing.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub struct MoveCheckpoint(pub String);

impl MoveCheckpoint {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }
}

#[derive(Debug, Deserialize)]
pub struct MoveReply {
    #[serde(rename = "moveCheckpoint")]
    pub checkpoint: Option<MoveCheckpoint>,
    #[serde(flatten, deserialize_with = "deserialize_state")]
    pub state: State,
}

#[derive(Serialize)]
pub struct Undo {}

#[derive(Serialize)]
pub struct Redo {}

/// Sets one or more tracks' `copy` flags in one undoable call (`merge.setCopy`).
#[derive(Serialize)]
pub struct SetCopy {
    pub tracks: Vec<String>,
    pub copy: bool,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrackEdit {
    Copy {
        track: String,
        copy: bool,
    },
    Property {
        track: String,
        key: String,
        value: serde_json::Value,
    },
}

#[derive(Serialize)]
pub struct EditTracks {
    pub edits: Vec<TrackEdit>,
}

#[derive(Serialize)]
pub struct SetTrack {
    pub tracks: Vec<String>,
    pub props: serde_json::Map<String, serde_json::Value>,
}

/// Installs an edited chapters/tags file for `track`, or restores embedded content when `path` is empty.
#[derive(Serialize)]
pub struct ReplaceMetadata {
    pub track: String,
    pub path: String,
}

/// Outcome of a track copy toggle (`merge.setCopy`).
#[derive(Debug, Deserialize)]
pub struct CopyDetails {
    pub applied: Vec<bool>,
}

/// Applied and skipped track edits returned alongside the updated state.
#[derive(Debug, Deserialize)]
pub struct TrackEditDetails {
    pub applied: Vec<AppliedTrackEdit>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Deserialize)]
pub struct AppliedTrackEdit {
    pub id: String,
    #[serde(flatten)]
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// Machine-readable reason a track or property edit was declined by the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    Appended,
    TypeMismatch,
    NothingApplicable,
    #[serde(other)]
    Other,
}

/// One track or property declined by a track edit and the core's reason.
#[derive(Debug, Deserialize)]
pub struct Skipped {
    #[allow(dead_code)]
    pub id: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub key: Option<String>,
    pub reason: SkipReason,
}

#[derive(Serialize)]
pub struct SetGlobal {
    pub key: String,
    pub value: String,
}

#[derive(Serialize)]
pub struct Run {
    pub overwrite: bool,
    #[serde(rename = "allowIncomplete")]
    pub allow_incomplete: bool,
}

#[derive(Serialize)]
pub struct Abort {}

#[derive(Serialize)]
pub struct Measure {}

#[derive(Serialize)]
pub struct Languages<'a> {
    pub query: &'a str,
    pub limit: u32,
}

#[derive(Debug, Deserialize)]
pub struct Vocabulary {
    pub languages: Vec<Language>,
}

/// Reads the chapters inside a source file for `$EDITOR` (`merge.chaptersOf`).
#[derive(Serialize)]
pub struct ChaptersOf {
    pub file: String,
}

/// Extracts an attachment into directory `into` for viewing (`merge.viewAttachment`).
#[derive(Serialize)]
pub struct ViewAttachment<'a> {
    pub track: String,
    pub into: &'a str,
}

#[derive(Serialize)]
pub struct CoverArtContext {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CoverSource {
    Image { image: String },
    Path { path: String },
    Generate { generate: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoverImage {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoverCatalog {
    pub images: Vec<CoverImage>,
    pub slots: [Option<CoverSource>; 4],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverRename {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverPlan {
    pub names: [Option<String>; 4],
    pub renames: Vec<CoverRename>,
}

#[derive(Serialize)]
pub struct PreviewCoverArt {
    pub choices: [Option<CoverSource>; 4],
}

#[derive(Serialize)]
pub struct ApplyCoverArt {
    pub choices: [Option<CoverSource>; 4],
    pub preview: CoverPlan,
}

/// Writes a tags row's XML into directory `into` for `$EDITOR` (`merge.editTags`).
#[derive(Serialize)]
pub struct EditTags<'a> {
    pub track: String,
    pub into: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct Tagged {
    pub path: String,
}

/// Extracted attachment path and byte-sniffed kind returned by `merge.viewAttachment`.
#[derive(Debug, Deserialize)]
pub struct Viewable {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
}

#[derive(Debug, Deserialize)]
pub struct Chapters {
    pub chapters: Vec<Chapter>,
    pub editions: u32,
}

/// One chapter entry in the flattened list returned by `merge.chaptersOf`.
#[derive(Debug, Clone, Deserialize)]
pub struct Chapter {
    /// Timestamp formatted as `00:00:00.000`.
    pub at: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub edition: u32,
    #[serde(rename = "nestedUnder", default)]
    pub nested_under: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(rename = "alsoCalled", default)]
    pub also_called: Vec<Named>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Named {
    pub language: String,
    pub name: String,
}

/// Queries the core's schema of editable track properties (`merge.trackSchema`).
#[derive(Serialize)]
pub struct TrackSchema {}

#[derive(Debug, Deserialize)]
pub struct Schema {
    pub properties: Vec<Property>,
}

/// Schema definition for one editable track property.
#[derive(Debug, Clone, Deserialize)]
pub struct Property {
    pub key: String,
    pub label: String,
    /// `string`, `bool`, `enum`, `language`, `unsigned`, or `path`.
    pub kind: String,
    /// Track types this property applies to (`audio`, `video`, `subtitles`, `chapters`).
    #[serde(rename = "appliesTo", default)]
    pub applies_to: Vec<String>,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub hint: String,
    #[serde(rename = "skipWhenAppended", default)]
    pub skip_when_appended: bool,
}

impl Property {
    pub fn applies_to(&self, kind: &str) -> bool {
        self.applies_to.iter().any(|named| named == kind)
    }

    pub fn is_a_path(&self) -> bool {
        self.kind == "path"
    }
}

/// Queries the file extensions supported by this build of `mkvmerge` (`prefs.fileTypes`).
#[derive(Serialize)]
pub struct FileTypes {}

#[derive(Debug, Deserialize)]
pub struct SupportedTypes {
    pub types: Vec<FileType>,
}

#[derive(Debug, Deserialize)]
pub struct FileType {
    #[allow(dead_code)]
    pub title: String,
    /// Bare lowercase extensions (`mkv`, not `*.mkv`).
    pub extensions: Vec<String>,
}

// ---------------------------------------------------------------------------
// The encoder sidecar
// ---------------------------------------------------------------------------

pub use encode_protocol::{
    About, Bitrate, ChannelPlan, CodecName, DownmixTarget, EncodeSpec, Encoder,
    EncoderCapabilities, EncodersRequest as Encoders, Finished as EncodeFinished, Listing,
    Outcome as EncodeOutcome, Probe as Ffmpeg, Progress as EncodeProgress, RateMode,
    ResampleInfo, Run as Encode, SampleFormat, SourceOf as Source, TrackSelector,
};

#[derive(Serialize)]
pub struct Probe {}

#[derive(Serialize)]
pub struct AbortEncode {}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

/// Mux or encode progress update.
#[derive(Debug, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub percent: Option<i64>,
}

/// A line of muxer diagnostic output.
#[derive(Debug, Deserialize)]
pub struct Line {
    pub text: String,
    /// `info`, `warning`, or `error`.
    pub kind: String,
}

/// Mux completion payload (`merge.finished`).
#[derive(Debug, Deserialize)]
pub struct Finished {
    #[serde(default)]
    pub status: Outcome,
    #[serde(default)]
    pub warnings: u64,
    #[serde(default, rename = "recoveredIncompleteInput")]
    pub recovered_incomplete_input: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Completion outcome reported by `merge.finished` (unknown values default to `Failed`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Warnings,
    Aborted,
    #[default]
    Failed,
}

impl<'de> Deserialize<'de> for Outcome {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(deserializer)?.as_str() {
            "ok" => Self::Ok,
            "warnings" => Self::Warnings,
            "aborted" => Self::Aborted,
            _ => Self::Failed,
        })
    }
}

/// Per-file measurement completion notification (`merge.measured`).
#[derive(Debug, Deserialize)]
pub struct Measured {
    #[allow(dead_code)]
    pub file: String,
}

/// Subtitle extraction progress notification (`merge.extractProgress`).
#[derive(Debug, Deserialize)]
pub struct ExtractProgress {
    #[serde(default)]
    pub percent: Option<i64>,
}

/// Subtitle extraction diagnostic output (`merge.extractLine`).
#[derive(Debug, Deserialize)]
pub struct ExtractLine {
    pub text: String,
    pub kind: String,
}

/// Subtitle extraction completion payload (`merge.extractFinished`).
#[derive(Debug, Deserialize)]
pub struct ExtractFinished {
    #[serde(default)]
    pub status: Outcome,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub warnings: u64,
    #[serde(default)]
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

macro_rules! methods {
    ($($request:ty => $name:literal, $reply:ty $(, $decode:ident)?;)*) => {
        $(impl Method for $request {
            const NAME: &'static str = $name;
            type Reply = $reply;
            $(
                fn decode_reply(value: serde_json::Value) -> Result<Self::Reply, CallError> {
                    $decode(value)
                }
            )?
        })*

        /// Every RPC method name sent by this frontend, verified by `tests/documented_protocol.rs`.
        pub const SENT: &[&str] = &[$($name),*];
        /// Every RPC request struct name paired with its method name.
        pub const SENT_REQUESTS: &[(&'static str, &'static str)] = &[
            $((stringify!($request), $name)),*
        ];
    };
}

macro_rules! notes {
    ($($payload:ty => $name:literal;)*) => {
        $(impl Note for $payload {
            const NAME: &'static str = $name;
        })*

        /// Every notification name handled by this frontend, verified by `tests/documented_protocol.rs`.
        pub const RECEIVED_NOTES: &[&str] = &[$($name),*];
    };
}

methods! {
    Hello           => "core.hello",         Greeting;
    Shutdown        => "core.shutdown",      Acknowledged;
    WholeState      => "merge.state",        State, decode_state;
    AddFiles        => "merge.addFiles",     AddedState, decode_added_state;
    AddAttachments    => "merge.addAttachments",    State, decode_state;
    RemoveAttachments => "merge.removeAttachments", State, decode_state;
    VerifyTrack<'_> => "merge.verifyTrack", TrackVerified;
    InstallEncodedTrack<'_> => "merge.installEncodedTrack", StateReply<Replacement>;
    NewConfig       => "merge.new",           AddedState, decode_added_state;
    AppendFiles     => "merge.appendFiles",  State, decode_state;
    AppendOpenFiles => "merge.appendFiles",  State, decode_state;
    UnappendFiles   => "merge.unappendFiles", State, decode_state;
    RemoveFiles     => "merge.removeFiles",  State, decode_state;
    OpenConfig      => "merge.open",         State, decode_state;
    SaveConfig      => "merge.save",         Acknowledged;
    MoveFiles       => "merge.moveFiles",    MoveReply;
    MoveTracks      => "merge.moveTracks",   MoveReply;
    Undo            => "merge.undo",         State, decode_state;
    Redo            => "merge.redo",         State, decode_state;
    SetTrack        => "merge.setTrack",     StateReply<TrackEditDetails>;
    EditTracks      => "merge.editTracks",   StateReply<TrackEditDetails>;
    Languages<'_>   => "prefs.languages",    Vocabulary;
    FileTypes       => "prefs.fileTypes",    SupportedTypes;
    TrackSchema     => "merge.trackSchema",  Schema;
    ChaptersOf      => "merge.chaptersOf",   Chapters;
    ViewAttachment<'_> => "merge.viewAttachment", Viewable;
    CoverArtContext => "merge.coverArt", CoverCatalog;
    PreviewCoverArt => "merge.previewCoverArt", CoverPlan;
    ApplyCoverArt => "merge.applyCoverArt", State, decode_state;
    EditTags<'_>    => "merge.editTags",     Tagged;
    ReplaceMetadata => "merge.replaceMetadata", State, decode_state;

    SetCopy         => "merge.setCopy",      StateReply<CopyDetails>;
    SetGlobal       => "merge.set",          StateReply;
    Run             => "merge.run",          StateReply;
    Abort           => "merge.abort",        StateReply;
    Extract         => "merge.extract",      StateReply;
    AbortExtract    => "merge.abortExtract", StateReply;
    Measure         => "merge.measure",      Acknowledged;

    Probe           => "encode.probe",       Ffmpeg;
    Encoders        => "encode.encoders",    Listing;
    Source          => "encode.source",      About;
    Encode          => "encode.run",         Acknowledged;
    AbortEncode     => "encode.abort",       Acknowledged;
}

notes! {
    Progress => "merge.progress";
    Line     => "merge.line";
    Finished => "merge.finished";
    Measured => "merge.measured";
    ExtractProgress => "merge.extractProgress";
    ExtractLine     => "merge.extractLine";
    ExtractFinished => "merge.extractFinished";
    EncodeProgress => "encode.progress";
    EncodeFinished => "encode.finished";
}

pub(crate) fn misshapen(error: serde_json::Error) -> CallError {
    CallError::Protocol(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incomplete_snapshot_is_a_protocol_error_for_every_reply_shape() {
        let reply = serde_json::json!({
            "global": {}, "files": [], "tracks": [], "measuring": [], "muxing": false,
            "undo": {}, "redo": {}, "future": 1,
        });
        assert!(WholeState::decode_reply(reply.clone()).is_ok());

        let mut missing = reply.clone();
        missing.as_object_mut().unwrap().remove("muxing");
        for result in [
            AddFiles::decode_reply(missing.clone()).map(|r| r.state),
            MoveFiles::decode_reply(missing.clone()).map(|r| r.state),
            InstallEncodedTrack::decode_reply(serde_json::json!({"track": "t1", "state": missing.clone()}))
                .map(|r| r.state),
            SetTrack::decode_reply(serde_json::json!({"applied": [], "skipped": [], "state": missing}))
                .map(|r| r.state),
        ] {
            assert!(matches!(
                result,
                Err(CallError::Protocol(error)) if error.contains("muxing")
            ));
        }
        assert!(matches!(
            SetTrack::decode_reply(serde_json::json!({"applied": [], "state": reply})),
            Err(CallError::Protocol(error)) if error.contains("skipped")
        ));
    }

    #[test]
    fn the_keys_on_the_wire_are_the_ones_the_core_reads() {
        let moved = serde_json::to_value(MoveTracks {
            tracks: vec!["t1".into()],
            direction: Direction::Up,
            after_move: Some(MoveCheckpoint("14".into())),
        })
        .unwrap();
        assert_eq!(
            moved,
            serde_json::json!({ "tracks": ["t1"], "direction": "up", "afterMove": "14" })
        );
        assert_eq!(
            serde_json::to_value(Direction::Down).unwrap(),
            serde_json::json!("down")
        );
    }

    #[test]
    fn an_ending_nobody_recognises_is_a_failure_rather_than_a_dropped_message() {
        let read = |status: &str| {
            serde_json::from_value::<Finished>(serde_json::json!({ "status": status }))
                .expect("should parse")
                .status
        };

        assert_eq!(read("ok"), Outcome::Ok);
        assert_eq!(read("warnings"), Outcome::Warnings);
        assert_eq!(read("aborted"), Outcome::Aborted);
        assert_eq!(read("failed"), Outcome::Failed);
        assert_eq!(
            read("something-new"),
            Outcome::Failed,
            "an unknown ending must not discard the message"
        );

        let bare: Finished = serde_json::from_value(serde_json::json!({})).expect("should parse");
        assert_eq!(bare.status, Outcome::Failed);
        assert_eq!(bare.warnings, 0);
        assert!(bare.error.is_none());
    }

    #[test]
    fn a_finished_mux_carries_its_warnings_and_a_failed_one_its_reason() {
        let ran: Finished = serde_json::from_value(
            serde_json::json!({ "status": "warnings", "exitCode": 1, "warnings": 3, "errors": 0, "recoveredIncompleteInput": true }),
        )
        .expect("the completed path should parse");
        assert_eq!((ran.status, ran.warnings), (Outcome::Warnings, 3));
        assert!(ran.recovered_incomplete_input);

        let threw: Finished = serde_json::from_value(
            serde_json::json!({ "status": "failed", "error": "no such file" }),
        )
        .expect("the exception path should parse");
        assert_eq!(threw.error.as_deref(), Some("no such file"));
    }

    #[test]
    fn a_reply_nothing_reads_requires_nothing() {
        assert!(
            serde_json::from_value::<Acknowledged>(serde_json::json!({ "started": true })).is_ok()
        );
        assert!(serde_json::from_value::<Acknowledged>(serde_json::json!({})).is_ok());
    }

    #[test]
    fn a_payload_that_will_not_parse_is_no_payload() {
        let note = |params: serde_json::Value| Notification {
            method: Line::NAME.to_owned(),
            params,
        };

        let read: Option<Line> =
            payload(&note(serde_json::json!({ "text": "x", "kind": "warning" })));
        assert_eq!(read.map(|line| line.kind), Some("warning".to_owned()));

        let missing: Option<Line> = payload(&note(serde_json::json!({ "kind": "warning" })));
        assert!(missing.is_none());
    }

    #[test]
    fn greeting_requires_matching_core_protocol_with_path_and_rebuild_hint() {
        let exe = std::path::Path::new("/tmp/custom/mkvtoolnix-core");
        let ok = Greeting {
            protocol: CORE_PROTOCOL_VERSION,
            version: "104.0".to_owned(),
            capabilities: Vec::new(),
        };
        assert!(ok.check_core(exe).is_ok());

        for bad in [1, CORE_PROTOCOL_VERSION + 1] {
            let err = Greeting {
                protocol: bad,
                version: "104.0".to_owned(),
                capabilities: Vec::new(),
            }
            .check_core(exe)
            .expect_err("mismatched protocol must fail");
            assert!(err.contains("/tmp/custom/mkvtoolnix-core"), "{err}");
            assert!(err.contains(&format!("protocol {bad}")), "{err}");
            assert!(err.contains(&format!("protocol {CORE_PROTOCOL_VERSION}")), "{err}");
            assert!(err.contains("just"), "{err}");
        }
    }

    #[test]
    fn verify_track_and_set_copy_require_strict_wire_replies() {
        assert!(VerifyTrack::decode_reply(serde_json::json!({ "ok": true })).is_ok_and(|v| v.ok));
        assert!(VerifyTrack::decode_reply(serde_json::json!({ "ok": false })).is_ok_and(|v| !v.ok));
        assert!(matches!(
            VerifyTrack::decode_reply(serde_json::json!({})),
            Err(CallError::Protocol(_))
        ));
        assert!(matches!(
            VerifyTrack::decode_reply(serde_json::json!({ "ok": "true" })),
            Err(CallError::Protocol(_))
        ));

        let empty_state = serde_json::json!({
            "global": {}, "files": [], "tracks": [], "measuring": [], "muxing": false,
            "undo": {}, "redo": {},
        });
        assert!(
            SetCopy::decode_reply(serde_json::json!({ "applied": [false], "state": empty_state }))
                .is_ok_and(|r| r.details.applied == vec![false])
        );
        for bad_applied in [serde_json::json!(false), serde_json::json!(null)] {
            assert!(matches!(
                SetCopy::decode_reply(serde_json::json!({ "applied": bad_applied, "state": empty_state })),
                Err(CallError::Protocol(_))
            ));
        }
        assert!(matches!(
            SetCopy::decode_reply(serde_json::json!({ "state": empty_state })),
            Err(CallError::Protocol(_))
        ));
    }
}
