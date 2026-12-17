//! Intentions sent across a process boundary.
//!
//! Commands express what the user wants without coupling to the input gesture or
//! widget that produced them.

/// Slice of the configuration handed to `$EDITOR`.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Every property of a single track row, by track id.
    Row(String),
    /// Chapters row (embedded or standalone external), by track id.
    Chapters(String),
    /// One property across every applicable row, by `merge.setTrack` key.
    Column(String),
    /// The tags of one row as XML, by row id.
    Tags(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractKind {
    Subtitle { extension: String },
    Chapters { overridden: bool },
    Attachment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExtract {
    Nothing,
    AddUnselected,
    ImportChapters,
}

/// Request returned by navigation so state transitions stay pure and RPC happens in one place.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetCopy {
        track: String,
        copy: bool,
    },
    /// Toggle `copy` across multiple tracks in one call and undo step.
    SetCopyMany {
        tracks: Vec<String>,
        copy: bool,
    },
    Undo,
    Redo,
    /// Probe source track channels/bitrate on the encoder sidecar before opening the encode box.
    ProbeSource {
        track: String,
    },
    /// Add files muxed in parallel with existing inputs.
    AddFiles {
        paths: Vec<String>,
        attachments: Vec<String>,
    },
    AddAttachments {
        paths: Vec<String>,
    },
    /// Start a fresh configuration from command-line paths via `merge.new` (clears undo history).
    StartFrom {
        paths: Vec<String>,
    },
    /// Concatenate files onto `target`.
    AppendFiles {
        paths: Vec<String>,
        target: String,
    },
    /// Promote an appended file to top-level in place via `merge.unappendFiles`.
    Detach {
        file: String,
    },
    /// Append an open top-level file onto the nearest top-level file above it (`target`).
    Reappend {
        file: String,
        target: String,
    },
    /// Hand part of the configuration to `$EDITOR` (intercepted by the terminal event loop).
    Externalize(Target),
    /// Extract an attachment and open it with the desktop viewer (intercepted by the event loop).
    View {
        track: String,
    },
    OpenCoverArt {
        track: String,
    },
    PreviewCoverArt,
    ApplyCoverArt,
    /// Batch of track edits from an `$EDITOR` session, applied as one undoable operation.
    SetMany {
        edits: Vec<crate::document::Edit>,
        /// Temporary `$EDITOR` draft path kept until `merge.editTracks` succeeds.
        draft: Option<std::path::PathBuf>,
    },
    /// Install an edited chapters/tags file for `track`, or restore embedded content when `path` is empty.
    ReplaceMetadata {
        track: String,
        path: String,
    },
    /// Replace the open configuration with a saved `.mtxcfg` file.
    OpenConfig {
        path: String,
    },
    /// Save the configuration to `.mtxcfg`.
    SaveConfig {
        path: String,
    },
    RemoveFiles {
        files: Vec<String>,
    },
    /// Remove external attachments added from disk.
    RemoveAttachments {
        attachments: Vec<String>,
    },
    /// Re-encode an audio track via the encoder sidecar.
    Encode {
        track: String,
        codec: Option<String>,
        bitrate: Option<String>,
    },
    /// Abort the active re-encode job.
    AbortEncode,
    /// Move files one position within their current band.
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
    Mux {
        overwrite: bool,
        allow_incomplete: bool,
    },
    Abort,
    Extract {
        track: String,
        path: String,
        overwrite: bool,
        after: AfterExtract,
    },
    AbortExtract,
    /// Set one property across one or more tracks.
    SetTrack {
        tracks: Vec<String>,
        property: String,
        value: serde_json::Value,
    },
}

impl Request {
    /// Whether this request can introduce unmeasured files into the configuration
    /// and should trigger a `merge.measure` call after adoption.
    pub fn brings_files(&self) -> bool {
        match self {
            Self::AddFiles { .. }
            | Self::AppendFiles { .. }
            | Self::OpenConfig { .. }
            | Self::StartFrom { .. } => true,
            Self::Encode { .. } | Self::AbortEncode => false,

            // Undo/redo can restore a closed file; `merge.measure` skips already-measured files.
            Self::Undo | Self::Redo => true,

            Self::Externalize(_)
            | Self::View { .. }
            | Self::AddAttachments { .. }
            | Self::OpenCoverArt { .. }
            | Self::PreviewCoverArt
            | Self::ApplyCoverArt
            | Self::SetMany { .. }
            | Self::ReplaceMetadata { .. }
            | Self::SaveConfig { .. }
            | Self::Detach { .. }
            | Self::Reappend { .. }
            | Self::SetCopy { .. }
            | Self::SetCopyMany { .. }
            | Self::ProbeSource { .. }
            | Self::RemoveFiles { .. }
            | Self::RemoveAttachments { .. }
            | Self::MoveFiles { .. }
            | Self::MoveTracks { .. }
            | Self::SetGlobal { .. }
            | Self::Mux { .. }
            | Self::Abort
            | Self::Extract { .. }
            | Self::AbortExtract
            | Self::SetTrack { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_knows_whether_it_can_bring_a_file_in() {
        let path = || "/media/incoming/Show.mkv".to_owned();

        assert!(Request::AddFiles {
            paths: vec![path()],
            attachments: Vec::new(),
        }
        .brings_files());
        assert!(Request::AppendFiles {
            paths: vec![path()],
            target: "f0".to_owned()
        }
        .brings_files());
        assert!(Request::OpenConfig { path: path() }.brings_files());
        assert!(!Request::SaveConfig { path: path() }.brings_files());
        assert!(Request::StartFrom {
            paths: vec![path()]
        }
        .brings_files());

        assert!(!Request::Detach {
            file: "f1".to_owned()
        }
        .brings_files());
        assert!(!Request::Reappend {
            file: "f1".to_owned(),
            target: "f0".to_owned()
        }
        .brings_files());

        assert!(!Request::SetCopy {
            track: "t0".to_owned(),
            copy: true
        }
        .brings_files());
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
        assert!(
            !Request::Mux {
                overwrite: false,
                allow_incomplete: false,
            }
            .brings_files()
        );
    }
}
