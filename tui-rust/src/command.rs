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
    /// file is identified again, so its tracks are new rows with the ticks adding
    /// a file gives them -- any you had changed on that file are back to the
    /// defaults -- and the undo stack clears, because adding and removing files is
    /// what clears it.
    ///
    /// It used to say the tracks "return at the end of the order", which is not
    /// what happens: measured, they land where a newly added file's tracks land,
    /// which for a file appended to a like-for-like parent is roughly where they
    /// were.
    ///
    /// Only for a file that *is* appended. The other direction -- making a
    /// top-level file appended -- is the same two calls with the other one, and it
    /// is not here: removing a file removes everything appended to it, so doing it
    /// to a file with children of its own would drop them.
    Detach {
        file: String,
        path: String,
    },
    /// Put a top-level file back into a relationship: appended onto the nearest
    /// top-level file above it.
    ///
    /// The mirror of `Detach`, and the same two calls in the other order -- close
    /// it, open it again with `appendFiles` this time. The target is the file
    /// above rather than a file you pick, because a list has an above and picking
    /// one would need a second gesture for something that has one sensible answer.
    ///
    /// Refused for a file with appended files of its own: closing it takes them
    /// with it, and an operation that silently drops two other files is not one
    /// this key should offer. It is dark there, as it is on the first file, which
    /// has nothing above it to join.
    Reappend {
        file: String,
        path: String,
        /// The file it joins, named as the protocol names it.
        target: String,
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

impl Request {
    /// Whether this can put a file in the configuration that was not there
    /// before -- and so whether the sizes of its tracks are still unknown.
    ///
    /// A method with an exhaustive match rather than a flag set by hand in the
    /// arms that need it: the reason a file opened after startup showed no size
    /// all session is that the one place which asked for a scan was startup, and
    /// nothing about adding a file said it should. Now the question is asked of
    /// the request, so a new way to bring a file in has to answer it before it
    /// compiles.
    ///
    /// Not the same as "changes the configuration": a scan is a pass over the
    /// whole file, and a tick or a reorder cannot make one necessary.
    pub fn brings_files(&self) -> bool {
        match self {
            // A file this session has never seen, or a whole configuration of
            // them.
            Self::AddFiles { .. } | Self::AppendFiles { .. } | Self::OpenConfig { .. } => true,
            // Both close a file and open it again. The core keeps measurements
            // per file id and the id is minted fresh, so what it knew about the
            // old one does not transfer -- the same file has to be read again.
            Self::Detach { .. } | Self::Reappend { .. } => true,
            // The encoder's output is added with `AddFiles` by the path that
            // runs it, so it is covered above rather than here.
            Self::Encode { .. } | Self::AbortEncode => false,

            // Undo and redo can. Closing a file is undoable now -- the core's
            // record owns what it removed -- so a step can put a file back, and
            // a file that is back wants its sizes again. It comes back with the
            // id it had, so a scan that already finished is still known and the
            // ask costs a round trip; one that was cancelled when it closed is
            // started again.
            Self::Undo | Self::Redo => true,

            Self::SetCopy { .. }
            | Self::SetCopyMany { .. }
            | Self::ProbeSource { .. }
            | Self::RemoveFiles { .. }
            | Self::MoveFiles { .. }
            | Self::MoveTracks { .. }
            | Self::SetGlobal { .. }
            | Self::Mux
            | Self::Abort
            | Self::SetTrack { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_knows_whether_it_can_bring_a_file_in() {
        // The three ways a file arrives, and the one that closes a file and
        // opens it again -- which needs a scan for the same reason a fresh file
        // does: the core keeps what it measured against a file id, and detaching
        // mints a new one.
        let path = || "/media/incoming/Show.mkv".to_owned();

        assert!(Request::AddFiles { paths: vec![path()] }.brings_files());
        assert!(Request::AppendFiles { paths: vec![path()], target: "f0".to_owned() }.brings_files());
        assert!(Request::OpenConfig { path: path() }.brings_files());
        assert!(Request::Detach { file: "f1".to_owned(), path: path() }.brings_files());

        // And the ones that must not: a scan is a pass over the whole file, so
        // asking for one after every edit would read gigabytes because a tick
        // moved.
        assert!(!Request::SetCopy { track: "t0".to_owned(), copy: true }.brings_files());
        // Undo can put a closed file back, so it asks for a scan like any other
        // way of bringing one in. It used to be false, on the grounds that every
        // method changing the file list cleared the stack -- which stopped being
        // true when closing a file became undoable.
        assert!(Request::Undo.brings_files());
        assert!(Request::Redo.brings_files());
        assert!(!Request::RemoveFiles { files: vec!["f0".to_owned()] }.brings_files());
        assert!(!Request::MoveFiles { files: vec!["f0".to_owned()], up: true }.brings_files());
        assert!(!Request::Mux.brings_files());
    }
}
