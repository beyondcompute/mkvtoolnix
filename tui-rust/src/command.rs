//! Intentions sent across a process boundary.
//!
//! A command says what the user wants without saying which key, pointer gesture
//! or widget produced it. Keeping this vocabulary outside the TUI state machine
//! makes the protocol-facing half visible to another frontend without claiming
//! that the TUI's navigation is reusable.

/// A request a sidecar has to answer. Returned rather than performed, so that
/// navigation stays pure and testable and every RPC happens in one place.
///
/// `must_use` because dropping one silently means the user acted and nothing
/// happened.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetCopy {
        track: String,
        copy: bool,
    },
    /// Several tracks at once. The core has no bulk setCopy, so this is a list
    /// the caller walks -- but it is one *intention*, and a front-end that
    /// issued twenty-six separate actions would report twenty-six outcomes for
    /// something the user did once.
    SetCopyMany {
        tracks: Vec<String>,
        copy: bool,
    },
    Undo,
    Redo,
    /// Ask the sidecar what a track is, then open the box on it.
    ProbeSource {
        track: String,
    },
    /// Files joining the configuration, muxed beside what is already there.
    AddFiles {
        paths: Vec<String>,
    },
    /// A file concatenated onto another: part two of a film, one track
    /// continuing into another. mkvmerge means something different by this than
    /// by adding, so it is a different request and a different key.
    AppendFiles {
        paths: Vec<String>,
        /// The file they are appended onto. Named as the protocol names it, and
        /// as `merge.canDrop` names the same idea: one word for "the object this
        /// attaches to", spelled the same in the request, on the wire and in the
        /// core. It was `to` here and `target` there, which cost an append that
        /// could never work -- see the note in `session::apply`.
        target: String,
    },
    /// Stand an appended file on its own: no longer part of the file above it, but
    /// a file of its own with its own tracks.
    ///
    /// Two calls rather than one, because the core has no operation for it -- and
    /// the Qt GUI has none either: appending is decided when a file is added, and
    /// its drag-and-drop refuses both directions of the change. So this closes the
    /// file and opens it again, which is what a person would otherwise do by hand,
    /// and the state that comes back is the answer.
    ///
    /// It costs what re-reading a file costs, and the status line says so: the
    /// file's tracks return at the end of the order with the ticks identification
    /// gives them, and the undo stack clears, because adding and removing files is
    /// what clears it.
    ///
    /// Only for a file that *is* appended. The other direction -- making a
    /// top-level file appended -- is the same two calls with the other one, and it
    /// is not here: removing a file removes everything appended to it, so doing it
    /// to a file with children of its own would drop them.
    Detach {
        file: String,
        path: String,
    },
    /// A saved configuration, which replaces the one open rather than joining
    /// it. Confirmed before it is sent, because it discards work and the undo
    /// stack cannot take it back -- the records name objects that stop existing.
    OpenConfig {
        path: String,
    },
    RemoveFiles {
        files: Vec<String>,
    },
    /// Re-encode a track, through the encoder sidecar rather than the core.
    /// mkvmerge cannot transcode by design, so this is the one request in the
    /// program that does not go to `mkvtoolnix-core` at all.
    Encode {
        track: String,
        codec: Option<String>,
        bitrate: Option<String>,
    },
    /// Stop the running re-encode. Nothing is left behind; the sidecar removes
    /// its own output, which is what lets the message say so plainly.
    AbortEncode,
    /// Move a file one position within the list it is in.
    ///
    /// One position per call, as the core offers it, and never past the end of its
    /// own band: see `App::file_step` for why the front-end stops there.
    MoveFiles {
        files: Vec<String>,
        up: bool,
    },
    MoveTracks {
        tracks: Vec<String>,
        up: bool,
    },
    SetGlobal {
        key: String,
        value: String,
    },
    Mux,
    Abort,
    /// One property, many tracks. The core takes a map and applies it across a
    /// list; one key is all any surface here sets at a time, and naming it
    /// singular keeps the reply's `skipped` easy to word.
    SetTrack {
        tracks: Vec<String>,
        property: String,
        value: serde_json::Value,
    },
}
