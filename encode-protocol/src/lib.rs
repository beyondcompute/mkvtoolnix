//! What the front-end and the encoder sidecar say to each other.
//!
//! One declaration per message, used by both ends. That is the difference
//! between this seam and the core's: the core is C++, so the best available there
//! is three checks that compare two spellings and complain -- and it took two
//! shipped defects to build them (see lesson 10 in
//! `doc/frontend-decoupling/learnings.md`). Here both ends are Rust in one
//! workspace, so the spelling can simply be one thing. Rename a field and neither
//! `mkvtui` nor `mtx-encode` compiles.
//!
//! The prose is in `doc/frontend-decoupling/encode-protocol.md`. This is the part
//! a compiler can read.
//!
//! **Required fields are the point.** The sidecar used to read its parameters as
//! `params.get("track").and_then(Value::as_u64).unwrap_or(0)`, so a caller that
//! misspelled `track` -- or a protocol that renamed it -- encoded track zero and
//! reported success. Every field below that the sidecar cannot sensibly guess is
//! required, and a request missing one is refused rather than filled in.

use serde::{Deserialize, Serialize};

/// Method names, spelled once for the client that sends them and the server that
/// dispatches on them.
pub mod method {
    pub const HELLO: &str = "core.hello";
    pub const SHUTDOWN: &str = "core.shutdown";
    pub const PROBE: &str = "encode.probe";
    pub const ENCODERS: &str = "encode.encoders";
    pub const SOURCE: &str = "encode.source";
    pub const RUN: &str = "encode.run";
    pub const ABORT: &str = "encode.abort";
    pub const STATE: &str = "encode.state";
}

/// Notification names, likewise.
pub mod note {
    pub const PROGRESS: &str = "encode.progress";
    pub const FINISHED: &str = "encode.finished";
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/// Explicit stream-selection target for `encode.source` and `encode.run`.
///
/// Precedence mirrors the protocol contract: `streamIdentity` (when present)
/// resolves by container-native stream/PID without fallback; otherwise
/// `audioIndex` selects the 0-based audio ordinal in ffmpeg's stream list;
/// otherwise `track` selects a global ffmpeg stream index for legacy callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackSelector<'a> {
    StreamIdentity(&'a StreamIdentity),
    AudioIndex(u64),
    TrackIndex(u64),
}

impl<'a> TrackSelector<'a> {
    pub fn from_parts(
        track: u64,
        audio_index: Option<u64>,
        stream_identity: Option<&'a StreamIdentity>,
    ) -> Self {
        match (stream_identity, audio_index) {
            (Some(identity), _) => Self::StreamIdentity(identity),
            (None, Some(index)) => Self::AudioIndex(index),
            (None, None) => Self::TrackIndex(track),
        }
    }
}

/// Container-native identity for disambiguating tracks when `mkvmerge` and
/// `ffmpeg` order or filter streams differently (for example MPEG-PS / VOB or
/// MPEG-TS transport streams).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum StreamIdentity {
    MpegPs {
        #[serde(rename = "streamId")]
        stream_id: u64,
        #[serde(
            default,
            rename = "subStreamId",
            skip_serializing_if = "Option::is_none"
        )]
        sub_stream_id: Option<u64>,
    },
    MpegTs {
        #[serde(rename = "streamId")]
        stream_id: u64,
        /// Optional normalized audio codec family (`"truehd"`, `"ac3"`, `"eac3"`, `"dts"`)
        /// used only to disambiguate coupled streams sharing a PID (e.g. Blu-ray TrueHD + AC-3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec: Option<String>,
    },
}

/// `encode.source`: what a track is, before offering to re-encode it.
#[derive(Debug, Serialize, Deserialize)]
pub struct SourceOf {
    pub source: String,
    /// Which track of that file. Required: guessing zero here answers about a
    /// different track than the one asked about, and answers confidently.
    ///
    /// Precedence in the sidecar: `streamIdentity` (when present) resolves the
    /// stream by container-native ID with no fallback; otherwise `audioIndex`
    /// selects the 0-based audio ordinal in ffmpeg's stream list; otherwise
    /// `track` is treated as a global ffmpeg stream index for legacy callers.
    pub track: u64,
    /// Zero-based index among audio streams in `source`, used to resolve the
    /// matching ffmpeg stream even when mkvmerge's `trackId` diverges from
    /// ffmpeg's global stream index (for example on MP4 or MPEG-TS).
    #[serde(
        default,
        rename = "audioIndex",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_index: Option<u64>,
    /// Optional container-native stream identity taking precedence over
    /// `audioIndex` and `track` without fallback.
    #[serde(
        default,
        rename = "streamIdentity",
        skip_serializing_if = "Option::is_none"
    )]
    pub stream_identity: Option<StreamIdentity>,
}

impl SourceOf {
    pub fn selector(&self) -> TrackSelector<'_> {
        TrackSelector::from_parts(self.track, self.audio_index, self.stream_identity.as_ref())
    }
}

/// `encode.run`: start one.
#[derive(Debug, Serialize, Deserialize)]
pub struct Run {
    pub source: String,
    /// Required, for the reason in the module note: the default was zero, and
    /// zero is a real track.
    ///
    /// Precedence in the sidecar: `streamIdentity` (when present) resolves the
    /// stream by container-native ID with no fallback; otherwise `audioIndex`
    /// selects the 0-based audio ordinal in ffmpeg's stream list; otherwise
    /// `track` is treated as a global ffmpeg stream index (`-map 0:{track}`)
    /// for legacy callers.
    pub track: u64,
    /// Zero-based index among audio streams in `source`. When present (and
    /// `streamIdentity` is absent), the sidecar selects the `audioIndex`-th
    /// audio stream from `ffmpeg -i` rather than trusting `track`.
    #[serde(
        default,
        rename = "audioIndex",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_index: Option<u64>,
    /// Optional container-native stream identity taking precedence over
    /// `audioIndex` and `track` without fallback.
    #[serde(
        default,
        rename = "streamIdentity",
        skip_serializing_if = "Option::is_none"
    )]
    pub stream_identity: Option<StreamIdentity>,
    pub output: String,
    /// Absent means copy, which is the pass-through -- it proves the whole path
    /// without an encoder being involved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// Absent for a lossless codec, where a bitrate means nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<String>,
    /// What the caller already knows, so the sidecar need not ask ffmpeg. Absent
    /// is the usual case.
    #[serde(
        default,
        rename = "durationMs",
        skip_serializing_if = "Option::is_none"
    )]
    pub duration_ms: Option<u64>,
}

impl Run {
    pub fn selector(&self) -> TrackSelector<'_> {
        TrackSelector::from_parts(self.track, self.audio_index, self.stream_identity.as_ref())
    }
}

/// The requests that carry nothing: `core.hello`, `core.shutdown`,
/// `encode.probe`, `encode.encoders`, `encode.abort`, `encode.state`.
///
/// A braced struct rather than a unit one, because a unit struct serialises to
/// `null` and these have to arrive as an object.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Nothing {}

// ---------------------------------------------------------------------------
// Replies
// ---------------------------------------------------------------------------

/// `encode.probe`: whether this machine can encode at all.
///
/// A machine with no ffmpeg is a different answer from a sidecar that will not
/// start, and the front-end says something different for each.
#[derive(Debug, Serialize, Deserialize)]
pub struct Probe {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `encode.encoders`: what this ffmpeg can encode to, shortlist first.
#[derive(Debug, Serialize, Deserialize)]
pub struct Listing {
    pub encoders: Vec<Encoder>,
}

/// One encoder.
///
/// `common` and `lossless` are required in both directions. A defaulted `common`
/// would make every encoder uncommon -- the eighty-one-item list the shortlist
/// exists to prevent -- and a defaulted `lossless` would put a bitrate field on
/// FLAC. A description is decoration.
#[derive(Debug, Serialize, Deserialize)]
pub struct Encoder {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub common: bool,
    pub lossless: bool,
}

/// `encode.source`: what ffmpeg could tell about the track.
///
/// Every field optional and none guessed at: ffmpeg does not always report a
/// channel count or a bitrate, and an invented channel count is what makes a
/// bitrate ladder ruinous -- 128k is ordinary over two channels and a 1990s web
/// stream over six.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct About {
    pub channels: Option<u16>,
    pub bitrate: Option<u64>,
    #[serde(rename = "durationMs")]
    pub duration_ms: Option<u64>,
}

/// `encode.run`: it started, and this is the command line it started.
#[derive(Debug, Serialize, Deserialize)]
pub struct Started {
    pub started: bool,
    pub arguments: Vec<String>,
}

/// `core.shutdown` and `encode.abort`: it is stopping.
#[derive(Debug, Serialize, Deserialize)]
pub struct Stopping {
    pub stopping: bool,
}

/// `encode.state`: whether one is running.
#[derive(Debug, Serialize, Deserialize)]
pub struct Encoding {
    pub encoding: bool,
}

/// `core.hello`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Greeting {
    pub protocol: i64,
    pub version: String,
    pub capabilities: Vec<String>,
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

/// `encode.progress`: sent whether or not there is a percentage in it.
///
/// "Running" and "how far" are different facts, and a front-end told only the
/// second cannot tell a silent encoder from a stopped one -- which is exactly
/// what an unknown duration used to look like. So the field is optional *and*
/// defaulted: a message without it still parses, because its arrival is the half
/// that matters.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default, rename = "outTimeMs", skip_serializing_if = "Option::is_none")]
    pub out_time_ms: Option<u64>,
}

/// `encode.finished`: always sent, whatever happened.
///
/// The three fields after the status are each present on exactly one path, which
/// is why every one of them is optional: a finished encode says what it wrote and
/// how big it is, and a failed one says what ffmpeg exited with. Declaring them
/// keeps the message the same message it was before it had a type -- a front-end
/// reads only the status today, and `against_ffmpeg.rs` reads the other two.
#[derive(Debug, Serialize, Deserialize)]
pub struct Finished {
    pub status: Outcome,
    /// The file it produced, on the path that produced one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// What ffmpeg exited with, when it exited badly rather than not at all.
    #[serde(default, rename = "exitCode", skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Present when it failed. Nothing is left behind either way -- the sidecar
    /// removes its own output -- which is what lets the front-end say so plainly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How an encode ended.
///
/// Three, not four: the sidecar has no partial success to report, so a front-end
/// matching on this exhaustively has no unreachable arm to write. The core's mux
/// does have one, and says so in its own protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Ok,
    Aborted,
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_with_nothing_in_it_is_still_an_object() {
        // A unit struct would serialise to `null`, and the far side reads params
        // as an object.
        assert_eq!(
            serde_json::to_value(Nothing {}).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn a_run_without_a_track_is_refused_rather_than_given_track_zero() {
        // The defect this crate exists to prevent. The sidecar read
        // `params.get("track")…unwrap_or(0)`, so a caller that named the field
        // anything else encoded the first track and was told it worked.
        let missing = serde_json::json!({ "source": "a.mkv", "output": "b.mka" });
        let error =
            serde_json::from_value::<Run>(missing).expect_err("a run with no track must not parse");
        assert!(
            error.to_string().contains("track"),
            "the error should name the field: {error}"
        );

        let named = serde_json::json!({ "source": "a.mkv", "output": "b.mka", "track": 3 });
        assert_eq!(
            serde_json::from_value::<Run>(named)
                .expect("a complete run")
                .track,
            3
        );
    }

    #[test]
    fn what_the_sidecar_may_leave_out_it_may_leave_out() {
        // Optional means optional in both directions: absent on the way in, and
        // absent rather than null on the way out.
        let run: Run =
            serde_json::from_value(serde_json::json!({ "source": "a", "track": 0, "output": "b" }))
                .expect("the pass-through form");
        assert!(run.codec.is_none() && run.bitrate.is_none() && run.duration_ms.is_none());
        assert_eq!(
            serde_json::to_value(&run).unwrap(),
            serde_json::json!({ "source": "a", "track": 0, "output": "b" }),
            "an absent option should not travel as a null"
        );
    }

    #[test]
    fn an_ending_is_one_of_three_words() {
        assert_eq!(
            serde_json::to_value(Outcome::Ok).unwrap(),
            serde_json::json!("ok")
        );
        assert_eq!(
            serde_json::to_value(Outcome::Aborted).unwrap(),
            serde_json::json!("aborted")
        );
        assert_eq!(
            serde_json::to_value(Outcome::Failed).unwrap(),
            serde_json::json!("failed")
        );

        let finished: Finished =
            serde_json::from_value(serde_json::json!({ "status": "failed", "error": "no ffmpeg" }))
                .expect("a failure");
        assert_eq!(
            (finished.status, finished.error.as_deref()),
            (Outcome::Failed, Some("no ffmpeg"))
        );
    }

    #[test]
    fn progress_survives_having_no_percentage() {
        let quiet: Progress =
            serde_json::from_value(serde_json::json!({})).expect("a bare progress note");
        assert!(
            quiet.percent.is_none(),
            "the arrival is the fact; the fraction is the extra"
        );
    }

    #[test]
    fn stream_identity_round_trips_and_is_omitted_when_absent() {
        let ac3 = StreamIdentity::MpegPs {
            stream_id: 0xbd,
            sub_stream_id: Some(0x80),
        };
        assert_eq!(
            serde_json::to_value(&ac3).unwrap(),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 })
        );
        let decoded_ac3: StreamIdentity =
            serde_json::from_value(serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 }))
                .unwrap();
        assert_eq!(decoded_ac3, ac3);

        let mp2 = StreamIdentity::MpegPs {
            stream_id: 0xc0,
            sub_stream_id: None,
        };
        assert_eq!(
            serde_json::to_value(&mp2).unwrap(),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 192 })
        );
        let decoded_mp2: StreamIdentity =
            serde_json::from_value(serde_json::json!({ "kind": "mpeg-ps", "streamId": 192 }))
                .unwrap();
        assert_eq!(decoded_mp2, mp2);

        let ts_pid = StreamIdentity::MpegTs {
            stream_id: 0x101,
            codec: None,
        };
        assert_eq!(
            serde_json::to_value(&ts_pid).unwrap(),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 257 })
        );
        let decoded_ts_pid: StreamIdentity =
            serde_json::from_value(serde_json::json!({ "kind": "mpeg-ts", "streamId": 257 }))
                .unwrap();
        assert_eq!(decoded_ts_pid, ts_pid);

        let ts_coupled = StreamIdentity::MpegTs {
            stream_id: 0x1100,
            codec: Some("truehd".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(&ts_coupled).unwrap(),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "codec": "truehd" })
        );
        let decoded_ts_coupled: StreamIdentity = serde_json::from_value(
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "codec": "truehd" }),
        )
        .unwrap();
        assert_eq!(decoded_ts_coupled, ts_coupled);

        let src: SourceOf =
            serde_json::from_value(serde_json::json!({ "source": "a.mkv", "track": 1 })).unwrap();
        assert!(src.stream_identity.is_none());
        assert_eq!(
            serde_json::to_value(&src).unwrap(),
            serde_json::json!({ "source": "a.mkv", "track": 1 })
        );

        let src_with_id = SourceOf {
            source: "two.vob".into(),
            track: 0,
            audio_index: Some(0),
            stream_identity: Some(ac3.clone()),
        };
        let src_json = serde_json::to_value(&src_with_id).unwrap();
        assert_eq!(
            src_json,
            serde_json::json!({
                "source": "two.vob",
                "track": 0,
                "audioIndex": 0,
                "streamIdentity": { "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 }
            })
        );
        assert_eq!(
            serde_json::from_value::<SourceOf>(src_json).unwrap().stream_identity,
            Some(ac3.clone())
        );

        let run_with_id = Run {
            source: "two.vob".into(),
            track: 0,
            audio_index: Some(0),
            stream_identity: Some(ac3),
            output: "out.mka".into(),
            codec: Some("libopus".into()),
            bitrate: Some("128k".into()),
            duration_ms: None,
        };
        let run_json = serde_json::to_value(&run_with_id).unwrap();
        assert_eq!(
            run_json["streamIdentity"],
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 })
        );
        assert_eq!(
            serde_json::from_value::<Run>(run_json).unwrap().stream_identity,
            run_with_id.stream_identity
        );
    }
}
