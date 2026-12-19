//! The dispatch loop.
//!
//! Stdout is the protocol stream, so nothing else may write to it -- ffmpeg's
//! output is read into memory and reported as notifications rather than
//! inherited. That is the same rule `mkvtoolnix-core`'s main.cpp keeps by
//! redirecting `g_mm_stdio` to stderr, and for the same reason.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use encode_protocol as wire;

use crate::ffmpeg::{self, EncoderInfo, Ffmpeg, Job, Running};

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Every write goes through this. A notification from the encoding thread and a
/// reply from the dispatch thread would otherwise interleave mid-frame, which
/// is unrecoverable rather than merely wrong.
struct Output {
    lock: Mutex<()>,
}

impl Output {
    fn send(&self, message: &Value) {
        let _held = self.lock.lock().unwrap_or_else(|error| error.into_inner());

        let body = serde_json::to_vec(message).unwrap_or_default();
        let mut stdout = std::io::stdout().lock();

        let _ = rpc_framing::write_frame(&mut stdout, &body);
        let _ = stdout.flush();
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Marks `state` idle before flushing the final notification frame while
    /// holding `self.lock`, so a client reacting immediately to `encode.finished`
    /// cannot race into `encode.run` and hit a spurious `-32012` busy error.
    fn notify_and_mark_idle(&self, method: &str, params: Value, state: &State) {
        let _held = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        state.mark_idle();

        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let body = serde_json::to_vec(&message).unwrap_or_default();
        let mut stdout = std::io::stdout().lock();

        let _ = rpc_framing::write_frame(&mut stdout, &body);
        let _ = stdout.flush();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RunPhase {
    #[default]
    Idle,
    Running,
    Stopping,
    Finishing,
}

#[derive(Default)]
struct StateInner {
    phase: RunPhase,
    child: Option<std::process::Child>,
}

/// Static `ffmpeg` binary and capability probes cached for the lifetime of the sidecar.
#[derive(Default)]
struct FfmpegCache {
    ffmpeg: Option<Ffmpeg>,
    lossless: Option<HashSet<String>>,
    encoders: Option<Vec<(String, String)>>,
    encoders_info: HashMap<String, EncoderInfo>,
}

/// What is running, if anything. One at a time: encoding is bound by the disk
/// and the CPU alike, and two at once finish later than two in a row.
#[derive(Default)]
struct State {
    encoding: AtomicBool,
    stopping: AtomicBool,
    inner: Mutex<StateInner>,
    /// Kept so shutdown can wait until the child has been reaped and its
    /// reserved output has either become complete or been removed.
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    capabilities: Mutex<FfmpegCache>,
}

/// Typed JSON-RPC error returned by sidecar dispatch handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RpcError {
    InvalidParams(String),
    MethodNotFound(String),
    Internal(String),
    FfmpegUnavailable(String),
    NothingToStop,
    AlreadyRunning,
    OutputReserveFailed(String),
}

impl RpcError {
    const fn code(&self) -> i64 {
        match self {
            Self::InvalidParams(_) => -32602,
            Self::MethodNotFound(_) => -32601,
            Self::Internal(_) => -32603,
            Self::FfmpegUnavailable(_) => -32010,
            Self::NothingToStop => -32011,
            Self::AlreadyRunning => -32012,
            Self::OutputReserveFailed(_) => -32013,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::InvalidParams(msg)
            | Self::MethodNotFound(msg)
            | Self::Internal(msg)
            | Self::FfmpegUnavailable(msg)
            | Self::OutputReserveFailed(msg) => msg,
            Self::NothingToStop => "nothing is running",
            Self::AlreadyRunning => "an encode is already running",
        }
    }
}

impl State {
    fn ffmpeg(&self) -> Option<Ffmpeg> {
        if let Some(found) = self
            .capabilities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ffmpeg
            .clone()
        {
            return Some(found);
        }
        let found = Ffmpeg::find()?;
        let mut cache = self.capabilities.lock().unwrap_or_else(|e| e.into_inner());
        Some(cache.ffmpeg.get_or_insert(found).clone())
    }

    fn lossless_encoders(&self, found: &Ffmpeg) -> Result<HashSet<String>, RpcError> {
        if let Some(cached) = self
            .capabilities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lossless
            .clone()
        {
            return Ok(cached);
        }
        let discovered = found
            .lossless_encoders()
            .map_err(RpcError::FfmpegUnavailable)?;
        let mut cache = self.capabilities.lock().unwrap_or_else(|e| e.into_inner());
        Ok(cache.lossless.get_or_insert(discovered).clone())
    }

    fn audio_encoders(&self, found: &Ffmpeg) -> Result<Vec<(String, String)>, RpcError> {
        if let Some(cached) = self
            .capabilities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .encoders
            .clone()
        {
            return Ok(cached);
        }
        let discovered = found
            .audio_encoders()
            .map_err(RpcError::FfmpegUnavailable)?;
        let mut cache = self.capabilities.lock().unwrap_or_else(|e| e.into_inner());
        Ok(cache.encoders.get_or_insert(discovered).clone())
    }

    fn rate_mode(&self, found: &Ffmpeg, codec: &str) -> Result<wire::RateMode, RpcError> {
        if ffmpeg::is_lossless_codec(codec) {
            return Ok(wire::RateMode::Lossless);
        }
        let listed_lossless = self.lossless_encoders(found)?.contains(codec);
        Ok(wire::classify_rate_mode(codec, listed_lossless))
    }

    #[cfg(test)]
    fn is_lossless(&self, found: &Ffmpeg, codec: &str) -> Result<bool, RpcError> {
        Ok(self.rate_mode(found, codec)? == wire::RateMode::Lossless)
    }

    fn encoder_info(&self, found: &Ffmpeg, codec: &str) -> Result<EncoderInfo, RpcError> {
        if let Some(cached) = self
            .capabilities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .encoders_info
            .get(codec)
            .cloned()
        {
            return Ok(cached);
        }
        let discovered = found
            .encoder_info(codec)
            .map_err(RpcError::FfmpegUnavailable)?;
        let mut cache = self.capabilities.lock().unwrap_or_else(|e| e.into_inner());
        Ok(cache
            .encoders_info
            .entry(codec.to_owned())
            .or_insert(discovered)
            .clone())
    }

    fn request_abort(&self) -> Result<wire::Stopping, RpcError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match inner.phase {
            RunPhase::Running => {
                inner.phase = RunPhase::Stopping;
                self.stopping.store(true, Ordering::SeqCst);
                if let Some(child) = inner.child.as_mut() {
                    let _ = child.kill();
                }
                Ok(wire::Stopping { stopping: true })
            }
            RunPhase::Stopping => Ok(wire::Stopping { stopping: true }),
            RunPhase::Idle | RunPhase::Finishing => Err(RpcError::NothingToStop),
        }
    }

    fn request_stop(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.phase = RunPhase::Stopping;
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(child) = inner.child.as_mut() {
            let _ = child.kill();
        }
    }

    fn kill_active_child(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = inner.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn mark_idle(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.phase = RunPhase::Idle;
        self.encoding.store(false, Ordering::SeqCst);
        self.stopping.store(false, Ordering::SeqCst);
    }

    fn finish_worker(&self) {
        self.kill_active_child();
        self.mark_idle();
    }

    fn join_worker(&self) {
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

/// Publishes a staged file to destination without clobbering an existing file.
fn publish(staged: &Path, destination: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(staged, destination) {
        Ok(()) => {
            let _ = std::fs::remove_file(staged);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(err),
        Err(_) => {
            if std::fs::symlink_metadata(destination).is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("the output already exists: {}", destination.display()),
                ));
            }
            std::fs::rename(staged, destination)
        }
    }
}

/// RAII cleanup guard for the encode worker thread.
///
/// Ensures that even on panic, early return, or abort:
/// - Stderr drain thread is joined
/// - Child process is reaped
/// - Uncommitted staged output directory is removed
/// - An encode.finished failure notification is sent if no outcome was emitted yet
/// - State (encoding, stopping, phase) is cleanly reset
struct WorkerGuard {
    state: Arc<State>,
    output: Arc<Output>,
    staging_dir: Option<PathBuf>,
    child: Option<std::process::Child>,
    complaints: Option<std::thread::JoinHandle<String>>,
    outcome_sent: bool,
}

impl WorkerGuard {
    fn new(state: Arc<State>, output: Arc<Output>, staging_dir: PathBuf) -> Self {
        Self {
            state,
            output,
            staging_dir: Some(staging_dir),
            child: None,
            complaints: None,
            outcome_sent: false,
        }
    }

    fn commit_staging(&mut self) {
        if let Some(dir) = self.staging_dir.take() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn cleanup_resources(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Kill/reap any child still registered in state so stderr reaches EOF
        // before joining complaints, while keeping phase non-Idle until after
        // FINISHED is emitted so a new run cannot slip in ahead of FINISHED.
        self.state.kill_active_child();
        if let Some(complaints) = self.complaints.take() {
            let _ = complaints.join();
        }
        if let Some(dir) = self.staging_dir.take() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn send_outcome(&mut self, outcome: wire::Finished) {
        if !self.outcome_sent {
            self.outcome_sent = true;
            self.cleanup_resources();
            self.output.notify_and_mark_idle(
                wire::note::FINISHED,
                serde_json::to_value(outcome).unwrap_or_default(),
                &self.state,
            );
        }
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if !self.outcome_sent {
            self.outcome_sent = true;
            self.cleanup_resources();
            let failure = failed("the encode worker terminated unexpectedly".to_owned());
            self.output.notify_and_mark_idle(
                wire::note::FINISHED,
                serde_json::to_value(failure).unwrap_or_default(),
                &self.state,
            );
        }
    }
}

static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

fn termination_requested() -> bool {
    TERMINATION_REQUESTED.load(Ordering::Acquire)
}

/// Installs a POSIX `SIGTERM` handler without `SA_RESTART` so blocking stdin reads wake on `EINTR`.
#[cfg(unix)]
pub fn install_termination_handler() {
    extern "C" fn handle_termination_signal(_sig: libc::c_int) {
        TERMINATION_REQUESTED.store(true, Ordering::Release);
    }

    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handle_termination_signal as *const () as usize;
    action.sa_flags = 0;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
pub fn install_termination_handler() {}

struct InterruptibleStdin(std::io::Stdin);

impl std::io::Read for InterruptibleStdin {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if termination_requested() {
            return Ok(0);
        }
        match self.0.read(buf) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                if termination_requested() {
                    Ok(0)
                } else {
                    Err(err)
                }
            }
            other => other,
        }
    }
}

pub fn serve() {
    let output = Arc::new(Output {
        lock: Mutex::new(()),
    });
    let state = Arc::new(State::default());

    let mut input = BufReader::new(InterruptibleStdin(std::io::stdin()));

    // Closed, interrupted by SIGTERM, or unreadable: stop any active worker.
    while !termination_requested() {
        let Ok(frame) = rpc_framing::read_frame(&mut input) else {
            break;
        };
        let Ok(message) = serde_json::from_slice::<Value>(&frame) else {
            output.send(&error(Value::Null, -32700, "not JSON"));
            continue;
        };

        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        // A notification -- no id -- is answered with nothing at all, including
        // when it is wrong. That is what makes it a notification.
        let answering = !id.is_null();

        let (reply_sent, wait_for_reply) = std::sync::mpsc::channel::<()>();
        match dispatch_with_gate(&method, &params, &output, &state, Some(wait_for_reply)) {
            Ok(result) if answering => {
                output.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            }
            Err(err) if answering => output.send(&error(id, err.code(), err.message())),
            _ => {}
        }
        drop(reply_sent);

        if method == "core.shutdown" {
            break;
        }
    }

    // Also covers EOF: killing the sidecar or closing its stdin must not orphan
    // ffmpeg. The worker owns cleanup, so stop it and wait for that cleanup.
    state.request_stop();
    state.join_worker();
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

type Answer = Result<Value, RpcError>;

/// One request's parameters, as the shared declaration spells them.
///
/// Refused rather than filled in. This used to be `params.get("track")
/// .and_then(Value::as_u64).unwrap_or(0)` and its neighbours: a caller that
/// misspelled a field -- or a protocol that renamed one -- got a request the
/// sidecar completed out of thin air, and `track` completed to zero, which is a
/// real track. Now the field names live in `encode-protocol`, shared with the
/// front-end so that neither end compiles if they disagree, and a message missing
/// one is an error naming it.
fn asked<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T, RpcError> {
    serde_json::from_value(params.clone()).map_err(|error| RpcError::InvalidParams(error.to_string()))
}

/// A reply, from the same shared declarations.
fn answered<T: serde::Serialize>(reply: T) -> Answer {
    serde_json::to_value(reply).map_err(|error| RpcError::Internal(error.to_string()))
}

#[cfg(test)]
fn dispatch(method: &str, params: &Value, output: &Arc<Output>, state: &Arc<State>) -> Answer {
    dispatch_with_gate(method, params, output, state, None)
}

fn dispatch_with_gate(
    method: &str,
    params: &Value,
    output: &Arc<Output>,
    state: &Arc<State>,
    reply_gate: Option<std::sync::mpsc::Receiver<()>>,
) -> Answer {
    match method {
        wire::method::HELLO => answered(wire::Greeting {
            protocol: wire::PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            // "passthrough" is announced separately from "encode": a build that
            // can copy a stream but has no encoders is still useful, and a
            // front-end should be able to tell.
            capabilities: ["encode", "passthrough", "notifications", "downmix"]
                .map(str::to_owned)
                .to_vec(),
        }),

        wire::method::SHUTDOWN => {
            state.request_stop();
            answered(wire::Stopping { stopping: true })
        }

        // Whether this machine can do anything at all, asked before offering to.
        // A front-end should be able to say "install ffmpeg" rather than fail at
        // the moment somebody asks for an encode.
        wire::method::PROBE => answered(match state.ffmpeg() {
            None => wire::Probe {
                available: false,
                version: None,
                path: None,
            },
            Some(found) => wire::Probe {
                available: true,
                version: Some(found.version),
                path: Some(found.path.to_string_lossy().into_owned()),
            },
        }),

        // What this build can encode to, rather than what was true when this was
        // written. The same discipline as the core's language vocabulary: the
        // answer depends on something this side cannot see.
        wire::method::ENCODERS => {
            // `detailed` is still accepted for protocol v2 compatibility; every
            // curated allowlisted encoder is always probed upfront.
            let _req: wire::EncodersRequest = asked(params)?;
            let Some(found) = state.ffmpeg() else {
                return Err(RpcError::FfmpegUnavailable("no ffmpeg".to_owned()));
            };

            let lossless = state.lossless_encoders(&found)?;

            let mut encoders: Vec<(Option<usize>, String, String)> = state
                .audio_encoders(&found)?
                .into_iter()
                .map(|(name, description)| {
                    let rank = ffmpeg::MATROSKA_AUDIO_ENCODERS
                        .iter()
                        .position(|listed| *listed == name);
                    (rank, name, description)
                })
                .collect::<Vec<_>>();

            // Follow the curated lossy-then-lossless order rather than ffmpeg's
            // alphabetical listing.
            //
            // Not `sort_by_key(rank)`: Rust orders `None` *before* `Some`, so
            // any unexpected entry stays after the curated list.
            encoders.sort_by_key(|(rank, _, _)| rank.unwrap_or(usize::MAX));

            let to_probe: Vec<String> = encoders
                .iter()
                .map(|(_, name, _)| name.clone())
                .collect();

            let probed = probe_encoder_capabilities(state, &found, &to_probe)?;

            let encoders = encoders
                .into_iter()
                .map(|(_, name, description)| wire::Encoder {
                    // Kept true for protocol v2 compatibility; every allowlisted
                    // encoder is shown directly without a shortlist toggle.
                    common: true,
                    // Consistent with `classify_rate_mode` so fixed-bitrate codecs
                    // are never mislabelled as lossless.
                    lossless: wire::classify_rate_mode(&name, lossless.contains(&name))
                        == wire::RateMode::Lossless,
                    capabilities: probed.get(&name).cloned(),
                    name,
                    description,
                })
                .collect();

            answered(wire::Listing { encoders })
        }

        // What the source is, which is what decides a sensible bitrate. A
        // front-end that does not know how many channels there are cannot offer
        // a default that is not occasionally ruinous: 128k over two channels is
        // ordinary and over six is a 1990s web stream.
        wire::method::SOURCE => {
            let asked: wire::SourceOf = asked(params)?;
            if asked.source.is_empty() {
                return Err(RpcError::InvalidParams(
                    "encode.source needs a source".to_owned(),
                ));
            }

            let Some(found) = state.ffmpeg() else {
                return Err(RpcError::FfmpegUnavailable("no ffmpeg".to_owned()));
            };

            let (about, _) = audio_source(
                &found,
                std::path::Path::new(&asked.source),
                &asked.selector,
            )?;

            answered(wire::About {
                channels: about.channels,
                bitrate: about.bitrate_bps,
                duration_ms: about.duration_ms,
                layout: about.channel_layout,
                sample_format: about.sample_format,
                bits_per_sample: about.bits_per_sample,
                sample_rate: about.sample_rate_hz,
                lossless: about.is_lossless,
            })
        }

        wire::method::RUN => start(params, output, state, reply_gate),

        wire::method::ABORT => {
            let stopping = state.request_abort()?;
            answered(stopping)
        }

        wire::method::STATE => answered(wire::Encoding {
            encoding: state.encoding.load(Ordering::SeqCst),
        }),

        _ => Err(RpcError::MethodNotFound(format!("no such method: {method}"))),
    }
}

fn probe_encoder_capabilities(
    state: &State,
    found: &Ffmpeg,
    codecs: &[String],
) -> Result<HashMap<String, EncoderInfo>, RpcError> {
    if codecs.is_empty() {
        return Ok(HashMap::new());
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(HashMap::with_capacity(codecs.len()));
    let first_err: Mutex<Option<RpcError>> = Mutex::new(None);
    let workers = codecs.len().min(8);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if first_err.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    break;
                }
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some(codec) = codecs.get(idx) else {
                    break;
                };
                match state.encoder_info(found, codec) {
                    Ok(info) => {
                        results
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(codec.clone(), info);
                    }
                    Err(err) => {
                        let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(err);
                        }
                        break;
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }
    Ok(results.into_inner().unwrap_or_else(|e| e.into_inner()))
}

fn start(
    params: &Value,
    output: &Arc<Output>,
    state: &Arc<State>,
    reply_gate: Option<std::sync::mpsc::Receiver<()>>,
) -> Answer {
    {
        let inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.phase != RunPhase::Idle || state.encoding.load(Ordering::SeqCst) {
            return Err(RpcError::AlreadyRunning);
        }
    }

    let asked: wire::Run = asked(params)?;
    let (source, target) = (asked.source.as_str(), asked.output.as_str());

    if source.is_empty() || target.is_empty() {
        return Err(RpcError::InvalidParams(
            "encode.run needs a source and an output".to_owned(),
        ));
    }

    let Some(found) = state.ffmpeg() else {
        return Err(RpcError::FfmpegUnavailable("no ffmpeg".to_owned()));
    };

    // What that index actually names, asked before anything is reserved or
    // started.
    let (about, resolved_track) = audio_source(
        &found,
        std::path::Path::new(source),
        &asked.selector,
    )?;

    let mode = match asked.spec {
        wire::EncodeSpec::Copy => ffmpeg::JobMode::Copy,
        wire::EncodeSpec::Transcode(t) => {
            let codec = t.codec();
            let listed = state.audio_encoders(&found)?;
            if !listed.iter().any(|(name, _)| name == codec.as_str()) {
                return Err(RpcError::InvalidParams(format!(
                    "unknown or unsupported audio encoder: {codec}"
                )));
            }
            let rate_mode = state.rate_mode(&found, codec.as_str())?;
            let bitrate = t.bitrate();
            if bitrate.is_some() && rate_mode != wire::RateMode::VariableBitrate {
                return Err(RpcError::InvalidParams(format!(
                    "bitrate cannot be set for {codec}"
                )));
            }
            let encoder = state.encoder_info(&found, codec.as_str())?;
            ffmpeg::JobMode::transcode(codec.clone(), rate_mode, encoder, bitrate, t.channels())
                .map_err(RpcError::InvalidParams)?
        }
    };
    let job = Job {
        source: source.into(),
        source_channels: about.channels,
        source_layout: about.channel_layout,
        source_sample_format: about.sample_format,
        source_bits_per_sample: about.bits_per_sample,
        source_sample_rate_hz: about.sample_rate_hz,
        source_lossless: about.is_lossless,
        track: resolved_track,
        output: target.into(),
        mode,
        duration_ms: asked
            .duration_ms
            .or_else(|| about.duration_ms.and_then(std::num::NonZeroU64::new)),
        output_ts_offset_us: about.output_ts_offset_us,
    };

    let plan = job.plan().map_err(RpcError::InvalidParams)?;
    let raw_arguments = plan.arguments();

    {
        let mut inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.phase != RunPhase::Idle || state.encoding.swap(true, Ordering::SeqCst) {
            return Err(RpcError::AlreadyRunning);
        }
        inner.phase = RunPhase::Running;
        inner.child = None;
    }
    state.stopping.store(false, Ordering::SeqCst);

    // Reap the previous completed worker after reserving the running slot
    // (its outcome was already emitted and state marked Idle before exiting).
    state.join_worker();

    if std::fs::symlink_metadata(target).is_ok() {
        state.finish_worker();
        return Err(RpcError::OutputReserveFailed(format!(
            "the output already exists: {target}"
        )));
    }

    let target_path = std::path::Path::new(target);
    let parent = target_path.parent().unwrap_or_else(|| std::path::Path::new(""));
    let parent = if parent.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        parent
    };

    let mut dir_builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }

    let file_name = target_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("output"));

    let mut staging_dir = None;
    for _ in 0..100 {
        let counter = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".mtx-encode-stage-{}-{counter}", std::process::id()));
        match dir_builder.create(&candidate) {
            Ok(()) => {
                staging_dir = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                state.finish_worker();
                return Err(RpcError::OutputReserveFailed(format!(
                    "the output could not be reserved: {e}"
                )));
            }
        }
    }

    let Some(staging_dir) = staging_dir else {
        state.finish_worker();
        return Err(RpcError::OutputReserveFailed(
            "the output could not be reserved: failed to create unique temporary directory"
                .to_owned(),
        ));
    };

    let staged_file = staging_dir.join(file_name);

    let arguments: Vec<String> = raw_arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

    let staged_plan = plan.with_output(staged_file.clone());

    let output = Arc::clone(output);
    let worker_state = Arc::clone(state);

    let worker = std::thread::spawn(move || {
        let mut guard = WorkerGuard::new(
            Arc::clone(&worker_state),
            Arc::clone(&output),
            staging_dir,
        );

        // Wait until `serve()` has flushed the `encode.run` reply before emitting
        // any `encode.progress` / `encode.finished` notifications.
        if let Some(gate) = reply_gate {
            let _ = gate.recv();
        }

        let outcome = run(
            &found,
            &plan,
            &staged_plan,
            &staged_file,
            &output,
            &worker_state,
            &mut guard,
        );

        guard.send_outcome(outcome);
    });

    *state
        .worker
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(worker);

    answered(wire::Started {
        started: true,
        arguments,
    })
}

fn run(
    found: &Ffmpeg,
    plan: &ffmpeg::EncodePlan,
    staged_plan: &ffmpeg::EncodePlan,
    staged_file: &std::path::Path,
    output: &Arc<Output>,
    state: &Arc<State>,
    guard: &mut WorkerGuard,
) -> wire::Finished {
    let mut running = match Running::start(found, staged_plan) {
        Ok(running) => running,
        Err(error) => {
            return failed(error.to_string());
        }
    };

    let stdout = running.child.stdout.take();
    let stderr = running.child.stderr.take();

    {
        let mut inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.phase == RunPhase::Stopping {
            let _ = running.child.kill();
        }
        inner.child = Some(running.child);
    }

    let complaints = std::thread::spawn(move || stderr.map(ffmpeg::drain).unwrap_or_default());
    guard.complaints = Some(complaints);

    if let Some(stdout) = stdout {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();

        while let Ok(Some(line)) = ffmpeg::read_line_lossy(&mut reader, &mut buf, ffmpeg::MAX_LINE_LEN) {
            if state.stopping.load(Ordering::SeqCst) {
                break;
            }

            if let Some(microseconds) = ffmpeg::out_time_of(&line) {
                let progress = wire::Progress {
                    percent: plan
                        .duration_ms()
                        .map(|total| ffmpeg::percent_from(microseconds, total)),
                    out_time_ms: Some(microseconds / 1000),
                };

                output.notify(
                    wire::note::PROGRESS,
                    serde_json::to_value(progress).unwrap_or_default(),
                );
            }
        }
    }

    let (mut child, should_abort) = {
        let mut inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        let child = inner.child.take();
        let should_abort = if inner.phase == RunPhase::Stopping {
            true
        } else {
            inner.phase = RunPhase::Finishing;
            false
        };
        (child, should_abort)
    };
    guard.child = child.take();

    if should_abort {
        if let Some(child) = guard.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = guard.complaints.take().and_then(|h| h.join().ok());

        return wire::Finished {
            status: wire::Outcome::Aborted,
            output: None,
            bytes: None,
            exit_code: None,
            error: None,
        };
    }

    let status = match guard.child.as_mut() {
        Some(child) => child.wait(),
        None => return failed("the encoder went missing".to_owned()),
    };

    let complaints = guard
        .complaints
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    match status {
        Ok(status) if status.success() => {
            match publish(staged_file, plan.output()) {
                Ok(()) => {
                    guard.commit_staging();
                    let bytes = std::fs::metadata(plan.output())
                        .map(|meta| meta.len())
                        .unwrap_or(0);
                    wire::Finished {
                        status: wire::Outcome::Ok,
                        output: Some(plan.output().to_string_lossy().into_owned()),
                        bytes: Some(bytes),
                        exit_code: None,
                        error: None,
                    }
                }
                Err(err) => {
                    let message = if err.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("the output already exists: {}", plan.output().display())
                    } else {
                        format!("failed to publish output: {err}")
                    };
                    failed(message)
                }
            }
        }

        Ok(status) => wire::Finished {
            status: wire::Outcome::Failed,
            output: None,
            bytes: None,
            exit_code: status.code(),
            error: Some(if complaints.is_empty() {
                "ffmpeg failed".to_owned()
            } else {
                complaints
            }),
        },

        Err(error) => failed(error.to_string()),
    }
}

/// An ending that says why, with the fields the other paths fill in left empty.
fn failed(why: String) -> wire::Finished {
    wire::Finished {
        status: wire::Outcome::Failed,
        output: None,
        bytes: None,
        exit_code: None,
        error: Some(why),
    }
}

/// What ffmpeg says about one stream, refused if ffmpeg says it is not audio.
///
/// Shared by `encode.source` and `encode.run`: when mkvmerge and ffmpeg number
/// a container's tracks differently, the probe that opens the bitrate box must
/// refuse a video or subtitle stream for the same reason the encode itself
/// does, rather than hand back the video stream's bitrate.
fn audio_source(
    found: &Ffmpeg,
    path: &std::path::Path,
    selector: &wire::TrackSelector,
) -> Result<(ffmpeg::Source, u64), RpcError> {
    let (about, resolved_track) = found
        .resolve_source(path, selector)
        .map_err(RpcError::InvalidParams)?;
    let checked = checked_audio(about, resolved_track)?;
    Ok((checked, resolved_track))
}

fn checked_audio(about: ffmpeg::Source, track: u64) -> Result<ffmpeg::Source, RpcError> {
    if let Some(kind) = about
        .kind
        .as_deref()
        .filter(|kind| !kind.eq_ignore_ascii_case("audio"))
    {
        return Err(RpcError::InvalidParams(format!(
            "track {track} of that file is {kind}, not audio -- the numbering does not match"
        )));
    }

    Ok(about)
}

#[cfg(test)]
mod tests {
    use super::{checked_audio, dispatch, Output, State};
    use crate::ffmpeg::Source;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn non_audio_streams_are_refused_for_source_just_like_run() {
        // When track numbers diverge on a non-Matroska container, `encode.source`
        // is called before `encode.run` to populate the bitrate ladder. Returning
        // a video stream's bitrate there would size an audio encode from a video
        // track.
        let video = Source {
            channels: None,
            bitrate_bps: Some(12_000_000),
            duration_ms: Some(90_000),
            kind: Some("Video".to_owned()),
            ..Source::default()
        };
        let error = checked_audio(video, 0).expect_err("video stream must be refused");
        assert_eq!(error.code(), -32602);
        assert!(
            error.message().contains("track 0 of that file is Video, not audio"),
            "{}",
            error.message()
        );

        let subtitle = Source {
            kind: Some("Subtitle".to_owned()),
            ..Source::default()
        };
        assert_eq!(checked_audio(subtitle, 4).unwrap_err().code(), -32602);

        // Audio (any case) and unknown kind (let ffmpeg report the missing
        // stream or unreadable file on run) pass through.
        let audio = Source {
            channels: Some(2),
            bitrate_bps: Some(192_000),
            duration_ms: Some(10_000),
            kind: Some("Audio".to_owned()),
            ..Source::default()
        };
        assert_eq!(checked_audio(audio.clone(), 1).unwrap(), audio);

        let unknown = Source::default();
        assert_eq!(checked_audio(unknown.clone(), 9).unwrap(), unknown);
    }

    #[test]
    fn source_rejects_an_empty_path() {
        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());

        let result = dispatch(
            "encode.source",
            &json!({ "source": "", "selector": { "kind": "audio-ordinal", "index": 0 } }),
            &output,
            &state,
        );
        let err = result.expect_err("empty source must be rejected");
        assert_eq!(err.code(), -32602);
        assert!(
            err.message().contains("source"),
            "unexpected error message: {}",
            err.message()
        );
    }

    #[test]
    fn source_and_run_reject_missing_legacy_unknown_and_mixed_selectors() {
        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());

        for bad_source in [
            json!({ "source": "/tmp/a.mkv" }),
            json!({ "source": "/tmp/a.mkv", "track": 0 }),
            json!({ "source": "/tmp/a.mkv", "track": 0, "audioIndex": 0 }),
            json!({ "source": "/tmp/a.mkv", "selector": { "kind": "bogus", "index": 0 } }),
            json!({
                "source": "/tmp/a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0, "streamId": 189 }
            }),
            json!({
                "source": "/tmp/a.mkv",
                "selector": { "kind": "mpeg-ps", "streamId": 189, "codec": "ac3" }
            }),
        ] {
            let err = dispatch("encode.source", &bad_source, &output, &state)
                .expect_err("invalid encode.source selector must fail");
            assert_eq!(err.code(), -32602, "{bad_source}");
        }

        for bad_run in [
            json!({ "source": "/tmp/a.mkv", "output": "/tmp/out.mka" }),
            json!({ "source": "/tmp/a.mkv", "track": 0, "output": "/tmp/out.mka" }),
            json!({
                "source": "/tmp/a.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "audioIndex": 0,
                "output": "/tmp/out.mka"
            }),
            json!({
                "source": "/tmp/a.mkv",
                "selector": { "kind": "mpeg-ts", "streamId": 257, "subStreamId": 128 },
                "output": "/tmp/out.mka"
            }),
        ] {
            let err = dispatch("encode.run", &bad_run, &output, &state)
                .expect_err("invalid encode.run selector must fail");
            assert_eq!(err.code(), -32602, "{bad_run}");
        }
    }

    #[test]
    fn abort_vs_finish_synchronization() {
        use super::RunPhase;

        let state = Arc::new(State::default());

        // Idle: abort rejected
        assert_eq!(state.request_abort().unwrap_err().code(), -32011);

        // Running: abort accepted
        {
            let mut inner = state.inner.lock().unwrap();
            inner.phase = RunPhase::Running;
            state.encoding.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let stopping = state.request_abort().expect("should accept abort when running");
        assert!(stopping.stopping);

        // When finishing: abort rejected so stopping: true is never sent right before finish ok
        {
            let mut inner = state.inner.lock().unwrap();
            inner.phase = RunPhase::Finishing;
        }
        assert_eq!(state.request_abort().unwrap_err().code(), -32011);
    }

    #[test]
    fn publish_refuses_to_clobber_existing_file() {
        use super::publish;

        let temp = std::env::temp_dir().join(format!("mtx-test-pub-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp);

        let staged = temp.join("staged.mka");
        let dest = temp.join("dest.mka");

        std::fs::write(&staged, b"staged content").unwrap();
        std::fs::write(&dest, b"preexisting content").unwrap();

        let res = publish(&staged, &dest);
        assert!(res.is_err());
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"preexisting content",
            "destination must be preserved"
        );

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn worker_guard_panic_cleans_up_and_resets_state() {
        use super::{RunPhase, WorkerGuard};
        use std::sync::atomic::Ordering;

        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());

        let temp = std::env::temp_dir().join(format!("mtx-test-guard-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp);
        let dummy_file = temp.join("staged.tmp");
        std::fs::write(&dummy_file, b"test").unwrap();

        {
            let mut inner = state.inner.lock().unwrap();
            inner.phase = RunPhase::Running;
            state.encoding.store(true, Ordering::SeqCst);
        }

        let worker_state = Arc::clone(&state);
        let worker_output = Arc::clone(&output);
        let staging_path = temp.clone();

        let handle = std::thread::spawn(move || {
            let mut _guard = WorkerGuard::new(worker_state, worker_output, staging_path);
            panic!("simulated worker panic");
        });

        let _ = handle.join();

        assert!(!state.encoding.load(Ordering::SeqCst));
        assert_eq!(state.inner.lock().unwrap().phase, RunPhase::Idle);
        assert!(!temp.exists(), "staging dir should be removed on worker panic");
    }

    #[test]
    fn stdout_reading_handles_non_utf8_progress() {
        use crate::ffmpeg::{self, out_time_of, read_line_lossy};
        use std::io::BufReader;

        let mut input = Vec::new();
        input.extend_from_slice(b"out_time_us=1000000\n");
        input.extend_from_slice(b"invalid utf8 byte: \xff\xfe\n");
        input.extend_from_slice(b"out_time_us=2000000\n");

        let mut reader = BufReader::new(&input[..]);
        let mut buf = Vec::new();
        let mut times = Vec::new();

        while let Ok(Some(line)) = read_line_lossy(&mut reader, &mut buf, ffmpeg::MAX_LINE_LEN) {
            if let Some(t) = out_time_of(&line) {
                times.push(t);
            }
        }

        assert_eq!(times, vec![1_000_000, 2_000_000]);
    }

    #[test]
    fn worker_guard_drop_after_send_outcome_does_not_clobber_next_job() {
        use super::{RunPhase, WorkerGuard};
        use std::sync::atomic::Ordering;

        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());

        let temp1 = std::env::temp_dir().join(format!("mtx-test-guard-next1-{}", std::process::id()));
        let temp2 = std::env::temp_dir().join(format!("mtx-test-guard-next2-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp1);
        let _ = std::fs::create_dir_all(&temp2);

        // Simulate Worker 1 having already completed send_outcome(), after which
        // Worker 2 immediately started and set phase = Running, encoding = true.
        {
            let mut inner = state.inner.lock().unwrap();
            inner.phase = RunPhase::Running;
            state.encoding.store(true, Ordering::SeqCst);
        }

        let mut finished_guard = WorkerGuard::new(Arc::clone(&state), Arc::clone(&output), temp1.clone());
        finished_guard.outcome_sent = true;
        drop(finished_guard);

        assert!(
            state.encoding.load(Ordering::SeqCst),
            "dropping an already-finished guard must not clear the next job's encoding flag"
        );
        assert_eq!(
            state.inner.lock().unwrap().phase,
            RunPhase::Running,
            "dropping an already-finished guard must not reset the next job's phase to Idle"
        );
        assert!(
            temp2.exists(),
            "unrelated staging directory must remain untouched"
        );

        // And a real send_outcome() cleans up its own staging dir and transitions to Idle.
        let mut active_guard = WorkerGuard::new(Arc::clone(&state), Arc::clone(&output), temp2.clone());
        active_guard.send_outcome(super::failed("test outcome".to_owned()));
        assert!(!state.encoding.load(Ordering::SeqCst));
        assert_eq!(state.inner.lock().unwrap().phase, RunPhase::Idle);
        assert!(!temp2.exists(), "send_outcome must clean up its staging dir");

        let _ = std::fs::remove_dir_all(&temp1);
        let _ = std::fs::remove_dir_all(&temp2);
    }

    #[test]
    fn run_rejects_busy_before_probing_source() {
        use super::{dispatch, RunPhase};

        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());
        state.inner.lock().unwrap().phase = RunPhase::Running;

        let err = dispatch(
            "encode.run",
            &json!({
                "source": "/definitely/nonexistent.mkv",
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": "/tmp/out.mka",
            }),
            &output,
            &state,
        )
        .unwrap_err();
        assert_eq!(err.code(), -32012, "expected busy -32012 before probing: {err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn capability_probes_are_cached_on_state() {
        use std::os::unix::fs::PermissionsExt;

        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temp = std::env::temp_dir().join(format!("mtx-cap-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let _cleanup = Cleanup(temp.clone());

        let log = temp.join("invocations.log");
        let script = temp.join("fake-ffmpeg.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                printf '%s\\n' \"$*\" >> \"{}\"\n\
                case \"$*\" in\n\
                  *-codecs*) echo \"Codecs:\"; echo \" DEAI.S flac                 FLAC\" ;;\n\
                  *-encoders*) echo \"Encoders:\"; echo \" A....D flac                 FLAC\"; echo \" A....D libopus              libopus Opus\" ;;\n\
                  *encoder=libopus*) echo \"Encoder libopus [libopus Opus]:\"; echo \"    Supported channel layouts: 7.1 5.1 stereo mono\" ;;\n\
                  *encoder=flac*) echo \"Encoder flac [FLAC]:\"; echo \"    Supported sample formats: s16 s32\" ;;\n\
                esac\n",
                log.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let found = super::Ffmpeg {
            path: script,
            version: "ffmpeg version test-cache".to_owned(),
        };
        let state = Arc::new(State::default());
        state.capabilities.lock().unwrap().ffmpeg = Some(found.clone());

        for _ in 0..2 {
            let reply = dispatch("encode.encoders", &json!({}), &output, &state).expect("encoders");
            assert!(reply["encoders"].as_array().is_some_and(|a| !a.is_empty()));
        }
        for _ in 0..2 {
            let info = state.encoder_info(&found, "libopus").expect("encoder_info");
            assert_eq!(info.layouts, vec!["7.1", "5.1", "stereo", "mono"]);
        }
        for _ in 0..2 {
            assert!(!state.is_lossless(&found, "libopus").expect("libopus lossy"));
            assert!(state.is_lossless(&found, "flac").expect("flac lossless"));
        }

        let lines: Vec<String> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.iter().filter(|l| l.contains("-codecs")).count(), 1);
        assert_eq!(lines.iter().filter(|l| l.contains("-encoders")).count(), 1);
        assert_eq!(
            lines.iter().filter(|l| l.contains("encoder=libopus")).count(),
            1
        );
        assert_eq!(lines.iter().filter(|l| l.contains("-version")).count(), 0);

        // Failing probe commands must NOT be cached permanently.
        let fail_script = temp.join("fail-ffmpeg.sh");
        let fail_log = temp.join("fail.log");
        std::fs::write(
            &fail_script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit 1\n",
                fail_log.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&fail_script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fail_script, perms).unwrap();
        let failing = super::Ffmpeg {
            path: fail_script,
            version: "failing".to_owned(),
        };
        let fresh = Arc::new(State::default());
        assert!(fresh.lossless_encoders(&failing).is_err());
        assert!(fresh.lossless_encoders(&failing).is_err());
        assert!(fresh.audio_encoders(&failing).is_err());
        assert!(fresh.encoder_info(&failing, "libmp3lame").is_err());
        assert!(fresh.encoder_info(&failing, "libmp3lame").is_err());
        let fail_lines: Vec<String> = std::fs::read_to_string(&fail_log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(fail_lines.iter().filter(|l| l.contains("-codecs")).count(), 2);
        assert_eq!(
            fail_lines
                .iter()
                .filter(|l| l.contains("encoder=libmp3lame"))
                .count(),
            2
        );
    }

    #[cfg(unix)]
    #[test]
    fn encoders_propagates_capability_probe_failure_and_run_validates_params_first() {
        use std::os::unix::fs::PermissionsExt;

        let temp = std::env::temp_dir().join(format!("mtx-test-probe-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let script = temp.join("fake-ffmpeg.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ncase \"$*\" in\n\
             *-codecs*) printf ' DEAIL. flac FLAC\\n' ;;\n\
             *-encoders*) printf 'Encoders:\\n ------\\n A....D libopus libopus Opus\\n' ;;\n\
             *encoder=libopus*) exit 1 ;;\n\
             *) exit 1 ;;\n\
             esac\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let output = Arc::new(Output {
            lock: Mutex::new(()),
        });
        let state = Arc::new(State::default());
        state.capabilities.lock().unwrap().ffmpeg = Some(super::Ffmpeg {
            path: script,
            version: "fake".to_owned(),
        });

        let err = dispatch("encode.encoders", &json!({}), &output, &state)
            .expect_err("encode.encoders must return -32010 when -h encoder= fails");
        assert_eq!(err.code(), -32010);

        let run_err = dispatch("encode.run", &json!({ "source": "", "output": "" }), &output, &state)
            .expect_err("encode.run must validate params before running ffmpeg");
        assert_eq!(run_err.code(), -32602);
        let _ = std::fs::remove_dir_all(&temp);
    }
}
