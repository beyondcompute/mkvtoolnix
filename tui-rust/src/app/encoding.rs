use crate::command::Request;

use super::surface::{SurfaceBinding, find_surface_action, surface_keys_row, surface_plain};
use super::{App, Mode, Row};

/// Availability and failure state of the audio encoder sidecar (`mtx-encode`).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Encoders {
    #[default]
    Unasked,
    Missing(Vec<String>),
    Unstartable(String),
    NoFfmpeg,
    Ready {
        encoders: Vec<Encoder>,
        stream_identity: bool,
    },
}

impl Encoders {
    pub fn ready(&self) -> Option<&[Encoder]> {
        match self {
            Self::Ready { encoders, .. } if !encoders.is_empty() => Some(encoders),
            _ => None,
        }
    }

    pub fn supports_stream_identity(&self) -> bool {
        matches!(
            self,
            Self::Ready {
                stream_identity: true,
                ..
            }
        )
    }

    /// Diagnostic message explaining why encoding is unavailable, or `None` when ready.
    pub fn why(&self) -> Option<String> {
        match self {
            Self::Ready { encoders, .. } if !encoders.is_empty() => None,
            Self::Ready { .. } => Some("ffmpeg reports no audio encoders".to_owned()),
            Self::Unasked => Some("the encoder has not been asked yet".to_owned()),
            Self::NoFfmpeg => {
                Some("no ffmpeg on this machine — install it to re-encode".to_owned())
            }
            Self::Unstartable(why) => Some(format!("the encoder sidecar would not start: {why}")),
            Self::Missing(looked) => Some(format!(
                "mtx-encode is not built — run `cargo build` at the repository root (looked in {})",
                looked.join(", ")
            )),
        }
    }

    pub fn why_for(&self, needs_stream_identity: bool) -> Option<String> {
        if let Some(why) = self.why() {
            return Some(why);
        }
        if needs_stream_identity && !self.supports_stream_identity() {
            return Some(
                "re-encoding MPEG-PS/MPEG-TS audio requires a newer mtx-encode sidecar (missing stream-identity capability)"
                    .to_owned(),
            );
        }
        None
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

/// One audio encoder reported by the sidecar (`name: None` represents stream copy).
#[derive(Debug, Clone, PartialEq)]
pub struct Encoder {
    pub name: Option<String>,
    pub description: String,
    pub common: bool,
    pub lossless: bool,
}

/// Known channel and bitrate ceiling for an audio encoder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodecLimits {
    pub max_channels: Option<u16>,
    pub max_bitrate_kbps: Option<u32>,
}

impl CodecLimits {
    pub fn of(codec: &str) -> Self {
        match codec {
            "libmp3lame" | "mp3" => Self {
                max_channels: Some(2),
                max_bitrate_kbps: Some(320),
            },
            "ac3" | "ac3_fixed" => Self {
                max_channels: Some(6),
                max_bitrate_kbps: Some(640),
            },
            "eac3" => Self {
                max_channels: Some(6),
                max_bitrate_kbps: None,
            },
            "aac_at" => Self {
                max_channels: Some(8),
                max_bitrate_kbps: None,
            },
            "libopus" => Self {
                max_channels: Some(8),
                max_bitrate_kbps: Some(510),
            },
            _ => Self::default(),
        }
    }
}

/// Channel count and bitrate of the source audio stream being re-encoded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
}

impl Source {
    pub fn channels(&self) -> u16 {
        self.channels.unwrap_or(2).max(1)
    }

    pub fn effective_channels(&self, limits: CodecLimits) -> u16 {
        limits
            .max_channels
            .map_or(self.channels(), |cap| self.channels().min(cap))
            .max(1)
    }

    pub fn ladder_for(&self, limits: CodecLimits) -> Vec<u32> {
        const PER_CHANNEL: [u32; 6] = [32, 48, 64, 80, 96, 128];

        let channels = u32::from(self.effective_channels(limits));
        let mut values: Vec<u32> = PER_CHANNEL.iter().map(|each| each * channels).collect();

        let source_cap = self
            .bitrate_bps
            .filter(|bits| *bits > 0)
            .map(|bits| u32::try_from(bits / 1000).unwrap_or(u32::MAX));
        let cap = match (source_cap, limits.max_bitrate_kbps) {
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

    /// Bitrate ladder in kbps scaled by channel count and capped at the source bitrate.
    pub fn ladder(&self) -> Vec<u32> {
        self.ladder_for(CodecLimits::default())
    }

    pub fn default_rung_for(&self, limits: CodecLimits) -> usize {
        let wanted = 64 * u32::from(self.effective_channels(limits));
        let ladder = self.ladder_for(limits);

        ladder
            .iter()
            .position(|value| *value == wanted)
            .unwrap_or(ladder.len().saturating_sub(1))
    }

    /// Default ladder index (64 kbps per channel, or the highest rung allowed by the source cap).
    pub fn default_rung(&self) -> usize {
        self.default_rung_for(CodecLimits::default())
    }
}

/// State of the re-encode settings dialog for a single audio track.
#[derive(Debug, Clone, PartialEq)]
pub struct Encode {
    pub(super) track: String,
    pub(super) subject: String,
    pub(super) every: Vec<Encoder>,
    pub(super) all: bool,
    pub(super) at: usize,
    pub(super) source: Source,
    pub(super) bitrates: Vec<u32>,
    pub(super) bitrate_at: usize,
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
            .filter(|choice| self.all || choice.common || choice.name.is_none())
            .collect()
    }

    pub fn has_more(&self) -> bool {
        self.every
            .iter()
            .any(|choice| !choice.common && choice.name.is_some())
    }

    pub fn showing_all(&self) -> bool {
        self.all
    }

    fn codec_limits(&self) -> CodecLimits {
        self.choices()
            .get(self.at)
            .and_then(|choice| choice.name.as_deref())
            .map(CodecLimits::of)
            .unwrap_or_default()
    }

    fn refresh_ladder(&mut self) {
        let lossy = self
            .choices()
            .get(self.at)
            .is_some_and(|choice| choice.name.is_some() && !choice.lossless);
        if !lossy {
            return;
        }
        let limits = self.codec_limits();
        let next = self.source.ladder_for(limits);
        if next != self.bitrates {
            self.bitrates = next;
            self.bitrate_at = self.source.default_rung_for(limits);
        }
    }

    /// Toggles between the common shortlist and all encoders, preserving the selected codec by name.
    fn widen(&mut self) {
        if !self.all && !self.has_more() {
            return;
        }
        if self.all && !self.every.iter().any(|choice| choice.common || choice.name.is_none()) {
            return;
        }

        let was = self
            .choices()
            .get(self.at)
            .and_then(|choice| choice.name.clone());
        self.all = !self.all;

        self.at = was
            .and_then(|name| {
                self.choices()
                    .iter()
                    .position(|choice| choice.name.as_deref() == Some(name.as_str()))
            })
            .unwrap_or(0);
        self.refresh_ladder();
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

    pub fn bitrate_note(&self) -> String {
        self.note_for(self.bitrate())
    }

    pub fn note_for(&self, rung: u32) -> String {
        self.note_for_limits(rung, self.codec_limits(), &self.bitrates)
    }

    fn note_for_limits(&self, rung: u32, limits: CodecLimits, rungs: &[u32]) -> String {
        let source_channels = self.source.channels();
        let channels = self.source.effective_channels(limits);
        let each = rung / u32::from(channels).max(1);
        let downmix = (channels < source_channels)
            .then(|| format!("downmixed from {source_channels} ch"));

        let source_note = match self.source.bitrate_bps.filter(|bits| *bits > 0) {
            Some(bits) => {
                let src_kbps = u32::try_from(bits / 1000).unwrap_or(u32::MAX);
                if Self::rungs_capped_at_source(rungs, channels, src_kbps) {
                    Some(format!("capped at source {src_kbps}k"))
                } else {
                    Some(format!("source {src_kbps}k"))
                }
            }
            None => None,
        };

        match (downmix, source_note) {
            (Some(dm), Some(src)) => format!("{channels} ch, {each}k each ({dm}; {src})"),
            (Some(dm), None) => format!("{channels} ch, {each}k each ({dm})"),
            (None, Some(src)) => format!("{channels} ch, {each}k each ({src})"),
            (None, None) => format!("{channels} ch, {each}k each"),
        }
    }

    /// Returns the widest bitrate ribbon + note across all available encoders so the
    /// dialog width stays constant regardless of which codec row is highlighted.
    pub fn widest_bitrate_row(&self) -> String {
        let mut widest = " bitrate (kb/s)  \u{2014}".to_owned();
        let mut best_len = crate::layout::display_width(&widest);

        for choice in &self.every {
            let Some(name) = choice.name.as_deref() else {
                continue;
            };
            if choice.lossless {
                continue;
            }
            let limits = CodecLimits::of(name);
            let rungs = self.source.ladder_for(limits);
            if rungs.is_empty() {
                continue;
            }
            let ribbon: String = rungs
                .iter()
                .map(|rung| format!(" {rung} "))
                .collect::<Vec<_>>()
                .join("");
            let note = rungs
                .iter()
                .map(|rung| self.note_for_limits(*rung, limits, &rungs))
                .max_by_key(|note| crate::layout::display_width(note))
                .unwrap_or_default();
            let candidate = format!(" {ribbon}   {note}");
            let len = crate::layout::display_width(&candidate);
            if len > best_len {
                best_len = len;
                widest = candidate;
            }
        }
        widest
    }

    fn rungs_capped_at_source(rungs: &[u32], channels: u16, source_kbps: u32) -> bool {
        const TOP_PER_CHANNEL: u32 = 128;
        let full = TOP_PER_CHANNEL * u32::from(channels).max(1);
        rungs
            .last()
            .is_some_and(|top| *top <= source_kbps && *top < full)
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
        self.choices()
            .get(self.at)
            .is_some_and(|choice| choice.name.is_some() && !choice.lossless)
            && !self.bitrates.is_empty()
    }

    fn step(&mut self, down: bool) {
        let shown = self.choices().len();

        self.at = match down {
            true => (self.at + 1).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(1),
        };
        self.refresh_ladder();
    }

    fn jump(&mut self, end: bool) {
        let shown = self.choices().len();
        self.at = if end { shown.saturating_sub(1) } else { 0 };
        self.refresh_ladder();
    }

    fn page(&mut self, down: bool) {
        const PAGE: usize = 10;
        let shown = self.choices().len();
        self.at = match down {
            true => (self.at + PAGE).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(PAGE),
        };
        self.refresh_ladder();
    }

    pub(crate) fn step_rate(&mut self, right: bool) {
        if !self.takes_bitrate() {
            return;
        }

        self.bitrate_at = match right {
            true => (self.bitrate_at + 1).min(self.bitrates.len().saturating_sub(1)),
            false => self.bitrate_at.saturating_sub(1),
        };
    }
}

/// Actions inside the re-encode dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeAction {
    Move(bool),
    Jump(bool),
    Page(bool),
    Rate(bool),
    Widen,
    Start,
    Cancel,
}

impl EncodeAction {
    fn available(self, setup: &Encode) -> bool {
        match self {
            Self::Rate(_) => setup.takes_bitrate(),
            Self::Widen => {
                setup.has_more()
                    && setup
                        .every
                        .iter()
                        .any(|choice| choice.common || choice.name.is_none())
            }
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
    surface_plain(crossterm::event::KeyCode::Left, EncodeAction::Rate(false), None),
    surface_plain(crossterm::event::KeyCode::Right, EncodeAction::Rate(true), None),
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
        EncodeAction::Move(false) => "choose",
        EncodeAction::Widen if showing_all => WIDEN_BACK,
        EncodeAction::Widen => "all codecs",
        EncodeAction::Start => "start",
        EncodeAction::Cancel => "cancel",
        EncodeAction::Move(true)
        | EncodeAction::Jump(_)
        | EncodeAction::Page(_)
        | EncodeAction::Rate(_) => return None,
    })
}

pub fn encode_keys_row(setup: &Encode) -> String {
    surface_keys_row(ENCODE_KEYS, |action| {
        action
            .available(setup)
            .then(|| encode_label(action, setup.showing_all()))
            .flatten()
    })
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

    pub fn supports_stream_identity(&self) -> bool {
        self.encoders.supports_stream_identity()
    }

    pub fn open_encode(&mut self, source: Source) {
        let Some(track) = self.encodable() else {
            return;
        };

        let language = track
            .stream()
            .map(|stream| stream.language().to_owned())
            .unwrap_or_default();
        let codec = track.codec_display();
        let subject = match (language.is_empty(), codec.is_empty()) {
            (false, false) => format!("{language} \u{b7} {codec}"),
            (false, true) => language,
            (true, false) => codec,
            (true, true) => track.id.clone(),
        };

        let every = self.encoders.ready().unwrap_or_default().to_vec();
        let all = !every.iter().any(|choice| choice.common || choice.name.is_none());

        let mut encode = Encode {
            track: track.id.clone(),
            subject,
            every,
            all,
            at: 0,
            bitrates: source.ladder(),
            bitrate_at: source.default_rung(),
            source,
        };
        encode.refresh_ladder();
        self.mode = Mode::Encoding(encode);
    }

    pub fn step_encode(&mut self, down: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step(down);
                true
            }
            _ => false,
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
                self.step_encode(down);
            }
            EncodeAction::Jump(end) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.jump(end);
                }
            }
            EncodeAction::Page(down) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.page(down);
                }
            }
            EncodeAction::Rate(right) => {
                self.rate_encode(right);
            }
            EncodeAction::Widen => {
                self.widen_encode();
            }
            EncodeAction::Cancel => self.stop_encoding(),
            EncodeAction::Start => return self.commit_encode(),
        }

        None
    }

    pub fn rate_encode(&mut self, right: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step_rate(right);
                true
            }
            _ => false,
        }
    }

    pub fn widen_encode(&mut self) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.widen();
                true
            }
            _ => false,
        }
    }

    pub fn stop_encoding(&mut self) {
        self.mode = Mode::Browsing;
    }

    pub fn commit_encode(&mut self) -> Option<Request> {
        let Mode::Encoding(setup) = std::mem::take(&mut self.mode) else {
            return None;
        };
        let codec = setup.choices().get(setup.at)?.name.clone();
        let takes = setup.takes_bitrate();
        let bitrate = takes.then(|| format!("{}k", setup.bitrate()));

        Some(Request::Encode {
            track: setup.track,
            bitrate,
            codec,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Effect, Focus};
    use super::*;

    fn ffmpeg() -> Encoders {
        Encoders::Ready {
            encoders: vec![
                Encoder {
                    name: Some("libopus".to_owned()),
                    description: "Opus".to_owned(),
                    common: true,
                    lossless: false,
                },
                Encoder {
                    name: Some("flac".to_owned()),
                    description: "FLAC".to_owned(),
                    common: true,
                    lossless: true,
                },
                Encoder {
                    name: Some("aac".to_owned()),
                    description: "AAC".to_owned(),
                    common: true,
                    lossless: false,
                },
                // Off the shortlist, as most of ffmpeg's are.
                Encoder {
                    name: Some("adpcm_adx".to_owned()),
                    description: "ADX".to_owned(),
                    common: false,
                    lossless: false,
                },
            ],
            stream_identity: true,
        }
    }

    /// A six-channel source at 448k, which is where the reported fault was:
    /// one bitrate for every channel count meant 128k spread over 5.1.
    fn five_one() -> Source {
        Source {
            channels: Some(6),
            bitrate_bps: Some(448_000),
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
    fn each_way_of_having_no_encoder_says_a_different_thing() {
        // The fault this type exists for.
        let reasons: Vec<String> = [
            Encoders::Unasked,
            Encoders::Missing(vec!["/nowhere/mtx-encode".to_owned()]),
            Encoders::Unstartable("broken pipe".to_owned()),
            Encoders::NoFfmpeg,
            Encoders::Ready {
                encoders: Vec::new(),
                stream_identity: true,
            },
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
            setup.choices()[0].name.is_some(),
            "the list starts with a real encoder"
        );

        // Onto the lossless one, which has every bit it started with and so no rate to choose.
        let lossless = setup
            .choices()
            .iter()
            .position(|choice| choice.name.as_deref() == Some("flac"))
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
                codec: Some("flac".to_owned()),
                bitrate: None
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
            setup.bitrate_note().contains("6 ch"),
            "it says what the number is made of: {}",
            setup.bitrate_note()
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
        };
        assert_eq!(
            stereo.ladder()[stereo.default_rung()],
            128,
            "64k a channel over two"
        );
    }

    #[test]
    fn a_lossless_encoder_is_offered_no_bitrate() {
        // ffmpeg ignores `-b:a` for FLAC, so the field was a control that did nothing -- and the tell was that nobody had asked what the field meant, only whether there was a codec.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.step_encode(true);

        let setup = app.encoding().expect("the box");
        assert_eq!(setup.choices()[setup.at()].name.as_deref(), Some("flac"));
        assert!(!setup.takes_bitrate(), "flac was offered a bitrate");

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                codec: Some("flac".to_owned()),
                bitrate: None
            }),
            "a bitrate was sent for a lossless encoder"
        );
    }

    #[test]
    fn the_bitrate_field_steps_through_the_ladder() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        // No travelling first: the rate belongs to whichever codec is chosen, and the keys that set it are live the moment one is.
        assert!(app.encoding().expect("the box").takes_bitrate());
        // The default is already the top rung here: 64k a channel is 384k, and a 448k source leaves no room above it.
        let was = app.encoding().unwrap().bitrate();

        // Sideways, because the ladder is drawn sideways.
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        assert!(
            app.encoding().unwrap().bitrate() < was,
            "left did not go down the ladder"
        );

        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            was,
            "and right came back"
        );

        // The ends hold.
        for _ in 0..20 {
            app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        }
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            192,
            "the bottom rung is 32k a channel"
        );

        // Up and down belong to the codec list and never touch the rate.
        let held = app.encoding().expect("the box").bitrate();
        let on = app.encoding().expect("the box").at();
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("the box");
        assert_ne!(setup.at(), on, "down moves through the codecs");
        assert_eq!(setup.bitrate(), held, "and does not step the ladder");
    }

    #[test]
    fn choosing_a_codec_and_then_its_rate_keeps_the_codec() {
        // The whole job of this box, and the thing it could not do.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        // libopus leads the shortlist, and it is lossy, so it has a rate.
        let wanted = app
            .encoding()
            .and_then(|setup| setup.choices().get(setup.at()).and_then(|c| c.name.clone()))
            .expect("a named encoder");
        assert_eq!(wanted, "libopus", "the fixture's first encoder");

        // And down a rung, with no journey in between: left and right set the rate of whatever the list is on.
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);

        let request = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::Encode { codec, bitrate, .. }) = request else {
            panic!("enter did not start the job: {request:?}");
        };

        assert_eq!(
            codec,
            Some(wanted.clone()),
            "the codec changed while the rate was being chosen"
        );
        assert!(bitrate.is_some(), "and it carries the rate that was chosen");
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

        // And from the rate, with the same key meaning the same thing.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);

        let from_the_rate = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(from_the_rate, Some(Request::Encode { .. })),
            "and after setting a rate: {from_the_rate:?}"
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
            .map(|i| Encoder {
                name: Some(format!("codec_{i:02}")),
                description: format!("Codec {i}"),
                common: true,
                lossless: false,
            })
            .collect();
        let mut app = at_audio(Encoders::Ready {
            encoders,
            stream_identity: true,
        });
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
        };
        assert_eq!(zero.ladder(), vec![64, 96, 128, 160, 192, 256]);

        let huge = Source {
            channels: Some(2),
            bitrate_bps: Some(u64::MAX),
        };
        assert_eq!(huge.ladder(), vec![64, 96, 128, 160, 192, 256]);

        let uncommon_only = Encoders::Ready {
            encoders: vec![Encoder {
                name: Some("pcm_s16le".to_owned()),
                description: "PCM 16-bit".to_owned(),
                common: false,
                lossless: true,
            }],
            stream_identity: true,
        };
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
        sub_app.learn_extract_subtitle(true);
        sub_app.focus = crate::app::Focus::Tracks;
        match sub_app.plan(crate::app::Action::Extract) {
            Some(crate::app::Transition::Message(msg)) => {
                assert!(msg.contains("incomplete"), "unexpected subtitle message: {msg}");
            }
            other => panic!("expected incomplete refusal for subtitle extract, got {other:?}"),
        }
    }

    #[test]
    fn codec_limits_cap_surround_and_low_bitrate_note_does_not_claim_capped() {
        let low = Source {
            channels: Some(2),
            bitrate_bps: Some(48_000),
        };
        let enc = Encode {
            track: "t0".into(),
            subject: "aud".into(),
            every: vec![Encoder {
                name: Some("libopus".into()),
                description: "Opus".into(),
                common: true,
                lossless: false,
            }],
            all: false,
            at: 0,
            bitrates: low.ladder(),
            bitrate_at: low.default_rung(),
            source: low,
        };
        assert_eq!(enc.bitrate(), 64);
        assert_eq!(enc.bitrate_note(), "2 ch, 32k each (source 48k)");

        let mut app = at_audio(Encoders::Ready {
            encoders: vec![
                Encoder {
                    name: Some("libopus".into()),
                    description: "Opus".into(),
                    common: true,
                    lossless: false,
                },
                Encoder {
                    name: Some("libmp3lame".into()),
                    description: "MP3".into(),
                    common: true,
                    lossless: false,
                },
            ],
            stream_identity: true,
        });
        app.open_encode(five_one());
        app.step_encode(true);
        let mp3 = app.encoding().expect("mp3 encode dialog");
        assert!(mp3.bitrate() <= 320, "mp3 capped at 320: {}", mp3.bitrate());
        assert!(
            mp3.bitrate_note().contains("downmixed from 6 ch"),
            "expected downmix notice, got {}",
            mp3.bitrate_note()
        );
    }

    #[test]
    fn mpeg_ps_requires_stream_identity_capability_while_other_containers_do_not() {
        let older_sidecar = Encoders::Ready {
            encoders: vec![Encoder {
                name: Some("libopus".to_owned()),
                description: "Opus".to_owned(),
                common: true,
                lossless: false,
            }],
            stream_identity: false,
        };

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
        vob_app.learn_encoders(older_sidecar.clone());
        assert_eq!(vob_app.effect_of(Action::Encode), Effect::Local);
        assert_eq!(vob_app.act(Action::Encode), None);
        assert!(
            vob_app
                .message()
                .is_some_and(|msg| msg.contains("stream-identity")),
            "expected refusal on MPEG-PS without stream-identity capability: {:?}",
            vob_app.message()
        );

        let mkv_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/film.mkv", "container": "Matroska" }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true }]
        }))
        .expect("mkv state");
        let mut mkv_app = App::new(mkv_state);
        mkv_app.learn_encoders(older_sidecar.clone());
        assert!(
            matches!(
                mkv_app.effect_of(Action::Encode),
                Effect::Ask(Request::ProbeSource { .. })
            ),
            "non-MPEG-PS/TS containers must remain encodable without stream-identity"
        );

        let ts_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{
                "id": "f0",
                "fileName": "/tmp/clip.ts",
                "container": "MPEG-Transportstrom",
                "containerId": "MPEG transport stream"
            }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true }]
        }))
        .expect("ts state");
        assert!(
            ts_state.files[0].requires_stream_identity(),
            "translated MPEG-TS container must require stream identity via containerId"
        );
        let mut ts_app = App::new(ts_state);
        ts_app.learn_encoders(older_sidecar);
        assert_eq!(ts_app.effect_of(Action::Encode), Effect::Local);
        assert_eq!(ts_app.act(Action::Encode), None);
        assert!(
            ts_app
                .message()
                .is_some_and(|msg| msg.contains("stream-identity")),
            "expected refusal on MPEG-TS without stream-identity capability: {:?}",
            ts_app.message()
        );
    }
}

