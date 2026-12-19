//! Finding ffmpeg, asking what it can do, and running it.
//!
//! Nothing here decides what a good encode is. The encoder list comes from the
//! local build rather than from a table written here, for the same reason the
//! core reports its own language vocabulary: the answer depends on something
//! this side cannot see, and a hardcoded list is a list that is wrong on
//! somebody's machine.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Encoders of a codec ffmpeg flags as both lossy and lossless (`L` and `S`)
/// that, in ffmpeg's implementation, only ever write lossless output.
///
/// `ffmpeg -codecs` describes the *format*: WavPack has a hybrid lossy mode,
/// so its codec line is `DEAILS wavpack`. ffmpeg's own `wavpack` encoder never
/// uses that mode -- it has no bitrate option, and `-b:a` is ignored -- so it
/// is lossless in every way a front-end cares about. `dca` (DTS) shares the
/// `LS` flags and is the opposite case: ffmpeg encodes only the lossy core,
/// so it must keep its bitrate picker. Hence an explicit list rather than a
/// flag rule alone.
const LOSSLESS_ONLY_HYBRID_ENCODERS: &[&str] = &["wavpack"];

/// Curated allowlist of FFmpeg audio encoders that write native Matroska `A_*` CodecIDs.
///
/// Using an allowlist avoids scraping telephony, WMA/ACM, and pseudo encoders that either
/// write opaque `A_MS/ACM` tags or crash `mkvmerge` (e.g. `dfpwm`).
const MATROSKA_AUDIO_ENCODERS: &[&str] = &[
    // Common shortlist
    "libopus",
    "flac",
    "libfdk_aac",
    "aac_at",
    "aac",
    "libmp3lame",
    "alac",
    "ac3",
    "eac3",
    "libvorbis",
    // Secondary native Matroska encoders
    "wavpack",
    "alac_at",
    "ac3_fixed",
    "mp2",
    "mp2fixed",
    "tta",
    "pcm_s16le",
    "pcm_s16be",
    "pcm_s24le",
    "pcm_s24be",
    "pcm_s32le",
    "pcm_s32be",
    "pcm_f32le",
    "pcm_f64le",
];

pub type EncoderInfo = encode_protocol::EncoderCapabilities;

fn parse_channel_layouts(listed: &str) -> Vec<String> {
    let tokens: Vec<&str> = listed.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if i + 2 < tokens.len()
            && tokens[i].parse::<u32>().is_ok()
            && tokens[i + 1] == "channels"
            && tokens[i + 2].starts_with('(')
        {
            let mut phrase = format!("{} {} {}", tokens[i], tokens[i + 1], tokens[i + 2]);
            let mut j = i + 3;
            while !phrase.ends_with(')') && j < tokens.len() {
                phrase.push(' ');
                phrase.push_str(tokens[j]);
                j += 1;
            }
            out.push(phrase);
            i = j;
        } else {
            out.push(tokens[i].to_owned());
            i += 1;
        }
    }
    out
}

fn parse_encoder_info(text: &str, expected_name: &str) -> Result<EncoderInfo, String> {
    let header_prefix = format!("Encoder {expected_name} [");
    if !text
        .lines()
        .any(|line| line.trim_start().starts_with(&header_prefix))
    {
        return Err(format!("ffmpeg does not recognize audio encoder {expected_name}"));
    }

    let mut layouts = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Supported channel layouts:"))
        .map(parse_channel_layouts)
        .unwrap_or_default();
    if layouts.is_empty() {
        layouts = encode_protocol::implicit_encoder_layouts(expected_name)
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
    }
    let sample_formats = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Supported sample formats:"))
        .map(|listed| {
            listed
                .split_whitespace()
                .filter_map(encode_protocol::SampleFormat::parse)
                .collect()
        })
        .unwrap_or_default();
    let mut sample_rates: Vec<u32> = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Supported sample rates:"))
        .map(|listed| {
            listed
                .split_whitespace()
                .filter_map(|tok| tok.parse::<u32>().ok().filter(|&hz| hz > 0))
                .collect()
        })
        .unwrap_or_default();
    if sample_rates.is_empty() {
        sample_rates = encode_protocol::implicit_encoder_sample_rates(expected_name).to_vec();
    }
    Ok(EncoderInfo {
        layouts,
        sample_rates,
        sample_formats,
    })
}

/// A local path as ffmpeg should be given it.
///
/// ffmpeg reads a leading `name:` as a protocol (`Show: Ep 1.mkv` fails with
/// "Protocol not found"; `concat:` or `pipe:` would do something else), and an
/// argument starting with `-` as an option -- or, as an output, stdout. An
/// absolute path is already safe: its first character is a separator, which
/// can never begin a protocol name. A relative one gets `./` in front, which
/// ends any would-be protocol name before a colon and stops a leading dash.
/// Checked against ffmpeg 9.1 for both `-i` and the output position.
///
/// `OsString` throughout, so a non-UTF-8 Unix name reaches ffmpeg byte for
/// byte rather than with replacement characters in it.
pub fn local_path(path: &Path) -> OsString {
    if path.has_root() || path.is_absolute() {
        path.as_os_str().to_owned()
    } else {
        Path::new(".").join(path).into_os_string()
    }
}

/// Where ffmpeg is, and what it says it is.
#[derive(Clone)]
pub struct Ffmpeg {
    pub path: PathBuf,
    pub version: String,
}

impl Ffmpeg {
    /// `None` when there is none. Reported rather than fatal: a front-end
    /// should be able to say "install ffmpeg" instead of failing at the moment
    /// someone asks for an encode.
    pub fn find() -> Option<Self> {
        let path = which("ffmpeg")?;

        let output = Command::new(&path)
            .arg("-version")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let first = String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();

        Some(Self {
            path,
            version: first,
        })
    }

    /// Queries declared channel layouts, sample rates, and sample formats for `encoder`.
    ///
    /// Fails closed on spawn errors, non-zero exit status, or unrecognized encoder
    /// output (since `ffmpeg -h encoder=bogus` exits 0 with a diagnostic line), so
    /// callers never cache empty capabilities for invalid encoders.
    pub fn encoder_info(&self, encoder: &str) -> Result<EncoderInfo, String> {
        let output = Command::new(&self.path)
            .args(["-hide_banner", "-h"])
            .arg(format!("encoder={encoder}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| format!("could not inspect ffmpeg encoder {encoder}: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "ffmpeg failed to describe encoder {encoder} (exit {})",
                output.status
            ));
        }

        parse_encoder_info(&String::from_utf8_lossy(&output.stdout), encoder)
    }

    /// The encoders whose codec is lossless, as ffmpeg reports it.
    ///
    /// Not a list kept here. `ffmpeg -codecs` marks each codec `L` for lossy
    /// and `S` for lossless in its flag column, and names the encoders that
    /// produce it -- `DEAI.S alac ... (encoders: alac alac_at)`. So the
    /// question "does this encoder take a bitrate" has an authoritative answer
    /// on the machine, and a front-end offering a bitrate for FLAC is a
    /// front-end that never asked.
    ///
    /// A codec flagged both `L` and `S` is a hybrid format (DTS, WavPack), and
    /// the flags alone cannot say which side ffmpeg's encoder writes; see
    /// [`LOSSLESS_ONLY_HYBRID_ENCODERS`].
    pub fn lossless_encoders(&self) -> Result<HashSet<String>, String> {
        let output = Command::new(&self.path)
            .args(["-hide_banner", "-codecs"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| format!("could not query ffmpeg codecs: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "ffmpeg -codecs failed (exit {})",
                output.status
            ));
        }

        Ok(lossless_in(&String::from_utf8_lossy(&output.stdout)))
    }

    /// What the source track actually is: how many channels, how many bits per
    /// second, how long, and the resolved ffmpeg global stream index.
    ///
    /// Asked because the answers decide what a sensible bitrate *is*. 128k is a
    /// reasonable default for two channels and ruinous for six -- it is the
    /// same number spread over three times the audio -- and a front-end with no
    /// idea how many channels there are cannot offer a default that is not
    /// occasionally terrible.
    ///
    /// Resolves the target stream for a validated [`encode_protocol::TrackSelector`].
    pub fn resolve_source(
        &self,
        path: &Path,
        selector: &encode_protocol::TrackSelector,
    ) -> Result<(Source, u64), String> {
        let output = Command::new(&self.path)
            .args(["-hide_banner", "-i"])
            .arg(local_path(path))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| format!("could not run ffmpeg: {error}"))?;

        // One run of ffmpeg, not two. The duration is in the very output already
        // in hand -- this used to call `duration_ms`, which ran `-i` again for
        // the same description, on a path the front-end waits on before it can
        // open a box.
        resolve_source_by(&String::from_utf8_lossy(&output.stderr), selector)
    }

    /// The encoders worth putting in front of someone, best first.
    ///
    /// ffmpeg lists eighty-one audio encoders on an ordinary macOS build, in
    /// alphabetical order, most of them formats nobody is choosing on purpose
    /// -- ADPCM variants, G.72x telephony codecs, sixteen flavours of raw PCM.
    /// FLAC sits about twenty entries down, which in a list showing six at a
    /// time is the same as absent, and was reported as absent.
    ///
    /// So there is an order, and it is a judgement: what someone re-encoding a
    /// Matroska audio track actually wants. Opus first because it is the best
    /// lossy encoder at any bitrate and the reason this feature exists; FLAC
    /// next because lossless-without-the-size is the other half of the job. The
    /// rest are there for compatibility with something -- a receiver, a phone,
    /// a car -- rather than for quality.
    ///
    /// Preferred spellings, where ffmpeg has several: `libopus` over the native
    /// `opus`, `libfdk_aac` and `aac_at` over the native `aac`. The native ones
    /// are still reported, just not promoted.
    ///
    /// Nothing is hidden by this. Every encoder ffmpeg has is still in the
    /// reply, marked `common: false` and sorted after; deciding what a machine
    /// can do is ffmpeg's job, and deciding what to show first is a front-end
    /// question this only answers once so that every front-end answers it the
    /// same way.
    pub const COMMON: &'static [&'static str] = &[
        "libopus",
        "flac",
        "libfdk_aac",
        "aac_at",
        "aac",
        "libmp3lame",
        "alac",
        "ac3",
        "eac3",
        "libvorbis",
    ];

    /// The audio encoders this build has, as `(name, description)`.
    ///
    /// Parsed from `ffmpeg -encoders`, whose lines look like
    /// ` A....D libopus              libopus Opus`. The first column is flags:
    /// position 0 is the media type, so "A" is what is wanted here.
    pub fn audio_encoders(&self) -> Result<Vec<(String, String)>, String> {
        let output = Command::new(&self.path)
            .args(["-hide_banner", "-encoders"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| format!("could not query ffmpeg encoders: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "ffmpeg -encoders failed (exit {})",
                output.status
            ));
        }

        // ffmpeg prints a legend before the list -- " V..... = Video",
        // " A..... = Audio" and so on -- terminated by a line of dashes. The
        // legend's lines have the same shape as an encoder's, so reading from
        // the top produced an encoder called "=" that ffmpeg would reject if
        // anyone chose it. Everything before the separator is prose.
        Ok(audio_encoders_in(&String::from_utf8_lossy(&output.stdout)))
    }
}

fn audio_encoders_in(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let listing = match lines.iter().position(|line| line.trim() == "------") {
        Some(sep) => &lines[sep + 1..],
        // No separator: an ffmpeg that prints its list differently. Better
        // to read what is there than to report none at all.
        None => &lines[..],
    };

    listing
        .iter()
        .copied()
        .filter_map(|line| {
            let line = line.strip_prefix(' ')?;
            let (flags, rest) = line.split_once(' ')?;

            // Six flag characters, the first of which is the media type.
            if (flags.len() != 6) || !flags.starts_with('A') {
                return None;
            }

            // Position three is X for experimental -- the native `opus`
            // encoder is one. ffmpeg refuses to use them without
            // `-strict experimental`, so offering one is offering a choice
            // that fails after the job has started.
            if flags.as_bytes().get(3) == Some(&b'X') {
                return None;
            }

            let rest = rest.trim_start();
            let (name, description) = rest.split_once(' ').unwrap_or((rest, ""));
            if !MATROSKA_AUDIO_ENCODERS.contains(&name) {
                return None;
            }

            Some((name.to_owned(), description.trim().to_owned()))
        })
        .collect()
}

/// Validated transcode parameters (private fields enforce rate-mode and bitrate invariants).
#[derive(Clone, Debug)]
pub struct TranscodeJob {
    codec: encode_protocol::CodecName,
    rate_mode: encode_protocol::RateMode,
    encoder: EncoderInfo,
    bitrate: Option<encode_protocol::Bitrate>,
    channels: encode_protocol::ChannelPlan,
}

#[cfg(test)]
impl TranscodeJob {
    pub const fn rate_mode(&self) -> encode_protocol::RateMode {
        self.rate_mode
    }

    pub const fn bitrate(&self) -> Option<encode_protocol::Bitrate> {
        self.bitrate
    }
}

/// What to make, from what.
#[derive(Clone, Debug)]
pub enum JobMode {
    Copy,
    Transcode(TranscodeJob),
}

impl JobMode {
    pub fn transcode(
        codec: encode_protocol::CodecName,
        rate_mode: encode_protocol::RateMode,
        encoder: EncoderInfo,
        bitrate: Option<encode_protocol::Bitrate>,
        channels: encode_protocol::ChannelPlan,
    ) -> Result<Self, String> {
        let expected_mode = encode_protocol::classify_rate_mode(
            codec.as_str(),
            rate_mode == encode_protocol::RateMode::Lossless,
        );
        if expected_mode != rate_mode {
            return Err(format!(
                "internal rate mode mismatch for {codec}: expected {expected_mode:?}, got {rate_mode:?}"
            ));
        }
        if bitrate.is_some() && rate_mode != encode_protocol::RateMode::VariableBitrate {
            return Err(format!("bitrate cannot be set for {codec}"));
        }
        Ok(Self::Transcode(TranscodeJob {
            codec,
            rate_mode,
            encoder,
            bitrate,
            channels,
        }))
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub source: PathBuf,
    /// Source channel count, layout name, sample format, raw bit depth, sample rate, and losslessness from `ffmpeg -i`.
    pub source_channels: Option<u16>,
    pub source_layout: Option<String>,
    pub source_sample_format: Option<encode_protocol::SampleFormat>,
    pub source_bits_per_sample: Option<u8>,
    pub source_sample_rate_hz: Option<u32>,
    pub source_lossless: Option<bool>,
    /// The track to take, as mkvmerge numbers them -- which is what the state a
    /// front-end is holding calls `trackId`. ffmpeg is told `-map 0:<id>`.
    pub track: u64,
    pub output: PathBuf,
    pub mode: JobMode,
    /// Positive duration in milliseconds, when known (used for progress percentage).
    pub duration_ms: Option<std::num::NonZeroU64>,
    /// Container timestamp offset in microseconds to pass via `-output_ts_offset`
    /// so single-stream `.mka` output retains the source track's start alignment.
    pub output_ts_offset_us: Option<i64>,
}

/// Validated, immutable execution plan consumed by [`Running::start`].
///
/// Can only be constructed by [`Job::plan`], ensuring invalid codec, layout,
/// downmix, or bit-depth combinations cannot reach process spawning.
#[derive(Clone, Debug)]
pub struct EncodePlan {
    source: PathBuf,
    track: u64,
    output: PathBuf,
    action: PlannedAction,
    duration_ms: Option<std::num::NonZeroU64>,
    output_ts_offset_us: Option<i64>,
}

#[derive(Clone, Debug)]
enum PlannedAction {
    Copy,
    Transcode {
        codec: String,
        filter: Option<String>,
        bitrate: Option<String>,
    },
}

impl EncodePlan {
    pub fn with_output(&self, output: PathBuf) -> Self {
        Self {
            output,
            ..self.clone()
        }
    }

    pub fn output(&self) -> &Path {
        &self.output
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms.map(std::num::NonZeroU64::get)
    }

    pub fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![
            // Overwrite: the caller chose the path and has already decided.
            "-y".into(),
            "-nostdin".into(),
            "-hide_banner".into(),
            // Decoding, not encoding. Audio encoders are single-threaded --
            // libopus and libmp3lame both encode one frame at a time and no
            // `-threads` value changes that -- but decoding a lossless source
            // like DTS-HD MA or TrueHD is the expensive half, and that does
            // thread. Auto rather than a number: ffmpeg knows how many cores
            // there are and we do not.
            "-threads".into(),
            "0".into(),
            "-loglevel".into(),
            "error".into(),
            // Machine-readable progress on stdout, so the human-readable
            // rewriting-line kind never has to be parsed.
            "-progress".into(),
            "pipe:1".into(),
            "-nostats".into(),
        ];

        // Fail loudly on corrupt/truncated input streams rather than silently
        // dropping damaged frames and publishing a shortened or gapped track
        // on a zero exit code. Stream copy leaves packets untouched.
        if matches!(self.action, PlannedAction::Transcode { .. }) {
            arguments.push("-xerror".into());
        }

        arguments.extend([
            "-i".into(),
            local_path(&self.source),
            "-map".into(),
            format!("0:{}", self.track).into(),
            "-map_chapters".into(),
            "-1".into(),
            "-map_metadata:g".into(),
            "-1".into(),
            "-fflags".into(),
            "+bitexact".into(),
        ]);

        match &self.action {
            PlannedAction::Copy => {
                arguments.extend(["-c".into(), "copy".into()]);
            }
            PlannedAction::Transcode {
                codec,
                filter,
                bitrate,
            } => {
                if let Some(af) = filter {
                    arguments.extend(["-af".into(), af.into()]);
                }
                arguments.extend(["-c:a".into(), codec.into()]);

                for stale in [
                    "BPS",
                    "DURATION",
                    "NUMBER_OF_FRAMES",
                    "NUMBER_OF_BYTES",
                    "_STATISTICS_WRITING_APP",
                    "_STATISTICS_WRITING_DATE_UTC",
                    "_STATISTICS_TAGS",
                ] {
                    arguments.extend(["-metadata:s:0".into(), format!("{stale}=").into()]);
                }

                if let Some(bitrate) = bitrate {
                    arguments.extend(["-b:a".into(), bitrate.into()]);
                }
            }
        }

        if let Some(us) = self.output_ts_offset_us
            && us > 0
        {
            arguments.push("-output_ts_offset".into());
            arguments.push(format!("{}.{:06}", us / 1_000_000, us % 1_000_000).into());
        }

        arguments.push(local_path(&self.output));
        arguments
    }
}

/// Whether a codec is inherently lossless (paired with `ffmpeg -codecs` lossless flags).
pub fn is_lossless_codec(codec: &str) -> bool {
    encode_protocol::is_lossless_codec(codec)
}

impl Job {
    /// Validates this job once and produces an immutable [`EncodePlan`] ready for [`Running::start`].
    pub fn plan(&self) -> Result<EncodePlan, String> {
        let action = match &self.mode {
            JobMode::Copy => PlannedAction::Copy,
            JobMode::Transcode(spec) => self.plan_transcode(
                spec.codec.as_str(),
                spec.rate_mode,
                &spec.encoder,
                spec.bitrate,
                spec.channels,
            )?,
        };

        Ok(EncodePlan {
            source: self.source.clone(),
            track: self.track,
            output: self.output.clone(),
            action,
            duration_ms: self.duration_ms,
            output_ts_offset_us: self.output_ts_offset_us,
        })
    }

    fn plan_transcode(
        &self,
        codec: &str,
        rate_mode: encode_protocol::RateMode,
        encoder: &EncoderInfo,
        bitrate: Option<encode_protocol::Bitrate>,
        channels: encode_protocol::ChannelPlan,
    ) -> Result<PlannedAction, String> {
        let expected_mode =
            encode_protocol::classify_rate_mode(codec, rate_mode == encode_protocol::RateMode::Lossless);
        if expected_mode != rate_mode {
            return Err(format!(
                "internal rate mode mismatch for {codec}: expected {expected_mode:?}, got {rate_mode:?}"
            ));
        }
        if bitrate.is_some() && rate_mode != encode_protocol::RateMode::VariableBitrate {
            return Err(format!("bitrate cannot be set for {codec}"));
        }
        let effective_sr = self.source_sample_rate_hz.map(|sr| {
            encode_protocol::resample_target(sr, &encoder.sample_rates)
                .map_or(sr, |r| r.target_hz)
        });
        let target_channels = channels.channels().or(self.source_channels);
        if let Some(br) = bitrate {
            encode_protocol::validate_bitrate(codec, br, target_channels, effective_sr)?;
        }

        let source = encode_protocol::SourceFormat {
            channels: self.source_channels,
            layout: self.source_layout.as_deref(),
            sample_format: self.source_sample_format,
            bits_per_sample: self.source_bits_per_sample,
            sample_rate_hz: self.source_sample_rate_hz,
            source_lossless: self.source_lossless,
        };
        let planned =
            encode_protocol::check_channel_plan(codec, rate_mode, Some(encoder), &source, channels)?;

        let mut filter_chain: Vec<String> = Vec::new();
        if let Some(ochl) = planned.downmix_ochl {
            filter_chain.push(format!("aresample=ochl={ochl}:rematrix_maxval=1.0"));
        }
        let mut aformat_parts: Vec<String> = Vec::new();
        if let Some(layouts) = planned.aformat_layout {
            aformat_parts.push(format!("channel_layouts={layouts}"));
        }
        let implicit_rates = encode_protocol::implicit_encoder_sample_rates(codec);
        if !implicit_rates.is_empty() {
            let rates = implicit_rates
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("|");
            aformat_parts.push(format!("sample_rates={rates}"));
        }
        if !aformat_parts.is_empty() {
            filter_chain.push(format!("aformat={}", aformat_parts.join(":")));
        }
        let filter = (!filter_chain.is_empty()).then(|| filter_chain.join(","));

        Ok(PlannedAction::Transcode {
            codec: codec.to_owned(),
            filter,
            bitrate: bitrate.map(encode_protocol::Bitrate::to_ffmpeg_arg),
        })
    }

    #[cfg(test)]
    pub fn arguments(&self) -> Vec<OsString> {
        self.plan()
            .expect("test job should have valid layout")
            .arguments()
    }
}

pub struct Running {
    pub child: Child,
}

impl Running {
    pub fn start(ffmpeg: &Ffmpeg, plan: &EncodePlan) -> std::io::Result<Self> {
        let child = Command::new(&ffmpeg.path)
            .args(plan.arguments())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        Ok(Self { child })
    }
}

/// The stream ffmpeg described at that index, from its `-i` output.
///
/// Matched on the index rather than counted, and the index must end there:
/// the character after it is the delimiter ffmpeg prints next -- `:`, `[` for
/// a hex id, `(` for a language -- and never another digit. Without that,
/// `#0:1` is a prefix of `#0:10`, and ffmpeg does not always list streams in
/// order: a multi-program MPEG-TS prints them grouped by program, so `#0:10`
/// can come before `#0:1`.
#[cfg(test)]
fn stream_line(text: &str, track: u64) -> Option<&str> {
    let wanted = format!("Stream #0:{track}");

    text.lines().find(|line| {
        line.trim_start()
            .strip_prefix(&wanted)
            .and_then(|after| after.chars().next())
            .is_some_and(|next| !next.is_ascii_digit())
    })
}

/// What ffmpeg called that stream: "Audio", "Video", "Subtitle".
///
/// The word after the stream's own name, which is why this splits on `": "` and
/// takes the *second* piece: the identifier can carry a hex id and a language --
/// `#0:1[0x2](jpn)` -- and the description that follows can carry parentheses of
/// its own, `aac (LC) (mp4a / 0x6134706D)`. Neither of those contains `": "`,
/// which is what makes the rule hold; the fixtures below are real lines from
/// four containers, because a rule like that is worth pinning rather than
/// believing.
fn kind_in(line: &str) -> Option<String> {
    line.split(": ").nth(1).map(|kind| kind.trim().to_owned())
}

/// How long the input is, in milliseconds, from the same output.
///
/// A pure function of the text rather than a second run of ffmpeg: the caller
/// already has the description, and asking twice for one answer is what this used
/// to do.
///
/// Only the line ffmpeg writes for it: `  Duration: ` at the start of a line,
/// after `Input #0`. A bare search for `Duration: ` found the first one
/// anywhere -- in the file's name on the `Input #0, ..., from '...'` line, or in
/// a `Metadata:` tag (indented further) printed above the real one.
fn duration_in(text: &str) -> Option<u64> {
    let stamp = text
        .lines()
        .skip_while(|line| !line.starts_with("Input #0"))
        .skip(1)
        .find_map(|line| line.strip_prefix("  Duration: "))?
        .split(',')
        .next()?
        .trim();

    // HH:MM:SS.hh, or "N/A" -- which fails the first parse and says so by
    // returning nothing, rather than a zero that would read as a known length.
    let mut parts = stamp.split(':');
    let hours = digits(parts.next()?)?;
    let minutes = digits(parts.next()?)?;
    let (whole, fraction) = parts.next()?.split_once('.').unwrap_or((stamp, ""));
    if parts.next().is_some() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let seconds = digits(whole.rsplit(':').next()?)?;

    // Milliseconds from the fraction, rounded on the digit after them rather
    // than truncated: `.0005` is a millisecond, `.0004` is not.
    let padded = format!("{fraction:0<4}");
    let mut milliseconds = digits(&padded[..3])?;
    if padded.as_bytes()[3] >= b'5' {
        milliseconds += 1;
    }

    let total = hours
        .checked_mul(3_600_000)?
        .checked_add(minutes.checked_mul(60_000)?)?
        .checked_add(seconds.checked_mul(1000)?)?
        .checked_add(milliseconds)?;
    (total > 0).then_some(total)
}

/// Demuxer name list from ffmpeg's `Input #0, <formats>, from '...'` line.
fn input_format_in(text: &str) -> Option<&str> {
    let line = text
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with("Input #0, "))?;
    let rest = line.strip_prefix("Input #0, ")?;
    let (formats, _) = rest.split_once(", from '")?;
    Some(formats.trim())
}

/// Parses a signed decimal second count into microseconds, rounding on the 7th digit.
fn parse_seconds_us(token: &str) -> Option<i64> {
    let token = token.trim();
    if token.is_empty() || token.starts_with('+') {
        return None;
    }
    let (negative, unsigned) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (whole_str, frac_str) = match unsigned.split_once('.') {
        Some((w, f)) => {
            if f.is_empty() {
                return None;
            }
            (w, f)
        }
        None => (unsigned, ""),
    };
    let whole: i128 = i128::from(digits(whole_str)?);
    if !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let padded = format!("{frac_str:0<7}");
    let mut frac: i128 = i128::from(digits(&padded[..6])?);
    if padded.as_bytes()[6] >= b'5' {
        frac += 1;
    }
    let magnitude = whole.checked_mul(1_000_000)?.checked_add(frac)?;
    let signed = if negative { -magnitude } else { magnitude };
    i64::try_from(signed).ok()
}

/// Container start time (`start: <secs>`) from `ffmpeg -i`'s `  Duration: ` line.
fn input_start_us_in(text: &str) -> Option<i64> {
    let line = text
        .lines()
        .skip_while(|line| !line.starts_with("Input #0"))
        .skip(1)
        .find(|line| line.starts_with("  Duration: "))?;
    for field in line.split(',').map(str::trim) {
        if let Some(rest) = field.strip_prefix("start:") {
            return parse_seconds_us(rest.trim());
        }
    }
    None
}

/// Stream start time (`start <secs>`) from a resolved `Stream #0:<n>` line.
fn stream_start_us_in(line: &str) -> Option<i64> {
    for field in line.split(',').map(str::trim) {
        if let Some(rest) = field.strip_prefix("start ") {
            let token = rest.split_whitespace().next()?;
            return parse_seconds_us(token);
        }
    }
    None
}

fn stream_is_opus(line: &str) -> bool {
    let Some(detail) = line.split(": ").nth(2) else {
        return false;
    };
    let codec_token = detail
        .trim_start()
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .next()
        .unwrap_or("");
    codec_token.eq_ignore_ascii_case("opus")
}

/// Timestamp offset to emit with `-output_ts_offset` so single-stream output preserves sync.
///
/// - Matroska/WebM inputs shift all timestamps by `-input_start` when decoding/remuxing to a
///   single stream; passing positive `input_start` restores the track's original timeline offset
///   (leaving `input_start <= 0` untouched, because mkv_0_2 already keeps 2.0s and negative bases
///   normalize to 0).
/// - MPEG-TS / MPEG-PS inputs carry relative A/V offsets against a non-zero container start
///   (`input_start`), which `mkvmerge` preserves relative to `input_start` while `ffmpeg` resets
///   single-stream audio output to 0; passing `stream_start - input_start` preserves that offset.
/// - Ogg/Opus inputs can carry a positive initial granulepos/start offset that `mkvmerge`
///   preserves verbatim while `ffmpeg` resets to 0.
fn output_ts_offset_us(
    formats: Option<&str>,
    input_start_us: Option<i64>,
    stream_start_us: Option<i64>,
    is_opus: bool,
) -> Option<i64> {
    let formats = formats?;
    let has_format = |wanted: &[&str]| {
        formats
            .split(',')
            .map(str::trim)
            .any(|fmt| wanted.contains(&fmt))
    };

    if has_format(&["matroska", "webm"]) {
        return input_start_us.filter(|&us| us > 0);
    }
    if has_format(&["mpegts", "mpeg"]) {
        let stream = stream_start_us?;
        let input = input_start_us?;
        return (stream > input).then(|| stream.saturating_sub(input));
    }
    if has_format(&["ogg"]) && is_opus {
        return stream_start_us.filter(|&us| us > 0);
    }
    None
}

/// A run of ASCII digits as a number; anything else, including a sign or an
/// empty string, is `None`.
fn digits(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The bits per second one comma-separated field states, if it states any.
///
/// ffmpeg puts a stream's dispositions straight after its last field with no
/// comma -- `384 kb/s (default)`, `(forced)`, `(original)`, `(comment)`, and
/// several at once -- so those come off before the unit is looked for. A
/// number too large to multiply out is no bitrate rather than a wrapped one.
fn bitrate_in(field: &str) -> Option<u64> {
    let mut field = field.trim();
    while let Some(inside) = field.strip_suffix(')') {
        field = inside.rsplit_once('(')?.0.trim_end();
    }

    digits(field.strip_suffix(" kb/s")?.trim())?.checked_mul(1000)
}

/// The channel count a layout name stands for.
fn channels_in(field: &str) -> Option<u16> {
    // Layouts, as ffmpeg names them. A count rather than the name, because
    // the count is the whole of what a bitrate needs.
    match field.split('(').next().unwrap_or(field).trim() {
        "mono" => Some(1),
        "stereo" | "downmix" | "binaural" => Some(2),
        "3.0" | "2.1" => Some(3),
        "quad" | "4.0" | "3.1" => Some(4),
        "5.0" | "4.1" => Some(5),
        "5.1" | "6.0" | "hexagonal" => Some(6),
        "6.1" | "7.0" => Some(7),
        "7.1" | "octagonal" | "cube" => Some(8),
        "hexadecagonal" => Some(16),
        "22.2" => Some(24),
        other => other
            .strip_suffix(" channels")
            .and_then(|count| count.parse().ok().filter(|&ch| ch > 0))
            .or_else(|| dotted_channels(other)),
    }
}

/// Parses `A.B` or `A.B.C` speaker layouts (such as Atmos/height `5.1.2`, `7.1.4`, `9.1.6`).
fn dotted_channels(layout: &str) -> Option<u16> {
    let mut parts = layout.split('.');
    let bed: u16 = parts.next()?.parse().ok()?;
    let lfe: u16 = parts.next()?.parse().ok()?;
    let height: u16 = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() || bed == 0 {
        return None;
    }
    bed.checked_add(lfe)?.checked_add(height)
}

/// One parsed stream line from `ffmpeg -i` output.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedStream<'a> {
    global_index: u64,
    stream_id: Option<u64>,
    kind: String,
    line: &'a str,
}

fn parse_stream_line(line: &str) -> Option<ParsedStream<'_>> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("Stream #0:")?;
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let global_index: u64 = rest[..digit_len].parse().ok()?;
    let after_digits = &rest[digit_len..];
    if after_digits.is_empty() {
        return None;
    }
    let stream_id = after_digits
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .and_then(|(inside, _)| {
            inside
                .strip_prefix("0x")
                .or_else(|| inside.strip_prefix("0X"))
                .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        });
    let kind = kind_in(line)?;
    Some(ParsedStream {
        global_index,
        stream_id,
        kind,
        line,
    })
}

/// Extracts the leading lowercase codec name from an `ffmpeg -i` Audio stream line
/// (e.g. `"Stream #0:1[0x1100](eng): Audio: truehd (Dolby TrueHD), ..."` -> `"truehd"`).
fn audio_codec_in(line: &str) -> Option<&str> {
    let after = line.split_once("Audio:")?.1.trim_start();
    let end = after
        .find(|ch: char| ch.is_whitespace() || ch == ',' || ch == '(')
        .unwrap_or(after.len());
    let token = &after[..end];
    (!token.is_empty()).then_some(token)
}

/// Extracts an FFmpeg sample rate token (`"48000 Hz"`) from a comma-separated stream field.
fn sample_rate_in(field: &str) -> Option<u32> {
    let raw = field.trim().strip_suffix(" Hz")?.trim();
    let hz: u32 = raw.parse().ok()?;
    (hz > 0).then_some(hz)
}

/// Extracts an FFmpeg `AVSampleFormat` and optional `(N bit)` raw bit depth from a stream field.
fn sample_format_and_bits_in(field: &str) -> Option<(encode_protocol::SampleFormat, Option<u8>)> {
    let mut parts = field.split_whitespace();
    let fmt = encode_protocol::SampleFormat::parse(parts.next()?)?;
    let bits = if let Some(rest) = field.split_once('(').map(|(_, tail)| tail)
        && let Some(num) = rest.split_once(" bit)")
    {
        num.0.trim().parse::<u8>().ok().filter(|&b| b > 0)
    } else {
        None
    };
    Some((fmt, bits))
}

/// Extracts the channel layout token from a comma-separated `ffmpeg -i` field, if valid.
fn channel_layout_in(field: &str) -> Option<String> {
    let mut trimmed = field.trim();
    while trimmed.ends_with(')') && trimmed.rsplit_once('(').is_some_and(|(_, tag)| {
        matches!(
            tag.trim(),
            "default)"
                | "forced)"
                | "original)"
                | "comment)"
                | "dub)"
                | "lyrics)"
                | "karaoke)"
                | "hearing impaired)"
                | "visual impaired)"
                | "descriptions)"
        )
    }) {
        trimmed = trimmed.rsplit_once('(')?.0.trim_end();
    }
    channels_in(trimmed).map(|_| trimmed.to_owned())
}

fn streams_in(text: &str) -> Vec<ParsedStream<'_>> {
    // MPEG-TS inputs with multiple programs can list the same Stream #0:N under
    // more than one program, and in PAT program order rather than PMT discovery
    // order. Deduplicate and sort by `global_index` so audio indexing matches mkvmerge.
    let mut seen = std::collections::HashSet::new();
    let mut streams: Vec<ParsedStream<'_>> = text
        .lines()
        .filter_map(parse_stream_line)
        .filter(|stream| seen.insert(stream.global_index))
        .collect();
    streams.sort_by_key(|stream| stream.global_index);
    streams
}

fn stream_bps_metadata(text: &str, stream_line: &str) -> Option<u64> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|line| std::ptr::eq(*line, stream_line))?;
    let stream_indent = stream_line.len() - stream_line.trim_start().len();

    for line in &lines[start + 1..] {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if indent <= stream_indent || trimmed.starts_with("Stream #") {
            break;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            if (key == "BPS" || key.starts_with("BPS-"))
                && let Some(bps) = digits(value.trim())
            {
                return Some(bps);
            }
        }
    }
    None
}

fn stderr_error_reason(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rev()
        .find(|line| !line.is_empty() && !line.starts_with("At least one output file"))
        .map(str::to_owned)
}

fn mpeg_ps_expected_stream_id(stream_id: u64, sub_stream_id: Option<u64>) -> Result<u64, String> {
    match (stream_id, sub_stream_id) {
        (0xbd, Some(sub)) => Ok(sub),
        (0xbd, None) => Err(
            "MPEG-PS private stream 0xbd requires subStreamId to identify the audio track"
                .to_owned(),
        ),
        (id, None) if (0xc0..=0xdf).contains(&id) => Ok(0x100 | id),
        (id, sub) => Err(format!(
            "unsupported MPEG-PS stream identity (streamId=0x{id:x}, subStreamId={sub:?})"
        )),
    }
}

/// Resolves the target stream from `ffmpeg -i` output using an explicit [`encode_protocol::TrackSelector`].
pub fn resolve_source_by(
    text: &str,
    selector: &encode_protocol::TrackSelector,
) -> Result<(Source, u64), String> {
    use encode_protocol::TrackSelector;

    let duration_ms = duration_in(text);
    let input_formats = input_format_in(text);
    let input_start_us = input_start_us_in(text);

    let (resolved_track, line) = match selector {
        TrackSelector::MpegPs {
            stream_id,
            sub_stream_id,
        } => {
            let expected = mpeg_ps_expected_stream_id(*stream_id, *sub_stream_id)?;
            let streams = streams_in(text);
            if streams.is_empty()
                && let Some(reason) = stderr_error_reason(text)
            {
                return Err(reason);
            }
            let matches: Vec<&ParsedStream<'_>> = streams
                .iter()
                .filter(|stream| {
                    stream.kind.eq_ignore_ascii_case("audio") && stream.stream_id == Some(expected)
                })
                .collect();
            match matches.as_slice() {
                [only] => (only.global_index, only.line),
                [] => {
                    return Err(format!(
                        "no audio stream matches MPEG-PS stream identity 0x{expected:x}"
                    ));
                }
                many => {
                    return Err(format!(
                        "ambiguous MPEG-PS stream identity 0x{expected:x}: matched {} audio streams",
                        many.len()
                    ));
                }
            }
        }
        TrackSelector::MpegTs { stream_id, codec } => {
            let streams = streams_in(text);
            if streams.is_empty()
                && let Some(reason) = stderr_error_reason(text)
            {
                return Err(reason);
            }
            let matches: Vec<&ParsedStream<'_>> = streams
                .iter()
                .filter(|stream| {
                    stream.kind.eq_ignore_ascii_case("audio") && stream.stream_id == Some(*stream_id)
                })
                .collect();
            if matches.is_empty() {
                return Err(format!(
                    "no audio stream matches MPEG-TS stream identity 0x{stream_id:x}"
                ));
            }
            if let Some(expected_codec) = codec.as_deref() {
                let narrowed: Vec<&ParsedStream<'_>> = matches
                    .iter()
                    .copied()
                    .filter(|stream| {
                        audio_codec_in(stream.line)
                            .is_some_and(|c| c.eq_ignore_ascii_case(expected_codec))
                    })
                    .collect();
                match narrowed.as_slice() {
                    [only] => (only.global_index, only.line),
                    [] => {
                        return Err(format!(
                            "no audio stream matches MPEG-TS stream identity 0x{stream_id:x} ({expected_codec})"
                        ));
                    }
                    many => {
                        return Err(format!(
                            "ambiguous MPEG-TS stream identity 0x{stream_id:x} ({expected_codec}): matched {} audio streams",
                            many.len()
                        ));
                    }
                }
            } else {
                match matches.as_slice() {
                    [only] => (only.global_index, only.line),
                    [] => unreachable!("checked matches.is_empty() above"),
                    many => {
                        return Err(format!(
                            "ambiguous MPEG-TS stream identity 0x{stream_id:x}: matched {} audio streams",
                            many.len()
                        ));
                    }
                }
            }
        }
        TrackSelector::AudioOrdinal { index: target_audio } => {
            let streams = streams_in(text);
            let mut audio_count = 0u64;
            let mut matched = None;
            for stream in &streams {
                if stream.kind.eq_ignore_ascii_case("audio") {
                    if audio_count == *target_audio {
                        matched = Some(stream);
                        break;
                    }
                    audio_count += 1;
                }
            }
            let Some(stream) = matched else {
                if streams.is_empty()
                    && let Some(reason) = stderr_error_reason(text)
                {
                    return Err(reason);
                }
                return Err(format!(
                    "audio stream index {target_audio} is out of bounds (file has {audio_count} audio stream(s))"
                ));
            };
            if !stream.kind.eq_ignore_ascii_case("audio") {
                return Err(format!(
                    "resolved stream {} (audio-ordinal {target_audio}) is {}, not audio",
                    stream.global_index, stream.kind
                ));
            }
            (stream.global_index, stream.line)
        }
    };

    // Matroska's segment Duration reflects the end timestamp, so when `start > 0`
    // FFmpeg reports `start + actual_duration`. Subtract `start` so progress reaches 100%.
    let duration_ms = match (input_formats, input_start_us, duration_ms) {
        (Some(formats), Some(start_us), Some(total_ms))
            if start_us > 0
                && formats
                    .split(',')
                    .map(str::trim)
                    .any(|fmt| matches!(fmt, "matroska" | "webm")) =>
        {
            let start_ms = (start_us as u64).saturating_add(500) / 1000;
            if total_ms > start_ms {
                Some(total_ms - start_ms)
            } else {
                Some(total_ms)
            }
        }
        _ => duration_ms,
    };

    let mut found = Source {
        duration_ms,
        kind: kind_in(line),
        is_lossless: audio_codec_in(line).map(|codec| {
            encode_protocol::is_lossless_stream_codec(
                codec,
                line.split_once("Audio:").map_or("", |(_, tail)| tail),
            )
        }),
        output_ts_offset_us: output_ts_offset_us(
            input_formats,
            input_start_us,
            stream_start_us_in(line),
            stream_is_opus(line),
        ),
        ..Source::default()
    };

    // A field that is not a number keeps what an earlier one found, for both.
    for field in line.split(',').map(str::trim) {
        found.bitrate_bps = bitrate_in(field).or(found.bitrate_bps);
        if found.channels.is_none()
            && let Some(ch) = channels_in(field)
        {
            found.channels = Some(ch);
            found.channel_layout = channel_layout_in(field);
        }
        if found.sample_format.is_none()
            && let Some((fmt, bits)) = sample_format_and_bits_in(field)
        {
            found.sample_format = Some(fmt);
            found.bits_per_sample = bits;
        }
        if found.sample_rate_hz.is_none() {
            found.sample_rate_hz = sample_rate_in(field);
        }
    }
    if found.bitrate_bps.is_none() {
        found.bitrate_bps = stream_bps_metadata(text, line);
    }

    Ok((found, resolved_track))
}

/// The encoders whose codec ffmpeg calls lossless, from `ffmpeg -codecs`.
///
/// Six flags: D E type I L S. Wanted: audio, `S`, and not `L` -- a codec with
/// both is a hybrid whose encoder may be lossy (`DEAILS dts`, encoder `dca`,
/// writes lossy DTS core). The hybrids whose ffmpeg encoder is lossless anyway
/// are listed in [`LOSSLESS_ONLY_HYBRID_ENCODERS`].
fn lossless_in(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|line| {
            let line = line.strip_prefix(' ')?;
            let (flags, rest) = line.split_once(' ')?;
            let flags = flags.as_bytes();

            if (flags.len() != 6) || (flags[2] != b'A') || (flags[5] != b'S') {
                return None;
            }
            let hybrid = flags[4] == b'L';

            let rest = rest.trim_start();
            let (codec, description) = rest.split_once(' ').unwrap_or((rest, ""));

            // The encoders it names, or the codec itself when it names
            // none -- FLAC has one encoder and does not bother listing it.
            let named = description
                .split_once("(encoders:")
                .and_then(|(_, tail)| tail.split_once(')'))
                .map(|(names, _)| {
                    names
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![codec.to_owned()]);

            Some(named.into_iter().filter(move |name| {
                !hybrid || LOSSLESS_ONLY_HYBRID_ENCODERS.contains(&name.as_str())
            }))
        })
        .flatten()
        .collect()
}

/// How far along, from one line of `-progress` output.
///
/// ffmpeg emits `key=value` lines and a `progress=continue` to end each block.
/// The only one wanted here is `out_time_us`, against a duration the caller
/// supplied.
/// What a source track is, as far as it decides how to re-encode it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    /// Channels, which is what a sensible bitrate is a multiple of.
    pub channels: Option<u16>,
    pub channel_layout: Option<String>,
    pub sample_format: Option<encode_protocol::SampleFormat>,
    pub bits_per_sample: Option<u8>,
    pub sample_rate_hz: Option<u32>,
    pub is_lossless: Option<bool>,
    pub bitrate_bps: Option<u64>,
    pub duration_ms: Option<u64>,
    /// What ffmpeg called the stream at the index asked about: "Audio", "Video",
    /// "Subtitle". `None` when there is no stream at that index at all.
    ///
    /// Here because the index arrives from a caller that counted differently.
    /// The front-end sends mkvmerge's track id and this side spends it as an
    /// ffmpeg stream index; for Matroska the two agree, and for a container
    /// where they do not, an index that lands on the video is a wrong-track
    /// encode. Free to notice, so noticed -- see `Running::start`.
    pub kind: Option<String>,
    pub output_ts_offset_us: Option<i64>,
}

/// How far into the output ffmpeg is, from one `-progress` line.
///
/// Split from the percentage deliberately. This says "still going", which is
/// true whether or not anyone knows how long the file is; the percentage is a
/// second question that needs a total. They used to be one function returning
/// `Option<u8>`, so an unknown duration produced `None` -- and `None` was also
/// what a line that says nothing produces, so no notification was sent and the
/// front-end could not tell a running encoder from a stopped one.
pub fn out_time_of(line: &str) -> Option<u64> {
    line.strip_prefix("out_time_us=")?.trim().parse().ok()
}

pub fn percent_from(microseconds: u64, duration_ms: u64) -> u8 {
    if duration_ms == 0 {
        return 0;
    }

    let ms = (microseconds / 1_000) as u128;
    let pct = ms.saturating_mul(100) / (duration_ms as u128);
    pct.min(100) as u8
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        path.is_file()
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.is_file()
    }
}

/// The first executable of that name on the PATH.
///
/// Rather than a crate: this is the whole of what one would provide, and a
/// dependency for eight lines is a dependency to keep updated.
pub fn which(program: &str) -> Option<PathBuf> {
    which_in(program, std::env::var_os("PATH"))
}

pub fn which_in(program: &str, path_var: Option<std::ffi::OsString>) -> Option<PathBuf> {
    path_var.and_then(|paths| {
        std::env::split_paths(&paths).find_map(|directory| {
            let candidate = directory.join(program);
            if is_executable(&candidate) {
                return Some(candidate);
            }
            #[cfg(windows)]
            {
                let with_exe = directory.join(format!("{program}.exe"));
                if is_executable(&with_exe) {
                    return Some(with_exe);
                }
            }
            None
        })
    })
}

pub const MAX_STDERR_BYTES: usize = 256 * 1024;
pub const MAX_LINE_LEN: usize = 64 * 1024;

/// Reads raw byte lines lossily up to `max_line_len`, discarding line overflow.
///
/// Returns `Ok(Some(line))` for each line read, or `Ok(None)` on EOF.
/// Non-UTF-8 bytes are converted using replacement characters so streams never
/// bail prematurely with an error.
pub fn read_line_lossy<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_line_len: usize,
) -> std::io::Result<Option<String>> {
    buf.clear();
    loop {
        match reader.by_ref().take(max_line_len as u64).read_until(b'\n', buf) {
            Ok(0) => return Ok(None),
            Ok(_) => {
                if buf.len() >= max_line_len && !buf.ends_with(b"\n") {
                    loop {
                        let available = match reader.fill_buf() {
                            Ok(bytes) => bytes,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        };
                        if available.is_empty() {
                            break;
                        }
                        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                            reader.consume(pos + 1);
                            break;
                        }
                        let len = available.len();
                        reader.consume(len);
                    }
                }

                let mut slice = &buf[..];
                while let Some(&last) = slice.last() {
                    if last == b'\n' || last == b'\r' {
                        slice = &slice[..slice.len() - 1];
                    } else {
                        break;
                    }
                }

                return Ok(Some(String::from_utf8_lossy(slice).into_owned()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn tail_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Reads a child's stderr to the end, retaining a bounded tail for the message when it fails.
///
/// Non-UTF-8 bytes are converted lossily so reading never drops early and sends SIGPIPE
/// to the child. Memory is bounded to `MAX_STDERR_BYTES` so runaway stderr output can
/// neither OOM nor exceed `MAXIMUM_MESSAGE`.
pub fn drain(reader: impl std::io::Read) -> String {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut total_line_bytes = 0;

    while let Ok(Some(line)) = read_line_lossy(&mut reader, &mut buf, MAX_LINE_LEN) {
        let line = tail_utf8(&line, MAX_STDERR_BYTES).to_owned();
        let line_len = line.len();

        while !queue.is_empty() && (total_line_bytes + line_len + queue.len()) > MAX_STDERR_BYTES {
            if let Some(front) = queue.pop_front() {
                total_line_bytes -= front.len();
            }
        }

        total_line_bytes += line_len;
        queue.push_back(line);
    }

    queue.into_iter().collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};

    use super::{
        audio_encoders_in, bitrate_in, duration_in, kind_in, local_path, lossless_in,
        resolve_source_by, stream_line, EncoderInfo, Job, JobMode, Source,
    };

    /// The legend ffmpeg prints above its list, real entries, and an experimental audio encoder.
    const LISTING: &str = "Encoders:\n V..... = Video\n A..... = Audio\n S..... = Subtitle\n ------\n A....D aac                  AAC (Advanced Audio Coding)\n V....D libx264              H.264\n A..X.D opus                 Opus\n A....D libopus              libopus Opus\n";

    /// Real `ffmpeg -i` output, from four containers. Kept verbatim: the parsing
    /// rules below hold because of exactly what these lines contain, and a
    /// paraphrase would stop testing that.
    const DESCRIBED: &str = "\
Input #0, matroska,webm, from 'a.mkv':
  Duration: 00:01:30.05, start: 0.000000, bitrate: 5123 kb/s
  Stream #0:0: Video: h264 (High) (avc1 / 0x31637661), yuv420p, 1920x1080 [SAR 1:1 DAR 16:9], 24 fps
  Stream #0:1[0x2](jpn): Audio: dts (DTS-HD MA), 48000 Hz, 5.1(side), fltp, 4523 kb/s
  Stream #0:2(eng): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s
  Stream #0:3: Audio: flac, 48000 Hz, stereo, s32 (24 bit)
  Stream #0:4(ger): Subtitle: subrip
";

    #[test]
    fn a_streams_kind_survives_the_parentheses_around_it() {
        // The one that would have been a false refusal: an index that names a
        // legitimate audio stream must not read as anything else because its
        // codec came with a fourcc in brackets. The sidecar refuses a non-audio
        // index, so a mistake here does not mislead -- it stops a re-encode that
        // should have run.
        let kind = |track| stream_line(DESCRIBED, track).and_then(kind_in);

        assert_eq!(kind(0).as_deref(), Some("Video"));
        assert_eq!(
            kind(1).as_deref(),
            Some("Audio"),
            "a hex id and a language before the kind"
        );
        assert_eq!(kind(2).as_deref(), Some("Audio"), "a fourcc after it");
        assert_eq!(kind(3).as_deref(), Some("Audio"), "and neither");
        assert_eq!(kind(4).as_deref(), Some("Subtitle"));
        assert_eq!(kind(9), None, "no such stream is nothing, not a guess");
    }

    #[test]
    fn a_duration_comes_from_the_description_already_in_hand() {
        assert_eq!(duration_in(DESCRIBED), Some(90_050));

        // What ffmpeg says about a stream it cannot measure. Nothing, rather than
        // a zero that would read as a known length and divide into a percentage.
        assert_eq!(
            duration_in("Input #0, matroska, from 'a.mkv':\n  Duration: N/A, bitrate: N/A\n"),
            None
        );
        assert_eq!(duration_in("no description at all"), None);
        assert_eq!(
            duration_in("Input #0, matroska, from 'a.mkv':\n  Duration: 00:00:00.00, start: 0.0\n"),
            None,
            "zero is not a length"
        );
    }

    #[test]
    fn a_stream_index_is_matched_not_counted() {
        // `#0:1` is a prefix of `#0:10`, which is safe only because ffmpeg
        // numbers contiguously -- the ten-stream case is what says so.
        let many: String = (0..12)
            .map(|n| format!("  Stream #0:{n}: Audio: flac, 48000 Hz\n"))
            .collect();

        assert!(
            stream_line(&many, 1).is_some_and(|line| line.contains("#0:1:")),
            "matched #0:10 for #0:1"
        );
        assert!(stream_line(&many, 10).is_some_and(|line| line.contains("#0:10:")));
    }

    #[test]
    fn the_legend_is_not_a_list_of_encoders() {
        // " A..... = Audio" has six flag characters beginning with A and a word
        // after them, which is the shape of an encoder line. Read from the top,
        // it produced an encoder named "=" -- offered in the front-end's list,
        // above the real ones, and rejected by ffmpeg if anyone chose it.
        let names: Vec<String> = audio_encoders_in(LISTING)
            .into_iter()
            .map(|(name, _)| name)
            .collect();

        assert_eq!(names, vec!["aac".to_owned(), "libopus".to_owned()]);
        assert!(
            !names.iter().any(|name| name == "="),
            "the legend came through as an encoder"
        );
    }

    #[test]
    fn a_listing_with_no_separator_is_still_read() {
        // An ffmpeg that formats differently should cost the odd bad entry, not
        // the whole list: an empty list is indistinguishable from "no ffmpeg".
        let names: Vec<String> = audio_encoders_in(" A....D aac                  AAC\n")
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, vec!["aac".to_owned()]);
    }

    fn set_encoder_layouts(j: &mut Job, layouts: Vec<String>) {
        match &mut j.mode {
            JobMode::Copy => panic!("copy has no encoder layouts"),
            JobMode::Transcode(spec) => spec.encoder.layouts = layouts,
        }
    }

    fn set_target_channels(j: &mut Job, target: encode_protocol::ChannelPlan) {
        match &mut j.mode {
            JobMode::Copy => panic!("copy has no target channels"),
            JobMode::Transcode(spec) => spec.channels = target,
        }
    }

    fn job(codec: Option<&str>) -> Job {
        let mode = match codec {
            None => JobMode::Copy,
            Some(name) => JobMode::transcode(
                encode_protocol::CodecName::parse(name).expect("valid test codec"),
                encode_protocol::classify_rate_mode(name, false),
                EncoderInfo::default(),
                None,
                encode_protocol::ChannelPlan::Keep,
            )
            .expect("valid test job mode"),
        };
        Job {
            source: "/media/incoming/Film.mkv".into(),
            source_channels: None,
            source_layout: None,
            source_sample_format: None,
            source_bits_per_sample: None,
            source_sample_rate_hz: None,
            source_lossless: None,
            track: 1,
            output: "/media/incoming/Film.track1.mka".into(),
            mode,
            duration_ms: None,
            output_ts_offset_us: None,
        }
    }

    #[test]
    fn explicit_downmix_builds_aresample_and_allows_alac_and_aac_at_71_sources() {
        use encode_protocol::{ChannelPlan, DownmixTarget};

        let mut opus_stereo = job(Some("libopus"));
        opus_stereo.source_channels = Some(6);
        opus_stereo.source_layout = Some("5.1(side)".into());
        set_target_channels(&mut opus_stereo, ChannelPlan::Downmix(DownmixTarget::Stereo));
        let args = opus_stereo.plan().expect("libopus 5.1->stereo").arguments();
        assert_eq!(
            value_of(&args, "-af").and_then(|s| s.to_str()),
            Some("aresample=ochl=stereo:rematrix_maxval=1.0")
        );

        let mut aac_at_stereo = job(Some("aac_at"));
        aac_at_stereo.source_channels = Some(8);
        aac_at_stereo.source_layout = Some("7.1".into());
        set_target_channels(&mut aac_at_stereo, ChannelPlan::Downmix(DownmixTarget::Stereo));
        let plan = aac_at_stereo.plan().expect("aac_at 7.1->stereo");
        let args = plan.arguments();
        let af = value_of(&args, "-af").and_then(|s| s.to_str()).expect("-af");
        assert!(
            af.starts_with("aresample=ochl=stereo:rematrix_maxval=1.0,aformat=sample_rates="),
            "unexpected -af for aac_at downmix: {af}"
        );

        // EncodePlan::with_output replaces only the destination path without re-validating.
        let staged = plan.with_output(PathBuf::from("/tmp/staged.mka"));
        assert_eq!(staged.output(), Path::new("/tmp/staged.mka"));
        assert_eq!(staged.arguments().last().map(OsString::as_os_str), Some(OsStr::new("/tmp/staged.mka")));

        let mut alac_51 = job(Some("alac_at"));
        alac_51.source_channels = Some(8);
        alac_51.source_layout = Some("7.1".into());
        set_target_channels(&mut alac_51, ChannelPlan::Downmix(DownmixTarget::Surround51));
        let args = alac_51.plan().expect("alac_at 7.1->5.1").arguments();
        assert_eq!(
            value_of(&args, "-af").and_then(|s| s.to_str()),
            Some("aresample=ochl=5.1:rematrix_maxval=1.0")
        );

        let mut opus_mono = job(Some("libopus"));
        opus_mono.source_channels = Some(2);
        opus_mono.source_layout = Some("stereo".into());
        set_target_channels(&mut opus_mono, ChannelPlan::Downmix(DownmixTarget::Mono));
        let args = opus_mono.plan().expect("libopus stereo->mono").arguments();
        assert_eq!(
            value_of(&args, "-af").and_then(|s| s.to_str()),
            Some("aresample=ochl=mono:rematrix_maxval=1.0")
        );
    }

    #[test]
    fn invalid_or_non_downmix_channels_are_refused() {
        use encode_protocol::{ChannelPlan, DownmixTarget};

        let mut same_mono = job(Some("libopus"));
        same_mono.source_channels = Some(1);
        set_target_channels(&mut same_mono, ChannelPlan::Downmix(DownmixTarget::Mono));
        assert!(same_mono.plan().is_err());

        let mut same = job(Some("libopus"));
        same.source_channels = Some(2);
        set_target_channels(&mut same, ChannelPlan::Downmix(DownmixTarget::Stereo));
        assert!(same.plan().is_err());

        let mut upmix = job(Some("libopus"));
        upmix.source_channels = Some(2);
        set_target_channels(&mut upmix, ChannelPlan::Downmix(DownmixTarget::Surround51));
        assert!(upmix.plan().is_err());

        // Downmix without known source channel count must refuse rather than risk upmixing.
        let mut unknown_src = job(Some("libopus"));
        unknown_src.source_channels = None;
        set_target_channels(&mut unknown_src, ChannelPlan::Downmix(DownmixTarget::Stereo));
        assert!(unknown_src.plan().is_err());

        // Lossless codecs with bitrate are rejected by JobMode::transcode.
        for bad in ["flac", "wavpack", "pcm_s16le"] {
            assert!(
                JobMode::transcode(
                    encode_protocol::CodecName::parse(bad).unwrap(),
                    encode_protocol::classify_rate_mode(bad, false),
                    EncoderInfo::default(),
                    Some(encode_protocol::Bitrate::parse("128k").unwrap()),
                    encode_protocol::ChannelPlan::Keep,
                )
                .is_err(),
                "{bad} with bitrate must be refused"
            );
        }
        // Misaligned rate_mode (e.g. claiming libopus is Lossless) also fails closed.
        assert!(
            JobMode::transcode(
                encode_protocol::CodecName::parse("libopus").unwrap(),
                encode_protocol::RateMode::Lossless,
                EncoderInfo::default(),
                None,
                encode_protocol::ChannelPlan::Keep,
            )
            .is_err(),
            "libopus claimed as lossless must be refused"
        );
        // Even direct plan_transcode defense-in-depth rejects misaligned rate_mode.
        let direct_err = job(Some("libopus")).plan_transcode(
            "libopus",
            encode_protocol::RateMode::Lossless,
            &EncoderInfo::default(),
            None,
            encode_protocol::ChannelPlan::Keep,
        );
        assert!(direct_err.is_err());

        // Non-table AC-3 bitrate is refused rather than silently quantized.
        let mut ac3_bad_br = job(Some("ac3"));
        ac3_bad_br.source_channels = Some(2);
        ac3_bad_br.source_layout = Some("stereo".into());
        ac3_bad_br.mode = JobMode::transcode(
            encode_protocol::CodecName::parse("ac3").unwrap(),
            encode_protocol::RateMode::VariableBitrate,
            EncoderInfo::default(),
            Some(encode_protocol::Bitrate::parse("300k").unwrap()),
            encode_protocol::ChannelPlan::Keep,
        )
        .unwrap();
        assert!(ac3_bad_br.plan().is_err());

        // Downmix without named source layout refuses cleanly.
        let mut unnamed_dm = job(Some("libopus"));
        unnamed_dm.source_channels = Some(6);
        unnamed_dm.source_layout = None;
        set_target_channels(&mut unnamed_dm, ChannelPlan::Downmix(DownmixTarget::Stereo));
        assert!(unnamed_dm.plan().is_err());
    }

    #[test]
    fn encoder_info_preserves_unnamed_layouts_and_refuses_bit_depth_truncation_and_remixes() {
        use encode_protocol::{DownmixTarget, SampleFormat};

        assert!(super::parse_encoder_info("Codec 'bogus' is not recognized by FFmpeg.\n", "bogus").is_err());

        let info = super::parse_encoder_info(
            "Encoder ac3 [ATSC A/52A (AC-3)]:\n    Supported sample rates: 48000 44100 32000\n    Supported sample formats: fltp\n    Supported channel layouts: mono stereo 2 channels (FC+LFE) 4 channels (FL+FR+LFE+BC) 5.1(side) 5.1\n",
            "ac3",
        )
        .expect("valid ac3 encoder info");
        assert_eq!(info.sample_formats, vec![SampleFormat::Fltp]);
        assert_eq!(info.sample_rates, vec![48_000, 44_100, 32_000]);
        assert!(info.layouts.iter().any(|l| l == "2 channels (FC+LFE)"));
        assert!(info.layouts.iter().any(|l| l == "4 channels (FL+FR+LFE+BC)"));

        // Native unnamed AC-3 layout passes through verbatim with no -af.
        let mut ac3_fc_lfe = job(Some("ac3"));
        set_encoder_layouts(&mut ac3_fc_lfe, info.layouts.clone());
        ac3_fc_lfe.source_channels = Some(2);
        ac3_fc_lfe.source_layout = Some("2 channels (FC+LFE)".into());
        assert_eq!(value_of(&ac3_fc_lfe.plan().expect("native FC+LFE").arguments(), "-af"), None);

        // AC-3 refuses 6.0 (no LFE) instead of remapping to 5.1.
        let mut ac3_60 = job(Some("ac3"));
        set_encoder_layouts(&mut ac3_60, info.layouts);
        ac3_60.source_channels = Some(6);
        ac3_60.source_layout = Some("6.0".into());
        assert!(ac3_60.plan().is_err());

        // plan_downmix_layout never substitutes 6.0 for 5.1 or binaural for stereo.
        assert!(encode_protocol::plan_downmix_layout("weird", DownmixTarget::Surround51, &["6.0".to_owned()]).is_err());
        assert!(encode_protocol::plan_downmix_layout("weird", DownmixTarget::Stereo, &["binaural".to_owned()]).is_err());
        assert!(encode_protocol::plan_downmix_layout("aac_at", DownmixTarget::Surround51, &["mono".to_owned()]).is_err());

        // alac_at refuses 24-bit/32-bit/float lossless audio, allows s16.
        let mut alac_at_24 = job(Some("alac_at"));
        alac_at_24.source_channels = Some(2);
        alac_at_24.source_layout = Some("stereo".into());
        alac_at_24.source_sample_format = Some(SampleFormat::S32);
        alac_at_24.source_bits_per_sample = Some(24);
        assert!(alac_at_24.plan().is_err());

        let mut alac_at_flt = alac_at_24.clone();
        alac_at_flt.source_sample_format = Some(SampleFormat::Fltp);
        alac_at_flt.source_bits_per_sample = None;
        assert!(alac_at_flt.plan().is_err());

        let mut alac_at_16 = alac_at_24;
        alac_at_16.source_sample_format = Some(SampleFormat::S16);
        alac_at_16.source_bits_per_sample = None;
        assert!(alac_at_16.plan().is_ok());

        // flac/alac refuse true 32-bit s32, allow 24-bit s32 (24 bit).
        for codec in ["flac", "alac"] {
            let mut s32 = job(Some(codec));
            s32.source_channels = Some(2);
            s32.source_layout = Some("stereo".into());
            s32.source_sample_format = Some(SampleFormat::S32);
            s32.source_bits_per_sample = None;
            assert!(s32.plan().is_err(), "{codec} must refuse true 32-bit s32");

            let mut s24 = s32;
            s24.source_bits_per_sample = Some(24);
            assert!(s24.plan().is_ok(), "{codec} must accept 24-bit s32 (24 bit)");
        }

        // libopus refuses layouts whose speaker roles would drop LFE or fold channels.
        for bad in ["2.1", "3.1", "4.1", "6.0", "7.0", "5.1.2", "6.1(back)", "7.1(wide)", "7.1(wide-side)"] {
            let mut opus = job(Some("libopus"));
            opus.source_channels = super::channels_in(bad);
            opus.source_layout = Some(bad.to_owned());
            assert!(
                opus.plan().is_err(),
                "libopus should refuse {bad} instead of dropping LFE or folding speakers"
            );
        }

        // aac_at refuses every layout outside AAC_AT_SAFE_LAYOUTS (and its surround equivalents).
        for bad in ["quad", "4.0", "6.0", "6.1", "7.0", "7.1", "7.1(wide)", "5.1.2", "octagonal"] {
            let mut aac_at = job(Some("aac_at"));
            aac_at.source_channels = super::channels_in(bad);
            aac_at.source_layout = Some(bad.to_owned());
            assert!(
                aac_at.plan().is_err(),
                "aac_at should refuse {bad}"
            );
        }

        // Unmuxable pseudo-encoders (including pcm_bluray/pcm_dvd/pcm_s8*) are filtered out of audio_encoders_in.
        let names: Vec<String> = audio_encoders_in(
            " ------\n A....D anull  null audio\n A....D comfortnoise  RFC 3389\n A....D dsd_msbf  DSD\n A....D pcm_bluray  BD PCM\n A....D pcm_dvd  DVD PCM\n A....D pcm_s8  PCM S8\n A....D pcm_s8_planar  PCM S8P\n A....D flac  FLAC\n",
        )
        .into_iter()
        .map(|(n, _)| n)
        .collect();
        assert_eq!(names, vec!["flac"]);

        // Sample rate & bit depth parsing.
        assert_eq!(super::sample_rate_in("48000 Hz"), Some(48_000));
        assert_eq!(super::sample_rate_in(" 96000 Hz "), Some(96_000));
        assert_eq!(super::sample_rate_in("192000 Hz"), Some(192_000));
        assert_eq!(super::sample_rate_in("88200 Hz"), Some(88_200));
        assert_eq!(super::sample_rate_in("0 Hz"), None);
        assert_eq!(super::sample_rate_in("stereo"), None);
        assert_eq!(super::sample_format_and_bits_in("s32 (24 bit)"), Some((SampleFormat::S32, Some(24))));
        assert_eq!(super::sample_format_and_bits_in("s32"), Some((SampleFormat::S32, None)));
    }

    #[test]
    fn lossy_encoders_refuse_unsupported_keep_and_downmix_channel_counts() {
        use encode_protocol::{ChannelPlan, DownmixTarget};

        let mp3_layouts: Vec<String> = ["mono", "stereo"].into_iter().map(str::to_owned).collect();
        let ac3_layouts: Vec<String> = [
            "mono",
            "stereo",
            "3.0(back)",
            "3.0",
            "quad(side)",
            "quad",
            "4.0",
            "5.0(side)",
            "5.0",
            "2.1",
            "3.1",
            "4.1",
            "5.1(side)",
            "5.1",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        // 7.1 -> libmp3lame: keep and 5.1 refused; explicit stereo succeeds cleanly.
        let mut mp3_keep = job(Some("libmp3lame"));
        set_encoder_layouts(&mut mp3_keep, mp3_layouts.clone());
        mp3_keep.source_channels = Some(8);
        mp3_keep.source_layout = Some("7.1".into());
        assert!(mp3_keep.plan().is_err());

        let mut mp3_51 = mp3_keep.clone();
        set_target_channels(&mut mp3_51, ChannelPlan::Downmix(DownmixTarget::Surround51));
        assert!(mp3_51.plan().is_err());

        let mut mp3_stereo = mp3_keep.clone();
        set_target_channels(&mut mp3_stereo, ChannelPlan::Downmix(DownmixTarget::Stereo));
        assert_eq!(
            value_of(&mp3_stereo.plan().expect("mp3 7.1->stereo").arguments(), "-af")
                .and_then(OsStr::to_str),
            Some("aresample=ochl=stereo:rematrix_maxval=1.0")
        );

        // 5.1 -> libmp3lame keep refused.
        let mut mp3_51_keep = mp3_keep;
        mp3_51_keep.source_channels = Some(6);
        mp3_51_keep.source_layout = Some("5.1".into());
        assert!(mp3_51_keep.plan().is_err());

        // 7.1 -> ac3: keep refused; explicit 5.1 succeeds cleanly.
        let mut ac3_keep = job(Some("ac3"));
        set_encoder_layouts(&mut ac3_keep, ac3_layouts);
        ac3_keep.source_channels = Some(8);
        ac3_keep.source_layout = Some("7.1".into());
        assert!(ac3_keep.plan().is_err());

        let mut ac3_51 = ac3_keep;
        set_target_channels(&mut ac3_51, ChannelPlan::Downmix(DownmixTarget::Surround51));
        assert_eq!(
            value_of(&ac3_51.plan().expect("ac3 7.1->5.1").arguments(), "-af")
                .and_then(OsStr::to_str),
            Some("aresample=ochl=5.1:rematrix_maxval=1.0")
        );

        // Mono-only encoder refuses stereo keep and 7.1->stereo, allows 7.1->mono.
        let mut mono_only = job(Some("custom_mono"));
        set_encoder_layouts(&mut mono_only, vec!["mono".to_owned()]);
        mono_only.source_channels = Some(2);
        mono_only.source_layout = Some("stereo".into());
        assert!(mono_only.plan().is_err());

        mono_only.source_channels = Some(8);
        mono_only.source_layout = Some("7.1".into());
        set_target_channels(&mut mono_only, ChannelPlan::Downmix(DownmixTarget::Stereo));
        assert!(mono_only.plan().is_err());

        set_target_channels(&mut mono_only, ChannelPlan::Downmix(DownmixTarget::Mono));
        assert_eq!(
            value_of(&mono_only.plan().expect("7.1->mono").arguments(), "-af")
                .and_then(OsStr::to_str),
            Some("aresample=ochl=mono:rematrix_maxval=1.0")
        );

        // 10-ch (5.1.4) -> libopus keep refused instead of silent CANONICAL downmix.
        let mut opus_10 = job(Some("libopus"));
        opus_10.source_channels = Some(10);
        opus_10.source_layout = Some("5.1.4".into());
        assert!(opus_10.plan().is_err());
    }

    /// The pair either side of a flag, so an assertion says "this value, for
    /// this flag" rather than "this string appears somewhere".
    fn value_of<'a>(arguments: &'a [OsString], flag: &str) -> Option<&'a OsStr> {
        arguments
            .iter()
            .position(|argument| argument == flag)
            .and_then(|at| arguments.get(at + 1))
            .map(OsString::as_os_str)
    }

    #[test]
    fn what_comes_out_is_a_track_and_not_a_film() {
        // A chapter list belongs to a film. ffmpeg copies one from the first
        // input that has any, so a re-encoded audio track arrived carrying the
        // whole film's chapters -- and since the front-end adds this file beside
        // the source it came from, mkvmerge saw two sets and wrote both: four
        // chapters out of a two-chapter film.
        //
        // The same for the file's own title, which would otherwise be offered as
        // the title of the mux.
        for codec in [None, Some("libopus")] {
            let mut j = job(codec);
            j.source_channels = Some(2);
            j.source_layout = Some("stereo".to_owned());
            let arguments = j.arguments();
            let what = codec.unwrap_or("a pass-through");

            assert_eq!(
                value_of(&arguments, "-map_chapters"),
                Some(OsStr::new("-1")),
                "{what} carries chapters"
            );
            assert_eq!(
                value_of(&arguments, "-map_metadata:g"),
                Some(OsStr::new("-1")),
                "{what} carries the title"
            );

            // And not the blunt version of the second one. `-map_metadata -1`
            // takes the stream's language and name with it -- ffmpeg 8.1 returns
            // `und` and no name -- and those are the things that should survive,
            // because the new track stands in for the old one.
            assert!(
                !arguments.iter().any(|argument| argument == "-map_metadata"),
                "{what} drops the stream's own metadata: {arguments:?}"
            );
        }
    }

    #[test]
    fn a_pass_through_keeps_the_numbers_the_source_states() {
        // Statistics tags describe the bytes of a track, so a re-encode has to
        // clear them -- a 2.7 kB file claiming a gigabyte is what happened when
        // it did not. A copy is the other way round: the bytes are the same
        // bytes, and the source's numbers are still true of them.
        let copied = job(None).arguments();
        let mut opus = job(Some("libopus"));
        opus.source_channels = Some(2);
        opus.source_layout = Some("stereo".to_owned());
        let encoded = opus.arguments();

        assert!(
            !copied.iter().any(|argument| argument == "NUMBER_OF_BYTES="),
            "a copy cleared what is still true"
        );
        assert!(
            encoded
                .iter()
                .any(|argument| argument == "NUMBER_OF_BYTES="),
            "a re-encode kept a stale size"
        );
    }

    #[test]
    fn a_bitrate_survives_the_dispositions_after_it() {
        // `ffmpeg -i` appends `(default)`, `(forced)`, `(original)`, `(comment)`
        // right onto the last field with no comma. Almost every primary audio
        // track is marked `(default)`, so a bare `strip_suffix(" kb/s")` missed
        // the bitrate of the very track someone was most likely to re-encode.
        assert_eq!(bitrate_in("384 kb/s"), Some(384_000));
        assert_eq!(bitrate_in("384 kb/s (default)"), Some(384_000));
        assert_eq!(
            bitrate_in("1536 kb/s (default) (forced) (original) (comment)"),
            Some(1_536_000)
        );
        assert_eq!(
            bitrate_in("18446744073709552 kb/s (default)"),
            None,
            "an overflow is no bitrate, not a panic or a wrapped one"
        );
        assert_eq!(bitrate_in("+384 kb/s"), None);
        assert_eq!(bitrate_in("N/A kb/s"), None);

        // And inside a full description, a later non-numeric `kb/s` fragment
        // never wipes out the bitrate an earlier field already gave.
        let text = "\
Input #0, matroska,webm, from 'a.mkv':
  Duration: 00:00:10.00, start: 0.000000, bitrate: 384 kb/s
  Stream #0:0(eng): Audio: ac3, 48000 Hz, 5.1(side), fltp, 384 kb/s (default), bogus kb/s
";
        assert_eq!(
            resolve_source_by(
                text,
                &encode_protocol::TrackSelector::AudioOrdinal { index: 0 },
            )
            .expect("audio stream 0")
            .0,
            Source {
                channels: Some(6),
                channel_layout: Some("5.1(side)".to_owned()),
                sample_format: Some(encode_protocol::SampleFormat::Fltp),
                bits_per_sample: None,
                sample_rate_hz: Some(48_000),
                is_lossless: Some(false),
                bitrate_bps: Some(384_000),
                duration_ms: Some(10_000),
                kind: Some("Audio".to_owned()),
                output_ts_offset_us: None,
            }
        );
    }

    #[test]
    fn offset_parsing_and_output_ts_offset_preserve_source_sync_without_doubling() {
        use encode_protocol::TrackSelector;
        let audio0 = TrackSelector::AudioOrdinal { index: 0 };

        // Standalone Matroska audio starting at +2s (`mka_2s`).
        let mka_2s = "\
Input #0, matroska,webm, from '/tmp/audio_2s.mka':
  Duration: 00:00:01.00, start: 1.999997, bitrate: 184 kb/s
  Stream #0:0: Audio: flac, 48000 Hz, mono, s16, start 1.999997 (default)
";
        let (parsed, _) = resolve_source_by(mka_2s, &audio0).expect("mka_2s");
        assert_eq!(parsed.output_ts_offset_us, Some(1_999_997));

        let mut j = job(Some("libopus"));
        j.source_channels = Some(2);
        j.source_layout = Some("stereo".to_owned());
        j.output_ts_offset_us = parsed.output_ts_offset_us;
        assert_eq!(
            value_of(&j.arguments(), "-output_ts_offset"),
            Some(OsStr::new("1.999997"))
        );
        let mut passthrough = job(None);
        passthrough.output_ts_offset_us = parsed.output_ts_offset_us;
        assert_eq!(
            value_of(&passthrough.arguments(), "-output_ts_offset"),
            Some(OsStr::new("1.999997"))
        );

        // Matroska container with video at 0s and audio at 2s (`input_start == 0` -> no extra offset).
        let mkv_0_2 = "\
Input #0, matroska,webm, from '/tmp/mkv_0_2.mkv':
  Duration: 00:00:03.00, start: 0.000000, bitrate: 68 kb/s
  Stream #0:0: Video: h264, 64x64, 25 fps
  Stream #0:1: Audio: flac, 48000 Hz, mono, s16, start 2.000000 (default)
";
        let (parsed_02, _) = resolve_source_by(mkv_0_2, &audio0).expect("mkv_0_2");
        assert_eq!(parsed_02.output_ts_offset_us, None);

        // Matroska container with video at 5s and audio at 7s (`input_start == 5s` -> shift +5s).
        let mkv_5_7 = "\
Input #0, matroska,webm, from '/tmp/mkv_5_7.mkv':
  Duration: 00:00:03.00, start: 5.000000, bitrate: 68 kb/s
  Stream #0:0: Video: h264, 64x64, 25 fps, start 5.000000
  Stream #0:1: Audio: flac, 48000 Hz, mono, s16, start 7.000000 (default)
";
        let (parsed_57, _) = resolve_source_by(mkv_5_7, &audio0).expect("mkv_5_7");
        assert_eq!(parsed_57.output_ts_offset_us, Some(5_000_000));

        // Negative Matroska start resets to 0 just like mkvmerge does.
        let mkv_neg = "\
Input #0, matroska,webm, from '/tmp/neg.mka':
  Duration: 00:00:01.00, start: -0.200000, bitrate: 68 kb/s
  Stream #0:0: Audio: flac, 48000 Hz, mono, s16
";
        assert_eq!(
            resolve_source_by(mkv_neg, &audio0)
                .expect("mkv_neg")
                .0
                .output_ts_offset_us,
            None
        );

        // MPEG-TS and MPEG-PS (VOB) carry relative offset `stream_start - input_start`.
        let ts_off = "\
Input #0, mpegts, from '/tmp/off.ts':
  Duration: 00:00:03.00, start: 1.440000, bitrate: 203 kb/s
  Stream #0:0[0x100]: Video: mpeg2video, 64x64, start 1.440000
  Stream #0:1[0x101]: Audio: mp2, 48000 Hz, mono, fltp, 384 kb/s, start 3.429978
";
        assert_eq!(
            resolve_source_by(ts_off, &audio0)
                .expect("ts_off")
                .0
                .output_ts_offset_us,
            Some(1_989_978)
        );

        let vob_off = "\
Input #0, mpeg, from '/tmp/off.vob':
  Duration: 00:00:02.89, start: 0.540000, bitrate: 56 kb/s
  Stream #0:0[0x1e0]: Video: mpeg2video, 64x64, start 0.540000
  Stream #0:1[0x80]: Audio: ac3, 48000 Hz, mono, fltp, 96 kb/s, start 2.534667
";
        assert_eq!(
            resolve_source_by(
                vob_off,
                &TrackSelector::MpegPs {
                    stream_id: 0xbd,
                    sub_stream_id: Some(0x80),
                },
            )
            .expect("vob_off")
            .0
            .output_ts_offset_us,
            Some(1_994_667)
        );

        // MP4 edit-list / primed offset is not treated as a packet timestamp offset.
        let mp4_off = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from '/tmp/off.mp4':
  Duration: 00:00:03.00, start: 0.000000, bitrate: 35 kb/s
  Stream #0:1[0x2](und): Audio: aac, 48000 Hz, mono, fltp, 67 kb/s, start 1.978667 (default)
";
        assert_eq!(
            resolve_source_by(mp4_off, &audio0)
                .expect("mp4_off")
                .0
                .output_ts_offset_us,
            None
        );

        // Ogg/Opus preserves positive initial granulepos offset, while Ogg/Vorbis does not.
        let ogg_opus = "\
Input #0, ogg, from '/tmp/opus_2s.ogg':
  Duration: 00:00:03.01, start: 2.000000, bitrate: 26 kb/s
  Stream #0:0: Audio: opus, 48000 Hz, mono, fltp, start 2.000000
";
        assert_eq!(
            resolve_source_by(ogg_opus, &audio0)
                .expect("ogg_opus")
                .0
                .output_ts_offset_us,
            Some(2_000_000)
        );
        let ogg_vorbis = "\
Input #0, ogg, from '/tmp/vorbis_2s.ogg':
  Duration: 00:00:03.01, start: 2.000000, bitrate: 128 kb/s
  Stream #0:0: Audio: vorbis, 48000 Hz, stereo, fltp, 128 kb/s, start 2.000000
";
        assert_eq!(
            resolve_source_by(ogg_vorbis, &audio0)
                .expect("ogg_vorbis")
                .0
                .output_ts_offset_us,
            None
        );
    }

    #[test]
    fn a_hybrid_codec_does_not_hide_a_lossy_encoders_bitrate() {
        // `ffmpeg -codecs` marks both DTS and WavPack `DEAILS` -- lossy *and*
        // lossless, because DTS has an XLL extension and WavPack has a hybrid
        // mode. ffmpeg's `dca` encoder only writes the lossy core (and needs a
        // bitrate), whereas ffmpeg's `wavpack` encoder only writes lossless
        // (and ignores `-b:a`).
        let codecs = "\
Codecs:
 D..... = Decoding supported
 .E.... = Encoding supported
 ..A... = Audio codec
 ...I.. = Intra frame-only codec
 ....L. = Lossy compression
 .....S = Lossless compression
 -------
 DEAI.S alac                 ALAC (Apple Lossless Audio Codec) (decoders: alac alac_at) (encoders: alac alac_at)
 DEAILS dts                  DCA (DTS Coherent Acoustics) (decoders: dca) (encoders: dca)
 DEAI.S flac                 FLAC (Free Lossless Audio Codec)
 DEAIL. opus                 Opus (decoders: opus libopus) (encoders: opus libopus)
 DEA..S truehd               TrueHD
 DEAILS wavpack              WavPack
";
        let lossless = lossless_in(codecs);

        assert!(lossless.contains("flac"));
        assert!(lossless.contains("alac"));
        assert!(lossless.contains("alac_at"));
        assert!(lossless.contains("truehd"));
        assert!(
            lossless.contains("wavpack"),
            "ffmpeg's wavpack encoder only writes lossless"
        );
        assert!(
            !lossless.contains("dca"),
            "dca is lossy DTS core and needs a bitrate picker"
        );
        assert!(!lossless.contains("libopus"));
    }

    #[test]
    fn a_duration_is_not_taken_from_a_filename_or_a_tag_above_it() {
        // `Input #0` names the file, and container `Metadata:` tags come before
        // the real `  Duration: ` line. Both can contain the literal bytes
        // `Duration: `, and fractional milliseconds round rather than truncate.
        let tricky = "\
Input #0, matroska,webm, from 'Duration: 99:00:00.00.mkv':
  Metadata:
    title           : Duration: 05:00:00.00
    DURATION        : Duration: 04:00:00.00
  Duration: 00:01:30.0506, start: 0.000000, bitrate: 5123 kb/s
  Stream #0:0: Audio: flac, 48000 Hz, stereo, s16
";
        assert_eq!(duration_in(tricky), Some(90_051));
        assert_eq!(
            duration_in("Input #0, matroska, from 'a.mkv':\n  Duration: 00:00:01.0004, start: 0\n"),
            Some(1_000)
        );
        assert_eq!(
            duration_in(
                "Input #0, matroska, from 'a.mkv':\n  Duration: 999999999999999:00:00.00\n"
            ),
            None,
            "an overflowing hour count is None, not a wrap"
        );
    }

    #[test]
    fn a_stream_index_does_not_collide_when_streams_are_out_of_order() {
        // Multi-program MPEG-TS lists streams per program, so `#0:10` can appear
        // above `#0:1`, and its delimiter can be `[` or `(` as well as `:`.
        let ts = "\
Input #0, mpegts, from 'transport.ts':
  Duration: 00:10:00.00, start: 1.400000, bitrate: 12000 kb/s
  Program 1
    Stream #0:0[0x100]: Video: mpeg2video, yuv420p
    Stream #0:10[0x10a](eng): Audio: ac3, 48000 Hz, stereo, fltp, 192 kb/s
  Program 2
    Stream #0:1[0x101](jpn): Audio: aac, 48000 Hz, 5.1, fltp, 384 kb/s (default)
    Stream #0:11(ger): Subtitle: dvb_subtitle
";
        assert!(
            stream_line(ts, 1).is_some_and(|line| line.contains("#0:1[0x101]")),
            "matched #0:10 ahead of #0:1"
        );
        assert!(stream_line(ts, 10).is_some_and(|line| line.contains("#0:10[0x10a]")));
        assert!(stream_line(ts, 11).is_some_and(|line| line.contains("#0:11(ger)")));
        assert_eq!(stream_line(ts, 2), None);
    }

    #[test]
    fn relative_paths_with_colons_or_leading_dashes_are_shielded_for_ffmpeg() {
        // To ffmpeg, `Show: Ep 1.mkv` is the `Show` URL protocol and `-out.mka`
        // is an option flag. A leading `./` turns both into ordinary relative
        // paths without touching absolute ones.
        let mut tricky = job(None);
        tricky.source = "Show: Ep 1.mkv".into();
        tricky.output = "-out.mka".into();

        let arguments = tricky.arguments();
        assert_eq!(
            value_of(&arguments, "-i"),
            Some(OsStr::new("./Show: Ep 1.mkv"))
        );
        assert_eq!(
            arguments.last().map(OsString::as_os_str),
            Some(OsStr::new("./-out.mka"))
        );
        assert_eq!(
            local_path(Path::new("/media/Show: Ep 1.mkv")),
            OsString::from("/media/Show: Ep 1.mkv")
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_survive_into_the_command_line_byte_for_byte() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let raw_source = OsString::from_vec(b"Show: \xff.mkv".to_vec());
        let raw_output = OsString::from_vec(b"-\xfe.mka".to_vec());

        let mut non_utf8 = job(None);
        non_utf8.source = raw_source.into();
        non_utf8.output = raw_output.into();

        let arguments = non_utf8.arguments();
        assert_eq!(
            value_of(&arguments, "-i").map(OsStr::as_bytes),
            Some(&b"./Show: \xff.mkv"[..])
        );
        assert_eq!(
            arguments.last().map(|arg| arg.as_os_str().as_bytes()),
            Some(&b"./-\xfe.mka"[..])
        );
    }

    #[test]
    fn lossless_codecs_skip_fallback_aformat_filter() {
        // FLAC and ALAC (when no layouts are declared) skip fallback aformat.
        let flac = job(Some("flac")).arguments();
        assert!(
            !flac.iter().any(|arg| arg == "-af"),
            "flac with empty layouts injected an aformat filter: {flac:?}"
        );

        assert!(
            job(Some("alac")).plan().is_err(),
            "alac uses implicit ALAC_SUPPORTED_LAYOUTS and must refuse unknown source layout"
        );
        let mut alac_stereo = job(Some("alac"));
        alac_stereo.source_channels = Some(2);
        alac_stereo.source_layout = Some("stereo".to_owned());
        let alac = alac_stereo.arguments();
        assert!(
            !alac.iter().any(|arg| arg == "-af"),
            "alac with supported stereo layout injected an aformat filter: {alac:?}"
        );

        // Native aac with no declared layouts also skips fallback CANONICAL filter.
        let native_aac = job(Some("aac")).arguments();
        assert!(
            !native_aac.iter().any(|arg| arg == "-af"),
            "native aac should not receive CANONICAL filter: {native_aac:?}"
        );

        // Lossy libopus with unknown source layout fails closed instead of using a wildcard.
        let opus_unknown = job(Some("libopus"));
        assert!(
            opus_unknown.plan().is_err(),
            "libopus with unknown source layout must refuse instead of emitting wildcard CANONICAL"
        );

        // With known speaker-preserving layout, libopus targets the exact canonical layout.
        let mut opus_51s = job(Some("libopus"));
        opus_51s.source_channels = Some(6);
        opus_51s.source_layout = Some("5.1(side)".to_owned());
        assert_eq!(
            value_of(&opus_51s.arguments(), "-af"),
            Some(OsStr::new("aformat=channel_layouts=5.1")),
        );

        // `7.1(wide)` and `6.1(back)` have different speaker roles from `7.1` / `6.1` and must be refused.
        for folded in ["7.1(wide)", "6.1(back)"] {
            let mut opus = job(Some("libopus"));
            opus.source_channels = super::channels_in(folded);
            opus.source_layout = Some(folded.to_owned());
            assert!(opus.plan().is_err(), "libopus must refuse {folded}");
        }

        // Shifted-start Matroska subtracts start offset from segment Duration.
        let probe = "\
Input #0, matroska,webm, from '/tmp/shifted.mkv':
  Duration: 01:00:20.00, start: 3600.000000, bitrate: 1536 kb/s
  Stream #0:0: Audio: flac, 48000 Hz, 5.1, s16
";
        let (src, _) = super::resolve_source_by(
            probe,
            &encode_protocol::TrackSelector::AudioOrdinal { index: 0 },
        )
        .expect("shifted matroska source");
        assert_eq!(src.duration_ms, Some(20_000));
        assert_eq!(src.output_ts_offset_us, Some(3_600_000_000));

        // Allowlist excludes telephony, WMA, ACM, and pseudo encoders.
        let encoders_text = "\
Encoders:
 ------
 A....D libopus              libopus Opus
 A....D dfpwm                DFPWM1a audio
 A....D wmav2                Windows Media Audio 2
 A....D g722                 G.722 ADPCM
 A....D adpcm_ms             ADPCM Microsoft
 A....D pcm_s64le            PCM signed 64-bit
 A....D wavpack              WavPack
";
        let names: Vec<String> = super::audio_encoders_in(encoders_text)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, vec!["libopus", "wavpack"]);

        // `aac_at` preserves 5.1 -> 5.1(side), refuses 7.1 cleanly.
        let mut aac_at_71 = job(Some("aac_at"));
        set_encoder_layouts(
            &mut aac_at_71,
            vec![
                "mono", "stereo", "3.0", "4.0", "5.0(side)", "5.1(side)", "6.0", "6.1", "7.0",
                "7.1(wide)", "quad", "octagonal",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        aac_at_71.source_channels = Some(8);
        aac_at_71.source_layout = Some("7.1".to_owned());
        let aac_at_71_err = aac_at_71
            .plan()
            .expect_err("aac_at must refuse standard 7.1 instead of remixing or dropping channels");
        assert!(aac_at_71_err.contains("7.1"), "{aac_at_71_err}");

        let mut aac_at_51 = aac_at_71.clone();
        aac_at_51.source_channels = Some(6);
        aac_at_51.source_layout = Some("5.1".to_owned());
        let aac_at_51_args = aac_at_51.arguments();
        assert!(
            value_of(&aac_at_51_args, "-af")
                .and_then(OsStr::to_str)
                .is_some_and(|af| af.starts_with("aformat=channel_layouts=5.1(side):sample_rates=")),
            "aac_at 5.1 should select 5.1(side), got: {aac_at_51_args:?}"
        );

        // Lossless `alac` refuses 7.1 (unsupported) and allows 5.1 / 7.1(wide) directly without -af.
        let mut alac_71 = job(Some("alac"));
        set_encoder_layouts(
            &mut alac_71,
            vec![
                "mono", "stereo", "3.0", "4.0", "5.0", "5.1", "6.1(back)", "7.1(wide)",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        alac_71.source_channels = Some(8);
        alac_71.source_layout = Some("7.1".to_owned());
        let alac_71_err = alac_71
            .plan()
            .expect_err("lossless alac must refuse standard 7.1 instead of remixing to 7.1(wide)");
        assert!(
            alac_71_err.contains("alac") && alac_71_err.contains("7.1"),
            "{alac_71_err}"
        );

        let mut alac_71w = alac_71.clone();
        alac_71w.source_layout = Some("7.1(wide)".to_owned());
        assert_eq!(value_of(&alac_71w.arguments(), "-af"), None);

        // `alac_at` declares no layouts yet silently corrupts >5.1 surround layouts.
        let mut alac_at_71 = job(Some("alac_at"));
        alac_at_71.source_channels = Some(8);
        alac_at_71.source_layout = Some("7.1".to_owned());
        assert!(alac_at_71.plan().is_err());

        // If the source layout is already accepted natively by alac, skip channel_layouts filter.
        let mut alac_51 = alac_71;
        alac_51.source_channels = Some(6);
        alac_51.source_layout = Some("5.1".to_owned());
        assert_eq!(value_of(&alac_51.arguments(), "-af"), None);

        // Unconstrained lossless codecs (`flac`) keep all layouts direct without -af.
        let mut flac_71 = job(Some("flac"));
        flac_71.source_channels = Some(8);
        flac_71.source_layout = Some("7.1".to_owned());
        assert_eq!(value_of(&flac_71.arguments(), "-af"), None);

        // If lossless layouts are explicitly declared and source layout is unknown, fail closed even for matching channel counts.
        let mut custom_flac = job(Some("flac"));
        set_encoder_layouts(&mut custom_flac, vec!["stereo".to_owned(), "5.1".to_owned()]);
        custom_flac.source_channels = Some(6);
        assert!(custom_flac.plan().is_err());
        custom_flac.source_layout = Some("5.1".to_owned());
        assert_eq!(value_of(&custom_flac.arguments(), "-af"), None);
        custom_flac.source_channels = Some(8);
        custom_flac.source_layout = None;
        assert!(custom_flac.plan().is_err());
    }

    #[test]
    fn percent_from_handles_large_microseconds_without_overflow() {
        assert_eq!(super::percent_from(0, 10_000), 0);
        assert_eq!(super::percent_from(10_000_000, 0), 0);
        assert_eq!(super::percent_from(5_000_000, 10_000), 50);
        assert_eq!(super::percent_from(10_000_000, 10_000), 100);

        // Huge microseconds that would overflow u64 during * 100:
        assert_eq!(super::percent_from(u64::MAX, 10_000), 100);
        assert_eq!(super::percent_from(u64::MAX, u64::MAX / 1_000), 100);
    }

    #[test]
    fn reencode_adds_xerror_while_copy_omits_it() {
        let reencode = job(Some("flac")).arguments();
        let copy = job(None).arguments();

        let xerror_at = reencode
            .iter()
            .position(|arg| arg == "-xerror")
            .expect("reencode should pass -xerror");
        let input_at = reencode
            .iter()
            .position(|arg| arg == "-i")
            .expect("reencode should pass -i");
        assert!(xerror_at < input_at, "-xerror must appear before -i");

        assert!(
            !copy.iter().any(|arg| arg == "-xerror"),
            "pass-through copy should not force -xerror: {copy:?}"
        );
    }

    #[test]
    fn channels_in_handles_extended_layouts() {
        assert_eq!(super::channels_in("cube"), Some(8));
        assert_eq!(super::channels_in("cube (side)"), Some(8));
        assert_eq!(super::channels_in("hexadecagonal"), Some(16));
        assert_eq!(super::channels_in("22.2"), Some(24));
        assert_eq!(super::channels_in("22.2 (point)"), Some(24));
    }

    #[test]
    fn which_checks_executable_permissions() {
        let temp = std::env::temp_dir().join(format!("which_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).expect("create temp dir");
        let script = temp.join("fake_tool");
        std::fs::write(&script, b"#!/bin/sh\necho ok\n").expect("write file");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(
                !super::is_executable(&script),
                "0o644 file should not be considered executable on Unix"
            );
            assert_eq!(
                super::which_in("fake_tool", Some(temp.as_os_str().to_os_string())),
                None
            );

            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(
                super::is_executable(&script),
                "0o755 file should be considered executable on Unix"
            );
            assert_eq!(
                super::which_in("fake_tool", Some(temp.as_os_str().to_os_string())),
                Some(script.clone())
            );
        }

        #[cfg(windows)]
        {
            let script_exe = temp.join("fake_tool.exe");
            std::fs::write(&script_exe, b"dummy").expect("write exe");
            assert_eq!(
                super::which_in("fake_tool", Some(temp.as_os_str().to_os_string())),
                Some(script_exe)
            );
        }

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn drain_handles_non_utf8_bytes_without_dropping() {
        use super::drain;
        let input = b"line 1\nline with invalid utf8: \xff\xfe\xfd\nline 3\n";
        let drained = drain(&input[..]);
        assert!(drained.contains("line 1"));
        assert!(drained.contains("line with invalid utf8: "));
        assert!(drained.contains("line 3"));
    }

    #[test]
    fn drain_retains_tail_on_large_output() {
        use super::{drain, MAX_STDERR_BYTES};
        let mut large_input = Vec::new();
        for i in 0..20_000 {
            large_input.extend_from_slice(format!("stderr line {i:05}\n").as_bytes());
        }
        let drained = drain(&large_input[..]);
        assert!(drained.len() <= MAX_STDERR_BYTES);
        assert!(drained.contains("stderr line 19999"));
        assert!(!drained.contains("stderr line 00000"));
    }

    #[test]
    fn drain_caps_line_without_newline() {
        use super::{drain, MAX_STDERR_BYTES};
        let input = vec![b'x'; MAX_STDERR_BYTES * 2];
        let drained = drain(&input[..]);
        assert!(drained.len() <= MAX_STDERR_BYTES);
    }

    #[test]
    fn audio_index_resolves_mp4_stream_when_track_id_diverges() {
        use encode_protocol::TrackSelector;
        // On MP4 with a timecode/data stream (#0:1), mkvmerge skips the data
        // stream and numbers the two audio tracks as trackId 1 and trackId 2.
        let mp4 = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'clip.mp4':
  Duration: 00:02:00.00, start: 0.000000, bitrate: 8000 kb/s
  Stream #0:0(und): Video: h264 (High), yuv420p, 1920x1080, 7000 kb/s
  Stream #0:1(eng): Data: none (tmcd / 0x64636D74)
  Stream #0:2(eng): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s
  Stream #0:3(jpn): Audio: ac3 (ac-3 / 0x332D6361), 48000 Hz, 5.1(side), fltp, 384 kb/s
";

        // Audio ordinal 1 selects #0:3 (5.1 AC-3), skipping video (#0:0) and data (#0:1).
        let (resolved_source, resolved_index) =
            resolve_source_by(mp4, &TrackSelector::AudioOrdinal { index: 1 })
                .expect("audio-ordinal 1 resolves to #0:3");
        assert_eq!(resolved_index, 3);
        assert_eq!(resolved_source.channels, Some(6));
        assert_eq!(resolved_source.bitrate_bps, Some(384_000));
        assert_eq!(resolved_source.kind.as_deref(), Some("Audio"));

        // Audio ordinal 0 resolves to #0:2 even when stream 1 is Data.
        let (first_source, first_index) =
            resolve_source_by(mp4, &TrackSelector::AudioOrdinal { index: 0 })
                .expect("audio-ordinal 0 resolves to #0:2");
        assert_eq!(first_index, 2);
        assert_eq!(first_source.channels, Some(2));
        assert_eq!(first_source.bitrate_bps, Some(128_000));

        // Out-of-bounds audio ordinal returns a clear error.
        let err = resolve_source_by(mp4, &TrackSelector::AudioOrdinal { index: 2 }).unwrap_err();
        assert!(
            err.contains("out of bounds") && err.contains("2 audio stream(s)"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn audio_index_respects_ffmpeg_stream_order_on_mpegts() {
        use encode_protocol::TrackSelector;
        let ts = "\
Input #0, mpegts, from 'transport.ts':
  Duration: 00:10:00.00, start: 1.400000, bitrate: 12000 kb/s
  Program 1
    Stream #0:0[0x100]: Video: mpeg2video, yuv420p
    Stream #0:10[0x10a](eng): Audio: ac3, 48000 Hz, stereo, fltp, 192 kb/s
  Program 2
    Stream #0:1[0x101](jpn): Audio: aac, 48000 Hz, 5.1, fltp, 384 kb/s (default)
    Stream #0:11(ger): Subtitle: dvb_subtitle
";
        let (first, first_idx) =
            resolve_source_by(ts, &TrackSelector::AudioOrdinal { index: 0 }).unwrap();
        assert_eq!(first_idx, 1);
        assert_eq!(first.channels, Some(6));
        assert_eq!(first.bitrate_bps, Some(384_000));

        let (second, second_idx) =
            resolve_source_by(ts, &TrackSelector::AudioOrdinal { index: 1 }).unwrap();
        assert_eq!(second_idx, 10);
        assert_eq!(second.channels, Some(2));
        assert_eq!(second.bitrate_bps, Some(192_000));
    }

    #[test]
    fn mkv_bps_metadata_supplies_bitrate_when_stream_line_omits_it() {
        use encode_protocol::TrackSelector;
        let mkv = "\
Input #0, matroska,webm, from 'opus.mkv':
  Duration: 00:01:00.00, start: 0.000000, bitrate: 1500 kb/s
  Stream #0:0(eng): Audio: opus, 48000 Hz, stereo, fltp (default)
    Metadata:
      BPS             : 64000
      DURATION        : 00:01:00.000000000
  Stream #0:1(jpn): Audio: aac (LC), 48000 Hz, stereo, fltp
";
        let (opus, _) = resolve_source_by(mkv, &TrackSelector::AudioOrdinal { index: 0 }).unwrap();
        assert_eq!(opus.bitrate_bps, Some(64_000));
        assert_eq!(opus.channel_layout.as_deref(), Some("stereo"));

        let (aac, _) = resolve_source_by(mkv, &TrackSelector::AudioOrdinal { index: 1 }).unwrap();
        assert_eq!(aac.bitrate_bps, None);
    }

    #[test]
    fn mpegts_shared_programs_deduplicate_streams_and_zero_streams_surfaces_ffmpeg_error() {
        use encode_protocol::TrackSelector;
        let ts = "\
Input #0, mpegts, from 'multi.ts':
  Program 1
    Stream #0:1[0x101](eng): Audio: ac3, 48000 Hz, stereo, fltp, 192 kb/s
  Program 2
    Stream #0:1[0x101](eng): Audio: ac3, 48000 Hz, stereo, fltp, 192 kb/s
    Stream #0:2[0x102](jpn): Audio: aac, 48000 Hz, 5.1, fltp, 384 kb/s
";
        let (second, second_idx) =
            resolve_source_by(ts, &TrackSelector::AudioOrdinal { index: 1 }).unwrap();
        assert_eq!(second_idx, 2, "duplicate #0:1 across programs must not shift audio index 1");
        assert_eq!(second.channels, Some(6));

        let err = resolve_source_by(
            "Input error: No such file or directory\nAt least one output file must be specified\n",
            &TrackSelector::AudioOrdinal { index: 0 },
        )
        .unwrap_err();
        assert!(
            err.contains("No such file or directory"),
            "zero-stream probe error should surface ffmpeg stderr, got: {err}"
        );
    }

    #[test]
    fn tta_is_lossless_and_drain_handles_multibyte_tail() {
        assert!(super::is_lossless_codec("tta"));
        let mut opus = job(Some("libopus"));
        opus.source_channels = Some(6);
        opus.source_layout = Some("5.1(side)".to_owned());
        let args = opus.arguments();
        let af = value_of(&args, "-af")
            .and_then(OsStr::to_str)
            .expect("libopus should normalize 5.1(side) to 5.1");
        assert_eq!(af, "aformat=channel_layouts=5.1");
        assert!(
            value_of(&job(Some("tta")).arguments(), "-af").is_none(),
            "lossless tta should not inject channel-layout normalization"
        );

        let multi = "xééééé";
        assert_eq!(super::tail_utf8(multi, 5), "éé");
        assert_eq!(super::tail_utf8(multi, 4), "éé");
        assert_eq!(super::tail_utf8(multi, 3), "é");
    }

    #[test]
    fn aac_at_adds_audiotoolbox_sample_rate_filter() {
        let mut j = job(Some("aac_at"));
        j.source_channels = Some(2);
        j.source_layout = Some("stereo".to_owned());
        let args = j.arguments();
        let af = value_of(&args, "-af")
            .and_then(OsStr::to_str)
            .expect("aac_at should include -af");
        assert!(
            af.contains("sample_rates=48000|44100|"),
            "aac_at filter missing AudioToolbox sample rates: {af}"
        );
    }

    #[test]
    fn channels_in_handles_binaural_and_atmos_height_layouts() {
        assert_eq!(super::channels_in("binaural"), Some(2));
        assert_eq!(super::channels_in("3.1.2"), Some(6));
        assert_eq!(super::channels_in("5.1.2(side)"), Some(8));
        assert_eq!(super::channels_in("5.1.4"), Some(10));
        assert_eq!(super::channels_in("7.1.4"), Some(12));
        assert_eq!(super::channels_in("9.1.6"), Some(16));
        assert_eq!(super::channels_in("0.0"), None);
    }

    #[test]
    fn mpeg_ps_stream_identity_resolves_regardless_of_ordinal_and_rejects_errors() {
        use encode_protocol::TrackSelector;

        let parsed_with_lang =
            super::parse_stream_line("  Stream #0:1[0x101](eng): Audio: ac3, 48000 Hz, stereo");
        assert_eq!(
            parsed_with_lang.as_ref().and_then(|p| p.stream_id),
            Some(0x101)
        );
        let parsed_without_hex =
            super::parse_stream_line("  Stream #0:0(eng): Audio: opus, 48000 Hz, stereo");
        assert_eq!(parsed_without_hex.as_ref().and_then(|p| p.stream_id), None);

        // `two.vob`: mkvmerge reports AC-3 (0xbd/0x80) as trackId 0 and MP2 (0xc0) as trackId 1,
        // while ffmpeg lists packet-discovery order #0:0[0x1c0] MP2 then #0:1[0x80] AC-3.
        let vob = "\
Input #0, mpeg, from 'two.vob':
  Duration: 00:00:01.00, start: 0.500000, bitrate: 600 kb/s
  Stream #0:0[0x1c0]: Audio: mp2, 48000 Hz, mono, s16p, 192 kb/s
  Stream #0:1[0x80]: Audio: ac3, 48000 Hz, stereo, fltp, 384 kb/s
";
        let ac3_id = TrackSelector::MpegPs {
            stream_id: 0xbd,
            sub_stream_id: Some(0x80),
        };
        let (ac3_src, ac3_idx) =
            super::resolve_source_by(vob, &ac3_id).expect("AC-3 by identity");
        assert_eq!(ac3_idx, 1);
        assert_eq!(ac3_src.channels, Some(2));
        assert_eq!(ac3_src.bitrate_bps, Some(384_000));

        let mp2_id = TrackSelector::MpegPs {
            stream_id: 0xc0,
            sub_stream_id: None,
        };
        let (mp2_src, mp2_idx) =
            super::resolve_source_by(vob, &mp2_id).expect("MP2 by identity");
        assert_eq!(mp2_idx, 0);
        assert_eq!(mp2_src.channels, Some(1));
        assert_eq!(mp2_src.bitrate_bps, Some(192_000));

        // 0xbd without subStreamId refuses clearly.
        let err = super::resolve_source_by(
            vob,
            &TrackSelector::MpegPs {
                stream_id: 0xbd,
                sub_stream_id: None,
            },
        )
        .unwrap_err();
        assert!(err.contains("subStreamId"), "{err}");

        // Nonexistent ID refuses rather than falling back to positional ordinal.
        let missing = super::resolve_source_by(
            vob,
            &TrackSelector::MpegPs {
                stream_id: 0xbd,
                sub_stream_id: Some(0x85),
            },
        )
        .unwrap_err();
        assert!(missing.contains("0x85"), "{missing}");

        // Private Stream 1 [0xc0] must NOT collide with MPEG-1/2 audio PES 0xc0 (which is [0x1c0]).
        let private_c0 = "\
Input #0, mpeg, from 'priv.vob':
  Duration: 00:00:01.00, bitrate: 600 kb/s
  Stream #0:0[0xc0]: Audio: eac3, 48000 Hz, stereo, fltp, 384 kb/s
";
        let no_collision = super::resolve_source_by(private_c0, &mp2_id).unwrap_err();
        assert!(no_collision.contains("0x1c0"), "{no_collision}");

        // Duplicate matching IDs refuse as ambiguous.
        let dup = "\
Input #0, mpeg, from 'dup.vob':
  Duration: 00:00:01.00, bitrate: 600 kb/s
  Stream #0:0[0x80]: Audio: ac3, 48000 Hz, stereo, fltp, 384 kb/s
  Stream #0:1[0x80]: Audio: ac3, 48000 Hz, stereo, fltp, 384 kb/s
";
        let ambiguous = super::resolve_source_by(dup, &ac3_id).unwrap_err();
        assert!(ambiguous.contains("ambiguous"), "{ambiguous}");
    }

    #[test]
    fn mpeg_ts_stream_identity_resolves_pid_and_disambiguates_coupled_streams() {
        use encode_protocol::TrackSelector;

        // mkvmerge drops unsupported Opus PID 0x100, reporting AC-3 PID 0x101 as audio ordinal 0.
        let ts = "\
Input #0, mpegts, from 'opus_ac3.ts':
  Duration: 00:00:01.00, start: 1.400000, bitrate: 300 kb/s
  Program 1
    Stream #0:0[0x100]: Audio: opus (Opus / 0x7375704F), 48000 Hz, mono, fltp
    Stream #0:1[0x101]: Audio: ac3 (AC-3 / 0x332D4341), 44100 Hz, mono, fltp, 96 kb/s
";
        let ac3_pid = TrackSelector::MpegTs {
            stream_id: 0x101,
            codec: None,
        };
        let (src, idx) = super::resolve_source_by(ts, &ac3_pid).expect("AC-3 by PID");
        assert_eq!(idx, 1, "must pick #0:1[0x101] rather than ordinal 0 (#0:0)");
        assert_eq!(src.bitrate_bps, Some(96_000));

        // Coupled Blu-ray TrueHD + AC-3 on shared PID 0x1100 disambiguate via normalized codec.
        let bluray = "\
Input #0, mpegts, from 'bluray.m2ts':
  Duration: 00:00:01.00, bitrate: 2000 kb/s
  Program 1
    Stream #0:1[0x1100](eng): Audio: truehd (Dolby TrueHD), 48000 Hz, 7.1, s32p
    Stream #0:2[0x1100](eng): Audio: ac3, 48000 Hz, 5.1(side), fltp, 640 kb/s
";
        let (thd_src, thd_idx) = super::resolve_source_by(
            bluray,
            &TrackSelector::MpegTs {
                stream_id: 0x1100,
                codec: Some("truehd".to_owned()),
            },
        )
        .expect("TrueHD by PID+codec");
        assert_eq!(thd_idx, 1);
        assert_eq!(thd_src.channels, Some(8));

        let (core_src, core_idx) = super::resolve_source_by(
            bluray,
            &TrackSelector::MpegTs {
                stream_id: 0x1100,
                codec: Some("ac3".to_owned()),
            },
        )
        .expect("AC-3 core by PID+codec");
        assert_eq!(core_idx, 2);
        assert_eq!(core_src.channels, Some(6));
        assert_eq!(core_src.bitrate_bps, Some(640_000));

        // Shared PID without codec or missing PID refuses without fallback.
        let ambig = super::resolve_source_by(
            bluray,
            &TrackSelector::MpegTs {
                stream_id: 0x1100,
                codec: None,
            },
        )
        .unwrap_err();
        assert!(ambig.contains("ambiguous"), "{ambig}");

        let missing = super::resolve_source_by(
            ts,
            &TrackSelector::MpegTs {
                stream_id: 0x999,
                codec: None,
            },
        )
        .unwrap_err();
        assert!(missing.contains("0x999"), "{missing}");

        // A requested codec must match even when FFmpeg sees only one stream on that PID.
        let mismatch = super::resolve_source_by(
            ts,
            &TrackSelector::MpegTs {
                stream_id: 0x101,
                codec: Some("truehd".to_owned()),
            },
        )
        .unwrap_err();
        assert!(
            mismatch.contains("0x101") && mismatch.contains("truehd"),
            "{mismatch}"
        );

        let (matched_with_codec, matched_idx) = super::resolve_source_by(
            ts,
            &TrackSelector::MpegTs {
                stream_id: 0x101,
                codec: Some("ac3".to_owned()),
            },
        )
        .expect("AC-3 by PID+codec on single-stream PID");
        assert_eq!(matched_idx, 1);
        assert_eq!(matched_with_codec.bitrate_bps, Some(96_000));
    }
}

#[cfg(test)]
mod proptests {
    use std::ffi::OsStr;
    use std::io::BufReader;
    use std::path::PathBuf;

    use proptest::prelude::*;

    use super::{
        EncoderInfo, Job, JobMode, out_time_of, percent_from, read_line_lossy, resolve_source_by,
        tail_utf8,
    };

    fn ts_stream_fixture(dup_id0: bool, target_layout: &str, bitrate: u32, target_idx: usize) -> String {
        let mut out = String::from("Input #0, mpegts, from 'in.ts':\r\n  Duration: 00:01:00.00, bitrate: 1000 kb/s\r\n  Program 1\r\n    Stream #0:0[0x100]: Video: h264, 1920x1080\r\n    Stream #0:1[0x101](eng): Audio: aac, 48000 Hz, stereo, fltp, 128 kb/s\r\n");
        if dup_id0 {
            out.push_str("  Program 2\r\n    Stream #0:1[0x101](eng): Audio: aac, 48000 Hz, stereo, fltp, 128 kb/s\r\n");
        }
        out.push_str(&format!(
            "    Stream #0:2[0x102](jpn): Audio: eac3, 48000 Hz, {target_layout}, fltp, {bitrate} kb/s\r\n"
        ));
        let _ = target_idx;
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::default())]

        #[test]
        fn resolve_source_in_handles_mpegts_duplicates_and_arbitrary_text(
            dup in any::<bool>(),
            layout in prop_oneof![
                Just("mono"),
                Just("stereo"),
                Just("4.0"),
                Just("5.1(side)"),
                Just("6.1"),
                Just("5.1.2"),
                Just("7.1.4"),
                Just("binaural"),
            ],
            kb in 64u32..1536,
            arbitrary in ".*",
        ) {
            let txt = ts_stream_fixture(dup, layout, kb, 1);
            let (src, idx) = resolve_source_by(
                &txt,
                &encode_protocol::TrackSelector::AudioOrdinal { index: 1 },
            )
            .expect("resolve audio ordinal 1");
            prop_assert_eq!(idx, 2);
            prop_assert_eq!(src.bitrate_bps, Some(u64::from(kb) * 1000));
            prop_assert!(src.channels.is_some());

            let _ = resolve_source_by(
                &arbitrary,
                &encode_protocol::TrackSelector::AudioOrdinal { index: 0 },
            );
        }

        #[test]
        fn job_arguments_preserve_safety_across_codecs_and_layouts(
            codec in prop_oneof![
                Just(Some("libopus")),
                Just(Some("aac_at")),
                Just(Some("aac")),
                Just(Some("flac")),
                Just(Some("alac")),
                Just(Some("tta")),
                Just(None),
            ],
            layout in prop_oneof![
                Just(vec![]),
                Just(vec!["mono".to_owned()]),
                Just(vec!["stereo".to_owned()]),
                Just(vec!["4.0".to_owned()]),
                Just(vec!["5.1(side)".to_owned()]),
                Just(vec!["6.1".to_owned()]),
                Just(vec!["5.1.2".to_owned()]),
            ],
            source_layout in prop_oneof![
                Just(None),
                Just(Some("mono")),
                Just(Some("stereo")),
                Just(Some("5.1(side)")),
                Just(Some("7.1(wide)")),
            ],
            bitrate in prop_oneof![Just(None), Just(Some("128k")), Just(Some("640k"))],
        ) {
            let encoder = EncoderInfo {
                layouts: layout.clone(),
                sample_rates: Vec::new(),
                sample_formats: Vec::new(),
            };
            let mode = match codec {
                None => JobMode::Copy,
                Some(name) => {
                    let rate_mode = encode_protocol::classify_rate_mode(name, false);
                    let parsed_br = bitrate.map(|b| encode_protocol::Bitrate::parse(b).unwrap());
                    match JobMode::transcode(
                        encode_protocol::CodecName::parse(name).unwrap(),
                        rate_mode,
                        encoder,
                        parsed_br,
                        encode_protocol::ChannelPlan::Keep,
                    ) {
                        Ok(mode) => mode,
                        Err(_) => {
                            prop_assert!(
                                parsed_br.is_some()
                                    && rate_mode != encode_protocol::RateMode::VariableBitrate
                            );
                            return Ok(());
                        }
                    }
                }
            };
            let job = Job {
                source: PathBuf::from("/tmp/in.mkv"),
                source_channels: source_layout.and_then(super::channels_in),
                source_layout: source_layout.map(str::to_owned),
                source_sample_format: None,
                source_bits_per_sample: None,
                source_sample_rate_hz: None,
                source_lossless: None,
                track: 1,
                output: PathBuf::from("/tmp/out.mka"),
                mode,
                duration_ms: std::num::NonZeroU64::new(10_000),
                output_ts_offset_us: None,
            };
            let Ok(plan) = job.plan() else {
                return Ok(());
            };
            let args = plan.arguments();
            prop_assert!(args.windows(2).any(|w| w[0] == "-map_metadata:g" && w[1] == "-1"));
            let af = args
                .windows(2)
                .find(|w| w[0] == "-af")
                .and_then(|w| w[1].to_str());

            if layout.is_empty()
                && codec.is_some_and(|c| {
                    super::is_lossless_codec(c)
                        && encode_protocol::implicit_encoder_layouts(c).is_empty()
                })
            {
                prop_assert!(af.is_none(), "lossless with empty layouts should skip -af: {af:?}");
            }
            if codec == Some("aac_at") {
                prop_assert!(af.is_some_and(|v| v.contains("sample_rates=48000|44100|")));
            }
            if matches!(
                &job.mode,
                JobMode::Transcode(spec)
                    if spec.rate_mode() == encode_protocol::RateMode::VariableBitrate
                        && spec.bitrate().is_some()
            ) {
                prop_assert!(args.iter().any(|a| a == OsStr::new("-b:a")));
            } else {
                prop_assert!(!args.iter().any(|a| a == OsStr::new("-b:a")));
            }
        }

        #[test]
        fn validated_arguments_never_silently_folds_speakers_and_matches_feasible_plans(
            codec in prop_oneof![
                Just("libmp3lame"),
                Just("ac3"),
                Just("eac3"),
                Just("aac_at"),
                Just("libopus"),
                Just("aac"),
                Just("flac"),
                Just("alac"),
                Just("alac_at"),
            ],
            declared_layouts in prop_oneof![
                Just(vec![]),
                Just(vec!["mono".to_owned()]),
                Just(vec!["mono".to_owned(), "stereo".to_owned()]),
                Just(vec!["mono".to_owned(), "stereo".to_owned(), "5.1(side)".to_owned()]),
                Just(vec!["mono".to_owned(), "stereo".to_owned(), "5.1".to_owned(), "5.1(side)".to_owned()]),
                Just(vec!["mono".to_owned(), "stereo".to_owned(), "3.0".to_owned(), "5.1(side)".to_owned(), "7.1(wide)".to_owned()]),
            ],
            (source_channels, source_layout) in prop_oneof![
                Just((1u16, Some("mono"))),
                Just((2u16, Some("stereo"))),
                Just((3u16, Some("3.0"))),
                Just((4u16, Some("quad"))),
                Just((5u16, Some("5.0"))),
                Just((6u16, Some("5.1"))),
                Just((6u16, Some("5.1(side)"))),
                Just((7u16, Some("6.1"))),
                Just((7u16, Some("6.1(back)"))),
                Just((8u16, Some("7.1"))),
                Just((8u16, Some("7.1(wide)"))),
                Just((8u16, Some("7.1(wide-side)"))),
                Just((10u16, Some("5.1.4"))),
                Just((8u16, None)),
            ],
            source_sample_format in prop_oneof![
                Just(None),
                Just(Some(encode_protocol::SampleFormat::S16)),
                Just(Some(encode_protocol::SampleFormat::S32)),
                Just(Some(encode_protocol::SampleFormat::Fltp)),
            ],
            source_bits_per_sample in prop_oneof![Just(None), Just(Some(24u8))],
        ) {
            let encoder = EncoderInfo {
                layouts: declared_layouts.clone(),
                sample_rates: Vec::new(),
                sample_formats: Vec::new(),
            };
            let rate_mode = encode_protocol::classify_rate_mode(codec, false);
            let source_fmt = encode_protocol::SourceFormat {
                channels: Some(source_channels),
                layout: source_layout,
                sample_format: source_sample_format,
                bits_per_sample: source_bits_per_sample,
                sample_rate_hz: None,
                source_lossless: None,
            };
            let feasible = encode_protocol::feasible_channel_plans(
                codec,
                rate_mode,
                Some(&encoder),
                &source_fmt,
            );
            let candidates = [
                encode_protocol::ChannelPlan::Keep,
                encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Surround51),
                encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Stereo),
                encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Mono),
            ];
            for target_channels in candidates {
                let job = Job {
                    source: PathBuf::from("/tmp/in.mkv"),
                    source_channels: Some(source_channels),
                    source_layout: source_layout.map(str::to_owned),
                    source_sample_format,
                    source_bits_per_sample,
                    source_sample_rate_hz: None,
                    source_lossless: None,
                    track: 1,
                    output: PathBuf::from("/tmp/out.mka"),
                    mode: JobMode::transcode(
                        encode_protocol::CodecName::parse(codec).unwrap(),
                        rate_mode,
                        encoder.clone(),
                        None,
                        target_channels,
                    )
                    .unwrap(),
                    duration_ms: std::num::NonZeroU64::new(10_000),
                    output_ts_offset_us: None,
                };
                let planned = job.plan();
                prop_assert_eq!(
                    planned.is_ok(),
                    feasible.contains(&target_channels),
                    "feasible_channel_plans disagreed with Job::plan() for codec={}, plan={:?}, source={:?}",
                    codec,
                    target_channels,
                    source_fmt
                );
                if let Ok(plan) = planned {
                    let args = plan.arguments();
                    let expected = target_channels.channels().unwrap_or(source_channels);
                    if let Some(af) = args
                        .windows(2)
                        .find(|w| w[0] == "-af")
                        .and_then(|w| w[1].to_str())
                    {
                        for part in af.split(',') {
                            if let Some(rest) = part.strip_prefix("aformat=") {
                                for opt in rest.split(':') {
                                    if let Some(layouts) = opt.strip_prefix("channel_layouts=") {
                                        for layout in layouts.split('|') {
                                            if target_channels == encode_protocol::ChannelPlan::Keep
                                                && let Some(src_name) = source_layout
                                            {
                                                let src_l = encode_protocol::ChannelLayout::parse(src_name);
                                                let dst_l = encode_protocol::ChannelLayout::parse(layout);
                                                prop_assert!(
                                                    src_l.is_speaker_equivalent(&dst_l),
                                                    "aformat folded speakers {src_name} -> {layout} for codec={codec}, af={af}"
                                                );
                                            }
                                            prop_assert_eq!(
                                                super::channels_in(layout),
                                                Some(expected),
                                                "aformat layout {} changed channel count for codec={}, af={}",
                                                layout,
                                                codec,
                                                af
                                            );
                                        }
                                    }
                                }
                            } else if let Some(rest) = part.strip_prefix("aresample=ochl=") {
                                let ochl = rest.split(':').next().unwrap_or(rest);
                                prop_assert_eq!(
                                    target_channels.channels(),
                                    Some(expected),
                                    "aresample ran without explicit target_channels: af={}",
                                    af
                                );
                                prop_assert_eq!(
                                    super::channels_in(ochl),
                                    Some(expected),
                                    "aresample target {} did not match expected={}",
                                    ochl,
                                    expected
                                );
                            }
                        }
                    }
                }
            }
        }

        #[test]
        fn read_line_lossy_and_tail_utf8_never_panic_on_arbitrary_bytes(
            raw in prop::collection::vec(any::<u8>(), 0..=256),
            cap in 0usize..64,
            s in ".*",
        ) {
            let mut reader = BufReader::new(raw.as_slice());
            let mut buf = Vec::new();
            let cap_line = cap.max(1);
            while let Some(line) = read_line_lossy(&mut reader, &mut buf, cap_line).expect("in-memory read") {
                prop_assert!(std::str::from_utf8(line.as_bytes()).is_ok());
                // Each invalid byte expands to U+FFFD (3 UTF-8 bytes).
                prop_assert!(line.chars().count() <= cap_line);
                prop_assert!(line.len() <= cap_line * 3);
            }
            let tail = tail_utf8(&s, cap);
            prop_assert!(tail.len() <= s.len());
            prop_assert!(s.ends_with(tail));
        }

        #[test]
        fn out_time_and_percent_never_overflow(
            us in any::<u64>(),
            dur in any::<u64>(),
            raw in ".*",
        ) {
            prop_assert!(percent_from(us, dur) <= 100);
            let _ = out_time_of(&raw);
        }
    }
}
