use crate::command::Request;

use super::surface::{SurfaceBinding, find_surface_action, surface_keys_row, surface_plain};
use super::{App, Mode, Row};

/// Availability and failure state of the audio encoder sidecar (`mtx-encode`).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Encoders {
    #[default]
    Unasked,
    Starting,
    Missing(Vec<String>),
    Unstartable(String),
    Incompatible(String),
    NoFfmpeg,
    Lost(String),
    Ready(Vec<Encoder>),
}

impl Encoders {
    pub fn ready(&self) -> Option<&[Encoder]> {
        match self {
            Self::Ready(encoders) if !encoders.is_empty() => Some(encoders),
            _ => None,
        }
    }

    /// Diagnostic message explaining why encoding is unavailable, or `None` when ready.
    pub fn why(&self) -> Option<String> {
        match self {
            Self::Ready(encoders) if !encoders.is_empty() => None,
            Self::Ready(_) => Some("ffmpeg reports no audio encoders".to_owned()),
            Self::Unasked => Some("the encoder has not been asked yet".to_owned()),
            Self::Starting => Some("starting the encoder sidecar\u{2026}".to_owned()),
            Self::NoFfmpeg => {
                Some("no ffmpeg on this machine — install it to re-encode".to_owned())
            }
            Self::Unstartable(why) => Some(format!("the encoder sidecar would not start: {why}")),
            Self::Lost(why) => Some(format!("the encoder sidecar is no longer running: {why}")),
            Self::Incompatible(why) => Some(format!("re-encoding disabled: {why}")),
            Self::Missing(looked) => Some(format!(
                "mtx-encode is not built — run `cargo build` at the repository root (looked in {})",
                looked.join(", ")
            )),
        }
    }
}

/// An encode that has been asked for and has not landed yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub track: String,
    pub output: String,
    pub in_fallback_dir: bool,
}

/// Active re-encode job paired with its live progress and pace.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) enum ActiveEncode {
    #[default]
    Idle,
    Running {
        pending: Pending,
        progress: super::RunProgress,
    },
}

/// Current encoder sidecar progress and pacing state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Idle,
    Running(super::RunProgress),
}

impl Encoding {
    pub fn running(self) -> bool {
        matches!(self, Self::Running(_))
    }

    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Running(progress) => progress.percent,
            Self::Idle => None,
        }
    }

    pub fn remaining(self) -> Option<std::time::Duration> {
        match self {
            Self::Running(progress) => progress.remaining(),
            Self::Idle => None,
        }
    }

    /// Updates progress while preserving the run's start timestamp in `Pace`.
    pub fn at(self, percent: Option<u8>) -> Self {
        Self::Running(match self {
            Self::Running(progress) => progress.at(percent),
            Self::Idle => super::RunProgress::started(percent),
        })
    }
}

/// Bitrate behavior class for an [`Encoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderRateMode {
    Copy,
    Lossless,
    VariableBitrate,
}

/// One audio encoder reported by the sidecar, or stream copy.
#[derive(Debug, Clone, PartialEq)]
pub enum Encoder {
    Copy {
        description: String,
    },
    Codec {
        name: encode_protocol::CodecName,
        description: String,
        common: bool,
        rate_mode: encode_protocol::RateMode,
        capabilities: Option<encode_protocol::EncoderCapabilities>,
    },
}

impl Encoder {
    pub fn copy(description: impl Into<String>) -> Self {
        Self::Copy {
            description: description.into(),
        }
    }

    pub fn codec(
        name: impl AsRef<str>,
        description: impl Into<String>,
        common: bool,
        listed_lossless: bool,
        capabilities: Option<encode_protocol::EncoderCapabilities>,
    ) -> Self {
        let name = encode_protocol::CodecName::parse(name.as_ref())
            .expect("encoder name must be a valid CodecName");
        let rate_mode = encode_protocol::classify_rate_mode(name.as_str(), listed_lossless);
        Self::Codec {
            name,
            description: description.into(),
            common,
            rate_mode,
            capabilities,
        }
    }

    pub fn from_wire(reported: encode_protocol::Encoder) -> Option<Self> {
        let name = encode_protocol::CodecName::parse(&reported.name).ok()?;
        let rate_mode = encode_protocol::classify_rate_mode(name.as_str(), reported.lossless);
        Some(Self::Codec {
            name,
            description: reported.description,
            common: reported.common,
            rate_mode,
            capabilities: reported.capabilities,
        })
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Copy { .. } => None,
            Self::Codec { name, .. } => Some(name.as_str()),
        }
    }

    pub fn codec_name(&self) -> Option<&encode_protocol::CodecName> {
        match self {
            Self::Copy { .. } => None,
            Self::Codec { name, .. } => Some(name),
        }
    }

    pub fn description(&self) -> &str {
        match self {
            Self::Copy { description } | Self::Codec { description, .. } => description,
        }
    }

    pub fn is_common(&self) -> bool {
        match self {
            Self::Copy { .. } => true,
            Self::Codec { common, .. } => *common,
        }
    }

    pub fn is_copy(&self) -> bool {
        matches!(self, Self::Copy { .. })
    }

    pub fn capabilities(&self) -> Option<&encode_protocol::EncoderCapabilities> {
        match self {
            Self::Copy { .. } => None,
            Self::Codec { capabilities, .. } => capabilities.as_ref(),
        }
    }

    pub fn rate_mode(&self) -> EncoderRateMode {
        match self {
            Self::Copy { .. } => EncoderRateMode::Copy,
            Self::Codec { rate_mode, .. } => match rate_mode {
                encode_protocol::RateMode::Lossless => EncoderRateMode::Lossless,
                encode_protocol::RateMode::VariableBitrate => EncoderRateMode::VariableBitrate,
            },
        }
    }
}

fn encoder_audio_codec(name: &str) -> Option<crate::model::AudioCodec> {
    use crate::model::AudioCodec;
    if name.starts_with("pcm_") {
        return Some(AudioCodec::Pcm);
    }
    match name {
        "libopus" | "opus" => Some(AudioCodec::Opus),
        "flac" => Some(AudioCodec::Flac),
        "aac" | "aac_at" | "libfdk_aac" => Some(AudioCodec::Aac),
        "libmp3lame" | "mp3" => Some(AudioCodec::Mp3),
        "alac" | "alac_at" => Some(AudioCodec::Alac),
        "ac3" | "ac3_fixed" => Some(AudioCodec::Ac3),
        "eac3" => Some(AudioCodec::Eac3),
        "libvorbis" | "vorbis" => Some(AudioCodec::Vorbis),
        "dca" => Some(AudioCodec::Dts),
        "truehd" => Some(AudioCodec::TrueHd),
        _ => None,
    }
}

/// Channel count, layout, sample format, raw bit depth, sample rate, and bitrate of the source audio stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
    pub layout: Option<String>,
    pub sample_format: Option<encode_protocol::SampleFormat>,
    pub bits_per_sample: Option<u8>,
    pub sample_rate_hz: Option<u32>,
    pub lossless: Option<bool>,
}

impl Source {
    pub fn as_protocol_format(&self) -> encode_protocol::SourceFormat<'_> {
        encode_protocol::SourceFormat {
            channels: self.channels,
            layout: self.layout.as_deref(),
            sample_format: self.sample_format,
            bits_per_sample: self.bits_per_sample,
            sample_rate_hz: self.sample_rate_hz,
            source_lossless: self.lossless,
        }
    }

    pub fn ladder_for(
        &self,
        max_kbps: Option<u32>,
        channels: Option<u16>,
        cap_to_source: bool,
    ) -> Vec<u32> {
        const PER_CHANNEL: [u32; 6] = [32, 48, 64, 80, 96, 128];
        const AGNOSTIC: [u32; 6] = [64, 96, 128, 160, 192, 256];

        let mut values: Vec<u32> = match channels {
            Some(ch) => {
                let count = u32::from(ch.max(1));
                PER_CHANNEL.iter().map(|each| each * count).collect()
            }
            None => AGNOSTIC.to_vec(),
        };

        let source_cap = (cap_to_source && self.lossless != Some(true))
            .then_some(self.bitrate_bps)
            .flatten()
            .filter(|bits| *bits > 0)
            .map(|bits| u32::try_from(bits / 1000).unwrap_or(u32::MAX));
        let cap = match (source_cap, max_kbps) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        if let Some(cap) = cap {
            let kept: Vec<u32> = values
                .iter()
                .copied()
                .filter(|value| *value <= cap)
                .collect();
            values = if kept.is_empty() {
                vec![values[0]]
            } else {
                kept
            };
        }

        values
    }

    /// Bitrate ladder in kbps scaled by channel count (or channel-agnostic when unknown).
    pub fn ladder(&self) -> Vec<u32> {
        self.ladder_for(None, self.channels, self.lossless != Some(true))
    }

    pub fn default_rung_for(
        &self,
        max_kbps: Option<u32>,
        channels: Option<u16>,
        cap_to_source: bool,
    ) -> usize {
        let wanted = match channels {
            Some(ch) => 64 * u32::from(ch.max(1)),
            None => 128,
        };
        let ladder = self.ladder_for(max_kbps, channels, cap_to_source);

        ladder
            .iter()
            .position(|value| *value == wanted)
            .unwrap_or(ladder.len().saturating_sub(1))
    }

    /// Default ladder index (64 kbps per channel when known, or 128 kbps when unknown).
    pub fn default_rung(&self) -> usize {
        self.default_rung_for(None, self.channels, self.lossless != Some(true))
    }
}

/// Resolution of channel planning for the currently selected encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectedPlan {
    Copy,
    Plan(encode_protocol::ChannelPlan),
    Unavailable,
}

/// Alert rendered beneath the re-encode summary line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeAlert {
    Warning(String),
    Note(String),
}

impl EncodeAlert {
    pub fn text(&self) -> &str {
        match self {
            Self::Warning(text) | Self::Note(text) => text,
        }
    }
}

/// Which column inside the re-encode dialog currently holds keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodePanel {
    Codec,
    Bitrate,
    Channels,
}

/// State of the re-encode settings dialog for a single audio track.
#[derive(Debug, Clone, PartialEq)]
pub struct Encode {
    pub(super) track: String,
    pub(super) subject: String,
    pub(super) every: Vec<Encoder>,
    pub(super) all: bool,
    pub(super) at: usize,
    pub(super) panel: EncodePanel,
    pub(super) source: Source,
    pub(super) source_codec: Option<crate::model::AudioCodec>,
    pub(super) source_quality: crate::model::AudioQuality,
    pub(super) bitrate_touched: bool,
    pub(super) downmix: encode_protocol::ChannelPlan,
    pub(super) bitrates: Vec<u32>,
    pub(super) bitrate_at: usize,
}

fn format_sample_rate_khz(hz: u32) -> String {
    if hz.is_multiple_of(1000) {
        format!("{} kHz", hz / 1000)
    } else if hz.is_multiple_of(100) {
        format!("{}.{} kHz", hz / 1000, (hz % 1000) / 100)
    } else {
        format!("{hz} Hz")
    }
}

fn channel_count_label(channels: u16) -> String {
    match channels {
        1 => "mono".to_owned(),
        n => format!("{n} ch"),
    }
}

pub fn per_channel_kbps(kbps: u32, channels: u16) -> u64 {
    let ch = u64::from(channels.max(1));
    (u64::from(kbps) + ch / 2) / ch
}

fn bitrate_with_per_channel(kbps: u32, channels: u16) -> String {
    if channels <= 1 {
        format!("{kbps}k")
    } else {
        format!("{kbps}k ({}k/ch)", per_channel_kbps(kbps, channels))
    }
}

impl Encode {
    pub fn track(&self) -> &str {
        &self.track
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn choices(&self) -> Vec<&Encoder> {
        self.every
            .iter()
            .filter(|choice| self.all || choice.is_common())
            .collect()
    }

    pub fn has_more(&self) -> bool {
        self.every.iter().any(|choice| !choice.is_common())
    }

    pub fn showing_all(&self) -> bool {
        self.all
    }

    pub fn needs_detailed_capabilities(&self) -> bool {
        self.every
            .iter()
            .any(|choice| matches!(choice, Encoder::Codec { capabilities: None, .. }))
    }

    fn effective_sample_rate_for(&self, name: &str) -> Option<u32> {
        let src = self.source.sample_rate_hz?;
        let choice = self.every.iter().find(|c| c.name() == Some(name));
        let target = choice
            .and_then(Encoder::capabilities)
            .and_then(|caps| encode_protocol::resample_target(src, &caps.sample_rates))
            .map(|info| info.target_hz);
        Some(target.unwrap_or(src))
    }

    fn source_format(&self) -> encode_protocol::SourceFormat<'_> {
        let source_lossless = self.source.lossless.or(match self.source_quality {
            crate::model::AudioQuality::Lossless => Some(true),
            crate::model::AudioQuality::Lossy => Some(false),
            crate::model::AudioQuality::Unknown => None,
        });
        encode_protocol::SourceFormat {
            source_lossless,
            ..self.source.as_protocol_format()
        }
    }

    fn caps_to_source(&self, codec: &str) -> bool {
        self.source_quality == crate::model::AudioQuality::Lossy
            && self.source.lossless != Some(true)
            && self.is_current_codec(Some(codec))
    }

    /// Valid explicit downmix options for this source: `Keep` preserves source
    /// channels; adds `5.1` (when `> 6` ch), `stereo` (when `> 2` ch), and `mono` (when `> 1` ch).
    /// When the source channel count is unknown, only `Keep` is offered.
    pub fn channel_options(&self) -> Vec<encode_protocol::ChannelPlan> {
        let mut opts = vec![encode_protocol::ChannelPlan::Keep];
        let Some(src) = self.source.channels else {
            return opts;
        };
        for target in encode_protocol::DownmixTarget::ALL_DESCENDING {
            if src > target.channels() {
                opts.push(encode_protocol::ChannelPlan::Downmix(target));
            }
        }
        opts
    }

    fn feasible_plans_for(&self, choice: &Encoder) -> Vec<encode_protocol::ChannelPlan> {
        let Encoder::Codec {
            name,
            rate_mode,
            capabilities,
            ..
        } = choice
        else {
            return Vec::new();
        };
        encode_protocol::feasible_channel_plans(
            name.as_str(),
            *rate_mode,
            capabilities.as_ref(),
            &self.source_format(),
        )
    }

    fn incompatibility_reason_for(&self, choice: &Encoder) -> Option<String> {
        let Encoder::Codec {
            name,
            rate_mode,
            capabilities,
            ..
        } = choice
        else {
            return None;
        };
        let err = encode_protocol::check_channel_plan(
            name.as_str(),
            *rate_mode,
            capabilities.as_ref(),
            &self.source_format(),
            encode_protocol::ChannelPlan::Keep,
        )
        .err()?;
        Some(err.split("; ").next().unwrap_or(&err).to_owned())
    }

    /// Channel options valid for the currently selected encoder, or empty for stream copy / unavailable.
    pub fn active_channel_options(&self) -> Vec<encode_protocol::ChannelPlan> {
        let Some(choice) = self.choices().get(self.at).copied() else {
            return Vec::new();
        };
        self.feasible_plans_for(choice)
    }

    pub fn has_downmix(&self) -> bool {
        self.active_channel_options().len() > 1
    }

    pub fn channel_at(&self) -> usize {
        let SelectedPlan::Plan(current) = self.selected_plan() else {
            return 0;
        };
        self.active_channel_options()
            .iter()
            .position(|opt| *opt == current)
            .unwrap_or(0)
    }

    pub fn panel(&self) -> EncodePanel {
        self.panel
    }

    pub fn enabled_panels(&self) -> Vec<EncodePanel> {
        let mut panels = vec![EncodePanel::Codec];
        if self.takes_bitrate() {
            panels.push(EncodePanel::Bitrate);
        }
        if self.has_downmix() {
            panels.push(EncodePanel::Channels);
        }
        panels
    }

    fn clamp_panel(&mut self) {
        if !self.enabled_panels().contains(&self.panel) {
            self.panel = EncodePanel::Codec;
        }
    }

    fn move_panel(&mut self, right: bool) {
        let panels = self.enabled_panels();
        let Some(at) = panels.iter().position(|p| *p == self.panel) else {
            self.panel = EncodePanel::Codec;
            return;
        };
        let next = if right {
            (at + 1).min(panels.len().saturating_sub(1))
        } else {
            at.saturating_sub(1)
        };
        self.panel = panels[next];
    }

    fn cycle_panel(&mut self, forward: bool) {
        let panels = self.enabled_panels();
        if panels.len() <= 1 {
            return;
        }
        let Some(at) = panels.iter().position(|p| *p == self.panel) else {
            self.panel = panels[0];
            return;
        };
        let next = if forward {
            (at + 1) % panels.len()
        } else {
            (at + panels.len() - 1) % panels.len()
        };
        self.panel = panels[next];
    }

    /// Channel plan resolution for the currently selected encoder.
    pub fn selected_plan(&self) -> SelectedPlan {
        let Some(choice) = self.choices().get(self.at).copied() else {
            return SelectedPlan::Unavailable;
        };
        if choice.is_copy() {
            return SelectedPlan::Copy;
        }
        let opts = self.feasible_plans_for(choice);
        if opts.is_empty() {
            return SelectedPlan::Unavailable;
        }
        let chosen = match self.downmix {
            encode_protocol::ChannelPlan::Keep => {
                if opts.contains(&encode_protocol::ChannelPlan::Keep) {
                    encode_protocol::ChannelPlan::Keep
                } else {
                    opts[0]
                }
            }
            encode_protocol::ChannelPlan::Downmix(wanted) => {
                let exact = encode_protocol::ChannelPlan::Downmix(wanted);
                if opts.contains(&exact) {
                    exact
                } else {
                    opts.iter()
                        .copied()
                        .filter_map(encode_protocol::ChannelPlan::target)
                        .find(|&target| target.channels() <= wanted.channels())
                        .map_or(opts[0], encode_protocol::ChannelPlan::Downmix)
                }
            }
        };
        SelectedPlan::Plan(chosen)
    }

    pub fn channel_option_label(&self, option: encode_protocol::ChannelPlan) -> String {
        match option {
            encode_protocol::ChannelPlan::Keep => match self.source.channels {
                Some(ch) => format!("keep ({})", channel_count_label(ch)),
                None => "keep".to_owned(),
            },
            encode_protocol::ChannelPlan::Downmix(target) => target.label().to_owned(),
        }
    }

    pub fn widest_channels_width(&self) -> usize {
        self.channel_options()
            .into_iter()
            .map(|opt| crate::layout::display_width(&self.channel_option_label(opt)))
            .max()
            .unwrap_or(0)
    }

    pub fn effective_channels(&self) -> Option<u16> {
        match self.selected_plan() {
            SelectedPlan::Unavailable => None,
            SelectedPlan::Copy => self.source.channels,
            SelectedPlan::Plan(plan) => plan.channels().or(self.source.channels),
        }
    }

    pub fn source_bitrate_kbps(&self) -> Option<u32> {
        self.source
            .bitrate_bps
            .filter(|bits| *bits > 0)
            .map(|bits| u32::try_from(bits / 1000).unwrap_or(u32::MAX))
    }

    pub fn is_current_codec(&self, name: Option<&str>) -> bool {
        self.source_codec.is_some() && name.and_then(encoder_audio_codec) == self.source_codec
    }

    fn ladder_for_codec(&self, codec: &str, channels: Option<u16>) -> Vec<u32> {
        let is_ac3 = matches!(codec, "ac3" | "ac3_fixed");
        let is_mp2 = matches!(codec, "mp2" | "mp2fixed");
        let eff_sr = self.effective_sample_rate_for(codec);
        let cap_to_source = self.caps_to_source(codec);
        let codec_cap = encode_protocol::max_bitrate_kbps(codec, channels, eff_sr);
        let mut values = self.source.ladder_for(None, channels, cap_to_source);
        if is_ac3 {
            for value in &mut values {
                *value = encode_protocol::snap_ac3_bitrate(*value);
            }
            if let Some(cap) = codec_cap
                && !cap_to_source
                && values.last().is_some_and(|&top| top < cap)
                && self.source.ladder_for(None, channels, false).last().is_some_and(|&raw_top| raw_top > cap)
            {
                values.push(encode_protocol::snap_ac3_bitrate(cap));
            }
        } else if is_mp2 {
            for value in &mut values {
                *value = encode_protocol::snap_mp2_bitrate(*value, eff_sr);
            }
        }
        if let Some(cap) = codec_cap {
            values.retain(|&v| v <= cap);
        }
        let keeping_channels = channels == self.source.channels;
        if keeping_channels
            && cap_to_source
            && let Some(src) = self.source_bitrate_kbps()
            && src >= 32
        {
            values.push(src);
        }
        values.retain(|&kbps| {
            std::num::NonZeroU32::new(kbps)
                .and_then(encode_protocol::Bitrate::from_kbps)
                .is_some_and(|br| {
                    encode_protocol::validate_bitrate(codec, br, channels, eff_sr).is_ok()
                })
        });
        values.sort_unstable();
        values.dedup();
        if values.is_empty() {
            values.push(if is_ac3 && channels.is_some_and(|ch| ch >= 5) {
                64
            } else {
                32
            });
        }
        values
    }

    pub fn bitrate_footnote_lines(&self) -> Vec<String> {
        let Some(name) = self.choices().get(self.at).and_then(|c| c.name()) else {
            return Vec::new();
        };
        let src_kbps = self.source_bitrate_kbps();
        let channels = self.effective_channels();
        let full_top = match channels {
            Some(ch) => 128 * u32::from(ch.max(1)),
            None => 256,
        };
        let eff_sr = self.effective_sample_rate_for(name);
        let codec_cap = encode_protocol::max_bitrate_kbps(name, channels, eff_sr);
        let cap_to_source = self.caps_to_source(name);

        if let Some(&top) = self.bitrates.last()
            && top < full_top
        {
            if let Some(cap) = codec_cap
                && cap < full_top
                && (!cap_to_source || src_kbps.is_none_or(|src| cap < src))
                && top <= cap
            {
                return vec!["capped at".to_owned(), format!("codec {cap}k")];
            }
            if cap_to_source
                && let Some(src) = src_kbps
                && top <= src
            {
                return vec!["capped at".to_owned(), format!("source {src}k")];
            }
        }

        Vec::new()
    }

    fn refresh_ladder(&mut self) {
        if self.selected_plan() == SelectedPlan::Unavailable {
            return;
        }
        let active_name = self
            .choices()
            .get(self.at)
            .and_then(|choice| match choice.rate_mode() {
                EncoderRateMode::VariableBitrate => choice.name(),
                EncoderRateMode::Copy | EncoderRateMode::Lossless => None,
            })
            .map(str::to_owned);
        let Some(name) = active_name else {
            return;
        };

        let eff_ch = self.effective_channels();
        let next = self.ladder_for_codec(&name, eff_ch);
        let prev_kbps = self.bitrates.get(self.bitrate_at).copied();

        self.bitrate_at = if self.bitrate_touched
            && let Some(prev) = prev_kbps
        {
            next.iter()
                .position(|rung| *rung == prev)
                .unwrap_or_else(|| {
                    next.iter()
                        .enumerate()
                        .min_by_key(|(_, rung)| (rung.abs_diff(prev), **rung))
                        .map_or(0, |(idx, _)| idx)
                })
        } else if self.is_current_codec(Some(&name))
            && self.source_quality == crate::model::AudioQuality::Lossy
            && let Some(src) = self.source_bitrate_kbps()
            && let Some(at) = next.iter().position(|rung| *rung == src)
        {
            at
        } else {
            let wanted = match eff_ch {
                Some(ch) => 64 * u32::from(ch.max(1)),
                None => 128,
            };
            next.iter()
                .position(|rung| *rung == wanted)
                .or_else(|| next.iter().rposition(|rung| *rung <= wanted))
                .unwrap_or_else(|| next.len().saturating_sub(1))
        };
        self.bitrates = next;
    }

    /// Toggles between the common shortlist and all encoders, preserving the selected codec by name.
    fn widen(&mut self) -> bool {
        if !self.all && !self.has_more() {
            return false;
        }
        if self.all && !self.every.iter().any(Encoder::is_common) {
            return false;
        }

        let was = self
            .choices()
            .get(self.at)
            .and_then(|choice| choice.name().map(str::to_owned));
        self.all = !self.all;

        self.at = was
            .and_then(|name| {
                self.choices()
                    .iter()
                    .position(|choice| choice.name() == Some(name.as_str()))
            })
            .unwrap_or(0);
        self.refresh_ladder();
        self.clamp_panel();
        self.all && self.needs_detailed_capabilities()
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn bitrate(&self) -> u32 {
        self.bitrates.get(self.bitrate_at).copied().unwrap_or(0)
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    fn resample_info(&self, choice: &Encoder) -> Option<encode_protocol::ResampleInfo> {
        let src = self.source.sample_rate_hz?;
        let caps = choice.capabilities()?;
        encode_protocol::resample_target(src, &caps.sample_rates)
    }

    pub fn has_any_alert(&self) -> bool {
        self.every
            .iter()
            .any(|choice| self.non_availability_alert_for(choice).is_some())
            || self
                .choices()
                .iter()
                .any(|choice| self.incompatibility_reason_for(choice).is_some() && self.feasible_plans_for(choice).is_empty())
    }

    fn non_availability_alert_for(&self, choice: &Encoder) -> Option<EncodeAlert> {
        let lossy_to_lossless = self.source_quality == crate::model::AudioQuality::Lossy
            && choice.rate_mode() == EncoderRateMode::Lossless;
        let resample = self.resample_info(choice);
        match (lossy_to_lossless, resample) {
            (true, Some(info)) => Some(EncodeAlert::Warning(format!(
                " \u{25b2} lossy \u{2192} lossless inflates size \u{b7} resamples {} \u{2192} {} ",
                format_sample_rate_khz(info.source_hz),
                format_sample_rate_khz(info.target_hz)
            ))),
            (true, None) => Some(EncodeAlert::Warning(
                " \u{25b2} lossy \u{2192} lossless inflates size without recovering quality "
                    .to_owned(),
            )),
            (false, Some(info)) if info.downsamples() => Some(EncodeAlert::Warning(format!(
                " \u{25b2} resamples {} \u{2192} {} ",
                format_sample_rate_khz(info.source_hz),
                format_sample_rate_khz(info.target_hz)
            ))),
            (false, Some(info)) => Some(EncodeAlert::Note(format!(
                "resamples {} \u{2192} {}",
                format_sample_rate_khz(info.source_hz),
                format_sample_rate_khz(info.target_hz)
            ))),
            (false, None) => None,
        }
    }

    fn alert_for(&self, choice: &Encoder) -> Option<EncodeAlert> {
        if !choice.is_copy() && self.feasible_plans_for(choice).is_empty() {
            let reason = self
                .incompatibility_reason_for(choice)
                .unwrap_or_else(|| "incompatible with this track".to_owned());
            return Some(EncodeAlert::Warning(format!(" \u{25b2} {reason} ")));
        }
        self.non_availability_alert_for(choice)
    }

    pub fn alert(&self) -> Option<EncodeAlert> {
        let choice = *self.choices().get(self.at)?;
        self.alert_for(choice)
    }

    pub fn source_summary(&self) -> String {
        let rate = match (
            self.source_bitrate_kbps(),
            self.source_quality,
            self.source.channels,
        ) {
            (Some(kbps), crate::model::AudioQuality::Lossless, _) => Some(format!("{kbps}k")),
            (Some(kbps), _, Some(ch)) => Some(bitrate_with_per_channel(kbps, ch)),
            (Some(kbps), _, None) => Some(format!("{kbps}k")),
            (None, crate::model::AudioQuality::Lossless, _) => Some("lossless".to_owned()),
            (None, _, _) => None,
        };
        match (rate, self.source.channels) {
            (Some(rate), Some(ch)) => {
                format!("{} \u{b7} {rate} \u{b7} {}", self.subject, channel_count_label(ch))
            }
            (Some(rate), None) => format!("{} \u{b7} {rate}", self.subject),
            (None, Some(ch)) => format!("{} \u{b7} {}", self.subject, channel_count_label(ch)),
            (None, None) => self.subject.clone(),
        }
    }

    pub fn target_summary(&self) -> String {
        let Some(choice) = self.choices().get(self.at).copied() else {
            return "copy".to_owned();
        };
        let Some(name) = choice.name() else {
            return "copy".to_owned();
        };
        let SelectedPlan::Plan(plan) = self.selected_plan() else {
            return format!("{name} \u{b7} unavailable");
        };
        let known_ch = plan.channels().or(self.source.channels);
        match choice.rate_mode() {
            EncoderRateMode::Copy => "copy".to_owned(),
            EncoderRateMode::Lossless => match known_ch {
                Some(ch) => format!("{name} \u{b7} lossless \u{b7} {}", channel_count_label(ch)),
                None => format!("{name} \u{b7} lossless"),
            },
            EncoderRateMode::VariableBitrate => match known_ch {
                Some(ch) => {
                    let rate = bitrate_with_per_channel(self.bitrate(), ch);
                    format!("{name} \u{b7} {rate} \u{b7} {}", channel_count_label(ch))
                }
                None => format!("{name} \u{b7} {}k", self.bitrate()),
            },
        }
    }

    pub fn summary(&self) -> String {
        format!("{}  \u{2192}  {}", self.source_summary(), self.target_summary())
    }

    pub fn widest_summary_line(&self) -> String {
        let from = self.source_summary();
        let mut best_summary = format!("{from}  \u{2192}  copy");
        let mut best_w = crate::layout::display_width(&best_summary);

        for choice in &self.every {
            let Some(name) = choice.name() else {
                continue;
            };
            let plans = self.feasible_plans_for(choice);
            if plans.is_empty() {
                let candidate = format!("{from}  \u{2192}  {name} \u{b7} unavailable");
                let w = crate::layout::display_width(&candidate);
                if w > best_w {
                    best_w = w;
                    best_summary = candidate;
                }
                continue;
            }
            for opt in plans {
                let eff_ch = opt.channels().or(self.source.channels);
                let to = match choice.rate_mode() {
                    EncoderRateMode::Copy => "copy".to_owned(),
                    EncoderRateMode::Lossless => match eff_ch {
                        Some(ch) => {
                            format!("{name} \u{b7} lossless \u{b7} {}", channel_count_label(ch))
                        }
                        None => format!("{name} \u{b7} lossless"),
                    },
                    EncoderRateMode::VariableBitrate => {
                        let top = self
                            .ladder_for_codec(name, eff_ch)
                            .last()
                            .copied()
                            .unwrap_or(0);
                        match eff_ch {
                            Some(ch) => {
                                let rate = bitrate_with_per_channel(top, ch);
                                format!("{name} \u{b7} {rate} \u{b7} {}", channel_count_label(ch))
                            }
                            None => format!("{name} \u{b7} {top}k"),
                        }
                    }
                };
                let candidate = format!("{from}  \u{2192}  {to}");
                let w = crate::layout::display_width(&candidate);
                if w > best_w {
                    best_w = w;
                    best_summary = candidate;
                }
            }
        }

        best_summary
    }

    pub fn widest_alert(&self) -> String {
        self.every
            .iter()
            .filter_map(|choice| self.non_availability_alert_for(choice))
            .map(|alert| alert.text().to_owned())
            .max_by_key(|text| crate::layout::display_width(text))
            .unwrap_or_default()
    }

    pub fn rungs(&self) -> &[u32] {
        &self.bitrates
    }

    pub fn rung_at(&self) -> usize {
        self.bitrate_at
    }

    pub fn every(&self) -> &[Encoder] {
        &self.every
    }

    pub fn takes_bitrate(&self) -> bool {
        self.selected_plan() != SelectedPlan::Unavailable
            && self
                .choices()
                .get(self.at)
                .is_some_and(|choice| choice.rate_mode() == EncoderRateMode::VariableBitrate)
            && !self.bitrates.is_empty()
    }

    fn step(&mut self, down: bool) {
        let shown = self.choices().len();

        self.at = match down {
            true => (self.at + 1).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(1),
        };
        self.refresh_ladder();
        self.clamp_panel();
    }

    fn step_panel(&mut self, panel: EncodePanel, down: bool) -> bool {
        match panel {
            EncodePanel::Codec => {
                self.step(down);
                true
            }
            EncodePanel::Bitrate => {
                if !self.takes_bitrate() {
                    return false;
                }
                self.step_rate(down);
                true
            }
            EncodePanel::Channels => {
                let opts = self.active_channel_options();
                if opts.len() <= 1 {
                    return false;
                }
                let at = self.channel_at();
                let next = if down {
                    (at + 1).min(opts.len() - 1)
                } else {
                    at.saturating_sub(1)
                };
                self.downmix = opts[next];
                self.refresh_ladder();
                true
            }
        }
    }

    fn jump_active(&mut self, end: bool) {
        match self.panel {
            EncodePanel::Codec => {
                let shown = self.choices().len();
                self.at = if end { shown.saturating_sub(1) } else { 0 };
                self.refresh_ladder();
                self.clamp_panel();
            }
            EncodePanel::Bitrate => {
                if self.takes_bitrate() {
                    self.bitrate_at = if end {
                        self.bitrates.len().saturating_sub(1)
                    } else {
                        0
                    };
                    self.bitrate_touched = true;
                }
            }
            EncodePanel::Channels => {
                let opts = self.active_channel_options();
                if opts.len() > 1 {
                    self.downmix = if end { opts[opts.len() - 1] } else { opts[0] };
                    self.refresh_ladder();
                }
            }
        }
    }

    fn page_active(&mut self, down: bool) {
        const PAGE: usize = 10;
        match self.panel {
            EncodePanel::Codec => {
                let shown = self.choices().len();
                self.at = match down {
                    true => (self.at + PAGE).min(shown.saturating_sub(1)),
                    false => self.at.saturating_sub(PAGE),
                };
                self.refresh_ladder();
                self.clamp_panel();
            }
            EncodePanel::Bitrate | EncodePanel::Channels => self.jump_active(down),
        }
    }

    fn select(&mut self, panel: EncodePanel, index: usize) -> bool {
        match panel {
            EncodePanel::Codec => {
                if index >= self.choices().len() {
                    return false;
                }
                self.panel = EncodePanel::Codec;
                self.at = index;
                self.refresh_ladder();
                self.clamp_panel();
                true
            }
            EncodePanel::Bitrate => {
                if !self.takes_bitrate() || index >= self.bitrates.len() {
                    return false;
                }
                self.panel = EncodePanel::Bitrate;
                self.bitrate_at = index;
                self.bitrate_touched = true;
                true
            }
            EncodePanel::Channels => {
                let opts = self.active_channel_options();
                if opts.len() <= 1 || index >= opts.len() {
                    return false;
                }
                self.panel = EncodePanel::Channels;
                self.downmix = opts[index];
                self.refresh_ladder();
                true
            }
        }
    }

    pub(crate) fn step_rate(&mut self, right: bool) {
        if !self.takes_bitrate() {
            return;
        }

        self.bitrate_at = match right {
            true => (self.bitrate_at + 1).min(self.bitrates.len().saturating_sub(1)),
            false => self.bitrate_at.saturating_sub(1),
        };
        self.bitrate_touched = true;
    }
}

/// Actions inside the re-encode dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeAction {
    Move(bool),
    Jump(bool),
    Page(bool),
    Cross(bool),
    CyclePanel(bool),
    Widen,
    Start,
    Cancel,
}

impl EncodeAction {
    fn available(self, setup: &Encode) -> bool {
        match self {
            Self::Cross(_) | Self::CyclePanel(_) => setup.enabled_panels().len() > 1,
            Self::Widen => {
                setup.has_more() && setup.every.iter().any(Encoder::is_common)
            }
            Self::Start => setup.selected_plan() != SelectedPlan::Unavailable,
            _ => true,
        }
    }
}

pub type EncodeBinding = SurfaceBinding<EncodeAction>;

pub const ENCODE_KEYS: &[EncodeBinding] = &[
    surface_plain(
        crossterm::event::KeyCode::Up,
        EncodeAction::Move(false),
        Some("arrows"),
    ),
    surface_plain(crossterm::event::KeyCode::Down, EncodeAction::Move(true), None),
    surface_plain(crossterm::event::KeyCode::Left, EncodeAction::Cross(false), None),
    surface_plain(crossterm::event::KeyCode::Right, EncodeAction::Cross(true), None),
    surface_plain(
        crossterm::event::KeyCode::Tab,
        EncodeAction::CyclePanel(true),
        Some("tab"),
    ),
    surface_plain(
        crossterm::event::KeyCode::BackTab,
        EncodeAction::CyclePanel(false),
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Home, EncodeAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, EncodeAction::Jump(true), None),
    surface_plain(crossterm::event::KeyCode::PageUp, EncodeAction::Page(false), None),
    surface_plain(crossterm::event::KeyCode::PageDown, EncodeAction::Page(true), None),
    surface_plain(
        crossterm::event::KeyCode::Char('a'),
        EncodeAction::Widen,
        Some("a"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Enter,
        EncodeAction::Start,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        EncodeAction::Cancel,
        Some("esc"),
    ),
];

const WIDEN_BACK: &str = "shortlist";

fn encode_label(action: EncodeAction, showing_all: bool) -> Option<&'static str> {
    Some(match action {
        EncodeAction::Move(false) => "move",
        EncodeAction::CyclePanel(true) => "panel",
        EncodeAction::Widen if showing_all => WIDEN_BACK,
        EncodeAction::Widen => "all codecs",
        EncodeAction::Start => "start",
        EncodeAction::Cancel => "cancel",
        EncodeAction::Move(true)
        | EncodeAction::Jump(_)
        | EncodeAction::Page(_)
        | EncodeAction::Cross(_)
        | EncodeAction::CyclePanel(false) => return None,
    })
}

pub fn encode_keys_row(setup: &Encode) -> String {
    encode_keys_row_within(setup, usize::MAX)
}

/// Renders the re-encode footer hints within `max_width` cells by shedding
/// optional hints before ever clipping `enter start` / `esc cancel`.
pub fn encode_keys_row_within(setup: &Encode, max_width: usize) -> String {
    for tier in 0..=4u8 {
        let row = surface_keys_row(ENCODE_KEYS, |action| {
            let keep = match tier {
                0 => true,
                1 => !matches!(action, EncodeAction::Widen),
                2 => !matches!(action, EncodeAction::Widen | EncodeAction::CyclePanel(_)),
                3 => matches!(action, EncodeAction::Start | EncodeAction::Cancel),
                _ => matches!(action, EncodeAction::Cancel),
            };
            (keep && action.available(setup))
                .then(|| encode_label(action, setup.showing_all()))
                .flatten()
        });
        if crate::layout::display_width(&row) <= max_width {
            return row;
        }
    }
    "esc cancel".to_owned()
}

pub fn widest_encode_keys_row() -> String {
    surface_keys_row(ENCODE_KEYS, |action| {
        let normal = encode_label(action, false)?;
        let all = encode_label(action, true).unwrap_or(normal);
        Some(if all.len() > normal.len() { all } else { normal })
    })
}

impl App {
    pub fn learn_encoders(&mut self, encoders: Encoders) {
        self.encoders = encoders;
    }

    pub fn refresh_encoder_capabilities(&mut self, listed: Vec<Encoder>) {
        if listed.is_empty() {
            self.encoders = Encoders::Ready(Vec::new());
            if matches!(self.mode, Mode::Encoding(_)) {
                self.mode = Mode::Browsing;
            }
            return;
        }
        self.encoders = Encoders::Ready(listed.clone());
        if let Mode::Encoding(setup) = &mut self.mode {
            let was = setup
                .choices()
                .get(setup.at)
                .and_then(|choice| choice.name().map(str::to_owned));
            setup.every = listed;
            if !setup.every.iter().any(Encoder::is_common) {
                setup.all = true;
            }
            setup.at = was
                .and_then(|name| {
                    setup
                        .choices()
                        .iter()
                        .position(|choice| choice.name() == Some(name.as_str()))
                })
                .unwrap_or(0);
            setup.refresh_ladder();
            setup.clamp_panel();
        }
    }

    /// Reverts an optimistic `a` widen back to the common shortlist after `LoadAllEncoders` fails.
    pub fn rollback_encode_widen(&mut self) {
        if let Mode::Encoding(setup) = &mut self.mode
            && setup.all
            && setup.every.iter().any(Encoder::is_common)
        {
            let was = setup
                .choices()
                .get(setup.at)
                .and_then(|choice| choice.name().map(str::to_owned));
            setup.all = false;
            setup.at = was
                .and_then(|name| {
                    setup
                        .choices()
                        .iter()
                        .position(|choice| choice.name() == Some(name.as_str()))
                })
                .unwrap_or(0);
            setup.refresh_ladder();
            setup.clamp_panel();
        }
    }

    pub fn encoding(&self) -> Option<&Encode> {
        self.mode.encoding()
    }

    /// Standalone audio track under the cursor (even if blocked by custom timestamps).
    fn standalone_audio(&self) -> Option<&crate::model::Track> {
        match self.rows().get(self.tracks.cursor()) {
            Some(Row::Stream(at)) => self.state.track(*at).filter(|track| {
                track.kind == "audio"
                    && !self
                        .state
                        .source_of(track)
                        .is_some_and(|file| file.multi_part || file.playlist)
                    && track.stream().is_some_and(|stream| !stream.appended())
                    && !self.state.tracks.iter().any(|other| {
                        other.stream().and_then(|stream| stream.appended_to())
                            == Some(track.id.as_str())
                    })
            }),
            _ => None,
        }
    }

    /// Standalone audio track under the cursor eligible for re-encoding.
    pub(super) fn encodable(&self) -> Option<&crate::model::Track> {
        self.standalone_audio().filter(|track| {
            !track.has_custom_timestamps()
                && !self
                    .state
                    .source_of(track)
                    .is_some_and(crate::model::File::is_incomplete)
        })
    }

    /// Explanation shown when `e` is pressed on an otherwise-encodable track that cannot be re-encoded in place.
    pub(super) fn encode_refusal(&self) -> Option<&'static str> {
        let track = self.standalone_audio()?;
        if self
            .state
            .source_of(track)
            .is_some_and(crate::model::File::is_incomplete)
        {
            Some("cannot re-encode while the source file is incomplete — wait for the download to finish")
        } else if track.has_custom_timestamps() {
            Some("tracks with a custom timestamps file cannot be re-encoded in place")
        } else {
            None
        }
    }

    pub fn encode_progress(&self) -> Encoding {
        match &self.active_encode {
            ActiveEncode::Idle => Encoding::Idle,
            ActiveEncode::Running { progress, .. } => Encoding::Running(*progress),
        }
    }

    pub fn pending_encode(&self) -> Option<&Pending> {
        match &self.active_encode {
            ActiveEncode::Idle => None,
            ActiveEncode::Running { pending, .. } => Some(pending),
        }
    }

    pub fn start_encode(&mut self, track: String, output: String, in_fallback_dir: bool) {
        self.active_encode = ActiveEncode::Running {
            pending: Pending {
                track,
                output,
                in_fallback_dir,
            },
            progress: super::RunProgress::started(None),
        };
    }

    pub fn note_encode_progress(&mut self, percent: Option<u8>) {
        if let ActiveEncode::Running { progress, .. } = &mut self.active_encode {
            *progress = progress.at(percent);
        }
    }

    pub fn finish_encode(&mut self) -> Option<Pending> {
        match std::mem::take(&mut self.active_encode) {
            ActiveEncode::Idle => None,
            ActiveEncode::Running { pending, .. } => Some(pending),
        }
    }

    pub fn encoded(&mut self, made: String, from: String) {
        self.encoded_from.insert(made.clone(), from);

        // Do not hijack the track cursor while the user is editing a cell, modal, or dragging.
        if self.pointer_dragging || !matches!(self.mode, Mode::Browsing) {
            return;
        }

        if let Some(at) = self.rows().iter().position(|row| {
            row.track()
                .and_then(|at| self.state.track(at))
                .map(|track| track.id.as_str())
                == Some(made.as_str())
        }) {
            let was_on = self.current_track().map(|track| track.id.clone());
            let rows = self.rows().len();
            self.tracks.place(at, rows);
            self.tracks.follow(rows, self.showing.0);
            self.settle_focus();
            self.follow_source_file();
            if self.current_track().map(|track| track.id.as_str()) != was_on.as_deref() {
                self.properties.scroll_to(0);
                self.properties.place(0);
                self.property_lines.clear();
            }
        }
    }

    pub fn made_from(&self, track: &str) -> Option<&str> {
        self.encoded_from.get(track).map(String::as_str)
    }

    pub fn no_encoder(&self) -> Option<String> {
        self.encoders.why()
    }

    pub fn open_encode(&mut self, source: Source) {
        self.open_encode_for(None, source);
    }

    pub fn open_encode_for(&mut self, expected_track: Option<&str>, source: Source) {
        let Some(track) = self.encodable() else {
            return;
        };
        if let Some(expected) = expected_track
            && track.id != expected
        {
            return;
        }

        let codec = track.codec_display();
        let source_codec = track.audio_codec();
        let source_quality = track.audio_quality();
        let subject = if codec.is_empty() {
            track.id.clone()
        } else {
            codec
        };

        let every = self.encoders.ready().unwrap_or_default().to_vec();
        let all = !every.iter().any(Encoder::is_common);

        let mut encode = Encode {
            track: track.id.clone(),
            subject,
            every,
            all,
            at: 0,
            panel: EncodePanel::Codec,
            source_codec,
            source_quality,
            bitrate_touched: false,
            downmix: encode_protocol::ChannelPlan::Keep,
            bitrates: source.ladder(),
            bitrate_at: source.default_rung(),
            source,
        };
        let choices = encode.choices();
        encode.at = choices
            .iter()
            .position(|choice| {
                encode.is_current_codec(choice.name())
                    && encode
                        .feasible_plans_for(choice)
                        .contains(&encode_protocol::ChannelPlan::Keep)
            })
            .or_else(|| {
                choices.iter().position(|choice| {
                    encode.is_current_codec(choice.name())
                        && !encode.feasible_plans_for(choice).is_empty()
                })
            })
            .or_else(|| {
                choices
                    .iter()
                    .position(|choice| choice.is_copy() || !encode.feasible_plans_for(choice).is_empty())
            })
            .unwrap_or(0);
        encode.refresh_ladder();
        self.mode = Mode::Encoding(encode);
    }

    pub fn step_encode(&mut self, down: bool) -> bool {
        if let Mode::Encoding(setup) = &mut self.mode {
            setup.step(down);
            self.clear_message();
            true
        } else {
            false
        }
    }

    pub fn key_in_encode(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.encoding()?;
        let action = find_surface_action(ENCODE_KEYS, key, modifiers, |_| true)?;

        self.clear_message();

        match action {
            EncodeAction::Move(down) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.step_panel(setup.panel, down);
                }
            }
            EncodeAction::Jump(end) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.jump_active(end);
                }
            }
            EncodeAction::Page(down) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.page_active(down);
                }
            }
            EncodeAction::Cross(right) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.move_panel(right);
                }
            }
            EncodeAction::CyclePanel(forward) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.cycle_panel(forward);
                }
            }
            EncodeAction::Widen => {
                if self.widen_encode() {
                    return Some(Request::LoadAllEncoders);
                }
            }
            EncodeAction::Cancel => self.stop_encoding(),
            EncodeAction::Start => return self.commit_encode(),
        }

        None
    }

    pub fn rate_encode(&mut self, right: bool) -> bool {
        if let Mode::Encoding(setup) = &mut self.mode {
            setup.step_rate(right);
            self.clear_message();
            true
        } else {
            false
        }
    }

    pub fn widen_encode(&mut self) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => setup.widen(),
            _ => false,
        }
    }

    pub fn click_encode(&mut self, panel: EncodePanel, index: usize) -> bool {
        if let Mode::Encoding(setup) = &mut self.mode {
            let changed = setup.select(panel, index);
            self.clear_message();
            changed
        } else {
            false
        }
    }

    pub fn focus_encode_panel(&mut self, panel: EncodePanel) -> bool {
        if let Mode::Encoding(setup) = &mut self.mode
            && setup.enabled_panels().contains(&panel)
        {
            setup.panel = panel;
            self.clear_message();
            true
        } else {
            false
        }
    }

    pub fn wheel_encode(&mut self, panel: EncodePanel, down: bool) -> bool {
        if let Mode::Encoding(setup) = &mut self.mode {
            let changed = setup.step_panel(panel, down);
            self.clear_message();
            changed
        } else {
            false
        }
    }

    pub fn stop_encoding(&mut self) {
        self.mode = Mode::Browsing;
    }

    pub fn commit_encode(&mut self) -> Option<Request> {
        let (track, spec) = {
            let Mode::Encoding(setup) = &self.mode else {
                return None;
            };
            let choice = *setup.choices().get(setup.at)?;
            let plan = setup.selected_plan();
            if plan == SelectedPlan::Unavailable {
                let reason = setup
                    .incompatibility_reason_for(choice)
                    .unwrap_or_else(|| "selected encoder is incompatible with this track".to_owned());
                self.set_error(reason);
                return None;
            }
            let spec = match (choice, plan) {
                (Encoder::Copy { .. }, _) | (_, SelectedPlan::Copy) => {
                    encode_protocol::EncodeSpec::Copy
                }
                (
                    Encoder::Codec {
                        name, rate_mode, ..
                    },
                    SelectedPlan::Plan(channels),
                ) => match rate_mode {
                    encode_protocol::RateMode::Lossless => {
                        encode_protocol::EncodeSpec::no_bitrate(name.clone(), channels)
                    }
                    encode_protocol::RateMode::VariableBitrate => {
                        let bitrate = setup
                            .takes_bitrate()
                            .then(|| setup.bitrate())
                            .and_then(std::num::NonZeroU32::new)
                            .and_then(encode_protocol::Bitrate::from_kbps);
                        match encode_protocol::EncodeSpec::transcode(
                            name.clone(),
                            bitrate,
                            channels,
                        ) {
                            Ok(spec) => spec,
                            Err(err) => {
                                self.set_error(err.to_string());
                                return None;
                            }
                        }
                    }
                },
                (_, SelectedPlan::Unavailable) => unreachable!(),
            };
            (setup.track.clone(), spec)
        };
        self.mode = Mode::Browsing;

        Some(Request::Encode { track, spec })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Effect, Focus};
    use super::*;

    fn caps(layouts: &[&str], sample_rates: &[u32]) -> Option<encode_protocol::EncoderCapabilities> {
        Some(encode_protocol::EncoderCapabilities {
            layouts: layouts.iter().map(|s| (*s).to_owned()).collect(),
            sample_rates: sample_rates.to_vec(),
            sample_formats: Vec::new(),
        })
    }

    fn codec(name: &str) -> encode_protocol::CodecName {
        encode_protocol::CodecName::parse(name).expect("valid codec")
    }

    fn ffmpeg() -> Encoders {
        Encoders::Ready(vec![
            Encoder::codec(
                "libopus",
                "Opus",
                true,
                false,
                caps(&[], &[48_000, 24_000, 16_000, 12_000, 8_000]),
            ),
            Encoder::codec("flac", "FLAC", true, true, None),
            Encoder::codec(
                "aac",
                "AAC",
                true,
                false,
                caps(
                    &[],
                    &[
                        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000,
                        12_000, 11_025, 8_000, 7_350,
                    ],
                ),
            ),
            // Off the shortlist, as secondary Matroska encoders are.
            Encoder::codec("wavpack", "WavPack", false, true, None),
        ])
    }

    /// A six-channel source at 448k, which is where the reported fault was:
    /// one bitrate for every channel count meant 128k spread over 5.1.
    fn five_one() -> Source {
        Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..Source::default()
        }
    }

    /// The cursor on the sample's first audio track.
    fn at_audio(encoders: Encoders) -> App {
        let mut app = App::new(crate::preview::sample_state());
        app.learn_encoders(encoders);

        let rows = app.rows().len();
        let at = app
            .rows()
            .iter()
            .position(|row| match row {
                Row::Stream(at) => app
                    .state
                    .track(*at)
                    .is_some_and(|track| track.kind == "audio"),
                _ => false,
            })
            .expect("an audio track");

        app.tracks.move_to(at, rows, rows);
        app
    }

    #[test]
    fn the_key_is_live_only_where_it_can_do_something() {
        let mut app = at_audio(ffmpeg());
        assert_ne!(
            app.effect_of(Action::Encode),
            Effect::Nothing,
            "an audio track with an encoder"
        );

        // Every other row.
        let rows = app.rows().len();
        for at in 0..rows {
            app.tracks.move_to(at, rows, rows);
            let audio = matches!(app.rows()[at], Row::Stream(index) if app.state.track(index).is_some_and(|t| t.kind == "audio"));
            assert_eq!(
                app.effect_of(Action::Encode) == Effect::Nothing,
                !audio,
                "row {at} ({:?}) disagrees with whether it is audio",
                app.rows()[at]
            );
        }
    }

    #[test]
    fn without_an_encoder_the_key_says_so_rather_than_doing_nothing() {
        // The two ways `e` can decline look identical from the outside, and they are not the same problem.
        let mut app = at_audio(Encoders::NoFfmpeg);
        assert_ne!(
            app.effect_of(Action::Encode),
            Effect::Nothing,
            "an audio row still offers the key"
        );

        app.act(Action::Encode);
        assert!(
            app.encoding().is_none(),
            "and does not open a box with nothing in it"
        );
        assert!(
            app.message()
                .is_some_and(|text| text.contains("ffmpeg")),
            "it explains: {:?}",
            app.notice()
        );
    }

    #[test]
    fn starting_encoder_allows_probe_only_on_encodable_audio_tracks() {
        let app = at_audio(Encoders::Starting);
        assert!(matches!(
            app.plan(Action::Encode),
            Some(crate::app::Transition::Ask(Request::ProbeSource { .. }))
        ));

        // Non-audio track stays dark (`None`).
        let video_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/v.mkv", "container": "Matroska" }],
            "tracks": [{ "id": "t0", "type": "video", "file": "f0", "trackId": 0, "codec": "HEVC", "copy": true }]
        }))
        .expect("video state");
        let mut video_app = App::new(video_state);
        video_app.learn_encoders(Encoders::Starting);
        assert_eq!(video_app.plan(Action::Encode), None);

        // Incomplete audio returns refusal message instead of probing.
        let incomplete_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{
                "id": "f0",
                "fileName": "/tmp/a.mkv",
                "container": "Matroska",
                "completeness": "short"
            }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "AAC", "copy": true }]
        }))
        .expect("incomplete state");
        let mut inc_app = App::new(incomplete_state);
        inc_app.learn_encoders(Encoders::Starting);
        assert!(matches!(
            inc_app.plan(Action::Encode),
            Some(crate::app::Transition::Message(_))
        ));

        // Custom timestamps audio returns refusal message instead of probing.
        let ts_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska" }],
            "tracks": [{
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "trackId": 0,
                "codec": "AAC",
                "copy": true,
                "timestamps": "/tmp/ts.txt"
            }]
        }))
        .expect("timestamps state");
        let mut ts_app = App::new(ts_state);
        ts_app.learn_encoders(Encoders::Starting);
        assert!(matches!(
            ts_app.plan(Action::Encode),
            Some(crate::app::Transition::Message(_))
        ));
    }

    #[test]
    fn each_way_of_having_no_encoder_says_a_different_thing() {
        // The fault this type exists for.
        let reasons: Vec<String> = [
            Encoders::Unasked,
            Encoders::Starting,
            Encoders::Missing(vec!["/nowhere/mtx-encode".to_owned()]),
            Encoders::Unstartable("broken pipe".to_owned()),
            Encoders::Incompatible(
                "mtx-encode at /usr/bin/mtx-encode speaks protocol 1, requires protocol 2"
                    .to_owned(),
            ),
            Encoders::NoFfmpeg,
            Encoders::Lost("sidecar exited".to_owned()),
            Encoders::Ready(Vec::new()),
        ]
        .iter()
        .map(|encoders| encoders.why().expect("none of these can encode"))
        .collect();

        for (at, reason) in reasons.iter().enumerate() {
            assert!(
                !reasons[..at].contains(reason),
                "two outcomes give the same message: {reason}"
            );
            // The one thing that made the old message useless.
            assert!(
                !reason.contains(" or "),
                "{reason:?} is not sure what happened"
            );
        }

        assert_eq!(
            ffmpeg().why(),
            None,
            "and a working one has nothing to explain"
        );
    }

    #[test]
    fn a_row_that_is_not_audio_is_dark_with_or_without_an_encoder() {
        for encoders in [Encoders::NoFfmpeg, ffmpeg()] {
            let mut app = at_audio(encoders);
            let rows = app.rows().len();

            for at in 0..rows {
                app.tracks.move_to(at, rows, rows);
                let audio = matches!(app.rows()[at], Row::Stream(index) if app.state.track(index).is_some_and(|t| t.kind == "audio"));

                if !audio {
                    assert_eq!(app.effect_of(Action::Encode), Effect::Nothing, "row {at}");
                }
            }
        }
    }

    #[test]
    fn a_lossless_encoder_takes_no_bitrate() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        let setup = app.encoding().expect("the box");
        assert_eq!(
            setup.choices().len(),
            3,
            "the sidecar's shortlist, and nothing put in front of it -- \"copy\" \
             is what esc means, not a row at the top of every list"
        );
        assert!(
            setup.choices()[0].name().is_some(),
            "the list starts with a real encoder"
        );

        // Onto the lossless one, which has every bit it started with and so no rate to choose.
        let lossless = setup
            .choices()
            .iter()
            .position(|choice| choice.name() == Some("flac"))
            .expect("the shortlist has a lossless encoder");

        for _ in 0..lossless {
            app.step_encode(true);
        }
        assert!(!app.encoding().expect("the box").takes_bitrate());

        let held = app.encoding().expect("the box").bitrate();
        app.rate_encode(true);
        assert_eq!(
            app.encoding().expect("the box").bitrate(),
            held,
            "there are no rungs to move along"
        );

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                spec: encode_protocol::EncodeSpec::no_bitrate(
                    codec("flac"),
                    encode_protocol::ChannelPlan::Keep,
                ),
            }),
            "and it sends no bitrate"
        );
    }

    #[test]
    fn the_bitrate_is_a_ladder_scaled_by_the_channels() {
        // The reported fault, and the worst kind: it did what it was told.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        // libopus leads the list -- no pass-through in front of it any more.
        let setup = app.encoding().expect("the box");
        assert!(setup.takes_bitrate(), "opus takes one");
        assert_eq!(setup.bitrate(), 384, "64k a channel over six channels");
        assert!(
            setup.target_summary().contains("6 ch"),
            "it says what the number is made of: {}",
            setup.target_summary()
        );

        // Nothing above what the source already is: re-encoding lossy audio upward spends space to keep the artefacts it came with.
        assert!(
            setup.source().ladder().iter().all(|rung| *rung <= 448),
            "the ladder offers more than the source has: {:?}",
            setup.source().ladder()
        );

        // Stereo asks for a third of what 5.1 does, from the same ladder.
        let stereo = Source {
            channels: Some(2),
            bitrate_bps: None,
            ..Source::default()
        };
        assert_eq!(
            stereo.ladder()[stereo.default_rung()],
            128,
            "64k a channel over two"
        );

        // Unknown channel count uses a channel-agnostic ladder and never invents stereo.
        let unknown = Source::default();
        assert_eq!(unknown.ladder(), vec![64, 96, 128, 160, 192, 256]);
        assert_eq!(unknown.ladder()[unknown.default_rung()], 128);
        assert_eq!(per_channel_kbps(u32::MAX, 2), u64::from(u32::MAX) / 2 + 1);
    }

    #[test]
    fn a_lossless_encoder_is_offered_no_bitrate() {
        // ffmpeg ignores `-b:a` for FLAC, so the field was a control that did nothing -- and the tell was that nobody had asked what the field meant, only whether there was a codec.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.step_encode(true);

        let setup = app.encoding().expect("the box");
        assert_eq!(setup.choices()[setup.at()].name(), Some("flac"));
        assert!(!setup.takes_bitrate(), "flac was offered a bitrate");

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                spec: encode_protocol::EncodeSpec::no_bitrate(
                    codec("flac"),
                    encode_protocol::ChannelPlan::Keep,
                ),
            }),
            "a bitrate was sent for a lossless encoder"
        );
    }

    #[test]
    fn the_bitrate_field_steps_through_the_ladder() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        assert!(app.encoding().expect("the box").takes_bitrate());
        assert_eq!(app.encoding().expect("the box").panel(), EncodePanel::Codec);
        let was = app.encoding().unwrap().bitrate();

        // Right moves focus from Codec to Bitrate without altering values, then Up/Down step rungs.
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().panel(), EncodePanel::Bitrate);
        assert_eq!(app.encoding().unwrap().bitrate(), was);

        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        assert!(
            app.encoding().unwrap().bitrate() < was,
            "up in Bitrate did not go down the ladder"
        );

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            was,
            "and down came back"
        );

        // The ends hold.
        for _ in 0..20 {
            app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        }
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            192,
            "the bottom rung is 32k a channel"
        );

        // Left returns to Codec without altering the chosen bitrate or codec.
        let held = app.encoding().expect("the box").bitrate();
        let on = app.encoding().expect("the box").at();
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("the box").panel(), EncodePanel::Codec);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("the box");
        assert_ne!(setup.at(), on, "down moves through the codecs");
        assert_eq!(setup.bitrate(), held, "and does not step the ladder");
    }

    #[test]
    fn choosing_a_codec_and_then_its_rate_keeps_the_codec() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        let wanted = app
            .encoding()
            .and_then(|setup| {
                setup
                    .choices()
                    .get(setup.at())
                    .and_then(|c| c.name().map(str::to_owned))
            })
            .expect("a named encoder");
        assert_eq!(wanted, "libopus", "the fixture's first encoder");

        // Tab to Bitrate, step down a rung, and start with Enter.
        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);

        let request = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::Encode { spec, .. }) = request else {
            panic!("enter did not start the job: {request:?}");
        };

        assert_eq!(
            spec.codec(),
            Some(wanted.as_str()),
            "the codec changed while the rate was being chosen"
        );
        assert!(spec.bitrate().is_some(), "and it carries the rate that was chosen");
    }

    #[test]
    fn the_codec_list_ends_where_it_ends() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        for _ in 0..20 {
            app.step_encode(true);
        }
        assert_eq!(
            app.encoding().expect("the box").at(),
            2,
            "the list does not wrap or run past its end"
        );

        for _ in 0..20 {
            app.step_encode(false);
        }
        assert_eq!(app.encoding().expect("the box").at(), 0, "nor past its top");
    }

    #[test]
    fn a_control_combination_in_the_box_is_not_the_bare_letter() {
        // The box was handed `key.code` and nothing else, so the half of the keystroke saying "ctrl was held" never arrived: ctrl+a widened the encoder list, exactly as ctrl+u once typed a `u` into the path field.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        let narrow = app.encoding().expect("the box is open").choices().len();
        assert!(
            app.encoding().is_some_and(|setup| setup.has_more()),
            "this fixture has nothing held back to widen to"
        );

        app.key_in_encode(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(
            app.encoding().map(|setup| setup.choices().len()),
            Some(narrow),
            "ctrl+a was taken as `a`"
        );

        // And the bare key still does its job, or the fix would be to break it.
        app.key_in_encode(KeyCode::Char('a'), KeyModifiers::NONE);
        assert!(
            app.encoding()
                .is_some_and(|setup| setup.choices().len() > narrow),
            "`a` stopped widening the list"
        );
    }

    #[test]
    fn encoding_is_about_a_row_and_stopping_is_about_the_job() {
        // `e` reads the cursor in the track table, so left ungated it stayed lit in the files pane and would have run ffmpeg on whichever track the table happened to be on -- the same defect `x` and `ctrl+x` were gated for, and the tell that the three are a group.
        let mut app = at_audio(ffmpeg());
        app.set_viewport(10, 10, 10, 10);

        assert!(
            app.is_available(Action::Encode),
            "the fixture should offer it in the table"
        );

        app.look_at(Focus::Files);
        assert!(
            !app.is_available(Action::Encode),
            "e was offered from the files pane"
        );
        app.look_at(Focus::Properties);
        assert!(
            !app.is_available(Action::Encode),
            "e was offered from the properties pane"
        );

        // But stopping one is about the *job*, not about a row, so it works from wherever you are -- and the gate above sits before the arm that answers for it, which is what made this worth a test.
        app.start_encode("t0".into(), "/tmp/out.mka".into(), false);
        app.note_encode_progress(Some(20));

        for pane in [Focus::Tracks, Focus::Files, Focus::Properties] {
            app.look_at(pane);
            assert_eq!(
                app.effect_of(Action::Encode),
                Effect::Ask(Request::AbortEncode),
                "a running encode could not be stopped from {pane:?}"
            );
        }
    }

    #[test]
    fn a_keystroke_in_the_box_clears_what_the_last_one_said() {
        // The bug: `act` clears the message on every key, and the box did not go through `act`.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.set_error("the encoder refused: no such codec".to_owned());

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.notice(), None, "the stale error survived a keystroke");
    }

    #[test]
    fn a_progress_report_is_what_makes_the_decision() {
        // The wiring, which nothing checked: `Pace::observe` was correct and `Encoding::at` did not call it, so the estimate would never have appeared at all.
        let watched = Encoding::Running(super::super::RunProgress {
            percent: Some(4),
            pace: crate::pace::Pace::began_ms_ago(4_000),
        });

        assert_eq!(
            watched.remaining(),
            None,
            "nothing is decided until a report arrives"
        );

        let reported = watched.at(Some(5));
        assert!(
            reported.remaining().is_some(),
            "the report did not make the decision"
        );
    }

    #[test]
    fn a_run_keeps_its_pace_as_it_progresses() {
        // The estimate needs to know when the *run* started, not when the last message arrived.
        let started = Encoding::Running(super::super::RunProgress {
            percent: Some(5),
            pace: crate::pace::Pace::began_ms_ago(5_000),
        });
        let later = started.at(Some(50));

        let (Encoding::Running(first), Encoding::Running(second)) = (started, later) else {
            panic!("both should be running");
        };

        assert!(
            second.pace.elapsed_ms() >= first.pace.elapsed_ms() && second.pace.elapsed_ms() >= 5_000,
            "the clock restarted mid-run (first={}ms, second={}ms)",
            first.pace.elapsed_ms(),
            second.pace.elapsed_ms()
        );

        // And a finished run that starts again gets a new one, or the second encode would be estimated from the first one's start.
        let Encoding::Running(fresh) = Encoding::Idle.at(Some(5)) else {
            panic!("should be running");
        };
        assert!(
            fresh.pace.elapsed_ms() < 5_000,
            "a new run must start with a fresh clock"
        );
    }

    #[test]
    fn a_running_encode_with_no_percentage_is_still_running() {
        // `Option<u8>` could not say "running, and nobody knows how far", so an encode whose duration ffmpeg had not reported rendered as one that was not happening: no bar at all, on a working process.
        let unknown = Encoding::Idle.at(None);
        assert!(unknown.running(), "a bar with no number is still a bar");
        assert_eq!(unknown.percent(), None);
        assert!(!Encoding::Idle.running());

        // And the key that stops one is live in both.
        for pct in [None, Some(40)] {
            let mut app = at_audio(ffmpeg());
            app.start_encode("t0".into(), "/tmp/out.mka".into(), false);
            app.note_encode_progress(pct);
            assert_eq!(
                app.effect_of(Action::Encode),
                Effect::Ask(Request::AbortEncode),
                "{pct:?}"
            );
        }
    }

    #[test]
    fn enter_starts_the_job_and_only_that() {
        // It used to advance from the codec and start only from the bitrate, because the rate was otherwise reachable only by knowing to press tab.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);

        let from_the_codec = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(from_the_codec, Some(Request::Encode { .. })),
            "enter starts the job from the codec: {from_the_codec:?}"
        );

        // And from the rate and channels panels, with the same key meaning the same thing.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);

        let from_the_rate = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(from_the_rate, Some(Request::Encode { .. })),
            "and after setting a rate: {from_the_rate:?}"
        );

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().panel(), EncodePanel::Channels);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let from_the_channels = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(
                from_the_channels,
                Some(Request::Encode { ref spec, .. })
                    if spec.channels() == encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Stereo)
            ),
            "enter starts the job from Channels: {from_the_channels:?}"
        );
    }

    #[test]
    fn escape_sends_nothing() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.stop_encoding();

        assert!(app.encoding().is_none());
        assert_eq!(
            app.commit_encode(),
            None,
            "a closed box has nothing to send"
        );
    }

    #[test]
    fn keyboard_navigation_in_encode() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let encoders: Vec<Encoder> = (0..25)
            .map(|i| Encoder::codec(format!("codec_{i:02}"), format!("Codec {i}"), true, false, None))
            .collect();
        let mut app = at_audio(Encoders::Ready(encoders));
        app.open_encode(five_one());

        assert_eq!(app.encoding().unwrap().at(), 0);

        // PageDown steps by 10 rows
        app.key_in_encode(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 10);

        app.key_in_encode(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 20);

        // End jumps to last (24)
        app.key_in_encode(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 24);

        // PageUp steps back by 10 rows
        app.key_in_encode(KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 14);

        // Home jumps to first (0)
        app.key_in_encode(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 0);
    }

    #[test]
    fn zero_or_huge_source_bitrate_and_non_common_only_encoders_stay_usable() {
        let zero = Source {
            channels: Some(2),
            bitrate_bps: Some(0),
            ..Source::default()
        };
        assert_eq!(zero.ladder(), vec![64, 96, 128, 160, 192, 256]);

        let huge = Source {
            channels: Some(2),
            bitrate_bps: Some(u64::MAX),
            ..Source::default()
        };
        assert_eq!(huge.ladder(), vec![64, 96, 128, 160, 192, 256]);

        let uncommon_only = Encoders::Ready(vec![Encoder::codec(
            "pcm_s16le",
            "PCM 16-bit",
            false,
            true,
            None,
        )]);
        let mut app = at_audio(uncommon_only);
        app.open_encode(zero);
        let setup = app.encoding().expect("encode dialog");
        assert!(
            !EncodeAction::Widen.available(setup),
            "Widen must not be advertised when no common/copy shortlist exists"
        );
        let setup = app.encoding().expect("encode box open");
        assert!(setup.showing_all(), "empty shortlist must auto-widen");
        assert_eq!(setup.choices().len(), 1);
    }

    #[test]
    fn multipart_and_playlist_sources_are_not_encodable() {
        for flag in ["multiPart", "playlist"] {
            let state: crate::model::State = serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "fileName": "/tmp/DISC/00001.mpls", flag: true }],
                "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 1, "copy": true }]
            }))
            .expect("state");
            let mut app = App::new(state);
            app.learn_encoders(ffmpeg());
            assert!(app.encodable().is_none(), "{flag} must not be encodable");
        }
    }

    #[test]
    fn custom_timestamps_track_is_not_encodable_and_explains_refusal() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/show.mkv" }],
            "tracks": [{
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "trackId": 1,
                "copy": true,
                "timestamps": "/tmp/custom.txt"
            }]
        }))
        .expect("state");
        let mut app = App::new(state);
        app.learn_encoders(ffmpeg());
        assert!(app.encodable().is_none(), "custom timestamps must dim encode");
        app.focus = crate::app::Focus::Tracks;
        match app.plan(crate::app::Action::Encode) {
            Some(crate::app::Transition::Message(msg)) => {
                assert!(msg.contains("timestamps"), "unexpected message: {msg}");
            }
            other => panic!("expected explanatory refusal message, got {other:?}"),
        }
    }

    #[test]
    fn incomplete_source_is_not_encodable_and_explains_refusal_while_stale_stays_allowed() {
        for completeness in ["short", "sparse"] {
            let state: crate::model::State = serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "fileName": "/tmp/downloading.mkv", "completeness": completeness }],
                "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 1, "copy": true }],
            }))
            .expect("state");
            let mut app = App::new(state);
            app.learn_encoders(ffmpeg());
            assert!(app.encodable().is_none(), "{completeness} must not be encodable");
            app.focus = crate::app::Focus::Tracks;
            match app.plan(crate::app::Action::Encode) {
                Some(crate::app::Transition::Message(msg)) => {
                    assert!(msg.contains("incomplete"), "unexpected message for {completeness}: {msg}");
                }
                other => panic!("expected incomplete refusal for {completeness}, got {other:?}"),
            }
        }

        // Complete + stale stays encodable (advisory badge only).
        let stale_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/reencoded.mkv", "completeness": "complete", "stale": true }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 1, "copy": true }],
        }))
        .expect("stale state");
        let mut stale_app = App::new(stale_state);
        stale_app.learn_encoders(ffmpeg());
        assert!(stale_app.encodable().is_some(), "complete+stale must stay encodable");

        // Incomplete source also refuses subtitle extraction on `e` instead of prompting for overwrite.
        let sub_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/downloading.mkv", "completeness": "short" }],
            "tracks": [{
                "id": "t0",
                "type": "subtitles",
                "codec": "SubRip/SRT",
                "extractableExtension": "srt",
                "file": "f0",
                "trackId": 2,
                "copy": true
            }],
        }))
        .expect("sub state");
        let mut sub_app = App::new(sub_state);
        sub_app.focus = crate::app::Focus::Tracks;
        match sub_app.plan(crate::app::Action::Extract) {
            Some(crate::app::Transition::Message(msg)) => {
                assert!(msg.contains("incomplete"), "unexpected subtitle message: {msg}");
            }
            other => panic!("expected incomplete refusal for subtitle extract, got {other:?}"),
        }
    }

    #[test]
    fn codec_limits_cap_surround_and_low_bitrate_footnote_stays_empty() {
        let low = Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(48_000),
            ..Source::default()
        };
        let enc = Encode {
            track: "t0".into(),
            subject: "aud".into(),
            every: vec![Encoder::codec("libopus", "Opus", true, false, None)],
            all: false,
            at: 0,
            panel: EncodePanel::Codec,
            source_codec: None,
            source_quality: crate::model::AudioQuality::Lossy,
            bitrate_touched: false,
            downmix: encode_protocol::ChannelPlan::Keep,
            bitrates: low.ladder(),
            bitrate_at: low.default_rung(),
            source: low,
        };
        assert_eq!(enc.bitrate(), 64);
        assert!(enc.bitrate_footnote_lines().is_empty());

        let mut app = at_audio(Encoders::Ready(vec![
            Encoder::codec("libopus", "Opus", true, false, None),
            Encoder::codec(
                "libmp3lame",
                "MP3",
                true,
                false,
                caps(&["mono", "stereo"], &[48_000, 44_100]),
            ),
        ]));
        app.open_encode(five_one());
        app.step_encode(true);
        let mp3 = app.encoding().expect("mp3 encode dialog");
        assert!(mp3.bitrate() <= 320, "mp3 capped at 320: {}", mp3.bitrate());
        assert_eq!(
            mp3.selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
                encode_protocol::DownmixTarget::Stereo
            ))
        );
    }

    #[test]
    fn incompatible_encoder_explains_reason_and_disables_encode_across_containers() {
        let incompatible = Encoders::Incompatible(
            "mtx-encode at /usr/local/bin/mtx-encode speaks protocol 1, requires protocol 2"
                .to_owned(),
        );

        let vob_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{
                "id": "f0",
                "fileName": "/tmp/two.vob",
                "container": "MPEG-Programmdatenstrom",
                "containerId": "MPEG program stream"
            }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true }]
        }))
        .expect("vob state");
        assert!(
            vob_state.files[0].requires_stream_identity(),
            "translated container must still require stream identity via containerId"
        );
        let mut vob_app = App::new(vob_state);
        vob_app.learn_encoders(incompatible.clone());
        assert_eq!(vob_app.effect_of(Action::Encode), Effect::Local);
        assert_eq!(vob_app.act(Action::Encode), None);
        assert!(
            vob_app
                .message()
                .is_some_and(|msg| msg.contains("protocol 1")),
            "expected refusal naming incompatible protocol: {:?}",
            vob_app.message()
        );

        let mkv_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/film.mkv", "container": "Matroska" }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true }]
        }))
        .expect("mkv state");
        let mut mkv_app = App::new(mkv_state);
        mkv_app.learn_encoders(incompatible);
        assert_eq!(mkv_app.effect_of(Action::Encode), Effect::Local);
        assert_eq!(mkv_app.act(Action::Encode), None);
            assert!(
                mkv_app
                    .message()
                    .is_some_and(|msg| msg.contains("protocol 1")),
                "expected refusal naming incompatible protocol on Matroska: {:?}",
                mkv_app.message()
            );
        }

    #[test]
    fn downmix_cycles_channels_rescales_ladder_and_clears_on_passthrough() {
        use crossterm::event::{KeyCode, KeyModifiers};

        // 7.1 source offers keep -> 5.1 -> stereo -> mono.
        // `libopus` allows up to 256k/ch (2048k for 8ch), so 8ch default lands on 512k,
        // 5.1 lands on 384k, stereo lands on 128k, mono lands on 64k.
        use encode_protocol::{ChannelPlan, DownmixTarget, EncodeSpec};
        let mut app = at_audio(ffmpeg());
        app.open_encode(Source {
            channels: Some(8),
            layout: Some("7.1".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        let setup = app.encoding().expect("box");
        assert_eq!(
            setup.channel_options(),
            vec![
                ChannelPlan::Keep,
                ChannelPlan::Downmix(DownmixTarget::Surround51),
                ChannelPlan::Downmix(DownmixTarget::Stereo),
                ChannelPlan::Downmix(DownmixTarget::Mono),
            ]
        );
        assert_eq!(setup.selected_plan(), SelectedPlan::Plan(ChannelPlan::Keep));
        assert_eq!(setup.bitrate(), 512);

        // Tab through Codec -> Bitrate -> Channels, and BackTab wraps cleanly.
        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Bitrate);
        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Channels);
        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Codec);
        app.key_in_encode(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Channels);
        app.key_in_encode(KeyCode::BackTab, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Bitrate);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Channels);

        // Move down through 5.1 -> stereo -> mono inside Channels.
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("box");
        assert_eq!(
            setup.selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Surround51))
        );
        assert_eq!(setup.rungs(), &[192, 288, 384, 480, 576, 768]);
        assert_eq!(setup.bitrate(), 384);

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("box");
        assert_eq!(
            setup.selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Stereo))
        );
        assert_eq!(setup.rungs(), &[64, 96, 128, 160, 192, 256]);
        assert_eq!(setup.bitrate(), 128);

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("box");
        assert_eq!(
            setup.selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Mono))
        );
        assert_eq!(setup.rungs(), &[32, 48, 64, 80, 96, 128]);
        assert_eq!(setup.bitrate(), 64);

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                spec: EncodeSpec::transcode(
                    codec("libopus"),
                    Some(encode_protocol::Bitrate::parse("64k").unwrap()),
                    ChannelPlan::Downmix(DownmixTarget::Mono),
                )
                .unwrap(),
            })
        );

        // Uncapped codec (`aac`) steps 512k -> 384k -> 128k -> 64k cleanly across 8 -> 6 -> 2 -> 1 ch.
        app.open_encode(Source {
            channels: Some(8),
            layout: Some("7.1".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        app.step_encode(true);
        app.step_encode(true);
        assert_eq!(
            app.encoding().expect("box").choices()[app.encoding().expect("box").at()].name(),
            Some("aac")
        );
        assert_eq!(app.encoding().expect("box").bitrate(), 512, "8 ch * 64k uncapped");
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").bitrate(), 384, "6 ch * 64k uncapped");
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").bitrate(), 128, "2 ch * 64k uncapped");
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").bitrate(), 64, "1 ch * 64k uncapped");

        // Lossless FLAC skips Bitrate (`Right` goes Codec <-> Channels).
        app.open_encode(five_one());
        app.step_encode(true);
        assert_eq!(
            app.encoding().expect("box").enabled_panels(),
            vec![EncodePanel::Codec, EncodePanel::Channels]
        );
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Channels);
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(app.encoding().expect("box").panel(), EncodePanel::Codec);

        // On `libmp3lame` (max 2 ch), 7.1 omits impossible `keep` and `5.1`, leaving [stereo, mono].
        let mut mp3_app = at_audio(Encoders::Ready(vec![Encoder::codec(
            "libmp3lame",
            "MP3",
            true,
            false,
            caps(&["mono", "stereo"], &[48_000, 44_100]),
        )]));
        mp3_app.open_encode(Source {
            channels: Some(8),
            layout: Some("7.1".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        assert_eq!(
            mp3_app.encoding().expect("box").active_channel_options(),
            vec![
                ChannelPlan::Downmix(DownmixTarget::Stereo),
                ChannelPlan::Downmix(DownmixTarget::Mono),
            ]
        );
        assert_eq!(
            mp3_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Stereo))
        );
        mp3_app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        mp3_app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        mp3_app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            mp3_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Mono))
        );
        mp3_app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(
            mp3_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Stereo))
        );
        assert_eq!(
            mp3_app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                spec: EncodeSpec::transcode(
                    codec("libmp3lame"),
                    Some(encode_protocol::Bitrate::parse("128k").unwrap()),
                    ChannelPlan::Downmix(DownmixTarget::Stereo),
                )
                .unwrap(),
            })
        );

        // On `ac3` (max 6 ch), 7.1 omits impossible `keep` and defaults explicitly to 5.1.
        let mut ac3_app = at_audio(Encoders::Ready(vec![Encoder::codec(
            "ac3",
            "AC-3",
            true,
            false,
            caps(&["mono", "stereo", "5.1", "5.1(side)"], &[48_000, 44_100, 32_000]),
        )]));
        ac3_app.open_encode(Source {
            channels: Some(8),
            layout: Some("7.1".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        assert_eq!(
            ac3_app.encoding().expect("box").active_channel_options(),
            vec![
                ChannelPlan::Downmix(DownmixTarget::Surround51),
                ChannelPlan::Downmix(DownmixTarget::Stereo),
                ChannelPlan::Downmix(DownmixTarget::Mono),
            ]
        );
        assert_eq!(
            ac3_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Surround51))
        );
        assert!(
            ac3_app.encoding().expect("box").target_summary().ends_with("6 ch"),
            "{}",
            ac3_app.encoding().expect("box").target_summary()
        );
        assert!(matches!(
            ac3_app.commit_encode(),
            Some(Request::Encode { spec, .. })
                if spec.codec() == Some("ac3")
                    && spec.channels() == ChannelPlan::Downmix(DownmixTarget::Surround51)
        ));

        // Switching libopus -> ac3 -> libmp3lame -> libopus clamps explicitly while preserving `keep`.
        let mut switch_app = at_audio(Encoders::Ready(vec![
            Encoder::codec("libopus", "Opus", true, false, None),
            Encoder::codec(
                "ac3",
                "AC-3",
                true,
                false,
                caps(&["mono", "stereo", "5.1", "5.1(side)"], &[48_000, 44_100, 32_000]),
            ),
            Encoder::codec(
                "libmp3lame",
                "MP3",
                true,
                false,
                caps(&["mono", "stereo"], &[48_000, 44_100]),
            ),
        ]));
        switch_app.open_encode(Source {
            channels: Some(8),
            layout: Some("7.1".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        assert_eq!(
            switch_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Surround51))
        );
        switch_app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(
            switch_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Keep)
        );
        switch_app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            switch_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Surround51))
        );
        switch_app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            switch_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Stereo))
        );
        switch_app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        switch_app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(
            switch_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Keep)
        );

        // 10-ch Atmos source on libopus omits `keep` and defaults explicitly to 5.1 (6 ch).
        let mut atmos_app = at_audio(Encoders::Ready(vec![Encoder::codec(
            "libopus", "Opus", true, false, None,
        )]));
        atmos_app.open_encode(Source {
            channels: Some(10),
            layout: Some("5.1.4".to_owned()),
            bitrate_bps: Some(1_500_000),
            ..Source::default()
        });
        let atmos = atmos_app.encoding().expect("box");
        assert_eq!(
            atmos.active_channel_options(),
            vec![
                ChannelPlan::Downmix(DownmixTarget::Surround51),
                ChannelPlan::Downmix(DownmixTarget::Stereo),
                ChannelPlan::Downmix(DownmixTarget::Mono),
            ]
        );
        assert_eq!(
            atmos.selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Surround51))
        );
        assert_eq!(atmos.effective_channels(), Some(6));

        // Pass-through disables both Bitrate & Channels and clears channels on commit.
        let mut pass_app = at_audio(Encoders::Ready(vec![
            Encoder::copy("keep original stream"),
            Encoder::codec("libopus", "Opus", true, false, None),
        ]));
        pass_app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..Source::default()
        });
        assert!(pass_app.click_encode(EncodePanel::Codec, 1));
        assert!(pass_app.click_encode(EncodePanel::Channels, 1));
        assert_eq!(pass_app.encoding().expect("box").panel(), EncodePanel::Channels);
        assert_eq!(
            pass_app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(ChannelPlan::Downmix(DownmixTarget::Stereo))
        );
        assert!(pass_app.wheel_encode(EncodePanel::Bitrate, false));
        assert_eq!(pass_app.encoding().expect("box").panel(), EncodePanel::Channels);
        pass_app.step_encode(false);
        assert_eq!(pass_app.encoding().expect("box").panel(), EncodePanel::Codec);
        assert_eq!(pass_app.encoding().expect("box").selected_plan(), SelectedPlan::Copy);
        assert_eq!(
            pass_app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                spec: EncodeSpec::Copy,
            })
        );

        // Stereo source allows downmix to mono; 1 ch mono source disables Channels.
        let mut stereo = at_audio(ffmpeg());
        stereo.open_encode(Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(320_000),
            ..Source::default()
        });
        assert_eq!(
            stereo.encoding().expect("box").active_channel_options(),
            vec![ChannelPlan::Keep, ChannelPlan::Downmix(DownmixTarget::Mono)]
        );
        let mut mono = at_audio(ffmpeg());
        mono.open_encode(Source {
            channels: Some(1),
            layout: Some("mono".to_owned()),
            bitrate_bps: Some(128_000),
            ..Source::default()
        });
        assert!(!mono.encoding().expect("box").has_downmix());
        assert_eq!(
            mono.encoding().expect("box").enabled_panels(),
            vec![EncodePanel::Codec, EncodePanel::Bitrate]
        );
    }

    #[test]
    fn lossy_source_warns_only_for_lossless_targets() {
        let state_for = |codec: &str, codec_id: &str, channels: u16| -> crate::model::State {
            serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "fileName": "/tmp/film.mkv", "container": "Matroska" }],
                "tracks": [{
                    "id": "t0",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 1,
                    "codec": codec,
                    "copy": true,
                    "properties": { "codec_id": codec_id, "audio_channels": channels }
                }]
            }))
            .expect("state")
        };

        // Lossy 5.1 AC-3 (448k): cross-codec target (libopus) stays uncapped; lossless (flac) warns.
        let mut lossy_app = App::new(state_for("AC-3", "A_AC3", 6));
        lossy_app.learn_encoders(ffmpeg());
        lossy_app.open_encode(five_one());
        let s = lossy_app.encoding().expect("box");
        assert!(s.has_any_alert());
        assert_eq!(
            s.summary(),
            "AC-3 \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  libopus \u{b7} 384k (64k/ch) \u{b7} 6 ch"
        );
        assert_eq!(s.rungs(), &[192, 288, 384, 480, 576, 768]);
        assert!(s.bitrate_footnote_lines().is_empty());
        assert_eq!(s.alert(), None);

        // Switching to FLAC warns about inflating size.
        lossy_app.step_encode(true);
        let flac_s = lossy_app.encoding().expect("box");
        assert_eq!(
            flac_s.summary(),
            "AC-3 \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  flac \u{b7} lossless \u{b7} 6 ch"
        );
        assert_eq!(
            flac_s.alert(),
            Some(EncodeAlert::Warning(
                " \u{25b2} lossy \u{2192} lossless inflates size without recovering quality "
                    .to_owned()
            ))
        );

        // Lossless DTS-HD Master Audio (A_DTS!) has NO warning at all.
        let mut ma_app = App::new(state_for("DTS-HD Master Audio", "A_DTS", 6));
        ma_app.learn_encoders(ffmpeg());
        ma_app.open_encode(five_one());
        let ma = ma_app.encoding().expect("box");
        assert!(!ma.has_any_alert());
        assert_eq!(ma.alert(), None);
    }

    #[test]
    fn current_codec_and_bitrate_are_highlighted_preselected_and_never_jump() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/film.mkv", "container": "Matroska" }],
            "tracks": [{
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "trackId": 1,
                "codec": "AC-3",
                "copy": true,
                "properties": { "codec_id": "A_AC3", "audio_channels": 6 }
            }]
        }))
        .expect("state");

        let encoders = Encoders::Ready(vec![
            Encoder::codec("libopus", "Opus", true, false, None),
            Encoder::codec("ac3", "ATSC A/52A (AC-3)", true, false, None),
        ]);

        let mut app = App::new(state);
        app.learn_encoders(encoders);
        app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..Source::default()
        });

        // Opening directly preselects matching codec `ac3` (at == 1) and its 448k bitrate;
        // AC-3 ladder snaps illegal 288k to 256k; downmixing to stereo uses standard rungs.
        let ac3 = app.encoding().expect("box");
        assert!(!ac3.is_current_codec(Some("libopus")));
        assert!(ac3.is_current_codec(Some("ac3")));
        assert_eq!(ac3.at(), 1);
        assert_eq!(ac3.bitrate(), 448);
        assert_eq!(ac3.rungs(), &[192, 256, 384, 448]);

        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let ac3_stereo = app.encoding().expect("box");
        assert_eq!(
            ac3_stereo.selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
                encode_protocol::DownmixTarget::Stereo
            ))
        );
        assert_eq!(ac3_stereo.rungs(), &[64, 96, 128, 160, 192, 256]);
        assert_eq!(ac3_stereo.bitrate(), 128);
        assert!(ac3_stereo.bitrate_footnote_lines().is_empty());

        // Moving to libopus mono respects 256k/ch hard limit (drops 448k, defaults 64k).
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        app.step_encode(false);
        let opus_mono = app.encoding().expect("box");
        assert_eq!(opus_mono.at(), 0);
        assert_eq!(
            opus_mono.selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
                encode_protocol::DownmixTarget::Mono
            ))
        );
        assert!(!opus_mono.rungs().contains(&448));
        assert_eq!(opus_mono.bitrate(), 64);

        // Manually choosing 192k on 5.1 preserves 192k on stereo downmix; choosing 288k snaps to nearest (256k).
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(
            app.encoding().expect("box").selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Keep)
        );
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        // Set 192k (bottom rung) manually.
        for _ in 0..6 {
            app.key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        }
        assert_eq!(app.encoding().expect("box").bitrate(), 192);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.encoding().expect("box").bitrate(),
            192,
            "downmixing to stereo must keep chosen 192k"
        );

        // Select 288k on 5.1 -> stereo must snap to nearest rung (256k), not jump to 128k.
        app.key_in_encode(KeyCode::Up, KeyModifiers::NONE); // back to keep (6 ch)
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // 288k
        assert_eq!(app.encoding().expect("box").bitrate(), 288);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // stereo
        assert_eq!(app.encoding().expect("box").bitrate(), 256);

        // Stereo 96k -> mono caps at total source (96k) when same codec, while stereo 192k -> mono caps at 128k uncapped.
        app.open_encode(Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(96_000),
            ..Source::default()
        });
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // mono
        let mono_96 = app.encoding().expect("box");
        assert_eq!(
            mono_96.selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
                encode_protocol::DownmixTarget::Mono
            ))
        );
        // Same-codec (`AC-3 -> AC-3`) stereo 96k -> mono caps at total source (96k).
        assert_eq!(mono_96.rungs(), &[32, 48, 64, 80, 96]);
        assert_eq!(
            mono_96.bitrate_footnote_lines(),
            vec!["capped at".to_owned(), "source 96k".to_owned()]
        );

        app.open_encode(Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(192_000),
            ..Source::default()
        });
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // mono
        let mono_192 = app.encoding().expect("box");
        assert_eq!(
            mono_192.selected_plan(),
            SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
                encode_protocol::DownmixTarget::Mono
            ))
        );
        assert_eq!(mono_192.rungs(), &[32, 48, 64, 80, 96, 128]);
        assert!(mono_192.bitrate_footnote_lines().is_empty());
        assert!(mono_192.summary().contains("64k \u{b7} mono"), "{}", mono_192.summary());
        assert!(!mono_192.summary().contains("1 ch"), "{}", mono_192.summary());
        assert!(!mono_192.summary().contains("(64k/ch)"), "{}", mono_192.summary());

        // Mono source shows `keep (mono)` and omits `(Nk/ch)` on the source side.
        app.open_encode(Source {
            channels: Some(1),
            bitrate_bps: Some(96_000),
            ..Source::default()
        });
        let src_mono = app.encoding().expect("box");
        assert_eq!(
            src_mono.channel_option_label(encode_protocol::ChannelPlan::Keep),
            "keep (mono)"
        );
        assert_eq!(
            src_mono.source_summary(),
            "AC-3 \u{b7} 96k \u{b7} mono"
        );
    }

    #[test]
    fn tui_matches_sidecar_capabilities_for_aac_at_alac_pcm_and_unknown_channels() {
        let aac_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska" }],
            "tracks": [{
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "trackId": 1,
                "codec": "AAC",
                "copy": true,
                "properties": { "codec_id": "A_AAC/MPEG4/LC", "audio_channels": 8 }
            }]
        }))
        .expect("state");
        let encoders = Encoders::Ready(vec![
            Encoder::codec(
                "aac_at",
                "AAC (AudioToolbox)",
                true,
                false,
                caps(
                    &[
                        "mono", "stereo", "3.0", "4.0", "5.0(side)", "5.1(side)", "6.0", "6.1",
                        "7.0", "7.1(wide)", "quad", "octagonal",
                    ],
                    encode_protocol::AAC_AT_SAMPLE_RATES,
                ),
            ),
            Encoder::codec(
                "aac",
                "AAC (FFmpeg native)",
                true,
                false,
                caps(&[], &[96_000, 88_200, 64_000, 48_000, 44_100]),
            ),
            Encoder::codec(
                "alac",
                "ALAC",
                true,
                true,
                caps(
                    &["mono", "stereo", "3.0", "4.0", "5.0", "5.1", "6.1(back)", "7.1(wide)"],
                    &[],
                ),
            ),
            Encoder::codec("wavpack", "WavPack", true, true, None),
        ]);
        let mut app = App::new(aac_state);
        app.learn_encoders(encoders);

        // 7.1 AAC prefers `aac` (can keep 7.1) over `aac_at` (max 5.1 safe).
        app.open_encode(Source {
            channels: Some(8),
            bitrate_bps: Some(512_000),
            layout: Some("7.1".into()),
            sample_format: Some(encode_protocol::SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: Some(false),
        });
        let box_71 = app.encoding().expect("box");
        assert_eq!(box_71.at(), 1, "expected native aac preselected for 7.1");
        assert!(
            !box_71
                .feasible_plans_for(&box_71.every()[0])
                .contains(&encode_protocol::ChannelPlan::Keep)
        );
        assert!(
            !box_71
                .feasible_plans_for(&box_71.every()[2])
                .contains(&encode_protocol::ChannelPlan::Keep)
        );

        // Quad omits `keep` on `aac_at`.
        app.open_encode(Source {
            channels: Some(4),
            bitrate_bps: Some(384_000),
            layout: Some("quad".into()),
            sample_format: Some(encode_protocol::SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: Some(false),
        });
        let box_quad = app.encoding().expect("box");
        assert!(
            !box_quad
                .feasible_plans_for(&box_quad.every()[0])
                .contains(&encode_protocol::ChannelPlan::Keep)
        );

        // `wavpack` omits bitrate picker, uses Lossless in summaries, and sends EncodeSpec::no_bitrate.
        app.click_encode(EncodePanel::Codec, 3);
        let box_wv = app.encoding().expect("box");
        assert!(!box_wv.takes_bitrate());
        assert_eq!(box_wv.target_summary(), "wavpack \u{b7} lossless \u{b7} 4 ch");
        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t0".to_owned(),
                spec: encode_protocol::EncodeSpec::no_bitrate(
                    codec("wavpack"),
                    encode_protocol::ChannelPlan::Keep,
                ),
            })
        );

        // Unknown channel count shows `keep` without fabricating `2 ch`.
        app.open_encode(Source::default());
        let box_unknown = app.encoding().expect("box");
        assert_eq!(box_unknown.channel_options(), vec![encode_protocol::ChannelPlan::Keep]);
        assert_eq!(
            box_unknown.channel_option_label(encode_protocol::ChannelPlan::Keep),
            "keep"
        );
        assert!(!box_unknown.source_summary().contains("2 ch"));
        assert!(!box_unknown.target_summary().contains("2 ch"));
    }

    #[test]
    fn sample_rate_resampling_distinguishes_upsample_note_from_downsample_warning_and_blocks_unavailable() {
        let encoders = Encoders::Ready(vec![
            Encoder::codec(
                "libopus",
                "Opus",
                true,
                false,
                caps(&[], &[48_000, 24_000, 16_000, 12_000, 8_000]),
            ),
            Encoder::codec(
                "aac_at",
                "AAC (AudioToolbox)",
                true,
                false,
                caps(&["mono", "stereo"], encode_protocol::AAC_AT_SAMPLE_RATES),
            ),
            Encoder::codec(
                "aac",
                "AAC (FFmpeg native)",
                true,
                false,
                caps(&[], &[96_000, 88_200, 64_000, 48_000, 44_100]),
            ),
            Encoder::codec(
                "ac3",
                "AC-3",
                true,
                false,
                caps(&["mono", "stereo", "5.1"], &[48_000, 44_100, 32_000]),
            ),
            Encoder::codec("flac", "FLAC", true, true, None),
            Encoder::codec(
                "aptx",
                "aptX",
                false,
                false,
                caps(&["stereo"], &[48_000, 44_100]),
            ),
        ]);

        // 44.1 kHz -> libopus produces a soft Note (unavoidable upsample).
        let mut app = at_audio(encoders);
        app.open_encode(Source {
            channels: Some(2),
            bitrate_bps: Some(192_000),
            layout: Some("stereo".into()),
            sample_format: Some(encode_protocol::SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(44_100),
            lossless: Some(false),
        });
        app.click_encode(EncodePanel::Codec, 0);
        assert_eq!(
            app.encoding().expect("box").alert(),
            Some(EncodeAlert::Note("resamples 44.1 kHz \u{2192} 48 kHz".to_owned()))
        );

        // Lossy 96 kHz source: warns on downsampling and refuses float -> flac.
        app.open_encode(Source {
            channels: Some(2),
            bitrate_bps: Some(320_000),
            layout: Some("stereo".into()),
            sample_format: Some(encode_protocol::SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(96_000),
            lossless: Some(false),
        });
        assert!(app.encoding().expect("box").has_any_alert());
        for (idx, expected) in [
            (0, Some(EncodeAlert::Warning(" \u{25b2} resamples 96 kHz \u{2192} 48 kHz ".to_owned()))),
            (1, Some(EncodeAlert::Warning(" \u{25b2} resamples 96 kHz \u{2192} 48 kHz ".to_owned()))),
            (2, None),
            (3, Some(EncodeAlert::Warning(" \u{25b2} resamples 96 kHz \u{2192} 48 kHz ".to_owned()))),
            (
                4,
                Some(EncodeAlert::Warning(
                    " \u{25b2} lossy \u{2192} lossless inflates size without recovering quality "
                        .to_owned(),
                )),
            ),
        ] {
            app.click_encode(EncodePanel::Codec, idx);
            assert_eq!(app.encoding().expect("box").alert(), expected, "idx {idx}");
        }

        // Lossy 96 kHz integer source warns lossy -> lossless on flac.
        app.open_encode(Source {
            channels: Some(2),
            bitrate_bps: Some(320_000),
            layout: Some("stereo".into()),
            sample_format: Some(encode_protocol::SampleFormat::S16),
            bits_per_sample: None,
            sample_rate_hz: Some(96_000),
            lossless: Some(false),
        });
        app.click_encode(EncodePanel::Codec, 4);
        assert_eq!(
            app.encoding().expect("box").alert(),
            Some(EncodeAlert::Warning(
                " \u{25b2} lossy \u{2192} lossless inflates size without recovering quality "
                    .to_owned(),
            ))
        );

        // T4: Mono source + stereo-only declared codec is Unavailable, hides Enter start, and blocks commit.
        app.open_encode(Source {
            channels: Some(1),
            bitrate_bps: Some(128_000),
            layout: Some("mono".into()),
            sample_format: Some(encode_protocol::SampleFormat::S16),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: None,
        });
        app.widen_encode();
        app.click_encode(EncodePanel::Codec, 5);
        let setup = app.encoding().expect("unavailable box");
        assert_eq!(setup.selected_plan(), SelectedPlan::Unavailable);
        assert!(!EncodeAction::Start.available(setup));
        assert!(!setup.takes_bitrate());
        assert!(setup.target_summary().ends_with("\u{b7} unavailable"));
        assert_eq!(app.commit_encode(), None);
        assert!(app.encoding().is_some(), "unavailable commit must leave dialog open");
        assert!(app.message().is_some());
    }

    #[test]
    fn bitrate_ladders_do_not_cap_lossless_or_cross_codec_and_match_validate_bitrate() {
        let state_for = |codec_name: &str, codec_id: &str, channels: u64| -> crate::model::State {
            serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska" }],
                "tracks": [{
                    "id": "t0",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 0,
                    "codec": codec_name,
                    "copy": true,
                    "properties": { "codec_id": codec_id, "audio_channels": channels }
                }]
            }))
            .expect("state")
        };
        let list = Encoders::Ready(vec![
            Encoder::codec("libopus", "Opus", true, false, None),
            Encoder::codec("ac3", "AC-3", true, false, None),
            Encoder::codec("aac_at", "AAC (AudioToolbox)", true, false, None),
        ]);

        // 1. Quiet 5.1 lossless FLAC (439k BPS) keeps full Opus 192..768k and AC-3 192..640k.
        let mut flac_app = App::new(state_for("FLAC", "A_FLAC", 6));
        flac_app.learn_encoders(list.clone());
        flac_app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(439_597),
            lossless: Some(true),
            ..Source::default()
        });
        assert_eq!(flac_app.encoding().unwrap().rungs(), &[192, 288, 384, 480, 576, 768]);
        assert!(flac_app.encoding().unwrap().bitrate_footnote_lines().is_empty());
        flac_app.click_encode(EncodePanel::Codec, 1); // ac3
        assert_eq!(flac_app.encoding().unwrap().rungs(), &[192, 256, 384, 448, 576, 640]);
        assert_eq!(
            flac_app.encoding().unwrap().bitrate_footnote_lines(),
            vec!["capped at".to_owned(), "codec 640k".to_owned()]
        );

        // 2. Lossy 192k 5.1 Opus -> AC-3 is not capped at 192k.
        let mut opus_app = App::new(state_for("Opus", "A_OPUS", 6));
        opus_app.learn_encoders(list.clone());
        opus_app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(192_000),
            lossless: Some(false),
            ..Source::default()
        });
        opus_app.click_encode(EncodePanel::Codec, 1); // ac3
        assert_eq!(opus_app.encoding().unwrap().rungs(), &[192, 256, 384, 448, 576, 640]);

        // 3. Lossy 1509k 5.1 DTS -> aac_at does not inject 1509k.
        let mut dts_app = App::new(state_for("DTS", "A_DTS", 6));
        dts_app.learn_encoders(list.clone());
        dts_app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(1_509_000),
            lossless: Some(false),
            ..Source::default()
        });
        dts_app.click_encode(EncodePanel::Codec, 2); // aac_at
        assert_eq!(dts_app.encoding().unwrap().rungs(), &[192, 288, 384, 480, 576, 768]);

        // 4. Lossy 32k 5.1 AC-3 -> AC-3 never offers < 64k.
        let mut ac3_app = App::new(state_for("AC-3", "A_AC3", 6));
        ac3_app.learn_encoders(list);
        ac3_app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(32_000),
            lossless: Some(false),
            ..Source::default()
        });
        let rungs = ac3_app.encoding().unwrap().rungs().to_vec();
        assert!(rungs.iter().all(|&k| k >= 64), "5.1 AC-3 offered <64k: {rungs:?}");
        for k in rungs {
            let br = encode_protocol::Bitrate::from_kbps(std::num::NonZeroU32::new(k).unwrap()).unwrap();
            assert!(encode_protocol::validate_bitrate("ac3", br, Some(6), Some(48_000)).is_ok());
        }
    }

    #[test]
    fn review_fixes_lossy_fltp_truncation_priority_bitrate_persistence_and_mouse_clear() {
        use crossterm::event::{KeyCode, KeyModifiers};
        use encode_protocol::{EncoderCapabilities, SampleFormat};

        let encoders = Encoders::Ready(vec![
            Encoder::codec("libopus", "Opus", true, false, None),
            Encoder::codec(
                "aptx",
                "aptX",
                true,
                false,
                Some(EncoderCapabilities {
                    layouts: vec!["stereo".into()],
                    sample_rates: vec![],
                    sample_formats: vec![],
                }),
            ),
            Encoder::codec("aac", "AAC", true, false, None),
            Encoder::codec("flac", "FLAC", true, true, None),
            Encoder::codec("alac", "ALAC", true, true, None),
            Encoder::codec("extra", "Extra", false, false, None),
        ]);
        let mut app = at_audio(encoders);

        // Lossy fltp source allows flac and warns lossy -> lossless.
        app.open_encode(Source {
            channels: Some(2),
            bitrate_bps: Some(192_000),
            layout: Some("stereo".into()),
            sample_format: Some(SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: Some(false),
        });
        app.click_encode(EncodePanel::Codec, 3); // flac
        assert_ne!(app.encoding().unwrap().selected_plan(), SelectedPlan::Unavailable);
        assert!(
            app.encoding()
                .unwrap()
                .alert()
                .is_some_and(|a| a.text().contains("lossy"))
        );

        // Stepping across Unavailable (`aptx`) preserves a custom bitrate on `libopus` -> `aac`.
        app.open_encode(Source {
            channels: Some(1),
            bitrate_bps: Some(256_000),
            layout: Some("mono".into()),
            sample_format: Some(SampleFormat::Fltp),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: Some(false),
        });
        app.click_encode(EncodePanel::Codec, 0); // libopus
        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // pick custom rung
        let custom = app.encoding().unwrap().bitrate();
        app.key_in_encode(KeyCode::BackTab, KeyModifiers::SHIFT);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // aptx (Unavailable)
        assert_eq!(app.encoding().unwrap().selected_plan(), SelectedPlan::Unavailable);
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE); // aac
        assert_eq!(app.encoding().unwrap().bitrate(), custom);

        // Clicking/scrolling clears stale error messages.
        app.set_error("stale error".to_owned());
        app.click_encode(EncodePanel::Codec, 0);
        assert!(app.message().is_none());
        app.set_error("stale error".to_owned());
        app.wheel_encode(EncodePanel::Codec, true);
        assert!(app.message().is_none());
        app.set_error("stale error".to_owned());
        app.focus_encode_panel(EncodePanel::Codec);
        assert!(app.message().is_none());
        app.set_error("stale error".to_owned());
        app.step_encode(false);
        assert!(app.message().is_none());

        // Rollback widen reverts optimistic `all = true`; empty refresh closes modal.
        assert!(app.widen_encode());
        assert!(app.encoding().unwrap().showing_all());
        app.rollback_encode_widen();
        assert!(!app.encoding().unwrap().showing_all());

        // 7.1 s32 lossless + alac reports 24-bit truncation rather than layout error.
        app.open_encode(Source {
            channels: Some(8),
            bitrate_bps: Some(4_000_000),
            layout: Some("7.1".into()),
            sample_format: Some(SampleFormat::S32),
            bits_per_sample: None,
            sample_rate_hz: Some(48_000),
            lossless: Some(true),
        });
        app.click_encode(EncodePanel::Codec, 4); // alac
        let alert = app.encoding().unwrap().alert().expect("alert").text().to_owned();
        assert!(alert.contains("24-bit"), "expected truncation error, got {alert}");

        app.refresh_encoder_capabilities(Vec::new());
        assert!(app.encoding().is_none(), "empty refresh must close encode dialog");
    }
}

