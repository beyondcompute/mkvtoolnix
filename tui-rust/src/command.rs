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
/// Which slice of the configuration goes to the editor.
///
/// The cursor decides what; the key decides how much. A row is everything about
/// one track, a column is one property of every track that has it -- which is
/// the pair a table is worst at, one being too many fields for a line and the
/// other twenty cells to walk to.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Every property this row can carry. Its id.
    Row(String),
    /// The chapters inside a source file, by the file's id. Reached from a
    /// chapters row, which is what somebody means by editing one.
    Chapters(String),
    /// One property, down every row that can carry it. Its `merge.setTrack` key.
    Column(String),
    /// The tags of one row, as XML, by the row's id.
    ///
    /// The row rather than the file, unlike `Chapters`: a file has one set of
    /// chapters and several sets of tags -- its own, and one per track -- and the
    /// table has a row for each. Which row is the whole question.
    Tags(String),
}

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
    /// The files this session was started with, from the command line.
    ///
    /// Its own request rather than an `AddFiles` at startup, because it means
    /// something different: this *is* the configuration, not an edit to one, and
    /// nothing preceded it to go back to. Sent as `merge.new`, which clears the
    /// undo stack -- so the first `u` of a session no longer closes the file you
    /// asked for.
    StartFrom {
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
    /// One call, and the file moves rather than going away and coming back. It
    /// used to be two -- close it, open the same path again -- because the core
    /// had no operation for it, and the Qt GUI still has none: appending is
    /// decided when a file is added and its drag-and-drop refuses to change it.
    /// That cost everything a re-read costs. The file was identified a second
    /// time, so what came back was a different object: new ids, the selections a
    /// newly added file gets rather than the ones you had set, and nothing left of
    /// what a scan had measured. It also took two presses of `u`, because two
    /// calls are two undo steps.
    ///
    /// `merge.unappendFiles` moves the file the core already has, so none of that
    /// happens and the status line has nothing to warn about.
    ///
    /// Only for a file that *is* appended; the core refuses it otherwise.
    Detach {
        file: String,
    },
    /// Put a top-level file back into a relationship: appended onto the nearest
    /// top-level file above it.
    ///
    /// The mirror of `Detach`, and the same single call with `files` instead of
    /// `paths`. The target is the file above rather than a file you pick, because
    /// a list has an above and picking one would need a second gesture for
    /// something that has one sensible answer.
    ///
    /// Refused for a file with appended files of its own -- by the core, and by
    /// the key, which is dark there. Only one level of appending exists, so its
    /// children would have nowhere to go.
    ///
    /// This one does change selections, and says so: an appended track takes the
    /// selection of the track it joins, because mkvmerge concatenates the two and
    /// a track that disagreed with the one it continues would be half in the
    /// output.
    Reappend {
        file: String,
        /// The file it joins, named as the protocol names it.
        target: String,
    },
    /// Hand part of the configuration to `$EDITOR`.
    ///
    /// The one request the session cannot carry out, because it needs the
    /// terminal and the terminal belongs to the event loop. Intercepted there,
    /// which turns it into a `SetMany` if anything was changed and into nothing
    /// if the editor was quit without saving.
    Externalise(Target),
    /// Write an attachment out and hand it to the desktop.
    ///
    /// Intercepted in the event loop like `Externalise`, and for the neighbouring
    /// reason: this one does not need the terminal, but it does spawn a process,
    /// and a test of the session must not launch an application on whoever is
    /// running it. The core is asked there and `viewer::show` called with what it
    /// answers.
    View {
        track: String,
    },
    /// The result of an editor session: a value per track, applied as one thing
    /// to take back.
    SetMany {
        edits: Vec<crate::document::Edit>,
    },
    /// Chapters, edited and written to a file, to be used instead of the ones
    /// inside a source file.
    ///
    /// One request rather than two because the halves must not come apart:
    /// mkvmerge takes chapters from the source *and* from `--chapters`, and
    /// measured, that puts both sets in the output -- two from the file and one
    /// from the edit came out as three. So the row that supplied them stops being
    /// copied in the same breath.
    UseChapters {
        path: String,
        /// The chapters row this replaces.
        instead_of: String,
    },
    /// Tags, edited and written to a file, to be used instead of the ones inside a
    /// source file.
    ///
    /// One request rather than two for the reason `UseChapters` is one: tags compose
    /// the same way. A source's tags are copied while its row is ticked and the
    /// edited file adds more, so setting the one without unticking the other puts
    /// both sets in the output.
    UseTags {
        path: String,
        /// The tags row this replaces, which is the row that stops being copied.
        instead_of: String,
        /// The stream whose `tags` property to set, or nothing for the file's own
        /// tags -- which are a global.
        ///
        /// Two calls behind one word, and the front-end picks because the row says
        /// which it is: a `global-tags` row is `globalTags`, and a `tags` row is the
        /// `tags` of the track it describes. That track is not the row -- a tags row
        /// carries the track id it is *about* -- which is what `State::tagged_track`
        /// is for.
        on: Option<String>,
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
            Self::AddFiles { .. }
            | Self::AppendFiles { .. }
            | Self::OpenConfig { .. }
            | Self::StartFrom { .. } => true,
            // The encoder's output is added with `AddFiles` by the path that
            // runs it, so it is covered above rather than here.
            Self::Encode { .. } | Self::AbortEncode => false,

            // Undo and redo can. Closing a file is undoable -- the core's record
            // owns what it removed -- so a step can put a file back, and a file
            // that is back wants its sizes again.
            //
            // Which is true of about one undo step in twenty, and this cannot tell
            // which: a request says what it is, not what the core will find. So
            // this asks after every step, and what stops that being a rescan of
            // every file is on the other side -- `merge.measure` skips a file it
            // has already measured. It did not, and this comment used to claim it
            // did: taking back a language change re-read every source file in the
            // configuration, half a minute per eight gigabytes.
            Self::Undo | Self::Redo => true,

            // Neither brings a file in. Both used to -- they closed a file and
            // opened it again, which mints a new id, and the core keeps what it
            // measured against the old one. The file moves now, so it arrives
            // knowing its own sizes.
            // Neither reads a file: one opens an editor on what is already
            // known, the other writes values back.
            // And this one reads a file without changing the configuration at all:
            // it copies an attachment out to be looked at, which puts nothing in
            // and takes nothing out.
            Self::Externalise(_)
            | Self::View { .. }
            | Self::SetMany { .. }
            | Self::UseTags { .. }
            | Self::UseChapters { .. }
            | Self::Detach { .. }
            | Self::Reappend { .. }
            | Self::SetCopy { .. }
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
        // The four ways a file this session has not read arrives.
        let path = || "/media/incoming/Show.mkv".to_owned();

        assert!(Request::AddFiles {
            paths: vec![path()]
        }
        .brings_files());
        assert!(Request::AppendFiles {
            paths: vec![path()],
            target: "f0".to_owned()
        }
        .brings_files());
        assert!(Request::OpenConfig { path: path() }.brings_files());
        assert!(Request::StartFrom {
            paths: vec![path()]
        }
        .brings_files());

        // And the two that move a file the core already has. They asked for a
        // scan while they were a close and an open, because that minted a new id
        // and the core keeps what it measured against the old one. Moving the
        // file keeps the id, so the sizes come with it.
        assert!(!Request::Detach {
            file: "f1".to_owned()
        }
        .brings_files());
        assert!(!Request::Reappend {
            file: "f1".to_owned(),
            target: "f0".to_owned()
        }
        .brings_files());

        // And the ones that must not: a scan is a pass over the whole file, so
        // asking for one after every edit would read gigabytes because a tick
        // moved.
        assert!(!Request::SetCopy {
            track: "t0".to_owned(),
            copy: true
        }
        .brings_files());
        // Undo can put a closed file back, so it asks for a scan like any other
        // way of bringing one in. It used to be false, on the grounds that every
        // method changing the file list cleared the stack -- which stopped being
        // true when closing a file became undoable.
        assert!(Request::Undo.brings_files());
        assert!(Request::Redo.brings_files());
        assert!(!Request::RemoveFiles {
            files: vec!["f0".to_owned()]
        }
        .brings_files());
        assert!(!Request::MoveFiles {
            files: vec!["f0".to_owned()],
            up: true
        }
        .brings_files());
        assert!(!Request::Mux.brings_files());
    }
}
