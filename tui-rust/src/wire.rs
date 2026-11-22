//! The messages, as the protocol spells them.
//!
//! One declaration per method, carrying its dispatch name, the parameters it
//! takes and the shape of what it answers. That is the whole point: every name
//! that crosses the process boundary is written once, in a table a reader can
//! check against
//! [`../../doc/frontend-decoupling/protocol.md`](../../doc/frontend-decoupling/protocol.md),
//! and a call site names a field instead of a string.
//!
//! This exists because of two defects that lesson 10 of `learnings.md` predicted
//! and the inventory beside it did not count. `merge.appendFiles` takes `target`
//! and this front-end sent `to`; `merge.removeFiles` took `files` and it sent
//! `ids`. Both were `json!({ ... })` literals -- a `Value` assembled by hand, in
//! which a field name is a string nothing checks. Appending answered "no such
//! file: " and named none; removing answered ok and removed nothing.
//!
//! **Not [`crate::command::Request`].** A request is what the application wants;
//! these are how it is said. They are deliberately different types, because they
//! are not the same shape: `Request::Encode` becomes an `encode.run` plus
//! bookkeeping, `Request::MoveTracks` gains a `continues` flag that lives in the
//! event loop rather than in the intention, and `Request::SetCopyMany` is the
//! same method as `Request::SetCopy` in its plural form. Folding the two together
//! would put the protocol's spelling into the vocabulary the front-end thinks in.

use serde::{Deserialize, Serialize};

use crate::core::client::{CallError, Notification};
use crate::model::{Language, State};

/// A request: its name, its parameters, and what comes back.
///
/// Implemented through the table at the bottom of this module, so the name and
/// the reply type sit on one line beside each other.
pub trait Method: Serialize {
    const NAME: &'static str;
    type Reply: serde::de::DeserializeOwned;

    fn decode_reply(value: serde_json::Value) -> Result<Self::Reply, CallError> {
        serde_json::from_value(value).map_err(misshapen)
    }
}

/// A notification, and the name it arrives under.
pub trait Note: serde::de::DeserializeOwned {
    const NAME: &'static str;
}

/// A reply whose contents nothing reads.
///
/// Accepts any object and requires nothing of it, deliberately. Declaring the
/// fields of an answer we throw away would invent a failure mode: a core that
/// stopped sending one would start failing a call that never looked. What each of
/// these really answers is in protocol.md, and the moment something here wants to
/// read one, it gets a struct of its own.
#[derive(Debug, Deserialize)]
pub struct Acknowledged {}

/// A notification's payload, or nothing when it is not shaped like one.
///
/// Nothing rather than a default. A payload that will not parse is a message we
/// did not understand, and the zero value of one is how a renamed field becomes a
/// confident wrong answer -- which is the whole of lesson 10.
pub fn payload<N: Note>(note: &Notification) -> Option<N> {
    serde_json::from_value(note.params.clone()).ok()
}

/// Which way a move goes.
///
/// An enum rather than the strings "up" and "down" at the call site, which is
/// where it was: two spellings of a direction that the core matches literally,
/// and `params[Q("direction")].toString() == Q("up")` means anything that is not
/// exactly "up" is a move downwards.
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

/// Asks either server to stop.
///
/// The one method that was still travelling as a string with a hand-built params
/// object, in `Client::shutdown`, because it is sent by the transport rather than
/// by the application -- which is exactly the sort of place a survey of call sites
/// walks past. It answers `{stopping}` and nothing reads it.
#[derive(Serialize)]
pub struct Shutdown {}

#[derive(Debug, Deserialize)]
pub struct Greeting {
    /// Required, unlike everything else here that is not read: the event loop
    /// refuses to start against a protocol it does not know, so a handshake
    /// without one is not a handshake.
    pub protocol: i64,
    pub version: String,
    pub capabilities: Vec<String>,
}

impl Greeting {
    pub fn check_core(&self) -> Result<(), String> {
        const REQUIRED: &[&str] = &[
            "merge",
            "structure",
            "notifications",
            "trackEditing",
            "undo",
            "languages",
            "encodedTrack",
        ];
        if self.protocol != 1 {
            return Err(format!(
                "the core speaks protocol {}, this front-end speaks 1",
                self.protocol
            ));
        }
        let missing: Vec<_> = REQUIRED
            .iter()
            .copied()
            .filter(|required| !self.capabilities.iter().any(|offered| offered == required))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "{} is missing required capabilities: {}",
                self.version,
                missing.join(", ")
            ));
        }
        Ok(())
    }
}

fn decode_state(value: serde_json::Value) -> Result<State, CallError> {
    state_from_wire(value).map_err(CallError::Protocol)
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

/// The whole configuration, which every mutating call also answers with.
#[derive(Serialize)]
pub struct WholeState {}

#[derive(Serialize)]
pub struct AddFiles {
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct InstallEncodedTrack<'a> {
    pub track: &'a str,
    pub path: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct InstalledTrack {
    pub track: String,
    #[serde(deserialize_with = "deserialize_state")]
    pub state: State,
}

/// The configuration a session starts from.
///
/// `merge.new` discards what is open and clears the undo stack; giving it paths
/// says "start over from these". That is what the files named on the command line
/// are -- a starting point rather than an edit -- and sending them through
/// `AddFiles` instead put them on the stack, so the first `u` of a session closed
/// the file you had asked for.
#[derive(Serialize)]
pub struct NewConfig {
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct AppendFiles {
    pub paths: Vec<String>,
    /// The file they are concatenated onto. `target`, as the core reads it and as
    /// `merge.canDrop` names the same idea -- this is the field the bug was in.
    pub target: String,
}

/// Files already open, moved onto another one.
///
/// The same method as [`AppendFiles`], taking `files` instead of `paths` -- one of
/// the two, not both, the shape `merge.setCopy` uses for `track` and `tracks`. Two
/// structs rather than one with optional fields, for the same reason `SetCopy` and
/// `SetCopyMany` are two: a struct that could carry both would be a request the
/// core refuses.
#[derive(Serialize)]
pub struct AppendOpenFiles {
    pub files: Vec<String>,
    pub target: String,
}

/// An appended file, back out on its own.
///
/// The file moves rather than being closed and opened again, so it is the same
/// file afterwards: same id, same selections, and what a scan measured is still
/// known. It used to be `removeFiles` then `addFiles`, which cost all three and
/// took two presses of `u` to take back.
#[derive(Serialize)]
pub struct UnappendFiles {
    pub files: Vec<String>,
}

#[derive(Serialize)]
pub struct RemoveFiles {
    /// `files`, as protocol.md promises. The core read `ids` and nothing
    /// compared the two, so this asked to remove nothing and was told it worked.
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

/// One position, within the list the file is in.
///
/// The core's mover carries an appended file off the end of its parent's band and
/// re-parents it onto the neighbour. That is a change of relationship rather than a
/// reorder, so the front-end does not send the step that would -- see
/// `App::file_step`.
#[derive(Serialize)]
pub struct MoveFiles {
    pub files: Vec<String>,
    pub direction: Direction,
    /// Folds this step into the one before it, so a drag is one thing to undo.
    /// The track mover has always sent it; a file move is recorded now, so it
    /// needs it too.
    pub continues: bool,
}

#[derive(Serialize)]
pub struct MoveTracks {
    pub tracks: Vec<String>,
    pub direction: Direction,
    /// Folds this move into the one before it, for undo. A drag crosses one row
    /// per call and is one gesture; only the front-end knows where it ends.
    pub continues: bool,
}

#[derive(Serialize)]
pub struct Undo {}

#[derive(Serialize)]
pub struct Redo {}

/// One track's copy flag.
///
/// Two structs for one method rather than one with two optional fields: the core
/// takes `track` or `tracks` and not both, and a struct that could carry both --
/// or neither -- would be a shape the protocol refuses.
#[derive(Serialize)]
pub struct SetCopy {
    pub track: String,
    pub copy: bool,
}

/// One track's copy flag, as half of a gesture.
///
/// A third struct rather than an optional field, for the reason the other two are
/// separate: a keystroke must not carry `continues`, and a struct that can omit it
/// makes forgetting it the default.
#[derive(Serialize)]
pub struct SetCopyContinuing {
    pub track: String,
    pub copy: bool,
    pub continues: bool,
}

/// Several tracks' copy flags, in one call.
///
/// One call rather than one per track, because keeping or dropping every tags row
/// is one decision and arriving as one call is what makes it one thing to undo.
#[derive(Serialize)]
pub struct SetCopyMany {
    pub tracks: Vec<String>,
    pub copy: bool,
}

/// The same method with `continues`, for a run of edits that is one gesture.
///
/// A second struct rather than an optional field, as with `SetCopy` and
/// `SetCopyMany`: one keystroke is one step and must not carry the flag, and a
/// struct that could omit it makes forgetting it the default.
#[derive(Serialize)]
pub struct SetTrackMany {
    pub tracks: Vec<String>,
    pub props: serde_json::Map<String, serde_json::Value>,
    /// Folds this call into the one before it. False on the first of a run, true
    /// on the rest.
    pub continues: bool,
}

#[derive(Serialize)]
pub struct SetTrack {
    pub tracks: Vec<String>,
    /// The one place a `Value` still crosses this boundary outbound, and it
    /// belongs here: which property is being set is chosen by the cell under the
    /// cursor, and their values are variously flags, strings and numbers.
    ///
    /// It could be checked against `merge.trackSchema`, and deliberately is not:
    /// that would keep a second copy of the rules the core owns. The core answers
    /// `skipped` with a reason instead, which [`Edited`] carries and the status
    /// line reports -- an unknown property is refused rather than guessed at.
    pub props: serde_json::Map<String, serde_json::Value>,
}

/// Installs an edited chapters/tags file for the row it supersedes. An empty
/// path restores the embedded content.
#[derive(Serialize)]
pub struct ReplaceMetadata {
    pub track: String,
    pub path: String,
}

/// What `merge.setTrack` answers: what it wrote, what it declined, and the state.
#[derive(Debug, Deserialize)]
pub struct Edited {
    #[allow(dead_code)]
    pub applied: Vec<serde_json::Value>,
    pub skipped: Vec<Skipped>,
    #[serde(deserialize_with = "deserialize_state")]
    pub state: State,
}

/// One track an edit did not reach, and why.
#[derive(Debug, Deserialize)]
pub struct Skipped {
    #[allow(dead_code)]
    pub id: String,
    /// `appended`, `type-mismatch`, `nothing-applicable`. Kept as the core's word
    /// and turned into a sentence at the presentation edge, so a reason this
    /// front-end has not heard of is still reported rather than swallowed.
    pub reason: String,
}

#[derive(Serialize)]
pub struct SetGlobal {
    pub key: String,
    pub value: String,
}

#[derive(Serialize)]
pub struct Run {
    pub overwrite: bool,
}

#[derive(Serialize)]
pub struct Abort {}

#[derive(Serialize)]
pub struct Measure {}

#[derive(Serialize)]
pub struct Languages<'a> {
    pub query: &'a str,
    /// A page, not the vocabulary: there are 8,783 of them.
    pub limit: u32,
}

#[derive(Debug, Deserialize)]
pub struct Vocabulary {
    pub languages: Vec<Language>,
}

/// The chapters inside a source file.
///
/// The one read that opens a file: a chapters row reports a count, because a
/// count is all muxing needs. Asked when somebody wants to edit them.
#[derive(Serialize)]
pub struct ChaptersOf {
    pub file: String,
}

/// The other read that opens a file. An attachment's bytes are only in there.
#[derive(Serialize)]
pub struct ViewAttachment<'a> {
    pub track: String,
    /// Where to put it. Ours to choose, and deliberately not the run's scratch
    /// directory -- see `paths::viewing`.
    pub into: &'a str,
}

/// One tags row's XML, written to be edited and handed back.
///
/// A tags row reports a count, because a count is all muxing needs; what the tags
/// say is only in the file. What comes back from the editor is given to mkvmerge as
/// `--global-tags` or as a track's `tags`, both of which are paths.
#[derive(Serialize)]
pub struct EditTags<'a> {
    pub track: String,
    pub into: &'a str,
}

/// Where a tags document was written. The path and nothing else -- the row already
/// carries a count, and a second one counted differently is two numbers for one row.
#[derive(Debug, Deserialize)]
pub struct Tagged {
    pub path: String,
}

/// What the core wrote, and what it turned out to be.
///
/// `kind` is sniffed from the bytes, never the type the file declared, and the
/// extension of `path` is derived from it. Neither the name nor the type in the
/// container is used for anything. See `doc/frontend-decoupling/protocol.md`.
#[derive(Debug, Deserialize)]
pub struct Viewable {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
}

#[derive(Debug, Deserialize)]
pub struct Chapters {
    pub chapters: Vec<Chapter>,
    /// More than one means the flattening lost which was which, and no comment
    /// can put that back.
    pub editions: u32,
}

/// One chapter, as a flat list can hold it.
///
/// The core answers all of them -- nested, hidden and disabled included, which
/// `mkvextract` drops -- with what each one is beside it. What to *say* about that
/// is this side's business.
#[derive(Debug, Clone, Deserialize)]
pub struct Chapter {
    /// Spelled as the simple format spells it: `00:00:00.000`.
    pub at: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub edition: u32,
    /// The name of the chapter this one sits inside, when it does.
    #[serde(rename = "nestedUnder", default)]
    pub nested_under: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub disabled: bool,
    /// The names a flat list cannot hold: one per further language.
    #[serde(rename = "alsoCalled", default)]
    pub also_called: Vec<Named>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Named {
    pub language: String,
    pub name: String,
}

/// The track properties, their kinds and what they apply to. Asked once.
///
/// The core's answer rather than a table kept here, for the reason `session.rs`
/// already gives about `skipped`: deciding for ourselves which properties apply
/// to which kind of track means keeping a second copy of rules the core owns,
/// and the copy is wrong the first time one of them changes.
///
/// What reads it is the file handed to `$EDITOR`: which lines a track gets, what
/// a value may be, and the guidance in the comments all come from here, so the
/// help inside the file cannot drift from the rules it describes.
#[derive(Serialize)]
pub struct TrackSchema {}

#[derive(Debug, Deserialize)]
pub struct Schema {
    pub properties: Vec<Property>,
}

/// One property a track can carry.
#[derive(Debug, Clone, Deserialize)]
pub struct Property {
    pub key: String,
    /// What the Qt GUI calls it, for a heading a person reads.
    pub label: String,
    /// `string`, `bool`, `enum`, `language`, `unsigned`, `path`.
    pub kind: String,
    /// The kinds of track it applies to: `audio`, `video`, `subtitles`,
    /// `chapters`. A property offered on a row it does not apply to is a line
    /// the core would decline.
    #[serde(rename = "appliesTo", default)]
    pub applies_to: Vec<String>,
    /// The permitted values, when `kind` is `enum`.
    #[serde(default)]
    pub choices: Vec<String>,
    /// What a valid value looks like, where the kind cannot say.
    ///
    /// Absent for most: a bool is yes or no and an enum publishes its choices. Sent
    /// for the `string` properties that have a syntax of mkvmerge's own -- a delay,
    /// a stretch factor, a default duration -- where "text" describes none of them.
    #[serde(default)]
    pub hint: String,
    /// Whether an appended track refuses it: an appended track takes its
    /// identity from the one it follows.
    #[serde(rename = "skipWhenAppended", default)]
    pub skip_when_appended: bool,
}

impl Property {
    /// Whether this property applies to a row of that kind.
    pub fn applies_to(&self, kind: &str) -> bool {
        self.applies_to.iter().any(|named| named == kind)
    }

    /// Whether this is a path to a file that has to exist.
    ///
    /// Its own kind in the core's table rather than a list of keys here, which
    /// would be a second copy of that table and wrong the first time a property is
    /// added to it.
    pub fn is_a_path(&self) -> bool {
        self.kind == "path"
    }
}

/// What this build of mkvmerge can read, asked once.
///
/// The core's answer rather than a list kept here: which extensions are media is
/// a fact about mkvmerge, it changes with the build -- one without libFLAC reads no
/// FLAC -- and a copy on this side would be right for one binary at best.
#[derive(Serialize)]
pub struct FileTypes {}

#[derive(Debug, Deserialize)]
pub struct SupportedTypes {
    pub types: Vec<FileType>,
}

/// One kind of file, named and with the extensions that mean it.
#[derive(Debug, Deserialize)]
pub struct FileType {
    /// mkvmerge's own name for it, for a picker that ever groups by type. Unread
    /// today, and declared because the protocol has it.
    #[allow(dead_code)]
    pub title: String,
    /// Bare and lower case -- `mkv`, not `*.mkv`.
    pub extensions: Vec<String>,
}

// ---------------------------------------------------------------------------
// The encoder sidecar
// ---------------------------------------------------------------------------

// Declared in `encode-protocol` and used from there rather than mirrored here,
// which is the difference between this seam and the core's. Both of its ends are
// Rust in one workspace, so a renamed field is a compile error on both sides
// instead of something three checks compare after the fact. The core is C++ and
// can only ever have the checks.
pub use encode_protocol::{
    About, Encoder, Finished as EncodeFinished, Listing, Probe as Ffmpeg,
    Progress as EncodeProgress,
};

pub use encode_protocol::{Outcome as EncodeOutcome, Run as Encode, SourceOf as Source};

/// The sidecar's requests that carry nothing.
///
/// Markers rather than the shared `Nothing`, because [`Method`] hangs a name off
/// the type: three methods that take no parameters need three types to hang three
/// names on. They serialise to the same `{}` it would.
#[derive(Serialize)]
pub struct Probe {}

#[derive(Serialize)]
pub struct Encoders {}

#[derive(Serialize)]
pub struct AbortEncode {}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

/// How far a mux or an encode has got.
#[derive(Debug, Deserialize)]
pub struct Progress {
    /// Absent when the sender does not know the length of what it is working on.
    /// Running and how-far are different facts, and a front-end told only the
    /// second cannot tell a silent encoder from a stopped one.
    ///
    /// Defaulted as well as optional, so a message with no `percent` key at all
    /// still parses: the fact that one arrived is the half that matters, and
    /// dropping the message would throw that away to be strict about the other.
    #[serde(default)]
    pub percent: Option<i64>,
}

/// A line of the muxer's output.
#[derive(Debug, Deserialize)]
pub struct Line {
    pub text: String,
    /// `info`, `warning` or `error`.
    pub kind: String,
}

/// How a mux or an encode ended.
#[derive(Debug, Deserialize)]
pub struct Finished {
    #[serde(default)]
    pub status: Outcome,
    /// Only on the path that ran to completion, so optional here.
    #[serde(default)]
    pub warnings: u64,
    /// Only on the path that threw, so optional here.
    #[serde(default)]
    pub error: Option<String>,
}

/// The four endings the two servers report.
///
/// An enum rather than a string, because the front-end says something different
/// for each and a fifth spelling has to land somewhere. It lands on `Failed`,
/// which is where the string comparison it replaces put it: an ending we cannot
/// read is not one to report as success. Same for an ending that arrives with no
/// status at all, which is why `Default` is `Failed` rather than `Ok`.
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
        // Through the string rather than through serde's enum handling, so an
        // unknown word is `Failed` instead of an error that would discard the
        // whole message -- and with it the fact that something ended at all.
        Ok(match String::deserialize(deserializer)?.as_str() {
            "ok" => Self::Ok,
            "warnings" => Self::Warnings,
            "aborted" => Self::Aborted,
            _ => Self::Failed,
        })
    }
}

/// A scan finished on one file.
#[derive(Debug, Deserialize)]
pub struct Measured {
    #[allow(dead_code)]
    pub file: String,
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

        /// Every method this front-end sends, from the table that declares them.
        ///
        /// Emitted by the macro rather than written out, so it cannot fall behind
        /// the declarations it lists -- which is also the reason to declare
        /// through the table and never by writing `impl Method` by hand: a method
        /// declared that way works, and is invisible to every check below. `tests/documented_protocol.rs` checks each
        /// against the protocol documents and insists every one of them is
        /// exercised there.
        pub const SENT: &[&str] = &[$($name),*];
    };
}

macro_rules! notes {
    ($($payload:ty => $name:literal;)*) => {
        $(impl Note for $payload {
            const NAME: &'static str = $name;
        })*
    };
}

methods! {
    Hello           => "core.hello",         Greeting;
    Shutdown        => "core.shutdown",      Acknowledged;
    WholeState      => "merge.state",        State, decode_state;
    AddFiles        => "merge.addFiles",     State, decode_state;
    InstallEncodedTrack<'_> => "merge.installEncodedTrack", InstalledTrack;
    NewConfig       => "merge.new",           State, decode_state;
    AppendFiles     => "merge.appendFiles",  State, decode_state;
    AppendOpenFiles => "merge.appendFiles",  State, decode_state;
    UnappendFiles   => "merge.unappendFiles", State, decode_state;
    RemoveFiles     => "merge.removeFiles",  State, decode_state;
    OpenConfig      => "merge.open",         State, decode_state;
    SaveConfig      => "merge.save",         Acknowledged;
    MoveFiles       => "merge.moveFiles",    State, decode_state;
    MoveTracks      => "merge.moveTracks",   State, decode_state;
    Undo            => "merge.undo",         State, decode_state;
    Redo            => "merge.redo",         State, decode_state;
    SetTrack        => "merge.setTrack",     Edited;
    SetTrackMany    => "merge.setTrack",     Edited;
    Languages<'_>   => "prefs.languages",    Vocabulary;
    FileTypes       => "prefs.fileTypes",    SupportedTypes;
    TrackSchema     => "merge.trackSchema",  Schema;
    ChaptersOf      => "merge.chaptersOf",   Chapters;
    ViewAttachment<'_> => "merge.viewAttachment", Viewable;
    EditTags<'_>    => "merge.editTags",     Tagged;
    ReplaceMetadata => "merge.replaceMetadata", State, decode_state;

    // Answered with something this front-end does not read. `setCopy` reports the
    // *effective* value, which it then re-reads the state for anyway -- and note
    // before typing it that `applied` is a bare value for one track and an array
    // for several, so a reader needs both shapes.
    SetCopy         => "merge.setCopy",      Acknowledged;
    SetCopyMany     => "merge.setCopy",      Acknowledged;
    SetCopyContinuing => "merge.setCopy",    Acknowledged;
    SetGlobal       => "merge.set",          Acknowledged;
    Run             => "merge.run",          Acknowledged;
    Abort           => "merge.abort",        Acknowledged;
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
}

// The encoder's notification payloads are the shared declarations too. They are
// distinct types from the core's rather than aliases of them, which is what stops
// a match arm reaching for the wrong protocol's status: the sidecar reports three
// endings and the core four.
notes! {
    EncodeProgress => "encode.progress";
    EncodeFinished => "encode.finished";
}

/// Turns a reply that will not parse into the error for exactly that.
///
/// `CallError::Protocol` already means "a reply that does not match the request",
/// which is what this is. It was `Io` at the three places that did this by hand,
/// which reads as a broken pipe.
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

        let mut missing = reply;
        missing.as_object_mut().unwrap().remove("muxing");
        assert!(matches!(
            AddFiles::decode_reply(missing.clone()),
            Err(CallError::Protocol(error)) if error.contains("muxing")
        ));
        let nested = serde_json::json!({"track": "t1", "state": missing});
        assert!(matches!(
            InstallEncodedTrack::decode_reply(nested),
            Err(CallError::Protocol(error)) if error.contains("muxing")
        ));
    }

    #[test]
    fn a_request_with_no_parameters_is_an_object_and_not_null() {
        // The core reads `params[Q("x")]`, which wants an object. A unit struct
        // would serialise to `null` here and every no-argument method would be
        // sending something the far side has to be lenient about.
        assert_eq!(
            serde_json::to_value(Undo {}).unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            serde_json::to_value(WholeState {}).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn the_keys_on_the_wire_are_the_ones_the_core_reads() {
        // The two that were wrong, pinned by name. protocol.md is checked against
        // the core by tests/corpus/rpc.rb; this is the third side of that
        // triangle -- what the application actually sends.
        let append = serde_json::to_value(AppendFiles {
            paths: vec!["a.mkv".into()],
            target: "f0".into(),
        })
        .unwrap();
        assert_eq!(
            append,
            serde_json::json!({ "paths": ["a.mkv"], "target": "f0" })
        );

        let remove = serde_json::to_value(RemoveFiles {
            files: vec!["f0".into()],
        })
        .unwrap();
        assert_eq!(remove, serde_json::json!({ "files": ["f0"] }));

        let moved = serde_json::to_value(MoveTracks {
            tracks: vec!["t1".into()],
            direction: Direction::Up,
            continues: false,
        })
        .unwrap();
        assert_eq!(
            moved,
            serde_json::json!({ "tracks": ["t1"], "direction": "up", "continues": false })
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

        // And one with no status at all still parses, because the alternative is
        // a mux that finished and a screen that never says so.
        let bare: Finished = serde_json::from_value(serde_json::json!({})).expect("should parse");
        assert_eq!(bare.status, Outcome::Failed);
        assert_eq!(bare.warnings, 0);
        assert!(bare.error.is_none());
    }

    #[test]
    fn a_finished_mux_carries_its_warnings_and_a_failed_one_its_reason() {
        // The two paths the core actually takes: one that ran, one that threw.
        let ran: Finished = serde_json::from_value(
            serde_json::json!({ "status": "warnings", "exitCode": 1, "warnings": 3, "errors": 0 }),
        )
        .expect("the completed path should parse");
        assert_eq!((ran.status, ran.warnings), (Outcome::Warnings, 3));

        let threw: Finished = serde_json::from_value(
            serde_json::json!({ "status": "failed", "error": "no such file" }),
        )
        .expect("the exception path should parse");
        assert_eq!(threw.error.as_deref(), Some("no such file"));
    }

    #[test]
    fn a_reply_nothing_reads_requires_nothing() {
        // Whatever `merge.run` answers, and whatever it answers next year.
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

        // A line with no text is not a line. Nothing, rather than an empty
        // string that would show as a blank status message.
        let missing: Option<Line> = payload(&note(serde_json::json!({ "kind": "warning" })));
        assert!(missing.is_none());
    }
}
