#![cfg(unix)]
//! Real PTY integration tests covering raw/cooked terminal transitions,
//! Ctrl+C (idle and two-step during active encode), SIGTERM/SIGHUP signal
//! shutdown, SIGKILL orphan/staging cleanup, delayed SSH/grace OSC 11 probing,
//! and `$EDITOR` external editing + SIGINT forwarding.

mod common;

use std::ffi::OsStr;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct PtySession {
    child: Child,
    master_fd: libc::c_int,
    output: Arc<(Mutex<Vec<u8>>, Condvar)>,
    stop_reader: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

impl PtySession {
    fn spawn<I, K, V>(
        args: &[&str],
        env: I,
        remove_env: &[&str],
        cwd: &Path,
        auto_reply_da1: bool,
    ) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        let mut ws = libc::winsize {
            ws_row: 24,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut ws,
            )
        };
        assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());

        let slave_in = unsafe { libc::dup(slave) };
        let slave_out = unsafe { libc::dup(slave) };
        let slave_err = unsafe { libc::dup(slave) };
        assert!(slave_in >= 0 && slave_out >= 0 && slave_err >= 0, "dup slave failed");

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mtx-tui"));
        cmd.args(args)
            .current_dir(cwd)
            .stdin(unsafe { Stdio::from_raw_fd(slave_in) })
            .stdout(unsafe { Stdio::from_raw_fd(slave_out) })
            .stderr(unsafe { Stdio::from_raw_fd(slave_err) });

        for var in [
            "MTXTUI_THEME",
            "NO_COLOR",
            "COLORFGBG",
            "SSH_CONNECTION",
            "SSH_TTY",
            "SSH_CLIENT",
            "VISUAL",
            "EDITOR",
            "MTX_ENCODE",
            "TERM",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
        ] {
            cmd.env_remove(var);
        }
        cmd.env("TERM", "xterm-256color");
        for var in remove_env {
            cmd.env_remove(var);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }

        // SAFETY: `setsid`, `ioctl(TIOCSCTTY)`, and `close` are async-signal-safe
        // and operate strictly on inherited fds in the post-fork child.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(master);
                libc::close(slave);
                Ok(())
            });
        }

        let child = cmd.spawn().expect("spawn mtx-tui on PTY");
        unsafe {
            libc::close(slave);
        }

        let output = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let output_sink = Arc::clone(&output);
        let stop_reader = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop_reader);

        let reader = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut da1_cursor = 0usize;
            while !stop_flag.load(Ordering::Relaxed) {
                let mut poller = libc::pollfd {
                    fd: master,
                    events: libc::POLLIN | libc::POLLHUP,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut poller, 1, 50) };
                if ready < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if ready == 0 {
                    continue;
                }
                if poller.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                    let n = unsafe {
                        libc::read(master, buf.as_mut_ptr().cast(), buf.len())
                    };
                    if n <= 0 {
                        break;
                    }
                    let slice = &buf[..n as usize];
                    let reply_needed = {
                        let (lock, cvar) = &*output_sink;
                        let mut guard = lock.lock().unwrap();
                        guard.extend_from_slice(slice);
                        let count = if auto_reply_da1 {
                            let tail = &guard[da1_cursor..];
                            let mut replies = 0usize;
                            let mut i = 0usize;
                            while i + 3 <= tail.len() {
                                if &tail[i..i + 3] == b"\x1b[c" {
                                    replies += 1;
                                    da1_cursor += i + 3;
                                    i += 3;
                                } else {
                                    i += 1;
                                }
                            }
                            if guard.len().saturating_sub(da1_cursor) > 4 {
                                da1_cursor = guard.len() - 4;
                            }
                            replies
                        } else {
                            0
                        };
                        cvar.notify_all();
                        count
                    };
                    for _ in 0..reply_needed {
                        let reply = b"\x1b[?62;c";
                        unsafe {
                            libc::write(master, reply.as_ptr().cast(), reply.len());
                        }
                    }
                }
            }
        });

        Self {
            child,
            master_fd: master,
            output,
            stop_reader,
            reader: Some(reader),
        }
    }

    fn pid(&self) -> libc::pid_t {
        self.child.id() as libc::pid_t
    }

    fn send_signal(&self, sig: libc::c_int) {
        let rc = unsafe { libc::kill(self.pid(), sig) };
        assert_eq!(rc, 0, "kill({}, {sig}) failed", self.pid());
    }

    fn write_bytes(&self, bytes: &[u8]) {
        let mut off = 0;
        while off < bytes.len() {
            let n = unsafe {
                libc::write(
                    self.master_fd,
                    bytes[off..].as_ptr().cast(),
                    bytes.len() - off,
                )
            };
            assert!(n > 0, "write to pty master failed: {}", std::io::Error::last_os_error());
            off += n as usize;
        }
    }

    fn raw_output(&self) -> Vec<u8> {
        self.output.0.lock().unwrap().clone()
    }

    fn plain_output(&self) -> String {
        strip_ansi(&self.raw_output())
    }

    fn wait_for_raw(&self, needle: &[u8], timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.output;
        let mut guard = lock.lock().unwrap();
        while !guard.windows(needle.len()).any(|w| w == needle) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                panic!(
                    "timed out waiting for raw {:?} in PTY output:\n{}",
                    String::from_utf8_lossy(needle),
                    strip_ansi(&guard)
                );
            };
            let (next, _) = cvar.wait_timeout(guard, left.min(Duration::from_millis(50))).unwrap();
            guard = next;
        }
    }

    fn wait_for_plain(&self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.output;
        let mut guard = lock.lock().unwrap();
        loop {
            let plain = strip_ansi(&guard);
            if plain.contains(needle) {
                return;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                panic!(
                    "timed out waiting for plain {needle:?} in PTY output:\n{plain}"
                );
            };
            let (next, _) = cvar.wait_timeout(guard, left.min(Duration::from_millis(50))).unwrap();
            guard = next;
        }
    }

    fn termios(&self) -> Option<libc::termios> {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(self.master_fd, &mut t) } == 0 {
            Some(t)
        } else {
            None
        }
    }

    fn term_is_raw(&self) -> bool {
        self.termios().is_some_and(|t| {
            (t.c_lflag & (libc::ICANON | libc::ECHO)) == 0
        })
    }

    fn term_is_cooked(&self) -> bool {
        self.termios().is_some_and(|t| {
            (t.c_lflag & (libc::ICANON | libc::ECHO)) == (libc::ICANON | libc::ECHO)
        })
    }

    fn wait_until(&self, label: &str, timeout: Duration, mut pred: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if pred(self) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "timed out waiting for condition: {label}\n--- plain output ---\n{}",
            self.plain_output()
        );
    }

    fn try_wait(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().expect("try_wait failed")
    }

    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "mtx-tui did not exit within {timeout:?}; plain output:\n{}",
                self.plain_output()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.stop_reader.store(true, Ordering::Relaxed);
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        // Close master fd safely via OwnedFd after child is reaped so reader sees EOF/EIO.
        drop(unsafe { OwnedFd::from_raw_fd(self.master_fd) });
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn strip_ansi(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                let mut last = '\0';
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        last = c;
                        break;
                    }
                }
                if matches!(last, 'H' | 'f' | 'G' | 'C' | 'J' | 'K') {
                    out.push(' ');
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

fn pid_is_alive(pid: libc::pid_t) -> bool {
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn wait_pid_dead(pid: libc::pid_t, label: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !pid_is_alive(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("process {label} (pid {pid}) remained alive after {timeout:?}");
}

fn read_pid_file(path: &Path, timeout: Duration) -> libc::pid_t {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<libc::pid_t>()
        {
            return pid;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out reading pid file {}", path.display());
}

fn wait_for_file(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {}", path.display());
}

fn make_executable(path: &Path, content: &str) {
    std::fs::write(path, content).expect("write script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod +x");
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

fn isolated_qt_home(root: &Path) -> PathBuf {
    let home = root.join(".qttest");
    std::fs::create_dir_all(&home).expect("create qt home");
    home
}

fn scripted_encoder_path(dir: &Path, pid_file: Option<&Path>, started_flag: Option<&Path>) -> PathBuf {
    let script_path = dir.join("fake-mtx-encode");
    let pid_line = pid_file
        .map(|p| format!("open({:?}, 'w').write(str(os.getpid()))", p.to_string_lossy()))
        .unwrap_or_default();
    let started_line = started_flag
        .map(|p| format!("open({:?}, 'w').write('1')", p.to_string_lossy()))
        .unwrap_or_default();

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, threading, time

{pid_line}

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(body)}}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

stop_evt = threading.Event()
worker_thread = None

def run_job():
    {started_line}
    send({{"jsonrpc": "2.0", "method": "encode.progress", "params": {{"percent": 15}}}})
    stop_evt.wait(30.0)

while True:
    headers = {{}}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            stop_evt.set()
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b":", 1)
        headers[k.strip().lower()] = int(v.strip())
    length = headers[b"content-length"]
    body = json.loads(sys.stdin.buffer.read(length))
    rid = body.get("id")
    method = body.get("method")
    if method == "core.hello":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"protocol": 1, "version": "0.1.0", "capabilities": ["encode", "passthrough", "notifications"]}}}})
    elif method == "encode.probe":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"available": True, "version": "fake", "path": "/usr/bin/ffmpeg"}}}})
    elif method == "encode.encoders":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"encoders": [{{"name": "libopus", "description": "Opus", "common": True, "lossless": False}}]}}}})
    elif method == "encode.source":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"channels": 2, "bitrate": 1536000, "durationMs": 2000}}}})
    elif method == "encode.run":
        stop_evt.clear()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"started": True}}}})
        worker_thread = threading.Thread(target=run_job, daemon=True)
        worker_thread.start()
    elif method == "encode.abort":
        stop_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "aborted"}}}})
    elif method == "core.shutdown":
        stop_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
        break
"#
    );
    make_executable(&script_path, &script);
    script_path
}

#[test]
fn pty_ctrl_c_idle_exits_cleanly_and_restores_terminal() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let qt_home = isolated_qt_home(dir.path());
    let missing_enc = dir.path().join("no-such-encoder");

    let mut session = PtySession::spawn(
        &[
            "--isolated",
            "--no-measure",
            "--theme",
            "dark",
            "--core",
            core.to_str().unwrap(),
        ],
        [
            ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
            ("MTX_ENCODE", missing_enc.to_str().unwrap()),
        ],
        &[],
        dir.path(),
        true,
    );

    session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
    session.wait_until("raw mode active", Duration::from_secs(5), PtySession::term_is_raw);

    session.write_bytes(b"\x03");
    let status = session.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "expected Ctrl+C idle exit 0, got {status:?}");
    session.wait_for_raw(b"\x1b[?1049l", Duration::from_secs(2));
    session.wait_for_raw(b"\x1b[?1000l", Duration::from_secs(2));
    assert!(session.term_is_cooked(), "terminal remained in raw mode after Ctrl+C exit");
}

#[test]
fn pty_sigterm_and_sighup_exit_cleanly_restore_terminal_and_reap_children() {
    let Some(core) = common::core_binary() else {
        return;
    };

    for sig in [libc::SIGTERM, libc::SIGHUP] {
        let dir = tempfile::tempdir().expect("tempdir");
        let qt_home = isolated_qt_home(dir.path());
        let core_pid_file = dir.path().join("core.pid");
        let enc_pid_file = dir.path().join("enc.pid");

        let core_wrap = dir.path().join("core-wrap");
        make_executable(
            &core_wrap,
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec \"{}\" \"$@\"\n",
                core_pid_file.display(),
                core.display()
            ),
        );
        let enc_script = scripted_encoder_path(dir.path(), Some(&enc_pid_file), None);

        let mut session = PtySession::spawn(
            &[
                "--isolated",
                "--no-measure",
                "--theme",
                "dark",
                "--core",
                core_wrap.to_str().unwrap(),
            ],
            [
                ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
                ("MTX_ENCODE", enc_script.to_str().unwrap()),
            ],
            &[],
            dir.path(),
            true,
        );

        session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
        session.wait_for_plain("Tracks", Duration::from_secs(10));
        session.wait_until("raw mode active", Duration::from_secs(5), PtySession::term_is_raw);
        let core_pid = read_pid_file(&core_pid_file, Duration::from_secs(5));
        let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));
        assert!(pid_is_alive(core_pid), "core wrapper not alive");
        assert!(pid_is_alive(enc_pid), "encoder sidecar not alive");

        session.send_signal(sig);
        let status = session.wait_exit(Duration::from_secs(5));
        assert!(
            status.success(),
            "signal {sig} should trigger clean exit 0 via guard, got {status:?}"
        );
        session.wait_for_raw(b"\x1b[?1049l", Duration::from_secs(2));
        assert!(session.term_is_cooked(), "terminal remained raw after signal {sig}");
        wait_pid_dead(core_pid, "core on signal", Duration::from_secs(5));
        wait_pid_dead(enc_pid, "encoder on signal", Duration::from_secs(5));
    }
}

#[test]
fn pty_two_step_ctrl_c_during_active_encode() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let qt_home = isolated_qt_home(dir.path());
    let wav = dir.path().join("Solo.wav");
    common::write_wav(&wav, 2_400);

    let enc_pid_file = dir.path().join("enc.pid");
    let started_flag = dir.path().join("encode.started");
    let enc_script = scripted_encoder_path(dir.path(), Some(&enc_pid_file), Some(&started_flag));

    let mut session = PtySession::spawn(
        &[
            "--isolated",
            "--no-measure",
            "--theme",
            "dark",
            "--core",
            core.to_str().unwrap(),
            wav.to_str().unwrap(),
        ],
        [
            ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
            ("MTX_ENCODE", enc_script.to_str().unwrap()),
        ],
        &[],
        dir.path(),
        true,
    );

    session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
    session.wait_for_plain("Solo.wav", Duration::from_secs(10));
    let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));

    // Open encode box and confirm libopus.
    session.write_bytes(b"e");
    session.wait_for_plain("libopus", Duration::from_secs(5));
    session.write_bytes(b"\r");
    wait_for_file(&started_flag, Duration::from_secs(5));
    session.wait_for_plain("15%", Duration::from_secs(5));

    // First Ctrl+C arms confirmation while leaving process and encoder alive.
    session.write_bytes(b"\x03");
    session.wait_for_plain("Ctrl+C again", Duration::from_secs(5));
    assert!(session.try_wait().is_none(), "first Ctrl+C exited unexpectedly during active encode");
    assert!(pid_is_alive(enc_pid), "first Ctrl+C killed encoder prematurely");

    // Second Ctrl+C quits cleanly and shuts down encoder.
    session.write_bytes(b"\x03");
    let status = session.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "second Ctrl+C should exit cleanly, got {status:?}");
    session.wait_for_raw(b"\x1b[?1049l", Duration::from_secs(2));
    assert!(session.term_is_cooked(), "terminal remained raw after second Ctrl+C");
    wait_pid_dead(enc_pid, "encoder after two-step Ctrl+C", Duration::from_secs(5));
}

#[test]
fn pty_sigkill_reaps_core_sidecar_ffmpeg_and_staging_dirs() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(real_encode) = [
        std::env::var_os("MTX_ENCODE").map(PathBuf::from),
        Some(common::repo_root().join("target/debug/mtx-encode")),
        Some(common::repo_root().join("target/release/mtx-encode")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
    else {
        common::skip_or_fail("mtx-encode binary not found for SIGKILL orphan test");
        return;
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let qt_home = isolated_qt_home(dir.path());
    let media_dir = dir.path().join("media");
    std::fs::create_dir_all(&media_dir).expect("media dir");
    let wav = media_dir.join("Solo.wav");
    common::write_wav(&wav, 2_400);

    let core_pid_file = dir.path().join("core.pid");
    let enc_pid_file = dir.path().join("enc.pid");
    let ffmpeg_pid_file = dir.path().join("ffmpeg.pid");

    let core_wrap = dir.path().join("core-wrap");
    make_executable(
        &core_wrap,
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec \"{}\" \"$@\"\n",
            core_pid_file.display(),
            core.display()
        ),
    );
    let enc_wrap = dir.path().join("enc-wrap");
    make_executable(
        &enc_wrap,
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec \"{}\" \"$@\"\n",
            enc_pid_file.display(),
            real_encode.display()
        ),
    );

    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin dir");
    let fake_ffmpeg = bin_dir.join("ffmpeg");
    make_executable(
        &fake_ffmpeg,
        &format!(
            r#"#!/usr/bin/env python3
import os, sys, time

if "-version" in sys.argv:
    print("ffmpeg version fake-1.0 Copyright (c) 2000-2026 the FFmpeg developers")
    sys.exit(0)

if "-encoders" in sys.argv:
    print("Encoders:")
    print(" A....D libopus              libopus Opus")
    sys.exit(0)

if "-progress" not in sys.argv:
    if len(sys.argv) >= 2 and sys.argv[-2] == "-i":
        sys.stderr.write("  Duration: 00:02:00.00, start: 0.000000, bitrate: 1536 kb/s\n")
        sys.stderr.write("  Stream #0:0: Audio: pcm_s16le, 48000 Hz, stereo, s16, 1536 kb/s\n")
        sys.exit(1)
    sys.exit(0)

open({:?}, "w").write(str(os.getpid()))
out_path = sys.argv[-1]
open(out_path, "wb").write(b"partial")
print("out_time_us=100000\nprogress=continue", flush=True)
time.sleep(30)
"#,
            ffmpeg_pid_file.to_string_lossy()
        ),
    );

    let path_env = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut session = PtySession::spawn(
        &[
            "--isolated",
            "--no-measure",
            "--theme",
            "dark",
            "--core",
            core_wrap.to_str().unwrap(),
            wav.to_str().unwrap(),
        ],
        [
            ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
            ("MTX_ENCODE", enc_wrap.to_str().unwrap()),
            ("PATH", path_env.as_str()),
        ],
        &[],
        dir.path(),
        true,
    );

    session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
    session.wait_for_plain("Solo.wav", Duration::from_secs(10));
    let core_pid = read_pid_file(&core_pid_file, Duration::from_secs(5));
    let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));

    session.write_bytes(b"e");
    session.wait_for_plain("libopus", Duration::from_secs(5));
    session.write_bytes(b"\r");

    let ffmpeg_pid = read_pid_file(&ffmpeg_pid_file, Duration::from_secs(5));
    let deadline = Instant::now() + Duration::from_secs(5);
    while staging_dirs(&media_dir).is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !staging_dirs(&media_dir).is_empty(),
        "expected staging dir under {}",
        media_dir.display()
    );

    // Hard SIGKILL (unblockable): OS closes child stdin pipes; both children must reap & clean up.
    session.send_signal(libc::SIGKILL);
    let _ = session.wait_exit(Duration::from_secs(5));

    wait_pid_dead(core_pid, "core after SIGKILL", Duration::from_secs(5));
    wait_pid_dead(enc_pid, "mtx-encode after SIGKILL", Duration::from_secs(5));
    wait_pid_dead(ffmpeg_pid, "ffmpeg after SIGKILL", Duration::from_secs(5));

    let clean_deadline = Instant::now() + Duration::from_secs(5);
    while !staging_dirs(&media_dir).is_empty() && Instant::now() < clean_deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        staging_dirs(&media_dir),
        Vec::<PathBuf>::new(),
        "staging directories leaked after SIGKILL"
    );
}

#[test]
fn pty_theme_probe_delayed_ssh_and_grace_window() {
    let dir = tempfile::tempdir().expect("tempdir");

    // Subtest A: SSH widens deadline from 120ms to 400ms; reply after 200ms succeeds.
    {
        let mut session = PtySession::spawn(
            &["--theme-probe"],
            [("SSH_CONNECTION", "127.0.0.1 12345 127.0.0.1 22")],
            &[],
            dir.path(),
            false,
        );
        session.wait_for_raw(b"\x1b]11;?\x07\x1b[c", Duration::from_secs(5));
        thread::sleep(Duration::from_millis(200));
        session.write_bytes(b"\x1b]11;rgb:ffff/ffff/ffff\x07");
        thread::sleep(Duration::from_millis(40));
        session.write_bytes(b"\x1b[?62;c");

        let status = session.wait_exit(Duration::from_secs(5));
        assert!(status.success(), "SSH theme-probe failed: {status:?}");
        let plain = session.plain_output();
        assert!(plain.contains("theme: Light"), "expected Light over SSH, got:\n{plain}");
        assert!(plain.contains("OSC 11"), "expected OSC 11 source, got:\n{plain}");
        assert!(session.term_is_cooked(), "termios left raw after SSH theme probe");
    }

    // Subtest B: local 120ms deadline extends by 150ms grace when partial ESC ] arrives first.
    {
        let mut session = PtySession::spawn(
            &["--theme-probe"],
            Vec::<(&str, &str)>::new(),
            &[],
            dir.path(),
            false,
        );
        session.wait_for_raw(b"\x1b]11;?\x07\x1b[c", Duration::from_secs(5));
        thread::sleep(Duration::from_millis(80));
        session.write_bytes(b"\x1b]11;rgb:ffff/");
        // Cross 120ms base deadline; finish within the 150ms partial-escape grace window.
        thread::sleep(Duration::from_millis(70));
        session.write_bytes(b"ffff/ffff\x07\x1b[?62;c");

        let status = session.wait_exit(Duration::from_secs(5));
        assert!(status.success(), "grace-window theme-probe failed: {status:?}");
        let plain = session.plain_output();
        assert!(plain.contains("theme: Light"), "expected Light in grace window, got:\n{plain}");
        assert!(plain.contains("OSC 11"), "expected OSC 11 source in grace window, got:\n{plain}");
        assert!(session.term_is_cooked(), "termios left raw after grace theme probe");
    }
}

#[test]
fn pty_external_editor_row_chapters_tags_cancel_sigint_and_missing() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let qt_home = isolated_qt_home(dir.path());

    let wav = dir.path().join("src.wav");
    common::write_wav(&wav, 2_400);
    let chapters = dir.path().join("chapters.txt");
    std::fs::write(&chapters, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Intro\n")
        .expect("write chapters");
    let global_tags = dir.path().join("global_tags.xml");
    std::fs::write(
        &global_tags,
        "<Tags><Tag><Simple><Name>TITLE</Name><String>FuzzTitle</String></Simple></Tag></Tags>\n",
    )
    .expect("write tags");

    let rich_mkv = dir.path().join("Rich.mkv");
    let built = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&rich_mkv)
        .arg(&wav)
        .args(["--chapters"])
        .arg(&chapters)
        .args(["--global-tags"])
        .arg(&global_tags)
        .status()
        .is_ok_and(|s| s.success());
    assert!(built, "mkvmerge failed to build Rich.mkv");

    let mode_file = dir.path().join("editor.mode");
    let log_file = dir.path().join("editor.log");
    let sigint_ready = dir.path().join("sigint.ready");
    let sigint_pid = dir.path().join("sigint.pid");
    let fake_editor = dir.path().join("fake-editor");
    let editor_script = format!(
        r#"#!/usr/bin/env python3
import os, re, sys, termios, time

path = sys.argv[1]
mode = open({:?}).read().strip()
cooked = bool(termios.tcgetattr(0)[3] & termios.ICANON)
with open({:?}, "a") as log:
    log.write(f"{{mode}}|{{path}}|{{cooked}}\n")
    log.flush()

if not cooked:
    sys.exit(2)

if mode == "row":
    assert path.endswith("track.conf"), path
    body = open(path).read()
    body = re.sub(r"^name:.*$", "name: PTY Edited Track", body, count=1, flags=re.M)
    open(path, "w").write(body)
    sys.exit(0)
elif mode == "sigint":
    open({:?}, "w").write(str(os.getpid()))
    open({:?}, "w").write("1")
    time.sleep(30)
    sys.exit(0)
elif mode == "chapters":
    assert path.endswith("chapters.conf"), path
    body = open(path).read()
    assert "Intro" in body, body
    open(path, "w").write(body.replace("Intro", "PTY Intro"))
    sys.exit(0)
elif mode == "tags":
    assert path.endswith(".xml"), path
    body = open(path).read()
    open(path, "w").write(body.replace("FuzzTitle", "PTYTitle"))
    sys.exit(0)
elif mode == "tags_cancel":
    assert path.endswith(".xml"), path
    open(path, "w").write("CORRUPT_DO_NOT_USE")
    sys.exit(1)
sys.exit(3)
"#,
        mode_file.to_string_lossy(),
        log_file.to_string_lossy(),
        sigint_pid.to_string_lossy(),
        sigint_ready.to_string_lossy(),
    );
    make_executable(&fake_editor, &editor_script);

    let missing_enc = dir.path().join("no-such-encoder");
    {
        let mut session = PtySession::spawn(
            &[
                "--isolated",
                "--no-measure",
                "--theme",
                "dark",
                "--core",
                core.to_str().unwrap(),
                rich_mkv.to_str().unwrap(),
            ],
            [
                ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
                ("EDITOR", fake_editor.to_str().unwrap()),
                ("MTX_ENCODE", missing_enc.to_str().unwrap()),
            ],
            &[],
            dir.path(),
            true,
        );

        session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
        session.wait_for_plain("Rich.mkv", Duration::from_secs(10));
        session.wait_until("initial raw mode", Duration::from_secs(5), PtySession::term_is_raw);

        // (a) Row edit on audio track 0.
        std::fs::write(&mode_file, "row").unwrap();
        session.write_bytes(b"x");
        session.wait_for_plain("PTY Edited Track", Duration::from_secs(5));
        session.wait_until("raw mode reclaimed after row edit", Duration::from_secs(5), PtySession::term_is_raw);

        // (b) Ctrl+C while waiting on $EDITOR cancels editor (SIG_DFL) without killing TUI (SIG_IGN).
        std::fs::write(&mode_file, "sigint").unwrap();
        session.write_bytes(b"x");
        wait_for_file(&sigint_ready, Duration::from_secs(5));
        session.wait_until("cooked mode handed to editor", Duration::from_secs(5), PtySession::term_is_cooked);
        let ed_pid = read_pid_file(&sigint_pid, Duration::from_secs(2));
        session.write_bytes(b"\x03");
        wait_pid_dead(ed_pid, "$EDITOR after Ctrl+C", Duration::from_secs(5));
        assert!(session.try_wait().is_none(), "Ctrl+C in $EDITOR killed mtx-tui");
        session.wait_until("raw mode reclaimed after $EDITOR SIGINT", Duration::from_secs(5), PtySession::term_is_raw);

        // (c) Chapters edit on row 1.
        std::fs::write(&mode_file, "chapters").unwrap();
        session.write_bytes(b"\x1b[B");
        thread::sleep(Duration::from_millis(80));
        session.write_bytes(b"x");
        session.wait_until(
            "chapters log recorded",
            Duration::from_secs(5),
            |_| {
                std::fs::read_to_string(&log_file)
                    .is_ok_and(|s| s.lines().any(|l| l.starts_with("chapters|")))
            },
        );
        session.wait_until("raw mode reclaimed after chapters edit", Duration::from_secs(5), PtySession::term_is_raw);

        // (d) Tags edit on row 3 (skipping the `all tags` header row) + canceled second edit.
        session.write_bytes(b"\x1b[B\x1b[B");
        session.wait_for_plain("edit tags", Duration::from_secs(5));
        std::fs::write(&mode_file, "tags").unwrap();
        session.write_bytes(b"x");
        session.wait_until(
            "tags log recorded",
            Duration::from_secs(5),
            |_| {
                std::fs::read_to_string(&log_file)
                    .is_ok_and(|s| s.lines().any(|l| l.starts_with("tags|")))
            },
        );
        session.wait_until("raw mode reclaimed after tags edit", Duration::from_secs(5), PtySession::term_is_raw);

        std::fs::write(&mode_file, "tags_cancel").unwrap();
        session.write_bytes(b"x");
        session.wait_for_plain("no changes", Duration::from_secs(5));
        session.wait_until("raw mode reclaimed after canceled tags edit", Duration::from_secs(5), PtySession::term_is_raw);

        let lines: Vec<String> = std::fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert!(lines.iter().all(|l| l.ends_with("|True")), "editor saw non-cooked tty: {lines:?}");
        let tag_path1 = PathBuf::from(
            lines.iter().find(|l| l.starts_with("tags|")).unwrap().split('|').nth(1).unwrap(),
        );
        let tag_path2 = PathBuf::from(
            lines.iter().find(|l| l.starts_with("tags_cancel|")).unwrap().split('|').nth(1).unwrap(),
        );
        assert_ne!(tag_path1, tag_path2, "re-edit must allocate a distinct directory");
        let kept = std::fs::read_to_string(&tag_path1).expect("first tag edit should survive");
        assert!(kept.contains("PTYTitle"), "canceled edit overwrote active tags file: {kept:?}");

        // (e) Clean quit.
        session.write_bytes(b"q");
        let status = session.wait_exit(Duration::from_secs(5));
        assert!(status.success(), "expected clean quit 0, got {status:?}");
        assert!(session.term_is_cooked());
    }

    // (f) Missing $EDITOR binary reports clear error and reclaims terminal cleanly.
    let missing_ed = dir.path().join("mtx-missing-editor");
    let mut session = PtySession::spawn(
        &[
            "--isolated",
            "--no-measure",
            "--theme",
            "dark",
            "--core",
            core.to_str().unwrap(),
            rich_mkv.to_str().unwrap(),
        ],
        [
            ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
            ("EDITOR", missing_ed.to_str().unwrap()),
            ("MTX_ENCODE", missing_enc.to_str().unwrap()),
        ],
        &[],
        dir.path(),
        true,
    );
    session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
    session.wait_for_plain("Rich.mkv", Duration::from_secs(10));
    session.write_bytes(b"x");
    session.wait_for_plain("mtx-missing-editor", Duration::from_secs(5));
    assert!(session.try_wait().is_none(), "missing editor crashed mtx-tui");
    session.wait_until("raw mode reclaimed after missing editor", Duration::from_secs(5), PtySession::term_is_raw);
    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());
}
