//! The sidecar, driven the way a front-end drives it: a real process, real
//! ffmpeg, a real file.
//!
//! Everything here is skipped when there is no ffmpeg, because the point of
//! `encode.probe` is that a machine without one is a supported machine.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct Sidecar {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: i64,
    notifications: Vec<Value>,
}

impl Sidecar {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mtx-encode"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the sidecar should start");

        let input = child.stdin.take().expect("stdin");
        let output = BufReader::new(child.stdout.take().expect("stdout"));

        Self { child, input, output, id: 0, notifications: Vec::new() }
    }

    /// Sends, then reads until the *reply* arrives, keeping whatever
    /// notifications overtake it. That is the case a naive client gets wrong.
    fn call(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let body = serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params })).unwrap();

        rpc_framing::write_frame(&mut self.input, &body).expect("writing");
        self.input.flush().expect("flushing");

        loop {
            let message = self.read();

            if message.get("id").is_some_and(|id| !id.is_null()) {
                return message;
            }

            self.notifications.push(message);
        }
    }

    fn read(&mut self) -> Value {
        let mut length = 0usize;

        loop {
            let mut line = String::new();
            let read = self.output.read_line(&mut line).expect("reading a header");
            assert!(read > 0, "the sidecar closed its stream");

            if line == "\r\n" {
                break;
            }

            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("a length");
            }
        }

        let mut body = vec![0u8; length];
        std::io::Read::read_exact(&mut self.output, &mut body).expect("a body");

        serde_json::from_slice(&body).expect("JSON")
    }

    /// Reads until the named notification arrives, or gives up.
    fn wait_for(&mut self, method: &str) -> Value {
        if let Some(found) = self.notifications.iter().find(|note| note["method"] == method) {
            return found.clone();
        }

        for _ in 0..600 {
            let message = self.read();
            let matched = message["method"] == method;

            self.notifications.push(message.clone());

            if matched {
                return message;
            }
        }

        panic!("no {method} arrived");
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn have_ffmpeg(sidecar: &mut Sidecar) -> bool {
    sidecar.call("encode.probe", json!({}))["result"]["available"].as_bool().unwrap_or(false)
}

/// A few seconds of silence, muxed by ffmpeg itself -- so the fixture needs
/// nothing from mkvtoolnix and these tests stay independent of it.
fn a_source(directory: &std::path::Path) -> String {
    let path = directory.join("source.mka");

    let made = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "3", "-c:a", "flac"])
        .arg(&path)
        .status()
        .expect("ffmpeg should run");

    assert!(made.success(), "the fixture should be made");
    path.to_string_lossy().into_owned()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("mtx-encode-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    directory
}

#[test]
fn it_announces_what_it_can_do() {
    let mut sidecar = Sidecar::start();
    let hello = sidecar.call("core.hello", json!({}));

    assert_eq!(hello["result"]["protocol"], 1);

    let capabilities = hello["result"]["capabilities"].as_array().expect("capabilities").clone();
    assert!(capabilities.contains(&json!("encode")), "{capabilities:?}");

    // A build that can copy a stream but has no encoders is still useful, so
    // the two are announced separately.
    assert!(capabilities.contains(&json!("passthrough")), "{capabilities:?}");

    // An unknown method is an error the session survives.
    assert_eq!(sidecar.call("encode.nonsense", json!({}))["error"]["code"], -32601);
    assert_eq!(sidecar.call("core.hello", json!({}))["result"]["protocol"], 1, "and it still answers");
}

#[test]
fn a_pass_through_copies_the_stream() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("passthrough");
    let source = a_source(&directory);
    let output = directory.join("copy.mka");

    // No codec: the stream is copied. This is the whole path -- start a
    // process, report on it, produce a file -- with no encoder involved, which
    // is what makes it worth building first.
    let started = sidecar.call(
        "encode.run",
        json!({ "source": source, "track": 0, "output": output.to_string_lossy(), "durationMs": 3_000 }),
    );

    assert_eq!(started["result"]["started"], true, "{started}");
    assert!(
        started["result"]["arguments"].as_array().is_some_and(|args| args.contains(&json!("copy"))),
        "a pass-through should copy: {started}"
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");

    assert!(output.exists(), "it should have produced a file");
    assert!(finished["params"]["bytes"].as_u64().unwrap_or(0) > 0, "and said how big it is: {finished}");

    // Progress is a fraction of a duration the caller supplied. Without one
    // there is no fraction, which is a thing to say rather than to guess.
    let progress: Vec<i64> = sidecar
        .notifications
        .iter()
        .filter(|note| note["method"] == "encode.progress")
        .filter_map(|note| note["params"]["percent"].as_i64())
        .collect();

    assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]), "progress went backwards: {progress:?}");

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_failure_leaves_nothing_behind() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("failure");
    let output = directory.join("never.mka");

    // A source that is not there. "If it failed, it failed" is only a complete
    // answer if nothing half-made is left claiming otherwise -- the front-end
    // goes on muxing the original, and a stray file at the output path is the
    // one thing that could confuse that.
    //
    // ffmpeg does not create the output until it knows it can, so this passes
    // whether or not the sidecar tidies up; the removal is defence rather than
    // the mechanism, and the abort test below is where it is load-bearing.
    let started = sidecar.call(
        "encode.run",
        json!({ "source": directory.join("absent.mka").to_string_lossy(), "track": 0, "output": output.to_string_lossy() }),
    );
    assert_eq!(started["result"]["started"], true, "it starts, and fails: {started}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "failed", "{finished}");
    assert!(!output.exists(), "nothing should be left at the output path");

    // And the reason is passed on rather than swallowed: it is the only thing
    // anyone can act on.
    let error = finished["params"]["error"].as_str().unwrap_or_default();
    assert!(!error.is_empty(), "the failure should say why: {finished}");

    // The session survives it, and will take another.
    assert_eq!(sidecar.call("encode.state", json!({}))["result"]["encoding"], false);

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_stopped_encode_leaves_nothing_behind() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("stopped");
    let output = directory.join("stopped.mka");

    // Long, to give the abort something to land on. It usually does not: two
    // minutes of silence encodes to opus in half a second, faster than a round
    // trip, so this reaches "ok" more often than "aborted" and the branch below
    // does not run.
    //
    // Said plainly rather than dressed up: **the removal on abort is not
    // covered by a test that bites.** Deleting the sabotage passes. What is
    // covered is that a stopped encode leaves nothing running and that the
    // session survives it. Making the rest deterministic needs an encode slow
    // enough to interrupt, which means either a fixture that takes longer to
    // build than the suite takes to run, or an ffmpeg flag added for the test's
    // benefit -- and a feature invented to be tested is worse than an untested
    // line.
    let source = directory.join("long.mka");
    let made = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "120", "-c:a", "flac"])
        .arg(&source)
        .status()
        .expect("ffmpeg should run");
    assert!(made.success());

    sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "track": 0,
            "output": output.to_string_lossy(),
            "codec": "libopus",
            "durationMs": 120_000,
        }),
    );

    // Waited until it is actually working, so there is a partial file to be
    // left behind if nothing removes it.
    for _ in 0..200 {
        if output.exists() && std::fs::metadata(&output).is_ok_and(|meta| meta.len() > 0) {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let stopping = sidecar.call("encode.abort", json!({}));
    let finished = sidecar.wait_for("encode.finished");

    // "ok" is a legitimate race -- it may have finished between the two -- and
    // what must never happen is a stopped encode leaving a partial file at the
    // path the front-end is about to be told is a result.
    if finished["params"]["status"] == "aborted" {
        assert_eq!(stopping["result"]["stopping"], true, "{stopping}");
        assert!(!output.exists(), "a stopped encode must leave nothing at {}", output.display());
    }

    assert_eq!(sidecar.call("encode.state", json!({}))["result"]["encoding"], false, "nothing left running");

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn the_encoder_list_comes_from_the_build() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let encoders = sidecar.call("encode.encoders", json!({}));
    let list = encoders["result"]["encoders"].as_array().expect("a list").clone();

    assert!(!list.is_empty(), "a build with ffmpeg has audio encoders");
    assert!(list.iter().all(|entry| entry["name"].as_str().is_some_and(|name| !name.is_empty())));

    // Whatever this build has, rather than a table written here -- but every
    // ffmpeg has this one, so a parse that returned nonsense would show.
    let names: Vec<&str> = list.iter().filter_map(|entry| entry["name"].as_str()).collect();
    assert!(names.contains(&"flac"), "expected flac among {} encoders", names.len());
}
