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

/// Encoder sidecar wire protocol revision spoken by `mtx-encode` (`core.hello`).
///
/// Kept independent of `mkvtui`'s `CORE_PROTOCOL_VERSION`: an incompatible
/// sidecar disables re-encoding with an explanation while project editing and
/// muxing remain available.
pub const PROTOCOL_VERSION: i64 = 2;

/// Layouts verified not to drop or permute channels on Apple's `aac_at` encoder.
pub const AAC_AT_SAFE_LAYOUTS: &[&str] = &["mono", "stereo", "3.0", "5.0(side)", "5.1(side)"];

/// Layouts accepted losslessly by Apple's `alac_at` encoder without silent truncation/zeroing.
pub const ALAC_AT_LOSSLESS_LAYOUTS: &[&str] = &["mono", "stereo", "3.0", "5.0", "5.1"];

/// Layouts accepted losslessly by FFmpeg's native `alac` encoder.
pub const ALAC_SUPPORTED_LAYOUTS: &[&str] = &[
    "mono",
    "stereo",
    "3.0",
    "4.0",
    "5.0",
    "5.1",
    "6.1(back)",
    "7.1(wide)",
];

/// Legal AC-3 frame bitrates in kb/s (ATSC A/52 table).
pub const AC3_VALID_BITRATES_KBPS: &[u32] = &[
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];

/// Lossy PCM codecs whose bitrate is fixed by sample rate and channels (ignoring `-b:a`).
pub fn is_fixed_bitrate_codec(codec: &str) -> bool {
    matches!(
        codec,
        "pcm_alaw" | "pcm_alaw_at" | "pcm_mulaw" | "pcm_mulaw_at" | "pcm_vidc"
    )
}

/// Whether a codec is inherently lossless (paired with `ffmpeg -codecs` lossless flags).
pub fn is_lossless_codec(codec: &str) -> bool {
    matches!(
        codec,
        "flac" | "alac" | "alac_at" | "wavpack" | "truehd" | "mlp" | "ape" | "shorten" | "tak" | "tta"
    ) || (codec.starts_with("pcm_") && !is_fixed_bitrate_codec(codec))
}

/// Whether an FFmpeg sample format carries more than 16-bit integer precision.
pub fn is_high_bit_depth_sample_format(fmt: &str) -> bool {
    matches!(
        fmt,
        "s32" | "s32p" | "s64" | "s64p" | "flt" | "fltp" | "dbl" | "dblp"
    )
}

/// Speaker-equivalent surround layout spelling accepted interchangeably (side vs back).
pub fn surround_equivalent(layout: &str) -> Option<&'static str> {
    match layout {
        "5.1" => Some("5.1(side)"),
        "5.1(side)" => Some("5.1"),
        "5.0" => Some("5.0(side)"),
        "5.0(side)" => Some("5.0"),
        _ => None,
    }
}

/// Canonical speaker-preserving layout name for `libopus`.
///
/// Only maps layouts with identical speaker roles (never dropping LFE from
/// `2.1`/`3.1`/`4.1` or folding height/back channels such as `6.0`/`7.0`/`5.1.2`).
pub fn libopus_canonical_layout(layout: &str) -> Option<&'static str> {
    match layout {
        "mono" => Some("mono"),
        "stereo" => Some("stereo"),
        "3.0" => Some("3.0"),
        "quad" => Some("quad"),
        "5.0" | "5.0(side)" => Some("5.0"),
        "5.1" | "5.1(side)" => Some("5.1"),
        "6.1" | "6.1(back)" => Some("6.1"),
        "7.1" | "7.1(wide)" | "7.1(wide-side)" => Some("7.1"),
        _ => None,
    }
}

/// Layouts accepted by FFmpeg's `pcm_bluray` encoder.
pub const PCM_BLURAY_SUPPORTED_LAYOUTS: &[&str] = &[
    "mono",
    "stereo",
    "3.0",
    "3.0(back)",
    "4.0",
    "quad(side)",
    "5.0(side)",
    "5.1(side)",
    "7.0",
    "7.1",
];

/// Layouts accepted by FFmpeg's `pcm_dvd` encoder.
pub const PCM_DVD_SUPPORTED_LAYOUTS: &[&str] = &["mono", "stereo", "5.1(side)", "7.1"];

/// Maximum sample rate (Hz) accepted natively by `codec` without resampling, when capped.
pub fn max_sample_rate_hz(codec: &str) -> Option<u32> {
    match codec {
        "libopus" | "opus" | "aac_at" | "ac3" | "ac3_fixed" | "eac3" | "libmp3lame" | "mp3"
        | "mp2" | "mp2fixed" | "libtwolame" => Some(48_000),
        "aac" | "pcm_dvd" => Some(96_000),
        "pcm_bluray" => Some(192_000),
        _ => None,
    }
}

/// Largest valid AC-3 bitrate `<= kbps` (or the minimum `32` kb/s).
pub fn snap_ac3_bitrate(kbps: u32) -> u32 {
    AC3_VALID_BITRATES_KBPS
        .iter()
        .copied()
        .rfind(|&v| v <= kbps)
        .unwrap_or(AC3_VALID_BITRATES_KBPS[0])
}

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

/// Explicit, owned stream-selection target required by `encode.source` and `encode.run`.
///
/// Every caller supplies exactly one tagged selector; the sidecar never falls
/// back from a container-native identity match to positional selection, and
/// unknown `kind` tags or mismatched/legacy fields are refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TrackSelector {
    /// Zero-based index among audio streams in `ffmpeg -i` (`0..`), used when
    /// container-native stream IDs are absent or already ordered cleanly (e.g. MKV, MP4).
    AudioOrdinal { index: u64 },
    /// Container-native PES identity for MPEG program streams (`.vob`/`.mpg`).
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
    /// Container-native PID identity for MPEG transport streams (`.ts`/`.m2ts`).
    MpegTs {
        #[serde(rename = "streamId")]
        stream_id: u64,
        /// Optional normalized audio codec family (`"truehd"`, `"ac3"`, `"eac3"`, `"dts"`)
        /// used to disambiguate coupled streams sharing a PID (e.g. Blu-ray TrueHD + AC-3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec: Option<String>,
    },
}

/// `encode.source`: what a track is, before offering to re-encode it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOf {
    pub source: String,
    /// Required stream selector. Guessing stream zero here would answer about a
    /// different track than the one asked about.
    pub selector: TrackSelector,
}

/// Explicit downmix targets accepted by the encoder sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DownmixTarget {
    Mono,
    Stereo,
    Surround51,
}

impl DownmixTarget {
    /// All supported downmix targets ordered from widest to narrowest.
    pub const ALL_DESCENDING: [Self; 3] = [Self::Surround51, Self::Stereo, Self::Mono];

    pub const fn channels(self) -> u16 {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::Surround51 => 6,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mono => "mono",
            Self::Stereo => "stereo",
            Self::Surround51 => "5.1",
        }
    }

    pub const fn preferred_layout(self) -> &'static str {
        match self {
            Self::Mono => "mono",
            Self::Stereo => "stereo",
            Self::Surround51 => "5.1",
        }
    }

    pub const fn try_from_channels(channels: u16) -> Option<Self> {
        match channels {
            1 => Some(Self::Mono),
            2 => Some(Self::Stereo),
            6 => Some(Self::Surround51),
            _ => None,
        }
    }
}

impl Serialize for DownmixTarget {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.channels())
    }
}

impl<'de> Deserialize<'de> for DownmixTarget {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let channels = u16::deserialize(deserializer)?;
        Self::try_from_channels(channels).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported target channel count {channels}; supported downmix targets are 1 (mono), 2 (stereo), and 6 (5.1)"
            ))
        })
    }
}

/// Whether an encode preserves the source channel layout or downmixes explicitly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ChannelPlan {
    #[default]
    Keep,
    Downmix(DownmixTarget),
}

impl ChannelPlan {
    pub const fn target(self) -> Option<DownmixTarget> {
        match self {
            Self::Keep => None,
            Self::Downmix(target) => Some(target),
        }
    }

    pub const fn channels(self) -> Option<u16> {
        match self {
            Self::Keep => None,
            Self::Downmix(target) => Some(target.channels()),
        }
    }
}

impl From<Option<DownmixTarget>> for ChannelPlan {
    fn from(value: Option<DownmixTarget>) -> Self {
        match value {
            None => Self::Keep,
            Some(target) => Self::Downmix(target),
        }
    }
}

/// Validated encoding specification for `encode.run`.
///
/// Illegal wire combinations (`copy` with bitrate or downmix, or lossless /
/// fixed-bitrate PCM with bitrate) cannot be constructed in this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeSpec {
    Copy,
    NoBitrate {
        codec: String,
        channels: ChannelPlan,
    },
    Lossy {
        codec: String,
        bitrate: Option<String>,
        channels: ChannelPlan,
    },
}

impl EncodeSpec {
    pub fn codec(&self) -> Option<&str> {
        match self {
            Self::Copy => None,
            Self::NoBitrate { codec, .. } | Self::Lossy { codec, .. } => Some(codec.as_str()),
        }
    }

    pub fn bitrate(&self) -> Option<&str> {
        match self {
            Self::Lossy { bitrate, .. } => bitrate.as_deref(),
            Self::Copy | Self::NoBitrate { .. } => None,
        }
    }

    pub fn channels(&self) -> ChannelPlan {
        match self {
            Self::Copy => ChannelPlan::Keep,
            Self::NoBitrate { channels, .. } | Self::Lossy { channels, .. } => *channels,
        }
    }

    pub const fn is_copy(&self) -> bool {
        matches!(self, Self::Copy)
    }
}

/// `encode.run`: start one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawRun", into = "RawRun")]
pub struct Run {
    pub source: String,
    /// Required stream selector shared with `encode.source`.
    pub selector: TrackSelector,
    pub output: String,
    pub spec: EncodeSpec,
    /// What the caller already knows, so the sidecar need not ask ffmpeg. Absent
    /// is the usual case.
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRun {
    source: String,
    selector: TrackSelector,
    output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bitrate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channels: Option<DownmixTarget>,
    #[serde(
        default,
        rename = "durationMs",
        skip_serializing_if = "Option::is_none"
    )]
    duration_ms: Option<u64>,
}

impl TryFrom<RawRun> for Run {
    type Error = String;

    fn try_from(raw: RawRun) -> Result<Self, Self::Error> {
        let spec = match raw.codec {
            None => {
                if raw.channels.is_some() {
                    return Err("channels cannot be set with stream copy (no codec)".to_owned());
                }
                if raw.bitrate.is_some() {
                    return Err("bitrate cannot be set with stream copy (no codec)".to_owned());
                }
                EncodeSpec::Copy
            }
            Some(codec) => {
                if codec.trim().is_empty() {
                    return Err("codec must not be empty".to_owned());
                }
                if raw.bitrate.as_deref().is_some_and(|br| br.trim().is_empty()) {
                    return Err("bitrate must not be empty".to_owned());
                }
                let channels: ChannelPlan = raw.channels.into();
                if is_lossless_codec(&codec) || is_fixed_bitrate_codec(&codec) {
                    if raw.bitrate.is_some() {
                        return Err(format!("bitrate cannot be set for {codec}"));
                    }
                    EncodeSpec::NoBitrate { codec, channels }
                } else {
                    EncodeSpec::Lossy {
                        codec,
                        bitrate: raw.bitrate,
                        channels,
                    }
                }
            }
        };

        Ok(Self {
            source: raw.source,
            selector: raw.selector,
            output: raw.output,
            spec,
            duration_ms: raw.duration_ms,
        })
    }
}

impl From<Run> for RawRun {
    fn from(run: Run) -> Self {
        let (codec, bitrate, channels) = match run.spec {
            EncodeSpec::Copy => (None, None, None),
            EncodeSpec::NoBitrate { codec, channels } => (Some(codec), None, channels.target()),
            EncodeSpec::Lossy {
                codec,
                bitrate,
                channels,
            } => (Some(codec), bitrate, channels.target()),
        };
        Self {
            source: run.source,
            selector: run.selector,
            output: run.output,
            codec,
            bitrate,
            channels,
            duration_ms: run.duration_ms,
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(default, rename = "sampleFormat", skip_serializing_if = "Option::is_none")]
    pub sample_format: Option<String>,
    #[serde(default, rename = "sampleRate", skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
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
    fn source_and_run_require_selector_and_refuse_legacy_or_unknown_fields() {
        let missing = serde_json::json!({ "source": "a.mkv", "output": "b.mka" });
        let error = serde_json::from_value::<Run>(missing)
            .expect_err("a run with no selector must not parse");
        assert!(
            error.to_string().contains("selector"),
            "the error should name the field: {error}"
        );

        let missing_source_sel = serde_json::json!({ "source": "a.mkv" });
        let error = serde_json::from_value::<SourceOf>(missing_source_sel)
            .expect_err("encode.source with no selector must not parse");
        assert!(
            error.to_string().contains("selector"),
            "the error should name the field: {error}"
        );

        for legacy in [
            serde_json::json!({ "source": "a.mkv", "track": 3 }),
            serde_json::json!({ "source": "a.mkv", "track": 0, "audioIndex": 1 }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 1 },
                "track": 1
            }),
        ] {
            assert!(
                serde_json::from_value::<SourceOf>(legacy.clone()).is_err(),
                "legacy fields must be refused on encode.source: {legacy}"
            );
        }

        for legacy_run in [
            serde_json::json!({ "source": "a.mkv", "output": "b.mka", "track": 3 }),
            serde_json::json!({
                "source": "a.mkv",
                "output": "b.mka",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "audioIndex": 0
            }),
        ] {
            assert!(
                serde_json::from_value::<Run>(legacy_run.clone()).is_err(),
                "legacy fields must be refused on encode.run: {legacy_run}"
            );
        }

        for bad_selector in [
            serde_json::json!({ "kind": "track-index", "index": 0 }),
            serde_json::json!({ "kind": "audio-ordinal" }),
            serde_json::json!({ "kind": "audio-ordinal", "index": 0, "streamId": 189 }),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "codec": "ac3" }),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "subStreamId": 128 }),
            serde_json::json!({ "kind": "mpeg-ts" }),
        ] {
            assert!(
                serde_json::from_value::<TrackSelector>(bad_selector.clone()).is_err(),
                "malformed or ambiguous selector must be refused: {bad_selector}"
            );
        }

        let named = serde_json::json!({
            "source": "a.mkv",
            "output": "b.mka",
            "selector": { "kind": "audio-ordinal", "index": 3 }
        });
        assert_eq!(
            serde_json::from_value::<Run>(named)
                .expect("a complete run")
                .selector,
            TrackSelector::AudioOrdinal { index: 3 }
        );
    }

    #[test]
    fn what_the_sidecar_may_leave_out_it_may_leave_out() {
        // Optional means optional in both directions: absent on the way in, and
        // absent rather than null on the way out.
        let run: Run = serde_json::from_value(serde_json::json!({
            "source": "a",
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": "b"
        }))
        .expect("the pass-through form");
        assert!(
            run.spec.is_copy()
                && run.spec.codec().is_none()
                && run.spec.bitrate().is_none()
                && run.spec.channels() == ChannelPlan::Keep
                && run.duration_ms.is_none()
        );
        assert_eq!(
            serde_json::to_value(&run).unwrap(),
            serde_json::json!({
                "source": "a",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b"
            }),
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
    fn track_selector_variants_round_trip_and_omit_absent_optionals() {
        let ordinal = TrackSelector::AudioOrdinal { index: 1 };
        assert_eq!(
            serde_json::to_value(&ordinal).unwrap(),
            serde_json::json!({ "kind": "audio-ordinal", "index": 1 })
        );
        assert_eq!(
            serde_json::from_value::<TrackSelector>(
                serde_json::json!({ "kind": "audio-ordinal", "index": 1 })
            )
            .unwrap(),
            ordinal
        );

        let ac3 = TrackSelector::MpegPs {
            stream_id: 0xbd,
            sub_stream_id: Some(0x80),
        };
        assert_eq!(
            serde_json::to_value(&ac3).unwrap(),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 })
        );
        assert_eq!(
            serde_json::from_value::<TrackSelector>(
                serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 })
            )
            .unwrap(),
            ac3
        );

        let mp2 = TrackSelector::MpegPs {
            stream_id: 0xc0,
            sub_stream_id: None,
        };
        assert_eq!(
            serde_json::to_value(&mp2).unwrap(),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 192 })
        );
        assert_eq!(
            serde_json::from_value::<TrackSelector>(
                serde_json::json!({ "kind": "mpeg-ps", "streamId": 192 })
            )
            .unwrap(),
            mp2
        );

        let ts_pid = TrackSelector::MpegTs {
            stream_id: 0x101,
            codec: None,
        };
        assert_eq!(
            serde_json::to_value(&ts_pid).unwrap(),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 257 })
        );
        assert_eq!(
            serde_json::from_value::<TrackSelector>(
                serde_json::json!({ "kind": "mpeg-ts", "streamId": 257 })
            )
            .unwrap(),
            ts_pid
        );

        let ts_coupled = TrackSelector::MpegTs {
            stream_id: 0x1100,
            codec: Some("truehd".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(&ts_coupled).unwrap(),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "codec": "truehd" })
        );
        assert_eq!(
            serde_json::from_value::<TrackSelector>(
                serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "codec": "truehd" })
            )
            .unwrap(),
            ts_coupled
        );

        let src_with_id = SourceOf {
            source: "two.vob".into(),
            selector: ac3.clone(),
        };
        let src_json = serde_json::to_value(&src_with_id).unwrap();
        assert_eq!(
            src_json,
            serde_json::json!({
                "source": "two.vob",
                "selector": { "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 }
            })
        );
        assert_eq!(
            serde_json::from_value::<SourceOf>(src_json).unwrap().selector,
            ac3
        );

        let run_with_id = Run {
            source: "two.vob".into(),
            selector: ac3.clone(),
            output: "out.mka".into(),
            spec: EncodeSpec::Lossy {
                codec: "libopus".into(),
                bitrate: Some("128k".into()),
                channels: ChannelPlan::Downmix(DownmixTarget::Stereo),
            },
            duration_ms: None,
        };
        let wire = serde_json::to_string(&run_with_id).expect("serialize Run");
        assert!(wire.contains(r#""channels":2"#), "unexpected wire: {wire}");
        let back: Run = serde_json::from_str(&wire).expect("deserialize Run");
        assert_eq!(back.spec.channels(), ChannelPlan::Downmix(DownmixTarget::Stereo));
        let run_json = serde_json::to_value(&run_with_id).unwrap();
        assert_eq!(
            run_json["selector"],
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "subStreamId": 128 })
        );
        assert_eq!(serde_json::from_value::<Run>(run_json).unwrap().selector, ac3);
    }

    #[test]
    fn about_round_trips_optional_layout_and_sample_format() {
        let minimal = About {
            channels: Some(2),
            bitrate: None,
            duration_ms: Some(1_000),
            ..About::default()
        };
        let min_json = serde_json::to_value(&minimal).unwrap();
        assert!(min_json.get("layout").is_none());
        assert!(min_json.get("sampleFormat").is_none());
        assert!(min_json.get("sampleRate").is_none());
        let decoded: About = serde_json::from_value(serde_json::json!({
            "channels": 6,
            "bitrate": 448000,
            "durationMs": 5000
        }))
        .unwrap();
        assert_eq!(decoded.layout, None);
        assert_eq!(decoded.sample_format, None);
        assert_eq!(decoded.sample_rate, None);

        let full = About {
            channels: Some(8),
            bitrate: Some(1_500_000),
            duration_ms: Some(5_000),
            layout: Some("7.1".into()),
            sample_format: Some("s32".into()),
            sample_rate: Some(96_000),
        };
        let full_json = serde_json::to_value(&full).unwrap();
        assert_eq!(full_json["layout"], "7.1");
        assert_eq!(full_json["sampleFormat"], "s32");
        assert_eq!(full_json["sampleRate"], 96_000);
        let back: About = serde_json::from_value(full_json).unwrap();
        assert_eq!(back.layout.as_deref(), Some("7.1"));
        assert_eq!(back.sample_format.as_deref(), Some("s32"));
        assert_eq!(back.sample_rate, Some(96_000));
    }

    #[test]
    fn downmix_target_and_run_spec_enforce_valid_combinations() {
        for (n, expected) in [
            (1, DownmixTarget::Mono),
            (2, DownmixTarget::Stereo),
            (6, DownmixTarget::Surround51),
        ] {
            assert_eq!(DownmixTarget::try_from_channels(n), Some(expected));
            assert_eq!(serde_json::to_value(expected).unwrap(), serde_json::json!(n));
            assert_eq!(
                serde_json::from_value::<DownmixTarget>(serde_json::json!(n)).unwrap(),
                expected
            );
        }
        for bad in [
            serde_json::json!(0),
            serde_json::json!(3),
            serde_json::json!(4),
            serde_json::json!(8),
            serde_json::json!("stereo"),
        ] {
            assert!(
                serde_json::from_value::<DownmixTarget>(bad.clone()).is_err(),
                "invalid downmix target must fail deserialization: {bad}"
            );
        }

        let no_br = Run {
            source: "a.mkv".into(),
            selector: TrackSelector::AudioOrdinal { index: 0 },
            output: "b.mka".into(),
            spec: EncodeSpec::NoBitrate {
                codec: "flac".into(),
                channels: ChannelPlan::Downmix(DownmixTarget::Surround51),
            },
            duration_ms: None,
        };
        let wire = serde_json::to_value(&no_br).unwrap();
        assert_eq!(wire["codec"], "flac");
        assert!(wire.get("bitrate").is_none());
        assert_eq!(wire["channels"], 6);
        assert_eq!(serde_json::from_value::<Run>(wire).unwrap(), no_br);

        for invalid in [
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "bitrate": "128k"
            }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "channels": 2
            }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "codec": "flac",
                "bitrate": "320k"
            }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "codec": "pcm_alaw",
                "bitrate": "128k"
            }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "codec": "   "
            }),
            serde_json::json!({
                "source": "a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "b.mka",
                "codec": "libopus",
                "bitrate": ""
            }),
        ] {
            assert!(
                serde_json::from_value::<Run>(invalid.clone()).is_err(),
                "invalid Run combination must be rejected at deserialization: {invalid}"
            );
        }
    }

    #[test]
    fn shared_codec_capability_helpers_stay_consistent() {
        assert!(is_fixed_bitrate_codec("pcm_alaw"));
        assert!(is_fixed_bitrate_codec("pcm_mulaw"));
        assert!(is_fixed_bitrate_codec("pcm_vidc"));
        assert!(!is_lossless_codec("pcm_alaw"));
        assert!(!is_lossless_codec("pcm_mulaw"));
        assert!(is_lossless_codec("pcm_s24le"));
        assert!(is_lossless_codec("flac"));
        assert!(is_high_bit_depth_sample_format("s32"));
        assert!(is_high_bit_depth_sample_format("fltp"));
        assert!(!is_high_bit_depth_sample_format("s16"));
        assert_eq!(libopus_canonical_layout("5.1(side)"), Some("5.1"));
        assert_eq!(libopus_canonical_layout("2.1"), None);
        assert_eq!(libopus_canonical_layout("3.1"), None);
        assert_eq!(libopus_canonical_layout("4.1"), None);
        assert_eq!(libopus_canonical_layout("6.0"), None);
        assert_eq!(libopus_canonical_layout("5.1.2"), None);
        assert_eq!(snap_ac3_bitrate(288), 256);
        assert_eq!(snap_ac3_bitrate(480), 448);
        assert_eq!(snap_ac3_bitrate(10), 32);
        assert_eq!(max_sample_rate_hz("libopus"), Some(48_000));
        assert_eq!(max_sample_rate_hz("aac_at"), Some(48_000));
        assert_eq!(max_sample_rate_hz("ac3"), Some(48_000));
        assert_eq!(max_sample_rate_hz("aac"), Some(96_000));
        assert_eq!(max_sample_rate_hz("pcm_dvd"), Some(96_000));
        assert_eq!(max_sample_rate_hz("pcm_bluray"), Some(192_000));
        assert_eq!(max_sample_rate_hz("flac"), None);
        assert!(PCM_BLURAY_SUPPORTED_LAYOUTS.contains(&"7.1"));
        assert!(!PCM_BLURAY_SUPPORTED_LAYOUTS.contains(&"quad"));
        assert!(PCM_DVD_SUPPORTED_LAYOUTS.contains(&"5.1(side)"));
        assert!(!PCM_DVD_SUPPORTED_LAYOUTS.contains(&"quad"));
    }
}
