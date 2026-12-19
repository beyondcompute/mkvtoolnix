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

use std::fmt;
use std::num::{NonZeroU32, NonZeroU64};

use serde::{Deserialize, Serialize};

/// Encoder sidecar wire protocol revision spoken by `mtx-encode` (`core.hello`).
///
/// Kept independent of `mkvtui`'s `CORE_PROTOCOL_VERSION`: an incompatible
/// sidecar disables re-encoding with an explanation while project editing and
/// muxing remain available.
pub const PROTOCOL_VERSION: i64 = 2;

/// Layouts verified not to drop or permute channels on Apple's `aac_at` encoder.
pub const AAC_AT_SAFE_LAYOUTS: &[&str] = &["mono", "stereo", "3.0", "5.0(side)", "5.1(side)"];

/// Sample rates accepted natively by Apple's `aac_at` encoder (fallback when `-h` omits them).
pub const AAC_AT_SAMPLE_RATES: &[u32] = &[
    48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
];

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

/// Native channel layouts accepted by `libopus` without folding or dropping speaker roles.
pub const LIBOPUS_NATIVE_LAYOUTS: &[&str] =
    &["mono", "stereo", "3.0", "quad", "5.0", "5.1", "6.1", "7.1"];

/// Legal AC-3 frame bitrates in kb/s (ATSC A/52 table).
pub const AC3_VALID_BITRATES_KBPS: &[u32] = &[
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];

/// Legal MPEG-1 Layer II (MP2) bitrates in kb/s (`>= 32 kHz`).
pub const MP2_MPEG1_BITRATES_KBPS: &[u32] = &[
    32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
];

/// Legal MPEG-2 Layer II (MP2) bitrates in kb/s (`< 32 kHz`).
pub const MP2_MPEG2_BITRATES_KBPS: &[u32] = &[
    8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160,
];

// ---------------------------------------------------------------------------
// Typed validation errors
// ---------------------------------------------------------------------------

/// Validation error returned by `encode-protocol` constructors and deserializers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeSpecError {
    EmptyCodec,
    InvalidCodec(String),
    EmptyBitrate,
    InvalidBitrate(String),
    BitrateOnCopy,
    ChannelsOnCopy,
    BitrateNotAllowed { codec: String },
    ZeroDuration,
    UnsupportedDownmixChannels(u16),
}

impl fmt::Display for EncodeSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCodec => f.write_str("codec must not be empty"),
            Self::InvalidCodec(raw) => write!(f, "invalid codec name: {raw:?}"),
            Self::EmptyBitrate => f.write_str("bitrate must not be empty"),
            Self::InvalidBitrate(raw) => write!(
                f,
                "invalid bitrate {raw:?}; expected positive digits with optional 'k' suffix (e.g. \"128k\" or \"128000\")"
            ),
            Self::BitrateOnCopy => f.write_str("bitrate cannot be set with stream copy (no codec)"),
            Self::ChannelsOnCopy => {
                f.write_str("channels cannot be set with stream copy (no codec)")
            }
            Self::BitrateNotAllowed { codec } => write!(f, "bitrate cannot be set for {codec}"),
            Self::ZeroDuration => f.write_str("durationMs must be greater than zero"),
            Self::UnsupportedDownmixChannels(ch) => write!(
                f,
                "unsupported target channel count {ch}; supported downmix targets are 1 (mono), 2 (stereo), and 6 (5.1)"
            ),
        }
    }
}

impl std::error::Error for EncodeSpecError {}

// ---------------------------------------------------------------------------
// Core newtypes: CodecName, Bitrate, RateMode, SampleFormat, ChannelLayout
// ---------------------------------------------------------------------------

/// Validated non-empty FFmpeg encoder name with no surrounding/internal whitespace or control chars.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CodecName(String);

impl CodecName {
    pub fn parse(raw: &str) -> Result<Self, EncodeSpecError> {
        if raw.is_empty() {
            return Err(EncodeSpecError::EmptyCodec);
        }
        if raw
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(EncodeSpecError::InvalidCodec(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CodecName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for CodecName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Serialize for CodecName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CodecName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Strictly validated positive target audio bitrate stored in bits per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Bitrate {
    bps: NonZeroU32,
}

impl Bitrate {
    pub const fn from_bps(bps: NonZeroU32) -> Self {
        Self { bps }
    }

    pub fn from_kbps(kbps: NonZeroU32) -> Option<Self> {
        let bps = kbps.get().checked_mul(1_000)?;
        NonZeroU32::new(bps).map(Self::from_bps)
    }

    /// Parses `<digits>` (bps) or `<digits>k` / `<digits>K` (kbps * 1000) without trimming.
    pub fn parse(raw: &str) -> Result<Self, EncodeSpecError> {
        if raw.is_empty() {
            return Err(EncodeSpecError::EmptyBitrate);
        }
        let (digits, mult) = if let Some(rest) = raw
            .strip_suffix('k')
            .or_else(|| raw.strip_suffix('K'))
        {
            (rest, 1_000u32)
        } else {
            (raw, 1u32)
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(EncodeSpecError::InvalidBitrate(raw.to_owned()));
        }
        let value: u32 = digits
            .parse()
            .map_err(|_| EncodeSpecError::InvalidBitrate(raw.to_owned()))?;
        let bps = value
            .checked_mul(mult)
            .and_then(NonZeroU32::new)
            .ok_or_else(|| EncodeSpecError::InvalidBitrate(raw.to_owned()))?;
        Ok(Self { bps })
    }

    pub const fn bps(self) -> u32 {
        self.bps.get()
    }

    pub const fn kbps_exact(self) -> Option<u32> {
        let bps = self.bps.get();
        if bps.is_multiple_of(1_000) {
            Some(bps / 1_000)
        } else {
            None
        }
    }

    pub fn to_ffmpeg_arg(self) -> String {
        match self.kbps_exact() {
            Some(kbps) => format!("{kbps}k"),
            None => self.bps.get().to_string(),
        }
    }
}

impl fmt::Display for Bitrate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_ffmpeg_arg())
    }
}

impl Serialize for Bitrate {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_ffmpeg_arg())
    }
}

impl<'de> Deserialize<'de> for Bitrate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Lossy codecs whose bitrate is fixed by sample rate and channels (ignoring `-b:a`).
pub fn is_fixed_bitrate_codec(codec: &str) -> bool {
    matches!(
        codec,
        "pcm_alaw"
            | "pcm_alaw_at"
            | "pcm_mulaw"
            | "pcm_mulaw_at"
            | "pcm_vidc"
            | "g722"
            | "g723_1"
            | "dfpwm"
            | "real_144"
            | "aptx"
            | "aptx_hd"
            | "roq_dpcm"
    ) || codec.starts_with("adpcm_")
}

/// Whether a codec is inherently lossless (paired with `ffmpeg -codecs` lossless flags).
pub fn is_lossless_codec(codec: &str) -> bool {
    matches!(
        codec,
        "flac" | "alac" | "alac_at" | "wavpack" | "truehd" | "mlp" | "ape" | "shorten" | "tak" | "tta"
    ) || (codec.starts_with("pcm_") && !is_fixed_bitrate_codec(codec))
}

/// Whether an `ffmpeg -i` source stream codec represents a lossless format (vs a lossy
/// decoder that merely emits `fltp` / float PCM internally).
pub fn is_lossless_stream_codec(codec: &str, stream_detail: &str) -> bool {
    let codec_lower = codec.to_ascii_lowercase();
    if is_lossless_codec(&codec_lower)
        || matches!(
            codec_lower.as_str(),
            "dst" | "als" | "mp4als" | "ralf" | "wmalossless"
        )
    {
        return true;
    }
    if codec_lower == "dts" {
        let detail_lower = stream_detail.to_ascii_lowercase();
        return detail_lower.contains("dts-hd ma") || detail_lower.contains("master audio");
    }
    false
}

/// Implicit channel layouts enforced by encoders whose `ffmpeg -h` output omits
/// `Supported channel layouts:`.
pub fn implicit_encoder_layouts(codec: &str) -> &'static [&'static str] {
    match codec {
        "alac" => ALAC_SUPPORTED_LAYOUTS,
        "alac_at" => ALAC_AT_LOSSLESS_LAYOUTS,
        "wmav1" | "wmav2" => &["mono", "stereo"],
        "g726" => &["mono"],
        _ => &[],
    }
}

/// Implicit discrete sample rates enforced by encoders whose `ffmpeg -h` output omits
/// `Supported sample rates:`.
pub fn implicit_encoder_sample_rates(codec: &str) -> &'static [u32] {
    match codec {
        "aac_at" => AAC_AT_SAMPLE_RATES,
        "g726" | "g723_1" => &[8_000],
        _ => &[],
    }
}

/// Bitrate behavior class for an audio encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RateMode {
    Lossless,
    FixedBitrate,
    VariableBitrate,
}

/// Single authoritative classifier shared by `encode-protocol`, `mtx-encode`, and `mkvtui`.
pub fn classify_rate_mode(codec: &str, listed_lossless: bool) -> RateMode {
    if is_fixed_bitrate_codec(codec) {
        RateMode::FixedBitrate
    } else if is_lossless_codec(codec) {
        RateMode::Lossless
    } else if matches!(
        codec,
        "libopus"
            | "opus"
            | "aac"
            | "aac_at"
            | "libfdk_aac"
            | "libmp3lame"
            | "ac3"
            | "ac3_fixed"
            | "eac3"
            | "libvorbis"
            | "vorbis"
            | "dca"
            | "mp2"
            | "mp2fixed"
            | "sbc"
    ) {
        RateMode::VariableBitrate
    } else if listed_lossless {
        RateMode::Lossless
    } else {
        RateMode::VariableBitrate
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

/// Largest valid MP2 bitrate `<= kbps` for `sample_rate_hz` (MPEG-1 for `>= 32 kHz`, MPEG-2 below).
pub fn snap_mp2_bitrate(kbps: u32, sample_rate_hz: Option<u32>) -> u32 {
    let table = if sample_rate_hz.is_some_and(|sr| sr < 32_000) {
        MP2_MPEG2_BITRATES_KBPS
    } else {
        MP2_MPEG1_BITRATES_KBPS
    };
    table.iter().copied().rfind(|&v| v <= kbps).unwrap_or(table[0])
}

/// Validates bitrate constraints for codecs with discrete tables or hard per-channel/rate bounds.
pub fn validate_bitrate(
    codec: &str,
    bitrate: Bitrate,
    target_channels: Option<u16>,
    effective_sample_rate_hz: Option<u32>,
) -> Result<(), String> {
    let bps = bitrate.bps();
    match codec {
        "ac3" | "ac3_fixed" => {
            if !bitrate
                .kbps_exact()
                .is_some_and(|kbps| AC3_VALID_BITRATES_KBPS.contains(&kbps))
            {
                return Err(format!(
                    "{codec} bitrate {bitrate} is not in the ATSC A/52 table; choose one of {}",
                    AC3_VALID_BITRATES_KBPS
                        .iter()
                        .map(|k| format!("{k}k"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if target_channels.is_some_and(|ch| ch >= 5)
                && bitrate.kbps_exact().is_some_and(|kbps| kbps < 64)
            {
                return Err(format!(
                    "{codec} bitrate {bitrate} is too low for surround audio; choose at least 64k"
                ));
            }
        }
        "mp2" | "mp2fixed" => {
            let table = if effective_sample_rate_hz.is_some_and(|sr| sr < 32_000) {
                MP2_MPEG2_BITRATES_KBPS
            } else {
                MP2_MPEG1_BITRATES_KBPS
            };
            if !bitrate.kbps_exact().is_some_and(|kbps| table.contains(&kbps)) {
                return Err(format!(
                    "{codec} bitrate {bitrate} is not a valid MP2 bitrate; choose one of {}",
                    table
                        .iter()
                        .map(|k| format!("{k}k"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        "libopus" => {
            if bps < 500 {
                return Err(format!(
                    "libopus bitrate {bitrate} is below the minimum of 500 bps"
                ));
            }
            if let Some(ch) = target_channels {
                let max_bps = 256_000u32.saturating_mul(u32::from(ch.max(1)));
                if bps > max_bps {
                    return Err(format!(
                        "libopus bitrate {bitrate} exceeds the {ch}-channel limit of {}k",
                        max_bps / 1000
                    ));
                }
            }
        }
        "libmp3lame" => {
            let max_bps = match effective_sample_rate_hz {
                Some(sr) if sr <= 12_000 => 64_000,
                Some(sr) if sr < 32_000 => 160_000,
                _ => 320_000,
            };
            if bps > max_bps {
                return Err(format!(
                    "libmp3lame bitrate {bitrate} exceeds the {}k limit for this sample rate",
                    max_bps / 1000
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Typed FFmpeg `AVSampleFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SampleFormat {
    U8,
    U8p,
    S16,
    S16p,
    S32,
    S32p,
    S64,
    S64p,
    Flt,
    Fltp,
    Dbl,
    Dblp,
}

impl SampleFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "u8" => Some(Self::U8),
            "u8p" => Some(Self::U8p),
            "s16" => Some(Self::S16),
            "s16p" => Some(Self::S16p),
            "s32" => Some(Self::S32),
            "s32p" => Some(Self::S32p),
            "s64" => Some(Self::S64),
            "s64p" => Some(Self::S64p),
            "flt" => Some(Self::Flt),
            "fltp" => Some(Self::Fltp),
            "dbl" => Some(Self::Dbl),
            "dblp" => Some(Self::Dblp),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U8p => "u8p",
            Self::S16 => "s16",
            Self::S16p => "s16p",
            Self::S32 => "s32",
            Self::S32p => "s32p",
            Self::S64 => "s64",
            Self::S64p => "s64p",
            Self::Flt => "flt",
            Self::Fltp => "fltp",
            Self::Dbl => "dbl",
            Self::Dblp => "dblp",
        }
    }

    pub const fn container_bits(self) -> u8 {
        match self {
            Self::U8 | Self::U8p => 8,
            Self::S16 | Self::S16p => 16,
            Self::S32 | Self::S32p | Self::Flt | Self::Fltp => 32,
            Self::S64 | Self::S64p | Self::Dbl | Self::Dblp => 64,
        }
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::Flt | Self::Fltp | Self::Dbl | Self::Dblp)
    }

    pub const fn effective_bits(self, bits_per_sample: Option<u8>) -> u8 {
        let cap = self.container_bits();
        match bits_per_sample {
            Some(bits) if bits > 0 && bits < cap => bits,
            _ => cap,
        }
    }
}

impl fmt::Display for SampleFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Returns a refusal message if lossless encoding with `codec` would truncate `source_fmt` / `source_bits`.
pub fn lossless_truncation_reason(
    codec: &str,
    declared_formats: &[SampleFormat],
    source_fmt: SampleFormat,
    source_bits: Option<u8>,
) -> Option<String> {
    let (max_int_bits, max_float_bits): (u8, u8) = match codec {
        "alac_at" | "pcm_s24daud" => (16, 0),
        "flac" | "alac" | "pcm_s24le" | "pcm_s24be" | "pcm_s24le_planar" | "pcm_u24le"
        | "pcm_u24be" | "tta" => (24, 0),
        "wavpack" => (32, 32),
        "pcm_f32le" | "pcm_f32be" => (24, 32),
        "pcm_f64le" | "pcm_f64be" => (53, 64),
        _ => {
            if declared_formats.is_empty() {
                return None;
            }
            let mut max_int = 0u8;
            let mut max_float = 0u8;
            for fmt in declared_formats {
                match fmt {
                    SampleFormat::U8 | SampleFormat::U8p => max_int = max_int.max(8),
                    SampleFormat::S16 | SampleFormat::S16p => max_int = max_int.max(16),
                    SampleFormat::S32 | SampleFormat::S32p => max_int = max_int.max(32),
                    SampleFormat::S64 | SampleFormat::S64p => max_int = max_int.max(64),
                    SampleFormat::Flt | SampleFormat::Fltp => {
                        max_int = max_int.max(24);
                        max_float = max_float.max(32);
                    }
                    SampleFormat::Dbl | SampleFormat::Dblp => {
                        max_int = max_int.max(53);
                        max_float = max_float.max(64);
                    }
                }
            }
            (max_int, max_float)
        }
    };

    if source_fmt.is_float() {
        let src_bits = source_fmt.container_bits();
        if max_float_bits < src_bits {
            let suggestion = if src_bits <= 32 {
                "choose wavpack or pcm_f32le"
            } else {
                "choose pcm_f64le"
            };
            return Some(format!(
                "{codec} cannot losslessly preserve {source_fmt} floating-point audio (max float: {max_float_bits}-bit); {suggestion}"
            ));
        }
        return None;
    }

    let src_bits = source_fmt.effective_bits(source_bits);
    if src_bits > max_int_bits {
        let suggestion = if max_int_bits < 24 {
            "choose flac or alac"
        } else if src_bits <= 32 {
            "choose wavpack or pcm_s32le"
        } else {
            "choose pcm_s64le"
        };
        return Some(format!(
            "{codec} only supports up to {max_int_bits}-bit integer output and would truncate {src_bits}-bit ({source_fmt}) lossless audio; {suggestion}"
        ));
    }

    None
}

// FFmpeg `AV_CH_*` speaker bit positions (matching `libavutil/channel_layout.h`).
pub mod speaker {
    pub const FL: u64 = 1 << 0;
    pub const FR: u64 = 1 << 1;
    pub const FC: u64 = 1 << 2;
    pub const LFE: u64 = 1 << 3;
    pub const BL: u64 = 1 << 4;
    pub const BR: u64 = 1 << 5;
    pub const FLC: u64 = 1 << 6;
    pub const FRC: u64 = 1 << 7;
    pub const BC: u64 = 1 << 8;
    pub const SL: u64 = 1 << 9;
    pub const SR: u64 = 1 << 10;
    pub const TC: u64 = 1 << 11;
    pub const TFL: u64 = 1 << 12;
    pub const TFC: u64 = 1 << 13;
    pub const TFR: u64 = 1 << 14;
    pub const TBL: u64 = 1 << 15;
    pub const TBC: u64 = 1 << 16;
    pub const TBR: u64 = 1 << 17;
    pub const DL: u64 = 1 << 29;
    pub const DR: u64 = 1 << 30;
    pub const WL: u64 = 1 << 31;
    pub const WR: u64 = 1 << 32;
    pub const SDL: u64 = 1 << 33;
    pub const SDR: u64 = 1 << 34;
    pub const LFE2: u64 = 1 << 35;
    pub const TSL: u64 = 1 << 36;
    pub const TSR: u64 = 1 << 37;
    pub const BFC: u64 = 1 << 38;
    pub const BFL: u64 = 1 << 39;
    pub const BFR: u64 = 1 << 40;
    pub const SSL: u64 = 1 << 41;
    pub const SSR: u64 = 1 << 42;
    pub const TTL: u64 = 1 << 43;
    pub const TTR: u64 = 1 << 44;
    pub const BIL: u64 = 1 << 45;
    pub const BIR: u64 = 1 << 46;
}

fn speaker_bit(token: &str) -> Option<u64> {
    use speaker::*;
    match token {
        "FL" => Some(FL),
        "FR" => Some(FR),
        "FC" => Some(FC),
        "LFE" => Some(LFE),
        "BL" => Some(BL),
        "BR" => Some(BR),
        "FLC" => Some(FLC),
        "FRC" => Some(FRC),
        "BC" => Some(BC),
        "SL" => Some(SL),
        "SR" => Some(SR),
        "TC" => Some(TC),
        "TFL" => Some(TFL),
        "TFC" => Some(TFC),
        "TFR" => Some(TFR),
        "TBL" => Some(TBL),
        "TBC" => Some(TBC),
        "TBR" => Some(TBR),
        "DL" => Some(DL),
        "DR" => Some(DR),
        "WL" => Some(WL),
        "WR" => Some(WR),
        "SDL" => Some(SDL),
        "SDR" => Some(SDR),
        "LFE2" => Some(LFE2),
        "TSL" => Some(TSL),
        "TSR" => Some(TSR),
        "BFC" => Some(BFC),
        "BFL" => Some(BFL),
        "BFR" => Some(BFR),
        "SSL" => Some(SSL),
        "SSR" => Some(SSR),
        "TTL" => Some(TTL),
        "TTR" => Some(TTR),
        "BIL" => Some(BIL),
        "BIR" => Some(BIR),
        _ => None,
    }
}

fn named_layout_mask(name: &str) -> Option<(u64, u16)> {
    use speaker::*;
    let (mask, ch) = match name {
        "mono" => (FC, 1),
        "stereo" => (FL | FR, 2),
        "downmix" => (DL | DR, 2),
        "binaural" => (BIL | BIR, 2),
        "2.1" => (FL | FR | LFE, 3),
        "3.0" => (FL | FR | FC, 3),
        "3.0(back)" => (FL | FR | BC, 3),
        "4.0" => (FL | FR | FC | BC, 4),
        "quad" => (FL | FR | BL | BR, 4),
        "quad(side)" => (FL | FR | SL | SR, 4),
        "3.1" => (FL | FR | FC | LFE, 4),
        "5.0" => (FL | FR | FC | BL | BR, 5),
        "5.0(side)" => (FL | FR | FC | SL | SR, 5),
        "4.1" => (FL | FR | FC | LFE | BC, 5),
        "5.1" => (FL | FR | FC | LFE | BL | BR, 6),
        "5.1(side)" => (FL | FR | FC | LFE | SL | SR, 6),
        "6.0" => (FL | FR | FC | BC | SL | SR, 6),
        "6.0(front)" => (FL | FR | FLC | FRC | SL | SR, 6),
        "3.1.2" => (FL | FR | FC | LFE | TFL | TFR, 6),
        "hexagonal" => (FL | FR | FC | BL | BR | BC, 6),
        "6.1" => (FL | FR | FC | LFE | BC | SL | SR, 7),
        "6.1(back)" => (FL | FR | FC | LFE | BL | BR | BC, 7),
        "6.1(front)" => (FL | FR | LFE | FLC | FRC | SL | SR, 7),
        "7.0" => (FL | FR | FC | BL | BR | SL | SR, 7),
        "7.0(front)" => (FL | FR | FC | FLC | FRC | SL | SR, 7),
        "7.1" => (FL | FR | FC | LFE | BL | BR | SL | SR, 8),
        "7.1(wide)" => (FL | FR | FC | LFE | BL | BR | FLC | FRC, 8),
        "7.1(wide-side)" => (FL | FR | FC | LFE | FLC | FRC | SL | SR, 8),
        "octagonal" => (FL | FR | FC | BL | BR | BC | SL | SR, 8),
        "cube" | "cube (side)" => (FL | FR | BL | BR | TFL | TFR | TBL | TBR, 8),
        "5.1.2" => (FL | FR | FC | LFE | SL | SR | TFL | TFR, 8),
        "5.1.2(back)" => (FL | FR | FC | LFE | BL | BR | TFL | TFR, 8),
        "5.1.4" => (FL | FR | FC | LFE | SL | SR | TFL | TFR | TBL | TBR, 10),
        "5.1.6" => (
            FL | FR | FC | LFE | SL | SR | TC | TFL | TFC | TFR | TBL | TBR,
            12,
        ),
        "7.1.2" => (FL | FR | FC | LFE | BL | BR | SL | SR | TFL | TFR, 10),
        "7.1.4" => (FL | FR | FC | LFE | BL | BR | SL | SR | TFL | TFR | TBL | TBR, 12),
        "7.1.6" => (
            FL | FR | FC | LFE | BL | BR | SL | SR | TC | TFL | TFC | TFR | TBL | TBR,
            14,
        ),
        "7.2.3" => (
            FL | FR | FC | LFE | BL | BR | SL | SR | TFL | TFR | TBC | LFE2,
            12,
        ),
        "9.1.4" => (
            FL | FR | FC | LFE | BL | BR | FLC | FRC | SL | SR | TFL | TFR | TBL | TBR,
            14,
        ),
        "9.1.6" => (
            FL | FR | FC | LFE | BL | BR | FLC | FRC | SL | SR | TFL | TFR | TBL | TBR | TSL | TSR,
            16,
        ),
        "hexadecagonal" => (
            FL | FR | FC | BL | BR | BC | SL | SR | TFL | TFC | TFR | TBL | TBC | TBR | WL | WR,
            16,
        ),
        "22.2" => (
            FL | FR
                | FC
                | LFE
                | BL
                | BR
                | FLC
                | FRC
                | BC
                | SL
                | SR
                | TC
                | TFL
                | TFC
                | TFR
                | TBL
                | TBC
                | TBR
                | LFE2
                | TSL
                | TSR
                | BFC
                | BFL
                | BFR,
            24,
        ),
        _ => return None,
    };
    Some((mask, ch))
}

/// Parsed FFmpeg channel layout carrying its exact speaker bitmask when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelLayout {
    name: String,
    mask: Option<u64>,
    channels: Option<u16>,
}

impl ChannelLayout {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if let Some((mask, ch)) = named_layout_mask(trimmed) {
            return Self {
                name: trimmed.to_owned(),
                mask: Some(mask),
                channels: Some(ch),
            };
        }
        // Unnamed custom layout syntax from FFmpeg: "2 channels (FC+LFE)".
        if let Some((count_part, rest)) = trimmed.split_once(" channels (")
            && let Some(speakers_str) = rest.strip_suffix(')')
            && let Ok(ch) = count_part.trim().parse::<u16>()
            && ch > 0
        {
            let mut mask = 0u64;
            let mut all_known = true;
            for tok in speakers_str.split('+').map(str::trim) {
                if let Some(bit) = speaker_bit(tok) {
                    mask |= bit;
                } else {
                    all_known = false;
                    break;
                }
            }
            if all_known && mask != 0 && mask.count_ones() as u16 == ch {
                return Self {
                    name: trimmed.to_owned(),
                    mask: Some(mask),
                    channels: Some(ch),
                };
            }
            return Self {
                name: trimmed.to_owned(),
                mask: None,
                channels: Some(ch),
            };
        }
        // Bare "N channels" or numeric dotted fallback without speaker names.
        if let Some(count_part) = trimmed.strip_suffix(" channels")
            && let Ok(ch) = count_part.trim().parse::<u16>()
            && ch > 0
        {
            return Self {
                name: trimmed.to_owned(),
                mask: None,
                channels: Some(ch),
            };
        }
        Self {
            name: trimmed.to_owned(),
            mask: None,
            channels: None,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.name
    }

    pub const fn mask(&self) -> Option<u64> {
        self.mask
    }

    pub const fn channels(&self) -> Option<u16> {
        self.channels
    }

    /// True when both layouts have identical speaker sets, allowing ONLY clean
    /// `BL+BR <-> SL+SR` surround-role equivalence for `quad` / `5.0` / `5.1`
    /// (front L+R, optional FC/LFE, no BC/height/wide/extra speakers).
    ///
    /// Strictly refuses lossy or speaker-folding conversions such as
    /// `6.1(back) <-> 6.1`, `7.1(wide) <-> 7.1`, `7.1(wide-side) <-> 7.1`,
    /// `6.0 <-> hexagonal`, `2.1 <-> 3.0`, or `5.1.2 <-> 7.1`.
    pub fn is_speaker_equivalent(&self, other: &Self) -> bool {
        use speaker::*;
        let (Some(a), Some(b)) = (self.mask, other.mask) else {
            return self.name == other.name && self.mask.is_none() && other.mask.is_none();
        };
        if a == b {
            return true;
        }
        // Only allow pure surround-side <-> surround-back rename on quad / 5.0 / 5.1.
        let surround_pair = BL | BR | SL | SR;
        let allowed_base = FL | FR | FC | LFE | BL | BR | SL | SR;
        a.count_ones() == b.count_ones()
            && (a ^ b) == surround_pair
            && (a & (FL | FR)) == (FL | FR)
            && (a & !allowed_base) == 0
            && (b & !allowed_base) == 0
            && ((a & (BL | BR)) == (BL | BR) || (a & (SL | SR)) == (SL | SR))
    }
}

/// Speaker-preserving target layout name for `libopus`, computed strictly from speaker bitmasks.
pub fn libopus_target_layout(layout: &str) -> Option<&'static str> {
    let source = ChannelLayout::parse(layout);
    source.mask()?;
    LIBOPUS_NATIVE_LAYOUTS
        .iter()
        .copied()
        .find(|candidate| source.is_speaker_equivalent(&ChannelLayout::parse(candidate)))
}

// ---------------------------------------------------------------------------
// Shared capability & feasibility model (called by BOTH sidecar and TUI)
// ---------------------------------------------------------------------------

/// Source audio properties used to decide channel/layout/bit-depth feasibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceFormat<'a> {
    pub channels: Option<u16>,
    pub layout: Option<&'a str>,
    pub sample_format: Option<SampleFormat>,
    pub bits_per_sample: Option<u8>,
    pub sample_rate_hz: Option<u32>,
    /// `Some(false)` marks lossy decoders (whose `fltp` output is NOT a lossless float master).
    pub source_lossless: Option<bool>,
}

/// Static encoder capabilities reported by `ffmpeg -hide_banner -h encoder=<name>`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncoderCapabilities {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<String>,
    #[serde(default, rename = "sampleRates", skip_serializing_if = "Vec::is_empty")]
    pub sample_rates: Vec<u32>,
    #[serde(default, rename = "sampleFormats", skip_serializing_if = "Vec::is_empty")]
    pub sample_formats: Vec<SampleFormat>,
}

/// Result of negotiating a channel plan against an encoder and source layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedLayout {
    pub downmix_ochl: Option<String>,
    pub aformat_layout: Option<String>,
}

/// Negotiates an explicit downmix layout against `codec` and its declared layouts.
pub fn plan_downmix_layout<'a>(
    codec: &str,
    target: DownmixTarget,
    declared_layouts: &'a [String],
) -> Result<&'a str, String> {
    if codec == "aac_at" {
        let chosen = match target {
            DownmixTarget::Mono => "mono",
            DownmixTarget::Stereo => "stereo",
            DownmixTarget::Surround51 => "5.1(side)",
        };
        if declared_layouts.is_empty() || declared_layouts.iter().any(|l| l == chosen) {
            return Ok(chosen);
        }
        return Err(format!(
            "{codec} does not support {}-channel downmix layout {chosen} (supported layouts: {}); choose a lower downmix target or another encoder",
            target.channels(),
            declared_layouts.join(", ")
        ));
    }

    let preferred = target.label();
    if declared_layouts.is_empty() {
        let implicit = implicit_encoder_layouts(codec);
        if implicit.is_empty() {
            return Ok(preferred);
        }
        if implicit.contains(&preferred) {
            return Ok(preferred);
        }
        if target == DownmixTarget::Surround51 && implicit.contains(&"5.1(side)") {
            return Ok("5.1(side)");
        }
        return Err(format!(
            "{codec} does not support {}-channel downmix layout {preferred} (supported layouts: {}); choose a lower downmix target or another encoder",
            target.channels(),
            implicit.join(", ")
        ));
    }
    let supported_layouts = declared_layouts;
    if let Some(exact) = supported_layouts.iter().find(|l| l.as_str() == preferred) {
        return Ok(exact.as_str());
    }
    if target == DownmixTarget::Surround51
        && let Some(side) = supported_layouts.iter().find(|l| l.as_str() == "5.1(side)")
    {
        return Ok(side.as_str());
    }
    Err(format!(
        "{codec} does not support {}-channel downmix layout {preferred} (supported layouts: {}); choose a lower downmix target or another encoder",
        target.channels(),
        supported_layouts.join(", ")
    ))
}

/// Plans the `channel_layouts` parameter for preserving `source_layout` with `codec`,
/// refusing any conversion that would drop, silence, or fold speaker roles.
pub fn plan_keep_layout(
    codec: &str,
    rate_mode: RateMode,
    declared_layouts: &[String],
    source_channels: Option<u16>,
    source_layout: Option<&str>,
) -> Result<Option<String>, String> {
    if rate_mode == RateMode::Lossless {
        if codec == "flac" {
            let eff_ch = source_channels
                .or_else(|| source_layout.and_then(|l| ChannelLayout::parse(l).channels()));
            if eff_ch.is_some_and(|ch| ch > 8) {
                return Err(
                    "flac supports at most 8 channels; choose a downmix target, wavpack, or pcm_s24le"
                        .to_owned(),
                );
            }
        }
        let owned_implicit: Vec<String>;
        let supported: &[String] = if !declared_layouts.is_empty() {
            declared_layouts
        } else {
            let implicit = implicit_encoder_layouts(codec);
            if implicit.is_empty() {
                return Ok(None);
            }
            owned_implicit = implicit.iter().map(|s| (*s).to_owned()).collect();
            &owned_implicit
        };

        let Some(raw_layout) = source_layout else {
            if let Some(ch) = source_channels
                && !supported
                    .iter()
                    .any(|c| ChannelLayout::parse(c).channels() == Some(ch))
            {
                return Err(format!(
                    "{codec} does not losslessly support {ch}-channel audio (supported: {}); choose flac or another encoder",
                    supported.join(", ")
                ));
            }
            return Err(format!(
                "{codec} requires a known source channel layout to preserve channels safely; choose a downmix target or flac"
            ));
        };
        let src = ChannelLayout::parse(raw_layout);
        if supported.iter().any(|c| c == raw_layout) {
            return Ok(None);
        }
        if src.mask().is_some()
            && let Some(equiv) = supported
                .iter()
                .find(|c| src.is_speaker_equivalent(&ChannelLayout::parse(c)))
        {
            return Ok(Some(equiv.clone()));
        }
        if src.mask().is_none() {
            return Err(format!(
                "{codec} cannot verify unnamed channel layout {raw_layout} (supported: {}); choose flac or another encoder",
                supported.join(", ")
            ));
        }
        return Err(format!(
            "{codec} does not losslessly support channel layout {raw_layout} (supported: {}); choose flac or another encoder",
            supported.join(", ")
        ));
    }

    // Apple's `aac_at` claims quad/4.0/6.0/6.1/7.0/7.1(wide)/octagonal in `-h`,
    // yet silently zeroes or permutes channels on all of them in ffmpeg 9.1.
    if codec == "aac_at" {
        let Some(raw_layout) = source_layout else {
            return Err(
                "aac_at requires a known source channel layout to preserve channels safely; choose a downmix target or aac/libopus"
                    .to_owned(),
            );
        };
        let src = ChannelLayout::parse(raw_layout);
        let declared_allows = |name: &str| {
            declared_layouts.is_empty() || declared_layouts.iter().any(|c| c == name)
        };
        if AAC_AT_SAFE_LAYOUTS.contains(&raw_layout) && declared_allows(raw_layout) {
            return Ok(None);
        }
        if src.mask().is_some()
            && let Some(equiv) = AAC_AT_SAFE_LAYOUTS
                .iter()
                .copied()
                .find(|safe| src.is_speaker_equivalent(&ChannelLayout::parse(safe)) && declared_allows(safe))
        {
            return Ok(Some(equiv.to_owned()));
        }
        return Err(format!(
            "aac_at does not safely support channel layout {raw_layout} (verified: {}); choose a downmix target, aac, or libopus",
            AAC_AT_SAFE_LAYOUTS.join(", ")
        ));
    }

    let owned_implicit: Vec<String>;
    let effective_declared: &[String] = if !declared_layouts.is_empty() {
        declared_layouts
    } else {
        let implicit = implicit_encoder_layouts(codec);
        if implicit.is_empty() {
            &[]
        } else {
            owned_implicit = implicit.iter().map(|s| (*s).to_owned()).collect();
            &owned_implicit
        }
    };

    if !effective_declared.is_empty() {
        let Some(raw_layout) = source_layout else {
            return Err(format!(
                "{codec} requires a known source channel layout to preserve channels safely; choose a downmix target or another encoder"
            ));
        };
        let src = ChannelLayout::parse(raw_layout);
        if effective_declared.iter().any(|c| c == raw_layout) {
            return Ok(None);
        }
        if src.mask().is_some()
            && let Some(equiv) = effective_declared
                .iter()
                .find(|c| src.is_speaker_equivalent(&ChannelLayout::parse(c)))
        {
            return Ok(Some(equiv.clone()));
        }
        return Err(format!(
            "{codec} does not support channel layout {raw_layout} without remixing (supported: {}); choose a downmix target or another encoder",
            effective_declared.join(", ")
        ));
    }

    if codec == "aac"
        && let Some(raw_layout) = source_layout
    {
        let parsed = ChannelLayout::parse(raw_layout);
        let unsupported = matches!(
            raw_layout,
            "3.1.2"
                | "cube"
                | "cube (side)"
                | "downmix"
                | "binaural"
                | "hexadecagonal"
                | "22.2"
                | "2 channels (FC+LFE)"
        ) || parsed
            .mask()
            .is_some_and(|m| (m & (speaker::DL | speaker::DR | speaker::BIL | speaker::BIR)) != 0)
            || parsed.channels().is_some_and(|c| c > 16);
        if unsupported {
            return Err(format!(
                "aac does not support channel layout {raw_layout}; choose a downmix target or another encoder"
            ));
        }
    }

    if codec == "libopus" {
        let Some(raw_layout) = source_layout else {
            return Err(
                "libopus requires a known source channel layout to preserve channels safely; choose a downmix target or another encoder"
                    .to_owned(),
            );
        };
        return match libopus_target_layout(raw_layout) {
            Some(target) => Ok((raw_layout != target).then(|| target.to_owned())),
            None => {
                let alt = if source_channels
                    .or_else(|| ChannelLayout::parse(raw_layout).channels())
                    .is_some_and(|c| c > 8)
                {
                    "wavpack"
                } else {
                    "flac"
                };
                Err(format!(
                    "libopus does not support channel layout {raw_layout} without dropping or remapping channels; choose a downmix target or {alt}"
                ))
            }
        };
    }

    Ok(None)
}

/// Authoritative single check for whether `(codec, rate_mode, caps, plan)` is safe for `source`.
pub fn check_channel_plan(
    codec: &str,
    rate_mode: RateMode,
    caps: Option<&EncoderCapabilities>,
    source: &SourceFormat<'_>,
    plan: ChannelPlan,
) -> Result<PlannedLayout, String> {
    let empty = EncoderCapabilities::default();
    let caps = caps.unwrap_or(&empty);

    if let ChannelPlan::Downmix(target) = plan {
        let target_ch = target.channels();
        let Some(src_ch) = source.channels else {
            return Err("cannot downmix without knowing the source channel count".to_owned());
        };
        if src_ch <= target_ch {
            return Err(format!(
                "cannot downmix {src_ch}-channel audio to {target_ch} channels"
            ));
        }
    }

    if rate_mode == RateMode::Lossless
        && source.source_lossless != Some(false)
        && let Some(src_fmt) = source.sample_format
        && let Some(reason) =
            lossless_truncation_reason(codec, &caps.sample_formats, src_fmt, source.bits_per_sample)
    {
        return Err(reason);
    }

    let (downmix_ochl, aformat_layout) = match plan {
        ChannelPlan::Keep => {
            let af = plan_keep_layout(
                codec,
                rate_mode,
                &caps.layouts,
                source.channels,
                source.layout,
            )?;
            (None, af)
        }
        ChannelPlan::Downmix(target) => {
            let target_ch = target.channels();
            let Some(raw_layout) = source.layout else {
                return Err(
                    "cannot downmix without a known source channel layout".to_owned(),
                );
            };
            let parsed = ChannelLayout::parse(raw_layout);
            let Some(mask) = parsed.mask() else {
                return Err(format!(
                    "cannot downmix unnamed channel layout {raw_layout} without risking incorrect speaker mapping"
                ));
            };
            if (mask & (speaker::BIL | speaker::BIR)) != 0 {
                return Err(
                    "cannot downmix binaural channel layout without specialized binaural processing"
                        .to_owned(),
                );
            }
            let ochl = plan_downmix_layout(codec, target, &caps.layouts)?;
            let af = plan_keep_layout(
                codec,
                rate_mode,
                &caps.layouts,
                Some(target_ch),
                Some(ochl),
            )?;
            (Some(ochl.to_owned()), af)
        }
    };

    Ok(PlannedLayout {
        downmix_ochl,
        aformat_layout,
    })
}

/// Evaluates all candidate channel plans via [`check_channel_plan`] so UI and sidecar agree exactly.
pub fn feasible_channel_plans(
    codec: &str,
    rate_mode: RateMode,
    caps: Option<&EncoderCapabilities>,
    source: &SourceFormat<'_>,
) -> Vec<ChannelPlan> {
    let mut candidates = vec![ChannelPlan::Keep];
    if let Some(src_ch) = source.channels {
        for target in DownmixTarget::ALL_DESCENDING {
            if src_ch > target.channels() {
                candidates.push(ChannelPlan::Downmix(target));
            }
        }
    }
    candidates
        .into_iter()
        .filter(|&plan| check_channel_plan(codec, rate_mode, caps, source, plan).is_ok())
        .collect()
}

/// Negotiated sample rate conversion when `source_hz` is not in an encoder's supported set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResampleInfo {
    pub source_hz: u32,
    pub target_hz: u32,
}

impl ResampleInfo {
    pub const fn downsamples(self) -> bool {
        self.target_hz < self.source_hz
    }
}

/// Returns FFmpeg's negotiated sample rate if `source_hz` is not natively supported by `supported_rates`.
///
/// Matches `swr`/`libavfilter` nearest-rate selection (smallest distance, breaking exact ties
/// by the encoder's declared list order).
pub fn resample_target(source_hz: u32, supported_rates: &[u32]) -> Option<ResampleInfo> {
    if supported_rates.is_empty() || supported_rates.contains(&source_hz) {
        return None;
    }
    let &target_hz = supported_rates
        .iter()
        .filter(|&&rate| rate > 0)
        .min_by_key(|&&rate| rate.abs_diff(source_hz))?;
    Some(ResampleInfo {
        source_hz,
        target_hz,
    })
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

/// Optional request parameters for `encode.encoders`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncodersRequest {
    /// When `true`, probe full capabilities for every audio encoder (not only `common`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detailed: bool,
}

/// Explicit, owned stream-selection target required by `encode.source` and `encode.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TrackSelector {
    /// Zero-based index among audio streams in `ffmpeg -i` (`0..`).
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec: Option<String>,
    },
}

/// `encode.source`: what a track is, before offering to re-encode it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOf {
    pub source: String,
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
        Self::try_from_channels(channels)
            .ok_or_else(|| serde::de::Error::custom(EncodeSpecError::UnsupportedDownmixChannels(channels)))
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

/// Opaque validated transcode parameters (private fields guarantee construction invariants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscodeSpec {
    codec: CodecName,
    bitrate: Option<Bitrate>,
    channels: ChannelPlan,
}

impl TranscodeSpec {
    pub fn codec(&self) -> &CodecName {
        &self.codec
    }

    pub const fn bitrate(&self) -> Option<Bitrate> {
        self.bitrate
    }

    pub const fn channels(&self) -> ChannelPlan {
        self.channels
    }
}

/// Validated encoding specification for `encode.run`.
///
/// Illegal combinations (`copy` + bitrate/downmix, or lossless/fixed-bitrate + bitrate)
/// cannot be constructed in Rust or deserialized from the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeSpec {
    Copy,
    Transcode(TranscodeSpec),
}

impl EncodeSpec {
    pub fn no_bitrate(codec: CodecName, channels: ChannelPlan) -> Self {
        Self::Transcode(TranscodeSpec {
            codec,
            bitrate: None,
            channels,
        })
    }

    pub fn transcode(
        codec: CodecName,
        bitrate: Option<Bitrate>,
        channels: ChannelPlan,
    ) -> Result<Self, EncodeSpecError> {
        if bitrate.is_some() && classify_rate_mode(codec.as_str(), false) != RateMode::VariableBitrate
        {
            return Err(EncodeSpecError::BitrateNotAllowed {
                codec: codec.as_str().to_owned(),
            });
        }
        Ok(Self::Transcode(TranscodeSpec {
            codec,
            bitrate,
            channels,
        }))
    }

    pub fn codec(&self) -> Option<&str> {
        match self {
            Self::Copy => None,
            Self::Transcode(spec) => Some(spec.codec.as_str()),
        }
    }

    pub const fn bitrate(&self) -> Option<Bitrate> {
        match self {
            Self::Copy => None,
            Self::Transcode(spec) => spec.bitrate,
        }
    }

    pub const fn channels(&self) -> ChannelPlan {
        match self {
            Self::Copy => ChannelPlan::Keep,
            Self::Transcode(spec) => spec.channels,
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
    pub selector: TrackSelector,
    pub output: String,
    pub spec: EncodeSpec,
    pub duration_ms: Option<NonZeroU64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRun {
    source: String,
    selector: TrackSelector,
    output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codec: Option<CodecName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bitrate: Option<Bitrate>,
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
    type Error = EncodeSpecError;

    fn try_from(raw: RawRun) -> Result<Self, Self::Error> {
        let duration_ms = match raw.duration_ms {
            None => None,
            Some(0) => return Err(EncodeSpecError::ZeroDuration),
            Some(ms) => NonZeroU64::new(ms),
        };
        let spec = match raw.codec {
            None => {
                if raw.channels.is_some() {
                    return Err(EncodeSpecError::ChannelsOnCopy);
                }
                if raw.bitrate.is_some() {
                    return Err(EncodeSpecError::BitrateOnCopy);
                }
                EncodeSpec::Copy
            }
            Some(codec) => EncodeSpec::transcode(codec, raw.bitrate, raw.channels.into())?,
        };

        Ok(Self {
            source: raw.source,
            selector: raw.selector,
            output: raw.output,
            spec,
            duration_ms,
        })
    }
}

impl From<Run> for RawRun {
    fn from(run: Run) -> Self {
        let (codec, bitrate, channels) = match run.spec {
            EncodeSpec::Copy => (None, None, None),
            EncodeSpec::Transcode(spec) => (Some(spec.codec), spec.bitrate, spec.channels.target()),
        };
        Self {
            source: run.source,
            selector: run.selector,
            output: run.output,
            codec,
            bitrate,
            channels,
            duration_ms: run.duration_ms.map(NonZeroU64::get),
        }
    }
}

/// The requests that carry nothing: `core.hello`, `core.shutdown`,
/// `encode.probe`, `encode.abort`, `encode.state`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Nothing {}

// ---------------------------------------------------------------------------
// Replies
// ---------------------------------------------------------------------------

/// `encode.probe`: whether this machine can encode at all.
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Encoder {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub common: bool,
    pub lossless: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<EncoderCapabilities>,
}

/// `encode.source`: what ffmpeg could tell about the track.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct About {
    pub channels: Option<u16>,
    pub bitrate: Option<u64>,
    #[serde(rename = "durationMs")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(default, rename = "sampleFormat", skip_serializing_if = "Option::is_none")]
    pub sample_format: Option<SampleFormat>,
    #[serde(default, rename = "bitsPerSample", skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<u8>,
    #[serde(default, rename = "sampleRate", skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lossless: Option<bool>,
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
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default, rename = "outTimeMs", skip_serializing_if = "Option::is_none")]
    pub out_time_ms: Option<u64>,
}

/// `encode.finished`: always sent, whatever happened.
#[derive(Debug, Serialize, Deserialize)]
pub struct Finished {
    pub status: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, rename = "exitCode", skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How an encode ended.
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
        assert_eq!(
            serde_json::to_value(Nothing {}).unwrap(),
            serde_json::json!({})
        );
        let empty_enc: EncodersRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!empty_enc.detailed);
    }

    #[test]
    fn source_and_run_require_selector_and_refuse_legacy_or_unknown_fields() {
        let missing = serde_json::json!({ "source": "a.mkv", "output": "b.mka" });
        let error = serde_json::from_value::<Run>(missing)
            .expect_err("a run with no selector must not parse");
        assert!(error.to_string().contains("selector"), "{error}");

        for legacy in [
            serde_json::json!({ "source": "a.mkv", "track": 3 }),
            serde_json::json!({ "source": "a.mkv", "track": 0, "audioIndex": 1 }),
        ] {
            assert!(serde_json::from_value::<SourceOf>(legacy).is_err());
        }

        for bad_selector in [
            serde_json::json!({ "kind": "track-index", "index": 0 }),
            serde_json::json!({ "kind": "audio-ordinal" }),
            serde_json::json!({ "kind": "mpeg-ps", "streamId": 189, "codec": "ac3" }),
            serde_json::json!({ "kind": "mpeg-ts", "streamId": 4352, "subStreamId": 128 }),
        ] {
            assert!(serde_json::from_value::<TrackSelector>(bad_selector).is_err());
        }
    }

    #[test]
    fn bitrate_codec_duration_and_run_enforce_invariants() {
        assert_eq!(Bitrate::parse("128k").unwrap().bps(), 128_000);
        assert_eq!(Bitrate::parse("128K").unwrap().to_ffmpeg_arg(), "128k");
        assert_eq!(Bitrate::parse("96000").unwrap().to_ffmpeg_arg(), "96k");
        assert_eq!(Bitrate::parse("12345").unwrap().to_ffmpeg_arg(), "12345");
        for bad in ["", "0", "0k", "-5k", "abc", " 128k ", "128k ", "999999999k"] {
            assert!(Bitrate::parse(bad).is_err(), "expected Bitrate error for {bad:?}");
        }
        for bad_codec in ["", " ", " flac", "flac ", "a b", "a\nb"] {
            assert!(CodecName::parse(bad_codec).is_err(), "expected CodecName error for {bad_codec:?}");
        }

        // Valid Run round-trips.
        let copy: Run = serde_json::from_value(serde_json::json!({
            "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b"
        }))
        .unwrap();
        assert!(copy.spec.is_copy());

        let transcode = Run {
            source: "two.vob".into(),
            selector: TrackSelector::MpegPs {
                stream_id: 0xbd,
                sub_stream_id: Some(0x80),
            },
            output: "out.mka".into(),
            spec: EncodeSpec::transcode(
                CodecName::parse("libopus").unwrap(),
                Some(Bitrate::parse("128k").unwrap()),
                ChannelPlan::Downmix(DownmixTarget::Stereo),
            )
            .unwrap(),
            duration_ms: NonZeroU64::new(10_000),
        };
        let wire = serde_json::to_value(&transcode).unwrap();
        assert_eq!(wire["bitrate"], "128k");
        assert_eq!(wire["channels"], 2);
        assert_eq!(wire["durationMs"], 10_000);
        assert_eq!(serde_json::from_value::<Run>(wire).unwrap(), transcode);

        // Invalid Run combinations fail deserialization.
        for invalid in [
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "bitrate": "128k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "channels": 2 }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "flac", "bitrate": "320k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "pcm_alaw", "bitrate": "128k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "adpcm_ms", "bitrate": "128k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "g722", "bitrate": "64k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "libopus", "bitrate": "0k" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": "libopus", "bitrate": " 128k " }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "codec": " flac" }),
            serde_json::json!({ "source": "a", "selector": { "kind": "audio-ordinal", "index": 0 }, "output": "b", "durationMs": 0 }),
        ] {
            assert!(
                serde_json::from_value::<Run>(invalid.clone()).is_err(),
                "expected Run rejection for {invalid}"
            );
        }
    }

    #[test]
    fn speaker_mask_prevents_libopus_folding_and_supports_clean_51_equivalence() {
        assert_eq!(libopus_target_layout("5.0(side)"), Some("5.0"));
        assert_eq!(libopus_target_layout("5.1(side)"), Some("5.1"));
        assert_eq!(libopus_target_layout("6.1"), Some("6.1"));
        assert_eq!(libopus_target_layout("7.1"), Some("7.1"));
        assert_eq!(libopus_target_layout("quad"), Some("quad"));

        // Different speakers MUST return None (never fold FLC+FRC or BL+BR into SL+SR/BC).
        for bad in [
            "6.1(back)",
            "7.1(wide)",
            "7.1(wide-side)",
            "2.1",
            "3.1",
            "4.1",
            "6.0",
            "7.0",
            "5.1.2",
        ] {
            assert_eq!(
                libopus_target_layout(bad),
                None,
                "libopus must refuse {bad} instead of folding speakers"
            );
        }

        // Custom unnamed layout with explicit speaker mask parses cleanly.
        let fc_lfe = ChannelLayout::parse("2 channels (FC+LFE)");
        assert_eq!(fc_lfe.channels(), Some(2));
        assert_eq!(fc_lfe.mask(), Some(speaker::FC | speaker::LFE));
        assert!(!fc_lfe.is_speaker_equivalent(&ChannelLayout::parse("stereo")));

        // `quad(side)` maps cleanly to `quad` for libopus; zero channels rejected.
        assert_eq!(libopus_target_layout("quad(side)"), Some("quad"));
        assert_eq!(ChannelLayout::parse("0 channels").channels(), None);
        assert_eq!(ChannelLayout::parse("0 channels (FC)").mask(), None);

        // `downmix` vs `binaural` masks and 7 high-speaker layouts.
        assert_eq!(
            ChannelLayout::parse("downmix").mask(),
            Some(speaker::DL | speaker::DR)
        );
        assert_eq!(
            ChannelLayout::parse("binaural").mask(),
            Some(speaker::BIL | speaker::BIR)
        );
        for (name, ch) in [
            ("3.1.2", 6),
            ("5.1.6", 12),
            ("7.2.3", 12),
            ("9.1.4", 14),
            ("9.1.6", 16),
            ("hexadecagonal", 16),
            ("22.2", 24),
        ] {
            let parsed = ChannelLayout::parse(name);
            assert_eq!(parsed.channels(), Some(ch), "{name} channels");
            let mask = parsed.mask().unwrap_or_else(|| panic!("{name} missing mask"));
            assert_eq!(mask.count_ones() as u16, ch, "{name} popcount");
            assert!(
                check_channel_plan(
                    "libopus",
                    RateMode::VariableBitrate,
                    None,
                    &SourceFormat {
                        channels: Some(ch),
                        layout: Some(name),
                        ..SourceFormat::default()
                    },
                    ChannelPlan::Downmix(DownmixTarget::Stereo)
                )
                .is_ok(),
                "expected {name} downmix to stereo to pass"
            );
        }
        assert!(
            check_channel_plan(
                "libopus",
                RateMode::VariableBitrate,
                None,
                &SourceFormat {
                    channels: Some(2),
                    layout: Some("binaural"),
                    ..SourceFormat::default()
                },
                ChannelPlan::Downmix(DownmixTarget::Mono)
            )
            .is_err()
        );
        assert!(
            check_channel_plan(
                "libopus",
                RateMode::VariableBitrate,
                None,
                &SourceFormat {
                    channels: Some(2),
                    layout: Some("downmix"),
                    ..SourceFormat::default()
                },
                ChannelPlan::Downmix(DownmixTarget::Mono)
            )
            .is_ok()
        );
    }

    #[test]
    fn lossless_source_scope_alac_side_equivalence_and_implicit_limits() {
        // Lossy `fltp` source is NOT blocked from FLAC/ALAC; lossless `fltp` IS blocked.
        let lossy_fltp = SourceFormat {
            channels: Some(2),
            layout: Some("stereo"),
            sample_format: Some(SampleFormat::Fltp),
            source_lossless: Some(false),
            ..SourceFormat::default()
        };
        assert!(
            check_channel_plan("flac", RateMode::Lossless, None, &lossy_fltp, ChannelPlan::Keep)
                .is_ok()
        );
        let lossless_fltp = SourceFormat {
            source_lossless: Some(true),
            ..lossy_fltp
        };
        assert!(
            check_channel_plan("flac", RateMode::Lossless, None, &lossless_fltp, ChannelPlan::Keep)
                .is_err()
        );
        assert!(
            check_channel_plan("wavpack", RateMode::Lossless, None, &lossless_fltp, ChannelPlan::Keep)
                .is_ok()
        );

        // Lossless truncation runs before layout refusal (so 7.1 s32 -> alac names bit depth).
        let err = check_channel_plan(
            "alac",
            RateMode::Lossless,
            None,
            &SourceFormat {
                channels: Some(8),
                layout: Some("7.1"),
                sample_format: Some(SampleFormat::S32),
                source_lossless: Some(true),
                ..SourceFormat::default()
            },
            ChannelPlan::Keep,
        )
        .unwrap_err();
        assert!(err.contains("24-bit"), "expected truncation error, got {err}");

        // ALAC / ALAC_AT accept 5.1(side) and 5.0(side) via speaker equivalence.
        assert_eq!(
            plan_keep_layout("alac", RateMode::Lossless, &[], Some(6), Some("5.1(side)")),
            Ok(Some("5.1".to_owned()))
        );
        assert_eq!(
            plan_keep_layout("alac_at", RateMode::Lossless, &[], Some(5), Some("5.0(side)")),
            Ok(Some("5.0".to_owned()))
        );

        // Implicit limits: flac <= 8ch, wmav2 <= 2ch, g726 <= 1ch, aac rejects unsupported layouts.
        assert!(plan_keep_layout("flac", RateMode::Lossless, &[], Some(10), Some("5.1.4")).is_err());
        assert!(plan_keep_layout("wmav2", RateMode::VariableBitrate, &[], Some(6), Some("5.1")).is_err());
        assert!(plan_keep_layout("g726", RateMode::VariableBitrate, &[], Some(2), Some("stereo")).is_err());
        assert!(plan_keep_layout("aac", RateMode::VariableBitrate, &[], Some(6), Some("3.1.2")).is_err());

        // Fixed-bitrate codecs and 24-bit PCM truncation guards.
        for codec in ["dfpwm", "real_144", "g723_1", "aptx", "aptx_hd"] {
            assert_eq!(classify_rate_mode(codec, false), RateMode::FixedBitrate, "{codec}");
        }
        assert!(lossless_truncation_reason("pcm_u24le", &[SampleFormat::S32], SampleFormat::S32, None).is_some());
        assert!(lossless_truncation_reason("pcm_s24le_planar", &[SampleFormat::S32p], SampleFormat::S32p, None).is_some());
        assert!(lossless_truncation_reason("pcm_s24daud", &[SampleFormat::S16], SampleFormat::S32, Some(24)).is_some());

        // List-order tie-breaking in resample_target.
        assert_eq!(
            resample_target(46_050, &[44_100, 48_000]),
            Some(ResampleInfo { source_hz: 46_050, target_hz: 44_100 })
        );
        assert_eq!(
            resample_target(36_000, &[48_000, 24_000]),
            Some(ResampleInfo { source_hz: 36_000, target_hz: 48_000 })
        );

        // Bitrate validator.
        assert!(validate_bitrate("ac3", Bitrate::parse("32k").unwrap(), Some(6), Some(48_000)).is_err());
        assert!(validate_bitrate("ac3", Bitrate::parse("64k").unwrap(), Some(6), Some(48_000)).is_ok());
        assert!(validate_bitrate("mp2", Bitrate::parse("144k").unwrap(), Some(2), Some(48_000)).is_err());
        assert!(validate_bitrate("mp2", Bitrate::parse("144k").unwrap(), Some(2), Some(24_000)).is_ok());
        assert!(validate_bitrate("libopus", Bitrate::parse("257k").unwrap(), Some(1), Some(48_000)).is_err());
        assert!(validate_bitrate("libopus", Bitrate::parse("768k").unwrap(), Some(6), Some(48_000)).is_ok());
        assert!(validate_bitrate("libmp3lame", Bitrate::parse("384k").unwrap(), Some(2), Some(48_000)).is_err());
        assert!(validate_bitrate("libmp3lame", Bitrate::parse("320k").unwrap(), Some(2), Some(22_050)).is_err());
    }

    #[test]
    fn lossless_truncation_and_rate_negotiation_and_classifiers() {
        assert_eq!(classify_rate_mode("adpcm_ms", false), RateMode::FixedBitrate);
        assert_eq!(classify_rate_mode("g722", false), RateMode::FixedBitrate);
        assert_eq!(classify_rate_mode("g726", false), RateMode::VariableBitrate);
        assert_eq!(classify_rate_mode("pcm_alaw", false), RateMode::FixedBitrate);
        assert_eq!(classify_rate_mode("pcm_s24le", true), RateMode::Lossless);
        assert_eq!(classify_rate_mode("wavpack", true), RateMode::Lossless);

        // Lossless bit depth / float checks.
        assert!(lossless_truncation_reason("flac", &[], SampleFormat::S32, None).is_some());
        assert!(lossless_truncation_reason("flac", &[], SampleFormat::S32, Some(24)).is_none());
        assert!(lossless_truncation_reason("alac", &[], SampleFormat::S32, None).is_some());
        assert!(lossless_truncation_reason("alac", &[], SampleFormat::Flt, None).is_some());
        assert!(lossless_truncation_reason("alac_at", &[], SampleFormat::S32, Some(24)).is_some());
        assert!(lossless_truncation_reason("alac_at", &[], SampleFormat::S16, None).is_none());
        assert!(lossless_truncation_reason("wavpack", &[], SampleFormat::S32, None).is_none());
        assert!(lossless_truncation_reason("wavpack", &[], SampleFormat::Fltp, None).is_none());
        assert!(lossless_truncation_reason("wavpack", &[], SampleFormat::Dbl, None).is_some());
        assert!(lossless_truncation_reason("pcm_u8", &[SampleFormat::U8], SampleFormat::S16, None).is_some());

        // Discrete sample-rate negotiation.
        let opus_rates = [48_000, 24_000, 16_000, 12_000, 8_000];
        assert_eq!(resample_target(48_000, &opus_rates), None);
        assert_eq!(
            resample_target(44_100, &opus_rates),
            Some(ResampleInfo {
                source_hz: 44_100,
                target_hz: 48_000
            })
        );
        assert!(!resample_target(44_100, &opus_rates).unwrap().downsamples());
        assert!(resample_target(96_000, &opus_rates).unwrap().downsamples());
        assert_eq!(
            resample_target(22_050, &[48_000, 44_100, 32_000]),
            Some(ResampleInfo {
                source_hz: 22_050,
                target_hz: 32_000
            })
        );

        // Downmix requires a named source layout (refuses unnamed/missing layout).
        let unnamed = SourceFormat {
            channels: Some(6),
            layout: None,
            ..SourceFormat::default()
        };
        assert!(
            check_channel_plan(
                "libopus",
                RateMode::VariableBitrate,
                None,
                &unnamed,
                ChannelPlan::Downmix(DownmixTarget::Stereo)
            )
            .is_err()
        );
        assert_eq!(snap_ac3_bitrate(288), 256);
    }

    #[test]
    fn about_and_encoder_round_trip_extended_fields() {
        let about = About {
            channels: Some(2),
            bitrate: Some(1_536_000),
            duration_ms: Some(5_000),
            layout: Some("stereo".into()),
            sample_format: Some(SampleFormat::S32),
            bits_per_sample: Some(24),
            sample_rate: Some(96_000),
            lossless: Some(true),
        };
        let val = serde_json::to_value(&about).unwrap();
        assert_eq!(val["sampleFormat"], "s32");
        assert_eq!(val["bitsPerSample"], 24);
        assert_eq!(val["sampleRate"], 96_000);
        assert_eq!(val["lossless"], true);
        let back: About = serde_json::from_value(val).unwrap();
        assert_eq!(back.sample_format, Some(SampleFormat::S32));
        assert_eq!(back.bits_per_sample, Some(24));
        assert_eq!(back.sample_rate, Some(96_000));
        assert_eq!(back.lossless, Some(true));

        let enc = Encoder {
            name: "libopus".into(),
            description: "Opus".into(),
            common: true,
            lossless: false,
            capabilities: Some(EncoderCapabilities {
                layouts: vec![],
                sample_rates: vec![48_000, 24_000],
                sample_formats: vec![SampleFormat::S16, SampleFormat::Flt],
            }),
        };
        let enc_val = serde_json::to_value(&enc).unwrap();
        assert_eq!(enc_val["capabilities"]["sampleRates"], serde_json::json!([48000, 24000]));
        assert_eq!(enc_val["capabilities"]["sampleFormats"], serde_json::json!(["s16", "flt"]));
        let decoded: Encoder = serde_json::from_value(enc_val).unwrap();
        assert_eq!(decoded.capabilities.unwrap().sample_rates, vec![48_000, 24_000]);
    }
}
