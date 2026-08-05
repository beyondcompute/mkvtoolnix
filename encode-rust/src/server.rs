//! The dispatch loop.
//!
//! Stdout is the protocol stream, so nothing else may write to it -- ffmpeg's
//! output is read into memory and reported as notifications rather than
//! inherited. That is the same rule `mkvtoolnix-core`'s main.cpp keeps by
//! redirecting `g_mm_stdio` to stderr, and for the same reason.

use std::io::{BufReader, Write};
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::ffmpeg::{self, Ffmpeg, Job, Running};

/// Bumped only on a breaking change. Additive features are announced as
/// capabilities, so a front-end can find one missing rather than fail on it.
const PROTOCOL: i64 = 1;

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
}

/// What is running, if anything. One at a time: encoding is bound by the disk
/// and the CPU alike, and two at once finish later than two in a row.
#[derive(Default)]
struct State {
    encoding: AtomicBool,
    stopping: AtomicBool,
    /// The process itself, so that stopping can reach it.
    ///
    /// Setting a flag and waiting for the reader to notice is not enough: the
    /// reader is blocked on ffmpeg's next line, and ffmpeg says nothing while it
    /// is working hard. A scripted encode that paused for thirty seconds took
    /// thirty seconds to stop, which is the same as not stopping.
    ///
    /// Killed here instead. That closes its stdout, which ends the reader
    /// immediately, and the thread goes on to tidy up.
    child: Mutex<Option<std::process::Child>>,
    /// Kept so shutdown can wait until the child has been reaped and its
    /// reserved output has either become complete or been removed.
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl State {
    fn request_stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);

        if let Ok(mut held) = self.child.lock() {
            if let Some(child) = held.as_mut() {
                let _ = child.kill();
            }
        }
    }

    fn join_worker(&self) {
        let worker = self.worker.lock().ok().and_then(|mut held| held.take());
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    fn reap_finished_worker(&self) {
        if !self.encoding.load(Ordering::SeqCst) {
            self.join_worker();
        }
    }
}

pub fn serve() {
    let output = Arc::new(Output { lock: Mutex::new(()) });
    let state = Arc::new(State::default());

    let mut input = BufReader::new(std::io::stdin());

    // Closed, or unreadable: either way there is nobody left to tell.
    while let Ok(frame) = rpc_framing::read_frame(&mut input) {
        let Ok(message) = serde_json::from_slice::<Value>(&frame) else {
            output.send(&error(Value::Null, -32700, "not JSON"));
            continue;
        };

        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        // A notification -- no id -- is answered with nothing at all, including
        // when it is wrong. That is what makes it a notification.
        let answering = !id.is_null();

        match dispatch(&method, &params, &output, &state) {
            Ok(result) if answering => output.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err((code, message)) if answering => output.send(&error(id, code, &message)),
            _ => {}
        }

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

type Answer = Result<Value, (i64, String)>;

fn dispatch(method: &str, params: &Value, output: &Arc<Output>, state: &Arc<State>) -> Answer {
    match method {
        "core.hello" => Ok(json!({
            "protocol": PROTOCOL,
            "version": env!("CARGO_PKG_VERSION"),
            // "passthrough" is announced separately from "encode": a build that
            // can copy a stream but has no encoders is still useful, and a
            // front-end should be able to tell.
            "capabilities": ["encode", "passthrough", "notifications"],
        })),

        "core.shutdown" => {
            state.request_stop();
            Ok(json!({ "stopping": true }))
        }

        // Whether this machine can do anything at all, asked before offering to.
        // A front-end should be able to say "install ffmpeg" rather than fail at
        // the moment somebody asks for an encode.
        "encode.probe" => Ok(match Ffmpeg::find() {
            None => json!({ "available": false }),
            Some(found) => json!({
                "available": true,
                "version": found.version,
                "path": found.path.to_string_lossy(),
            }),
        }),

        // What this build can encode to, rather than what was true when this was
        // written. The same discipline as the core's language vocabulary: the
        // answer depends on something this side cannot see.
        "encode.encoders" => {
            let Some(found) = Ffmpeg::find() else {
                return Err((-32010, "no ffmpeg".to_owned()));
            };

            let lossless = found.lossless_encoders();

            let mut encoders: Vec<(Option<usize>, String, String)> = found
                .audio_encoders()
                .into_iter()
                .map(|(name, description)| {
                    let rank = Ffmpeg::COMMON.iter().position(|common| *common == name);
                    (rank, name, description)
                })
                .collect::<Vec<_>>();

            // The shortlist in its own order, then everything else in ffmpeg's.
            //
            // Not `sort_by_key(rank)`: Rust orders `None` *before* `Some`, so
            // that put the ADPCM variants in front and the shortlist at the
            // bottom -- the exact complaint this is fixing, upside down. Stable,
            // so the rest keep ffmpeg's alphabetical listing.
            encoders.sort_by_key(|(rank, _, _)| rank.unwrap_or(usize::MAX));

            let encoders: Vec<Value> = encoders
                .into_iter()
                .map(|(rank, name, description)| {
                    json!({
                        "name": name,
                        "description": description,
                        "common": rank.is_some(),
                        // So a front-end never offers a bitrate for FLAC.
                        "lossless": lossless.contains(&name),
                    })
                })
                .collect();

            Ok(json!({ "encoders": encoders }))
        }

        // What the source is, which is what decides a sensible bitrate. A
        // front-end that does not know how many channels there are cannot offer
        // a default that is not occasionally ruinous: 128k over two channels is
        // ordinary and over six is a 1990s web stream.
        "encode.source" => {
            let Some(found) = Ffmpeg::find() else {
                return Err((-32010, "no ffmpeg".to_owned()));
            };

            let source = params.get("source").and_then(Value::as_str).unwrap_or_default();
            if source.is_empty() {
                return Err((-32602, "encode.source needs a source".to_owned()));
            }

            let about = found.source(std::path::Path::new(source), params.get("track").and_then(Value::as_u64).unwrap_or(0));

            Ok(json!({
                "channels": about.channels,
                "bitrate": about.bitrate_bps,
                "durationMs": about.duration_ms,
            }))
        }

        "encode.run" => start(params, output, state),

        "encode.abort" => {
            if !state.encoding.load(Ordering::SeqCst) {
                return Err((-32011, "nothing is running".to_owned()));
            }

            state.request_stop();

            Ok(json!({ "stopping": true }))
        }

        "encode.state" => Ok(json!({ "encoding": state.encoding.load(Ordering::SeqCst) })),

        _ => Err((-32601, format!("no such method: {method}"))),
    }
}

fn start(params: &Value, output: &Arc<Output>, state: &Arc<State>) -> Answer {
    let Some(found) = Ffmpeg::find() else {
        return Err((-32010, "no ffmpeg".to_owned()));
    };

    let source = params.get("source").and_then(Value::as_str).unwrap_or_default();
    let target = params.get("output").and_then(Value::as_str).unwrap_or_default();

    if source.is_empty() || target.is_empty() {
        return Err((-32602, "encode.run needs a source and an output".to_owned()));
    }

    // Reap the previous completed worker before its slot is reused.
    state.reap_finished_worker();

    // Test and set, so that two calls in a row cannot both start one. Asking
    // first and setting afterwards leaves room between the two.
    if state.encoding.swap(true, Ordering::SeqCst) {
        return Err((-32012, "an encode is already running".to_owned()));
    }
    state.stopping.store(false, Ordering::SeqCst);

    // `create_new` is the ownership boundary. ffmpeg may overwrite this empty
    // reservation with `-y`, and failure/abort may delete it, because it cannot
    // have existed before this request. A caller-selected or raced-in file is
    // never silently replaced and never mistaken for ours during cleanup.
    if let Err(error) = OpenOptions::new().write(true).create_new(true).open(target) {
        state.encoding.store(false, Ordering::SeqCst);
        let message = if error.kind() == std::io::ErrorKind::AlreadyExists {
            format!("the output already exists: {target}")
        } else {
            format!("the output could not be reserved: {error}")
        };
        return Err((-32013, message));
    }

    let codec = params.get("codec").and_then(Value::as_str).map(str::to_owned);

    let job = Job {
        source: source.into(),
        layouts: codec.as_deref().map(|codec| found.channel_layouts(codec)).unwrap_or_default(),
        track: params.get("track").and_then(Value::as_u64).unwrap_or(0),
        output: target.into(),
        // Absent means copy. That is the pass-through: it proves the whole path
        // -- start a process, report progress, produce a file -- without an
        // encoder being involved at all.
        codec,
        bitrate: params.get("bitrate").and_then(Value::as_str).map(str::to_owned),
        // Asked of ffmpeg when the caller does not know, which is the usual
        // case. Without it there is no fraction to report, and reporting
        // nothing was indistinguishable from not running.
        duration_ms: params
            .get("durationMs")
            .and_then(Value::as_u64)
            .or_else(|| found.duration_ms(std::path::Path::new(source))),
    };

    let arguments = job.arguments();
    let output = Arc::clone(output);
    let worker_state = Arc::clone(state);

    let worker = std::thread::spawn(move || {
        let outcome = run(&found, &job, &output, &worker_state);

        worker_state.encoding.store(false, Ordering::SeqCst);

        // Last, and always. A front-end that never hears this shows a bar for
        // ever -- which is why `encode.state` exists as well, so a lost
        // notification is a missed refresh rather than a stuck screen.
        output.notify("encode.finished", outcome);
    });

    *state.worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(worker);

    Ok(json!({ "started": true, "arguments": arguments }))
}

fn run(found: &Ffmpeg, job: &Job, output: &Arc<Output>, state: &Arc<State>) -> Value {
    use std::io::BufRead;

    let mut running = match Running::start(found, job) {
        Ok(running) => running,
        Err(error) => {
            let _ = std::fs::remove_file(&job.output);
            return json!({ "status": "failed", "error": error.to_string() });
        }
    };

    let stdout = running.child.stdout.take();
    let stderr = running.child.stderr.take();

    // Handed over so that `encode.abort` can reach it. Taken back below to be
    // waited on -- a child nobody waits for is a zombie.
    if let Ok(mut held) = state.child.lock() {
        *held = Some(running.child);

        // Abort or shutdown may have won the race between marking the job as
        // active and registering its child. Honour it before reading a byte.
        if state.stopping.load(Ordering::SeqCst) {
            if let Some(child) = held.as_mut() {
                let _ = child.kill();
            }
        }
    }

    // stderr on a thread of its own: ffmpeg writes its diagnostics there, and a
    // pipe nobody reads fills and stops the process it belongs to.
    let complaints = std::thread::spawn(move || stderr.map(ffmpeg::drain).unwrap_or_default());

    if let Some(stdout) = stdout {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if state.stopping.load(Ordering::SeqCst) {
                break;
            }

            // Sent whether or not there is a percentage in it. "How far" and
            // "still going" are different facts, and a front-end that hears
            // only the first cannot tell a silent encoder from a stopped one --
            // which is exactly what an unknown duration used to look like.
            if let Some(microseconds) = ffmpeg::out_time_of(&line) {
                output.notify(
                    "encode.progress",
                    json!({
                        "percent": job.duration_ms.map(|total| ffmpeg::percent_from(microseconds, total)),
                        "outTimeMs": microseconds / 1000,
                    }),
                );
            }
        }
    }

    let mut child = state.child.lock().ok().and_then(|mut held| held.take());

    if state.stopping.load(Ordering::SeqCst) {
        if let Some(child) = child.as_mut() {
            // Already killed by the abort in most cases; harmless to repeat, and
            // the one that matters is the wait.
            let _ = child.kill();
            let _ = child.wait();
        }

        // Whatever it had written is removed. An encode is abandoned rather
        // than paused -- nothing resumes it -- and a partial file with a
        // finished file's name is litter that looks like a result. The same
        // answer the core reached for an interrupted mux.
        let _ = std::fs::remove_file(&job.output);
        let _ = complaints.join();

        return json!({ "status": "aborted" });
    }

    let status = match child.as_mut() {
        Some(child) => child.wait(),
        None => return json!({ "status": "failed", "error": "the encoder went missing".to_owned() }),
    };

    let complaints = complaints.join().unwrap_or_default();

    match status {
        Ok(status) if status.success() => json!({
            "status": "ok",
            "output": job.output.to_string_lossy(),
            "bytes": std::fs::metadata(&job.output).map(|meta| meta.len()).unwrap_or(0),
        }),

        Ok(status) => {
            // Nothing usable was produced, so nothing usable is left. The
            // original track is what the front-end will mux, which is what
            // makes "if it failed, it failed" a complete answer.
            let _ = std::fs::remove_file(&job.output);

            json!({
                "status": "failed",
                "exitCode": status.code(),
                "error": if complaints.is_empty() { "ffmpeg failed".to_owned() } else { complaints },
            })
        }

        Err(error) => {
            let _ = std::fs::remove_file(&job.output);
            json!({ "status": "failed", "error": error.to_string() })
        }
    }
}
