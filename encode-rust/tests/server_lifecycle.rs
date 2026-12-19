//! Worker-lifecycle concurrency stress tests for the `mtx-encode` binary.
//!
//! Uses `tests/support/fake-ffmpeg` so timing-sensitive races (immediate aborts,
//! back-to-back runs, worker crashes/failures, busy rejection, `core.shutdown`,
//! and abrupt stdin EOF) are deterministic and fast.

use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use rpc_framing::FramingError;
use serde_json::{Value, json};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mtx_encode_lifecycle_{label}_{}_{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn staging_dirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".mtx-encode-stage-"))
        })
        .collect()
}

fn read_frame(reader: &mut BufReader<impl std::io::Read>) -> Result<Value, String> {
    let body = rpc_framing::read_frame(reader).map_err(|e| match e {
        FramingError::Closed => "EOF".to_owned(),
        other => other.to_string(),
    })?;
    serde_json::from_slice(&body).map_err(|e| format!("JSON decode error: {e}"))
}

struct Sidecar {
    child: Child,
    input: Option<ChildStdin>,
    rx: Receiver<Result<Value, String>>,
    reader_thread: Option<std::thread::JoinHandle<()>>,
    script_path: PathBuf,
    next_id: i64,
    transcript: Vec<Value>,
}

impl Sidecar {
    fn faked(dir: &Path, initial_script: &str) -> Self {
        let script_path = dir.join("ffmpeg.script");
        std::fs::write(&script_path, initial_script).expect("write fake script");

        let fake = dir.join("ffmpeg");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/fake-ffmpeg"),
            &fake,
        )
        .expect("copy fake-ffmpeg");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
                .expect("chmod +x fake-ffmpeg");
        }

        let path = std::env::var("PATH").unwrap_or_default();
        let mut child = Command::new(env!("CARGO_BIN_EXE_mtx-encode"))
            .arg("serve")
            .env("PATH", format!("{}:{path}", dir.display()))
            .env("MTX_FAKE_FFMPEG", &script_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mtx-encode");

        let input = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = BufReader::new(stdout);
            loop {
                let msg = read_frame(&mut buf);
                let eof = msg.is_err();
                if tx.send(msg).is_err() || eof {
                    break;
                }
            }
        });

        Self {
            child,
            input: Some(input),
            rx,
            reader_thread: Some(reader_thread),
            script_path,
            next_id: 0,
            transcript: Vec::new(),
        }
    }

    fn set_script(&self, contents: &str) {
        std::fs::write(&self.script_path, contents).expect("update fake script");
    }

    fn run_encode(&mut self, src: &Path, out: &Path, duration_ms: Option<u64>) -> (i64, usize, Value) {
        let mut params = json!({
            "source": src.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out.to_string_lossy(),
            "codec": "libopus",
        });
        if let Some(ms) = duration_ms {
            params["durationMs"] = json!(ms);
        }
        self.call("encode.run", params)
    }

    fn call(&mut self, method: &str, params: Value) -> (i64, usize, Value) {
        self.next_id += 1;
        let id = self.next_id;
        let start_idx = self.transcript.len();
        let body =
            serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
                .expect("serialize request");
        let stdin = self.input.as_mut().expect("stdin still open");
        rpc_framing::write_frame(stdin, &body).expect("write frame");
        stdin.flush().expect("flush frame");

        loop {
            let msg = self
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("timed out waiting for RPC reply")
                .expect("sidecar closed stream before RPC reply");
            let idx = self.transcript.len();
            self.transcript.push(msg.clone());
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return (id, start_idx.min(idx), msg);
            }
        }
    }

    fn wait_for_notification_since(&mut self, method: &str, since: usize) -> (usize, Value) {
        for (i, msg) in self.transcript.iter().enumerate().skip(since) {
            if msg.get("method").and_then(Value::as_str) == Some(method) {
                return (i, msg.clone());
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for notification");
            let msg = self
                .rx
                .recv_timeout(remaining)
                .expect("timed out waiting for notification")
                .expect("sidecar closed stream while waiting for notification");
            let idx = self.transcript.len();
            self.transcript.push(msg.clone());
            if msg.get("method").and_then(Value::as_str) == Some(method) {
                return (idx, msg);
            }
        }
    }

    fn close_stdin(&mut self) {
        drop(self.input.take());
    }

    fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "mtx-encode did not exit within {timeout:?}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.reader_thread.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn rapid_run_abort_leaves_no_stage_or_output() {
    let dir = ScratchDir::new("rapid_abort");
    let mut sidecar = Sidecar::faked(dir.path(), "write\nprogress 1000000\nsleep 10\nexit 0\n");
    let src = dir.path().join("source.mka");
    std::fs::write(&src, b"dummy").expect("write source");

    for iter in 0..12 {
        let script = if iter % 2 == 0 {
            "write\nprogress 1000000\nsleep 10\nexit 0\n"
        } else {
            "write\nprogress 1000000\nsleep 0.01\nexit 0\n"
        };
        sidecar.set_script(script);

        let out = dir.path().join(format!("out_{iter}.mka"));
        let since = sidecar.transcript.len();
        let (_, start_idx, started) = sidecar.run_encode(&src, &out, Some(120_000));
        assert_eq!(started["result"]["started"], true, "iter {iter}: {started}");

        // No notification for this run may precede the encode.run reply frame.
        let reply_idx = sidecar.transcript.len() - 1;
        assert!(
            sidecar.transcript[start_idx..reply_idx].iter().all(|m| {
                !matches!(
                    m.get("method").and_then(Value::as_str),
                    Some("encode.progress" | "encode.finished")
                )
            }),
            "iter {iter}: notification overtook Started reply: {:?}",
            &sidecar.transcript[start_idx..=reply_idx]
        );

        let (_, _, abort_reply) = sidecar.call("encode.abort", json!({}));
        let aborted_or_finishing = abort_reply["result"]["stopping"] == true
            || abort_reply["error"]["code"] == -32011;
        assert!(
            aborted_or_finishing,
            "iter {iter}: unexpected encode.abort reply: {abort_reply}"
        );

        let (_, finished) = sidecar.wait_for_notification_since("encode.finished", since);
        let status = finished["params"]["status"].as_str().unwrap_or("");
        assert!(
            matches!(status, "aborted" | "ok"),
            "iter {iter}: unexpected finish status: {finished}"
        );
        if status != "ok" {
            assert!(
                !out.exists(),
                "iter {iter}: aborted/failed run leaked output at {}",
                out.display()
            );
        }

        let (_, _, state) = sidecar.call("encode.state", json!({}));
        assert_eq!(state["result"]["encoding"], false, "iter {iter}: {state}");
        assert_eq!(
            staging_dirs(dir.path()),
            Vec::<PathBuf>::new(),
            "iter {iter}: staging dir leaked"
        );
    }
}

#[test]
fn back_to_back_runs_preserve_ordering_and_never_kill_successor() {
    let dir = ScratchDir::new("back_to_back");
    let mut sidecar = Sidecar::faked(dir.path(), "write\nprogress 500000\nsleep 0.01\nexit 0\n");
    let src = dir.path().join("source.mka");
    std::fs::write(&src, b"dummy").expect("write source");

    let mut run_ids = Vec::new();
    for iter in 0..10 {
        let out = dir.path().join(format!("seq_{iter}.mka"));
        let since = sidecar.transcript.len();
        let (req_id, _, started) = sidecar.run_encode(&src, &out, Some(120_000));
        assert_eq!(started["result"]["started"], true, "iter {iter}: {started}");
        run_ids.push(req_id);

        let (_, finished) = sidecar.wait_for_notification_since("encode.finished", since);
        assert_eq!(
            finished["params"]["status"], "ok",
            "iter {iter}: expected ok (successor killed or failed?): {finished}"
        );
        assert!(
            out.metadata().is_ok_and(|m| m.len() > 0),
            "iter {iter}: missing or empty output"
        );
    }

    // Check strict global wire order: Started(i) < Finished(i) < Started(i+1) < Finished(i+1).
    let mut events = Vec::new();
    for msg in &sidecar.transcript {
        if let Some(id) = msg.get("id").and_then(Value::as_i64)
            && run_ids.contains(&id)
        {
            events.push(("started", id));
        } else if msg.get("method").and_then(Value::as_str) == Some("encode.finished") {
            events.push(("finished", 0));
        }
    }
    assert_eq!(events.len(), 20, "unexpected lifecycle events: {events:?}");
    let (pairs, rem) = events.as_chunks::<2>();
    assert!(rem.is_empty());
    for (pair_idx, pair) in pairs.iter().enumerate() {
        assert_eq!(pair[0], ("started", run_ids[pair_idx]));
        assert_eq!(pair[1].0, "finished");
    }

    let (_, _, state) = sidecar.call("encode.state", json!({}));
    assert_eq!(state["result"]["encoding"], false);
    assert!(staging_dirs(dir.path()).is_empty());
}

#[test]
fn busy_rejection_and_failure_cleanup() {
    let dir = ScratchDir::new("busy_fail");
    let mut sidecar = Sidecar::faked(dir.path(), "write\nprogress 100000\nsleep 10\nexit 0\n");
    let src = dir.path().join("source.mka");
    std::fs::write(&src, b"dummy").expect("write source");

    let out1 = dir.path().join("slow.mka");
    let out2 = dir.path().join("busy.mka");
    let since1 = sidecar.transcript.len();
    let (_, _, start1) = sidecar.run_encode(&src, &out1, Some(120_000));
    assert_eq!(start1["result"]["started"], true);
    sidecar.wait_for_notification_since("encode.progress", since1);
    assert_eq!(staging_dirs(dir.path()).len(), 1);

    let (_, _, busy) = sidecar.run_encode(&src, &out2, Some(120_000));
    assert_eq!(busy["error"]["code"], -32012, "expected busy -32012: {busy}");

    let (_, _, abort_reply) = sidecar.call("encode.abort", json!({}));
    assert_eq!(abort_reply["result"]["stopping"], true);
    let (_, fin_abort) = sidecar.wait_for_notification_since("encode.finished", since1);
    assert_eq!(fin_abort["params"]["status"], "aborted", "{fin_abort}");
    assert!(!out1.exists());
    assert!(!out2.exists());
    assert!(staging_dirs(dir.path()).is_empty());

    // Now run a script that writes partial output then crashes/exits with status 3.
    sidecar.set_script("write\nprogress 500000\nexit 3\n");
    let out_fail = dir.path().join("fail.mka");
    let since_fail = sidecar.transcript.len();
    let (_, _, start_fail) = sidecar.run_encode(&src, &out_fail, Some(120_000));
    assert_eq!(start_fail["result"]["started"], true);
    let (_, fin_fail) = sidecar.wait_for_notification_since("encode.finished", since_fail);
    assert_eq!(fin_fail["params"]["status"], "failed", "{fin_fail}");
    assert_eq!(fin_fail["params"]["exitCode"], 3, "{fin_fail}");
    assert!(!out_fail.exists());
    assert!(staging_dirs(dir.path()).is_empty());

    let (_, _, state) = sidecar.call("encode.state", json!({}));
    assert_eq!(state["result"]["encoding"], false);

    // Pre-existing destination is refused pre-flight without running ffmpeg or clobbering it.
    sidecar.set_script("write\nexit 0\n");
    let existing = dir.path().join("important.mka");
    std::fs::write(&existing, "keep this").expect("write existing output");
    let (_, _, refused) = sidecar.run_encode(&src, &existing, None);
    assert_eq!(refused["error"]["code"], -32013, "{refused}");
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep this");
    let (_, _, state) = sidecar.call("encode.state", json!({}));
    assert_eq!(state["result"]["encoding"], false);

    // Destination created *after* pre-flight while ffmpeg is encoding must be
    // refused at publish time (without clobbering) and staging must be cleaned up.
    let release = dir.path().join("publish_race.release");
    let raced = dir.path().join("raced.mka");
    sidecar.set_script(&format!(
        "write\nprogress 500000\nwait {} 10\nexit 0\n",
        release.display()
    ));
    let since_race = sidecar.transcript.len();
    let (_, _, start_race) = sidecar.run_encode(&src, &raced, Some(120_000));
    assert_eq!(start_race["result"]["started"], true, "{start_race}");
    sidecar.wait_for_notification_since("encode.progress", since_race);
    assert_eq!(staging_dirs(dir.path()).len(), 1);

    std::fs::write(&raced, "concurrent writer payload").expect("create raced destination");
    std::fs::write(&release, "").expect("release fake-ffmpeg");

    let (_, fin_race) = sidecar.wait_for_notification_since("encode.finished", since_race);
    assert_eq!(fin_race["params"]["status"], "failed", "{fin_race}");
    assert!(
        fin_race["params"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("already exists")),
        "expected already-exists publish error, got {fin_race}"
    );
    assert_eq!(
        std::fs::read_to_string(&raced).unwrap(),
        "concurrent writer payload",
        "publish clobbered destination created during encode"
    );
    assert!(
        staging_dirs(dir.path()).is_empty(),
        "staging directory leaked after publish collision"
    );
    let (_, _, state) = sidecar.call("encode.state", json!({}));
    assert_eq!(state["result"]["encoding"], false);
}

#[test]
fn shutdown_and_eof_reap_active_worker_and_cleanup_staging() {
    for use_eof in [false, true] {
        let dir = ScratchDir::new(if use_eof { "eof" } else { "shutdown" });
        let mut sidecar = Sidecar::faked(dir.path(), "write\nprogress 100000\nsleep 30\nexit 0\n");
        let src = dir.path().join("source.mka");
        std::fs::write(&src, b"dummy").expect("write source");
        let out = dir.path().join("interrupted.mka");

        let since = sidecar.transcript.len();
        let (_, _, started) = sidecar.run_encode(&src, &out, Some(120_000));
        assert_eq!(started["result"]["started"], true);
        sidecar.wait_for_notification_since("encode.progress", since);
        assert_eq!(staging_dirs(dir.path()).len(), 1);

        if use_eof {
            sidecar.close_stdin();
        } else {
            let (_, _, shut) = sidecar.call("core.shutdown", json!({}));
            assert_eq!(shut["result"]["stopping"], true);
        }

        let status = sidecar.wait_exit(Duration::from_secs(5));
        assert!(status.success(), "mtx-encode exited abnormally: {status}");
        assert!(!out.exists(), "output file should not be published on abort/shutdown");
        assert!(
            staging_dirs(dir.path()).is_empty(),
            "staging directory leaked after {}",
            if use_eof { "stdin EOF" } else { "core.shutdown" }
        );
    }
}

#[cfg(unix)]
#[test]
fn sigterm_reaps_active_ffmpeg_and_cleans_staging() {
    let dir = ScratchDir::new("sigterm");
    let pid_file = dir.path().join("ffmpeg.pid");
    let mut sidecar = Sidecar::faked(
        dir.path(),
        &format!("pid {}\nwrite\nprogress 100000\nsleep 30\nexit 0\n", pid_file.display()),
    );
    let src = dir.path().join("source.mka");
    std::fs::write(&src, b"dummy").expect("write source");
    let out = dir.path().join("interrupted.mka");

    let since = sidecar.transcript.len();
    let (_, _, started) = sidecar.run_encode(&src, &out, Some(120_000));
    assert_eq!(started["result"]["started"], true);
    sidecar.wait_for_notification_since("encode.progress", since);
    assert_eq!(staging_dirs(dir.path()).len(), 1);

    let ffmpeg_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .expect("ffmpeg pid file")
        .trim()
        .parse()
        .expect("numeric ffmpeg pid");

    // Signal only mtx-encode while stdin remains open.
    let rc = unsafe { libc::kill(sidecar.child.id() as libc::pid_t, libc::SIGTERM) };
    assert_eq!(rc, 0, "SIGTERM failed");

    let status = sidecar.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "mtx-encode exited abnormally on SIGTERM: {status}");

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = unsafe { libc::kill(ffmpeg_pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
        if !alive {
            break;
        }
        assert!(Instant::now() < deadline, "ffmpeg pid {ffmpeg_pid} survived SIGTERM");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!out.exists(), "output file should not be published after SIGTERM");
    assert!(
        staging_dirs(dir.path()).is_empty(),
        "staging directory leaked after SIGTERM"
    );
}
