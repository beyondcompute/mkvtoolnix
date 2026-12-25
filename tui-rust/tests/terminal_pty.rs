#![cfg(unix)]
//! Real PTY integration tests covering raw/cooked terminal transitions,
//! Ctrl+C (idle and two-step during active encode), SIGTERM/SIGHUP signal
//! shutdown, SIGKILL orphan/staging cleanup, delayed SSH/grace OSC 11 probing,
//! and `$EDITOR` external editing + SIGINT forwarding.

mod common;

use std::ffi::OsStr;
use std::os::fd::{FromRawFd, OwnedFd};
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
    fn spawn_tui(
        dir: &Path,
        core: &Path,
        extra_args: &[&str],
        extra_env: &[(&str, &str)],
    ) -> Self {
        let qt_home = isolated_qt_home(dir);
        let missing_enc = dir.join("no-such-encoder");
        let core_str = core.to_str().unwrap();
        let mut args = vec!["--isolated", "--no-measure", "--theme", "dark", "--core", core_str];
        args.extend_from_slice(extra_args);
        let qt_home_str = qt_home.to_str().unwrap();
        let missing_enc_str = missing_enc.to_str().unwrap();
        let mut env = vec![
            ("CFFIXED_USER_HOME", qt_home_str),
            ("MTX_ENCODE", missing_enc_str),
        ];
        env.extend_from_slice(extra_env);
        let session = Self::spawn(&args, env, dir, true);
        session.wait_for_raw(b"\x1b[?1049h", Duration::from_secs(10));
        session
    }

    fn spawn<I, K, V>(args: &[&str], env: I, cwd: &Path, auto_reply_da1: bool) -> Self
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

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mkvtui"));
        cmd.args(args)
            .current_dir(cwd)
            .stdin(unsafe { Stdio::from_raw_fd(slave_in) })
            .stdout(unsafe { Stdio::from_raw_fd(slave_out) })
            .stderr(unsafe { Stdio::from_raw_fd(slave_err) });

        for var in [
            "MKVTUI_THEME",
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

        let child = cmd.spawn().expect("spawn mkvtui on PTY");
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
                if (poller.revents & (libc::POLLERR | libc::POLLNVAL)) != 0
                    && (poller.revents & libc::POLLIN) == 0
                {
                    break;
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

    fn raw_len(&self) -> usize {
        self.output.0.lock().unwrap().len()
    }

    fn raw_output(&self) -> Vec<u8> {
        self.output.0.lock().unwrap().clone()
    }

    fn plain_output(&self) -> String {
        strip_ansi(&self.raw_output())
    }

    fn plain_since(&self, since: usize) -> String {
        let guard = self.output.0.lock().unwrap();
        strip_ansi(&guard[since.min(guard.len())..])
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

    fn wait_for_plain_since(&self, since: usize, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.output;
        let mut guard = lock.lock().unwrap();
        loop {
            let slice = &guard[since.min(guard.len())..];
            let plain = strip_ansi(slice);
            if plain.contains(needle) {
                return;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                let tail_start = plain.char_indices().rev().nth(4000).map_or(0, |(idx, _)| idx);
                panic!(
                    "timed out waiting for plain {needle:?} since byte {since} in PTY output:\n{}",
                    &plain[tail_start..]
                );
            };
            let (next, _) = cvar.wait_timeout(guard, left.min(Duration::from_millis(50))).unwrap();
            guard = next;
        }
    }

    fn wait_for_plain(&self, needle: &str, timeout: Duration) {
        self.wait_for_plain_since(0, needle, timeout);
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
                "mkvtui did not exit within {timeout:?}; plain output:\n{}",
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
            unsafe {
                libc::kill(-self.pid(), libc::SIGKILL);
            }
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

fn poll_until<T>(label: &str, timeout: Duration, mut pred: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(val) = pred() {
            return val;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {label} after {timeout:?}");
}

fn wait_pid_dead(pid: libc::pid_t, label: &str, timeout: Duration) {
    poll_until(&format!("process {label} (pid {pid}) exit"), timeout, || {
        (!pid_is_alive(pid)).then_some(())
    });
}

fn read_pid_file(path: &Path, timeout: Duration) -> libc::pid_t {
    poll_until(&format!("pid file {}", path.display()), timeout, || {
        std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok())
    })
}

fn wait_for_file(path: &Path, timeout: Duration) {
    poll_until(&format!("file {}", path.display()), timeout, || {
        path.exists().then_some(())
    });
}

fn write_pid_wrapper(dir: &Path, name: &str, target: &Path, pid_file: &Path) -> PathBuf {
    let path = dir.join(name);
    common::make_executable(
        &path,
        &format!("#!/bin/sh\necho $$ > \"{}\"\nexec \"{}\" \"$@\"\n", pid_file.display(), target.display()),
    );
    path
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

#[test]
fn pty_ctrl_c_idle_exits_cleanly_and_restores_terminal() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let mut session = PtySession::spawn_tui(dir.path(), &core, &[], &[]);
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
        let core_pid_file = dir.path().join("core.pid");
        let enc_pid_file = dir.path().join("enc.pid");
        let core_wrap = write_pid_wrapper(dir.path(), "core-wrap", &core, &core_pid_file);
        let enc_script = common::write_scripted_encoder(
            dir.path(),
            &common::ScriptedEncoderOpts {
                pid_file: Some(&enc_pid_file),
                started_flag: None,
                mode_file: None,
                template_wav: None,
                release_flag: None,
            },
        );

        let mut session = PtySession::spawn_tui(
            dir.path(),
            &core_wrap,
            &[],
            &[("MTX_ENCODE", enc_script.to_str().unwrap())],
        );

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
    let wav = dir.path().join("Solo.wav");
    common::write_wav(&wav, 2_400);

    let enc_pid_file = dir.path().join("enc.pid");
    let started_flag = dir.path().join("encode.started");
    let enc_script = common::write_scripted_encoder(
        dir.path(),
        &common::ScriptedEncoderOpts {
            pid_file: Some(&enc_pid_file),
            started_flag: Some(&started_flag),
            mode_file: None,
            template_wav: None,
            release_flag: None,
        },
    );

    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[wav.to_str().unwrap()],
        &[("MTX_ENCODE", enc_script.to_str().unwrap())],
    );

    session.wait_for_plain("Solo.wav", Duration::from_secs(10));
    let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));

    // Open encode box and confirm libopus.
    session.write_bytes(b"r");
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
    let Some(real_encode) = common::encode_binary() else {
        return;
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let media_dir = dir.path().join("media");
    std::fs::create_dir_all(&media_dir).expect("media dir");
    let wav = media_dir.join("Solo.wav");
    common::write_wav(&wav, 2_400);

    let core_pid_file = dir.path().join("core.pid");
    let enc_pid_file = dir.path().join("enc.pid");
    let ffmpeg_pid_file = dir.path().join("ffmpeg.pid");

    let core_wrap = write_pid_wrapper(dir.path(), "core-wrap", &core, &core_pid_file);
    let enc_wrap = write_pid_wrapper(dir.path(), "enc-wrap", &real_encode, &enc_pid_file);

    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin dir");
    let fake_ffmpeg = bin_dir.join("ffmpeg");
    common::make_executable(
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

if "encoder=libopus" in sys.argv:
    print("Encoder libopus [libopus Opus]:")
    print("    Supported sample rates: 48000 24000 16000 12000 8000")
    print("    Supported sample formats: s16 flt")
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
    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core_wrap,
        &[wav.to_str().unwrap()],
        &[
            ("MTX_ENCODE", enc_wrap.to_str().unwrap()),
            ("PATH", path_env.as_str()),
        ],
    );

    session.wait_for_plain("Solo.wav", Duration::from_secs(10));
    let core_pid = read_pid_file(&core_pid_file, Duration::from_secs(5));
    let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));

    session.write_bytes(b"r");
    session.wait_for_plain("libopus", Duration::from_secs(5));
    session.write_bytes(b"\r");

    let ffmpeg_pid = read_pid_file(&ffmpeg_pid_file, Duration::from_secs(5));
    poll_until("staging dir created", Duration::from_secs(5), || {
        (!staging_dirs(&media_dir).is_empty()).then_some(())
    });

    // Hard SIGKILL (unblockable): OS closes child stdin pipes; both children must reap & clean up.
    session.send_signal(libc::SIGKILL);
    let _ = session.wait_exit(Duration::from_secs(5));

    wait_pid_dead(core_pid, "core after SIGKILL", Duration::from_secs(5));
    wait_pid_dead(enc_pid, "mtx-encode after SIGKILL", Duration::from_secs(5));
    wait_pid_dead(ffmpeg_pid, "ffmpeg after SIGKILL", Duration::from_secs(5));

    poll_until("staging dirs cleaned after SIGKILL", Duration::from_secs(5), || {
        staging_dirs(&media_dir).is_empty().then_some(())
    });
}

#[test]
fn pty_theme_probe_delayed_ssh_and_grace_window() {
    let dir = tempfile::tempdir().expect("tempdir");

    // Subtest A: SSH widens deadline from 120ms to 400ms; reply after 200ms succeeds.
    {
        let mut session = PtySession::spawn(
            &["--theme-probe"],
            [("SSH_CONNECTION", "127.0.0.1 12345 127.0.0.1 22")],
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

    // Subtest C: silent terminal (no OSC 11 or DA1 reply) times out promptly instead of hanging.
    {
        let mut session = PtySession::spawn(
            &["--theme-probe"],
            Vec::<(&str, &str)>::new(),
            dir.path(),
            false,
        );
        session.wait_for_raw(b"\x1b]11;?\x07\x1b[c", Duration::from_secs(5));
        let started = Instant::now();
        let status = session.wait_exit(Duration::from_secs(2));
        assert!(status.success(), "silent theme-probe failed: {status:?}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "silent theme-probe took {:?} (expected ~120ms timeout)",
            started.elapsed()
        );
        let plain = session.plain_output();
        assert!(plain.contains("theme: Dark"), "expected Dark fallback on silent tty, got:\n{plain}");
        assert!(plain.contains("nothing"), "expected fallback source on silent tty, got:\n{plain}");
        assert!(session.term_is_cooked(), "termios left raw after silent theme probe");
    }

    // Subtest D: incomplete escape prefix extends grace once and still exits cleanly on timeout.
    {
        let mut session = PtySession::spawn(
            &["--theme-probe"],
            Vec::<(&str, &str)>::new(),
            dir.path(),
            false,
        );
        session.wait_for_raw(b"\x1b]11;?\x07\x1b[c", Duration::from_secs(5));
        thread::sleep(Duration::from_millis(50));
        session.write_bytes(b"\x1b]11;rgb:ffff/");
        let started = Instant::now();
        let status = session.wait_exit(Duration::from_secs(2));
        assert!(status.success(), "truncated-escape theme-probe failed: {status:?}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "truncated-escape theme-probe took {:?} (expected ~270ms)",
            started.elapsed()
        );
        let plain = session.plain_output();
        assert!(plain.contains("theme: Dark"), "expected Dark fallback on truncated OSC 11, got:\n{plain}");
        assert!(session.term_is_cooked(), "termios left raw after truncated theme probe");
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
    common::run_mkvmerge(
        &mkvmerge,
        &rich_mkv,
        &[
            wav.to_str().unwrap(),
            "--chapters",
            chapters.to_str().unwrap(),
            "--global-tags",
            global_tags.to_str().unwrap(),
        ],
    );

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
    body = body.replace("Intro", "PTY Intro").rstrip("\n")
    open(path, "w").write(body + "\nCHAPTER02=00:00:00.010\nCHAPTER02NAME=PTY Second\n")
    sys.exit(0)
elif mode == "tags":
    assert path.endswith(".xml"), path
    body = open(path).read()
    open(path, "w").write(body.replace("FuzzTitle", "PTYTitle"))
    sys.exit(0)
elif mode == "tags_cancel":
    assert path.endswith(".xml"), path
    body = open(path).read()
    assert "PTYTitle" in body, f"re-edit did not carry active tag override: {{body!r}}"
    open(path, "w").write("CORRUPT_DO_NOT_USE")
    sys.exit(1)
sys.exit(3)
"#,
        mode_file.to_string_lossy(),
        log_file.to_string_lossy(),
        sigint_pid.to_string_lossy(),
        sigint_ready.to_string_lossy(),
    );
    common::make_executable(&fake_editor, &editor_script);
    let project = dir.path().join("Rich.mtxcfg");

    let saved_tag_path = {
        let mut session = PtySession::spawn_tui(
            dir.path(),
            &core,
            &[rich_mkv.to_str().unwrap()],
            &[("EDITOR", fake_editor.to_str().unwrap())],
        );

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
        assert!(session.try_wait().is_none(), "Ctrl+C in $EDITOR killed mkvtui");
        session.wait_until("raw mode reclaimed after $EDITOR SIGINT", Duration::from_secs(5), PtySession::term_is_raw);

        // (c) Chapters edit on row 1 — verify the core actually adopted the override.
        std::fs::write(&mode_file, "chapters").unwrap();
        session.write_bytes(b"\x1b[B");
        thread::sleep(Duration::from_millis(80));
        session.write_bytes(b"x");
        poll_until("chapters log recorded", Duration::from_secs(5), || {
            std::fs::read_to_string(&log_file)
                .ok()
                .filter(|s| s.lines().any(|l| l.starts_with("chapters|")))
        });
        session.wait_for_plain("Override", Duration::from_secs(5));
        session.wait_for_plain("2 entries", Duration::from_secs(5));
        session.wait_until("raw mode reclaimed after chapters edit", Duration::from_secs(5), PtySession::term_is_raw);

        // (d) Tags edit on row 3 (skipping the `all tags` header row) + canceled second edit.
        session.write_bytes(b"\x1b[B\x1b[B");
        session.wait_for_plain("edit tags", Duration::from_secs(5));
        std::fs::write(&mode_file, "tags").unwrap();
        session.write_bytes(b"x");
        poll_until("tags log recorded", Duration::from_secs(5), || {
            std::fs::read_to_string(&log_file)
                .ok()
                .filter(|s| s.lines().any(|l| l.starts_with("tags|")))
        });
        session.wait_for_plain("PTYTitle", Duration::from_secs(5));
        session.wait_until("raw mode reclaimed after tags edit", Duration::from_secs(5), PtySession::term_is_raw);

        std::fs::write(&mode_file, "tags_cancel").unwrap();
        session.write_bytes(b"x");
        session.wait_for_plain("editor exited with status 1", Duration::from_secs(5));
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

        // Save via the actual keymap. Quitting discards the editor's scratch directory.
        session.write_bytes(b"s\r");
        session.wait_until("saved project", Duration::from_secs(5), |s| {
            project.is_file() && s.plain_output().contains("saved")
        });

        // (e) Clean quit.
        session.write_bytes(b"q");
        let status = session.wait_exit(Duration::from_secs(5));
        assert!(status.success(), "expected clean quit 0, got {status:?}");
        assert!(session.term_is_cooked());
        tag_path1
    };

    assert!(
        !saved_tag_path.exists(),
        "editor tag scratch file survived clean quit: {}",
        saved_tag_path.display()
    );
    let scratch_root = saved_tag_path
        .parent()
        .and_then(Path::parent)
        .expect("editor scratch root");
    assert!(
        !scratch_root.exists(),
        "editor scratch directory survived clean quit: {}",
        scratch_root.display()
    );

    // A fresh process must be able to mux the edits using only the saved project
    // and its persistent assets. Check the media after both processes exit.
    if let Some(mkvextract) = common::mkvextract_binary() {
        let output = dir.path().join("Rich.mka");
        let mut session = PtySession::spawn_tui(
            dir.path(),
            &core,
            &[project.to_str().unwrap()],
            &[],
        );
        session.wait_until("reopened project rendered", Duration::from_secs(10), |s| {
            let out = s.plain_output();
            out.contains("Rich.mkv") && out.contains("PTY Edited Track")
        });
        session.write_bytes(b"m");
        session.wait_until("mux after reopen", Duration::from_secs(10), |s| {
            output.is_file() && s.plain_output().contains("muxing finished")
        });
        assert!(
            !session.plain_output().to_ascii_lowercase().contains("warning"),
            "unexpected warning in reopen mux:\n{}",
            session.plain_output()
        );
        session.write_bytes(b"q");
        assert!(session.wait_exit(Duration::from_secs(5)).success());
        assert!(session.term_is_cooked());

        let run_tool = |tool: &Path, args: &[&str]| {
            let result = Command::new(tool).args(args).output().expect("inspect mux");
            assert!(
                result.status.success(),
                "{} {:?} failed: {}{}",
                tool.display(),
                args,
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr),
            );
            String::from_utf8(result.stdout).expect("UTF-8 media metadata")
        };
        let out_str = output.to_str().unwrap();
        let info: serde_json::Value =
            serde_json::from_str(&run_tool(&mkvmerge, &["-J", out_str])).expect("identify");
        assert_eq!(info["tracks"].as_array().map(Vec::len), Some(1));
        assert_eq!(info["tracks"][0]["properties"]["track_name"], "PTY Edited Track");
        let chapters = run_tool(&mkvextract, &[out_str, "chapters"]);
        assert!(chapters.contains("<ChapterString>PTY Intro</ChapterString>"), "{chapters}");
        assert!(!chapters.contains("<ChapterString>Intro</ChapterString>"), "{chapters}");
        let tags = run_tool(&mkvextract, &[out_str, "tags"]);
        assert!(tags.contains("<String>PTYTitle</String>"), "{tags}");
        assert!(!tags.contains("FuzzTitle") && !tags.contains("CORRUPT_DO_NOT_USE"), "{tags}");
    }

    // (f) Missing $EDITOR binary reports clear error and reclaims terminal cleanly.
    let missing_ed = dir.path().join("mtx-missing-editor");
    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[rich_mkv.to_str().unwrap()],
        &[("EDITOR", missing_ed.to_str().unwrap())],
    );
    session.wait_for_plain("Rich.mkv", Duration::from_secs(10));
    session.write_bytes(b"x");
    session.wait_for_plain("mtx-missing-editor", Duration::from_secs(5));
    assert!(session.try_wait().is_none(), "missing editor crashed mkvtui");
    session.wait_until("raw mode reclaimed after missing editor", Duration::from_secs(5), PtySession::term_is_raw);
    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());
}

fn run_tool_stdout(tool: &Path, args: &[&str], timeout: Duration, context: &str) -> String {
    let mut cmd = Command::new(tool);
    cmd.args(args);
    let output = common::run_command_bounded(&mut cmd, timeout, context);
    assert!(
        output.status.success(),
        "{context}: {} {:?} exited {}\nstdout:\n{}\nstderr:\n{}",
        tool.display(),
        args,
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).expect("UTF-8 tool stdout")
}

fn run_ffmpeg_fixture(args: &[&str], out: &Path, context: &str) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error"]).args(args).arg(out);
    let output = common::run_command_bounded(&mut cmd, Duration::from_secs(30), context);
    assert!(
        output.status.success(),
        "{context} ({}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn parse_srt_timestamp_ms(ts: &str) -> u64 {
    let (hms, ms_str) = ts
        .trim()
        .split_once(',')
        .unwrap_or_else(|| panic!("invalid SRT timestamp: {ts:?}"));
    let parts: Vec<&str> = hms.split(':').collect();
    assert_eq!(parts.len(), 3, "invalid SRT HMS timestamp: {ts:?}");
    let h: u64 = parts[0].parse().expect("SRT hours");
    let m: u64 = parts[1].parse().expect("SRT minutes");
    let s: u64 = parts[2].parse().expect("SRT seconds");
    let ms: u64 = ms_str.parse().expect("SRT milliseconds");
    ((h * 60 + m) * 60 + s) * 1000 + ms
}

fn parse_srt_single_cue(raw: &str) -> (u64, u64, String) {
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw).replace("\r\n", "\n");
    let lines: Vec<&str> = clean.lines().collect();
    let timing_idx = lines
        .iter()
        .position(|line| line.contains(" --> "))
        .unwrap_or_else(|| panic!("SRT missing timing line:\n{clean}"));
    let (start_s, end_s) = lines[timing_idx].split_once(" --> ").unwrap();
    let end_s = end_s.split_whitespace().next().unwrap_or(end_s);
    let text = lines[timing_idx + 1..]
        .iter()
        .copied()
        .take_while(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (parse_srt_timestamp_ms(start_s), parse_srt_timestamp_ms(end_s), text)
}

fn numbered_entries(obj: &serde_json::Value) -> Vec<&serde_json::Value> {
    let map = obj.as_object().expect("numbered JSON object");
    let mut keys: Vec<(&String, &serde_json::Value)> = map
        .iter()
        .filter(|(k, _)| k.as_str() != "numberOfEntries")
        .collect();
    keys.sort_by_key(|(k, _)| k.parse::<usize>().unwrap_or(usize::MAX));
    keys.into_iter().map(|(_, v)| v).collect()
}

#[test]
fn pty_remux_three_tracks_reordered_renamed_and_excluded() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let Some(mkvextract) = common::mkvextract_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");

    let wav_a = dir.path().join("A.wav");
    let wav_b = dir.path().join("B.wav");
    let wav_c = dir.path().join("C.wav");
    let pcm_a = common::write_mono_square_wav(&wav_a, 1_200, 2_400);
    let pcm_b = common::write_mono_square_wav(&wav_b, 2_400, 2_400);
    let _pcm_c = common::write_mono_square_wav(&wav_c, 3_600, 2_400);

    let trio_mkv = dir.path().join("Trio.mkv");
    run_tool_stdout(
        &mkvmerge,
        &[
            "-q",
            "--disable-track-statistics-tags",
            "-o",
            trio_mkv.to_str().unwrap(),
            wav_a.to_str().unwrap(),
            wav_b.to_str().unwrap(),
            wav_c.to_str().unwrap(),
        ],
        Duration::from_secs(15),
        "build Trio.mkv fixture",
    );

    let out_mka = dir.path().join("Trio.mka");
    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[trio_mkv.to_str().unwrap()],
        &[],
    );
    session.wait_for_plain("Trio.mkv", Duration::from_secs(10));
    session.wait_until("initial raw mode", Duration::from_secs(5), PtySession::term_is_raw);

    // Move track B above track A (cursor follows B onto row 0); undo becomes available.
    let mark = session.raw_len();
    session.write_bytes(b"\x1b[B<");
    session.wait_for_plain_since(mark, "u undo", Duration::from_secs(5));

    // Navigate from Copy to Name (`Right x3`) and open inline rename prompt.
    let mark = session.raw_len();
    session.write_bytes(b"\x1b[C\x1b[C\x1b[C\r");
    session.wait_for_plain_since(mark, "ctrl+u clear", Duration::from_secs(5));

    // Type `Lead` and commit, waiting until inline prompt closes back to normal hints.
    let mark = session.raw_len();
    session.write_bytes(b"Lead\r");
    session.wait_until("inline name Lead committed", Duration::from_secs(5), |s| {
        let plain = s.plain_since(mark);
        plain.contains("Lead") && plain.contains("mux")
    });

    // Exclude track C (now on row 2) and mux to Trio.mka.
    let mark = session.raw_len();
    session.write_bytes(b"\x1b[B\x1b[B m");
    session.wait_until("Trio.mka mux finished", Duration::from_secs(10), |s| {
        out_mka.is_file() && s.plain_since(mark).contains("muxing finished")
    });
    let mux_plain = session.plain_since(mark);
    assert!(
        !mux_plain.to_ascii_lowercase().contains("warning"),
        "unexpected warning during Trio.mka mux:\n{mux_plain}"
    );

    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());

    let out_str = out_mka.to_str().unwrap();
    let info: serde_json::Value = serde_json::from_str(&run_tool_stdout(
        &mkvmerge,
        &["-J", out_str],
        Duration::from_secs(10),
        "identify Trio.mka",
    ))
    .expect("Trio.mka identify json");
    let tracks = info["tracks"].as_array().expect("tracks array");
    assert_eq!(tracks.len(), 2, "expected 2 tracks in Trio.mka: {info}");
    assert_eq!(tracks[0]["type"], "audio");
    assert_eq!(tracks[1]["type"], "audio");
    assert_eq!(tracks[0]["properties"]["track_name"], "Lead");
    assert_eq!(
        tracks[1]["properties"]
            .get("track_name")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        ""
    );

    let id0 = tracks[0]["id"].as_u64().expect("track 0 id");
    let id1 = tracks[1]["id"].as_u64().expect("track 1 id");
    let ext0 = dir.path().join("out0.wav");
    let ext1 = dir.path().join("out1.wav");
    let spec0 = format!("{id0}:{}", ext0.display());
    let spec1 = format!("{id1}:{}", ext1.display());
    run_tool_stdout(
        &mkvextract,
        &[out_str, "tracks", &spec0, &spec1],
        Duration::from_secs(10),
        "extract reordered tracks from Trio.mka",
    );

    let got0 = std::fs::read(&ext0).expect("read out0.wav");
    let got1 = std::fs::read(&ext1).expect("read out1.wav");
    assert_eq!(
        common::wav_data_chunk(&got0),
        pcm_b.as_slice(),
        "first output track PCM did not match B.wav"
    );
    assert_eq!(
        common::wav_data_chunk(&got1),
        pcm_a.as_slice(),
        "second output track PCM did not match A.wav"
    );
}

#[test]
fn pty_decline_overwrite_then_mux_new_destination_in_same_session() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let Some(mkvextract) = common::mkvextract_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");

    let keep_wav = dir.path().join("Keep.wav");
    let pcm_keep = common::write_mono_square_wav(&keep_wav, 1_800, 2_400);
    let taken = dir.path().join("Taken.mka");
    std::fs::write(&taken, b"ORIGINAL").expect("seed Taken.mka sentinel");
    let new_mka = dir.path().join("New.mka");
    assert!(!new_mka.exists());

    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[keep_wav.to_str().unwrap()],
        &[],
    );
    session.wait_for_plain("Keep.wav", Duration::from_secs(10));
    session.wait_until("initial raw mode", Duration::from_secs(5), PtySession::term_is_raw);

    // Explicitly set destination to existing Taken.mka via bracketed paste.
    let mark = session.raw_len();
    session.write_bytes(b"d\r");
    session.wait_for_plain_since(mark, "Use destination", Duration::from_secs(5));

    let mark = session.raw_len();
    session.write_bytes(format!("\x1b[200~{}\x1b[201~", taken.display()).as_bytes());
    session.wait_for_plain_since(mark, "mux will ask before overwriting", Duration::from_secs(5));

    let mark = session.raw_len();
    session.write_bytes(b"\r");
    session.wait_until("Taken.mka destination committed", Duration::from_secs(5), |s| {
        let plain = s.plain_since(mark);
        plain.contains("s save cfg") && plain.contains("Tak")
    });

    // Attempt mux -> confirm overwrite prompt names Taken.mka, then decline.
    let mark = session.raw_len();
    session.write_bytes(b"m");
    session.wait_for_plain_since(mark, "overwrite it?", Duration::from_secs(5));
    assert!(
        session.plain_since(mark).contains("Taken.mka"),
        "overwrite prompt did not name Taken.mka:\n{}",
        session.plain_since(mark)
    );

    let mark = session.raw_len();
    session.write_bytes(b"n");
    session.wait_for_plain_since(mark, "mux", Duration::from_secs(5));
    assert_eq!(
        std::fs::read(&taken).expect("read Taken.mka after decline"),
        b"ORIGINAL",
        "declining overwrite altered Taken.mka"
    );

    // Choose New.mka in the same session and mux.
    let mark = session.raw_len();
    session.write_bytes(b"d\r");
    session.wait_for_plain_since(mark, "Use destination", Duration::from_secs(5));

    let mark = session.raw_len();
    session.write_bytes(format!("\x1b[200~{}\x1b[201~", new_mka.display()).as_bytes());
    session.wait_for_plain_since(mark, "New.mka", Duration::from_secs(5));

    let mark = session.raw_len();
    session.write_bytes(b"\r");
    session.wait_until("New.mka destination committed", Duration::from_secs(5), |s| {
        let plain = s.plain_since(mark);
        plain.contains("s save cfg") && plain.contains("/N")
    });

    let mark = session.raw_len();
    session.write_bytes(b"m");
    session.wait_until("New.mka mux finished", Duration::from_secs(10), |s| {
        new_mka.is_file() && s.plain_since(mark).contains("muxing finished")
    });

    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());

    assert_eq!(
        std::fs::read(&taken).expect("recheck Taken.mka after exit"),
        b"ORIGINAL",
        "delayed publication altered Taken.mka after quit"
    );
    for entry in std::fs::read_dir(dir.path()).expect("read tempdir") {
        let name = entry.expect("dir entry").file_name();
        let name = name.to_string_lossy();
        assert!(
            !name.contains(".mtx-stage") && !name.ends_with(".tmp") && !name.ends_with(".part"),
            "unexpected leftover staging file in {}: {name}",
            dir.path().display()
        );
    }

    let out_str = new_mka.to_str().unwrap();
    let info: serde_json::Value = serde_json::from_str(&run_tool_stdout(
        &mkvmerge,
        &["-J", out_str],
        Duration::from_secs(10),
        "identify New.mka",
    ))
    .expect("New.mka identify json");
    let tracks = info["tracks"].as_array().expect("tracks array");
    assert_eq!(tracks.len(), 1, "expected 1 track in New.mka: {info}");
    assert_eq!(tracks[0]["type"], "audio");
    let tid = tracks[0]["id"].as_u64().expect("track id");
    let ext_wav = dir.path().join("kept.wav");
    let spec = format!("{tid}:{}", ext_wav.display());
    run_tool_stdout(
        &mkvextract,
        &[out_str, "tracks", &spec],
        Duration::from_secs(10),
        "extract audio from New.mka",
    );
    assert_eq!(
        common::wav_data_chunk(&std::fs::read(&ext_wav).expect("read kept.wav")),
        pcm_keep.as_slice(),
        "New.mka PCM did not match Keep.wav"
    );
}

#[test]
fn pty_extract_subtitle_and_add_unchecked_then_mux() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let Some(mkvextract) = common::mkvextract_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");

    let voice_wav = dir.path().join("Voice.wav");
    common::write_mono_square_wav(&voice_wav, 1_500, 2_400);
    let words_srt = dir.path().join("words.srt");
    std::fs::write(&words_srt, "1\n00:00:00,010 --> 00:00:00,090\nPineapple\n\n")
        .expect("write words.srt");

    let show_mkv = dir.path().join("Show.mkv");
    run_tool_stdout(
        &mkvmerge,
        &[
            "-q",
            "--disable-track-statistics-tags",
            "-o",
            show_mkv.to_str().unwrap(),
            voice_wav.to_str().unwrap(),
            "--language",
            "0:eng",
            words_srt.to_str().unwrap(),
        ],
        Duration::from_secs(15),
        "build Show.mkv fixture",
    );

    let extracted_srt = dir.path().join("Show.en.srt");
    let project = dir.path().join("Show.mtxcfg");
    let out_mka = dir.path().join("Show.mka");
    assert!(!extracted_srt.exists());

    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[show_mkv.to_str().unwrap()],
        &[],
    );
    session.wait_for_plain("Show.mkv", Duration::from_secs(10));
    session.wait_until("initial raw mode", Duration::from_secs(5), PtySession::term_is_raw);

    // Move down to the embedded subtitle track and open Extract modal.
    let mark = session.raw_len();
    session.write_bytes(b"\x1b[Be");
    session.wait_until("extract subtitle dialog opened", Duration::from_secs(5), |s| {
        let plain = s.plain_since(mark);
        plain.contains("Extract & add") && plain.contains("Show.en.srt")
    });

    // Select [ Extract & add ] (`Tab Tab Right Enter`) so Show.en.srt is extracted and added unchecked.
    let mark = session.raw_len();
    session.write_bytes(b"\t\t\x1b[C\r");
    session.wait_until("extracted & added Show.en.srt", Duration::from_secs(10), |s| {
        extracted_srt.is_file()
            && s.plain_since(mark)
                .contains("extracted & added Show.en.srt (unselected)")
    });

    // Save project to prove Show.en.srt was genuinely added unchecked.
    let mark = session.raw_len();
    session.write_bytes(b"s");
    session.wait_for_plain_since(mark, "save configuration", Duration::from_secs(5));
    let mark = session.raw_len();
    session.write_bytes(b"\r");
    session.wait_until("saved Show.mtxcfg", Duration::from_secs(5), |s| {
        project.is_file() && s.plain_since(mark).contains("saved")
    });

    // Mux Show.mka with only the original enabled audio + embedded subtitle.
    let mark = session.raw_len();
    session.write_bytes(b"m");
    session.wait_until("Show.mka mux finished", Duration::from_secs(10), |s| {
        out_mka.is_file() && s.plain_since(mark).contains("muxing finished")
    });

    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());

    let srt_raw = std::fs::read_to_string(&extracted_srt).expect("read Show.en.srt");
    let (start_ms, end_ms, cue_text) = parse_srt_single_cue(&srt_raw);
    assert!(start_ms.abs_diff(10) <= 1, "expected ~10 ms start, got {start_ms} in:\n{srt_raw}");
    assert!(end_ms.abs_diff(90) <= 1, "expected ~90 ms end, got {end_ms} in:\n{srt_raw}");
    assert_eq!(cue_text, "Pineapple", "unexpected Show.en.srt cue:\n{srt_raw}");

    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project).expect("read Show.mtxcfg"))
            .expect("Show.mtxcfg json");
    let files = numbered_entries(&cfg["input"]["files"]);
    assert_eq!(files.len(), 2, "expected 2 input files in Show.mtxcfg: {cfg}");
    let find_file = |suffix: &str| {
        files
            .iter()
            .copied()
            .find(|f| f["fileName"].as_str().is_some_and(|name| name.ends_with(suffix)))
            .unwrap_or_else(|| panic!("missing {suffix} in Show.mtxcfg input.files: {cfg}"))
    };
    let show_entry = find_file("Show.mkv");
    let srt_entry = find_file("Show.en.srt");

    let srt_tracks = numbered_entries(&srt_entry["tracks"]);
    assert_eq!(srt_tracks.len(), 1, "expected 1 track in added Show.en.srt");
    assert_eq!(
        srt_tracks[0]["muxThis"],
        serde_json::Value::Bool(false),
        "added Show.en.srt should be unchecked in Show.mtxcfg"
    );

    let show_tracks = numbered_entries(&show_entry["tracks"]);
    assert_eq!(show_tracks.len(), 2, "expected 2 tracks in Show.mkv entry");
    assert!(
        show_tracks.iter().all(|t| t["muxThis"] == serde_json::Value::Bool(true)),
        "expected both Show.mkv tracks to remain enabled: {show_tracks:?}"
    );

    let out_str = out_mka.to_str().unwrap();
    let info: serde_json::Value = serde_json::from_str(&run_tool_stdout(
        &mkvmerge,
        &["-J", out_str],
        Duration::from_secs(10),
        "identify Show.mka",
    ))
    .expect("Show.mka identify json");
    let tracks = info["tracks"].as_array().expect("tracks array");
    assert_eq!(tracks.len(), 2, "expected 2 tracks in Show.mka: {info}");
    assert_eq!(tracks.iter().filter(|t| t["type"] == "audio").count(), 1);
    let sub_track = tracks
        .iter()
        .find(|t| t["type"] == "subtitles")
        .unwrap_or_else(|| panic!("missing subtitle track in Show.mka: {info}"));
    let sub_id = sub_track["id"].as_u64().expect("subtitle id");
    let reextracted = dir.path().join("muxed.srt");
    let sub_spec = format!("{sub_id}:{}", reextracted.display());
    run_tool_stdout(
        &mkvextract,
        &[out_str, "tracks", &sub_spec],
        Duration::from_secs(10),
        "extract subtitle from Show.mka",
    );
    let muxed_srt = std::fs::read_to_string(&reextracted).expect("read muxed.srt");
    let (m_start, m_end, m_text) = parse_srt_single_cue(&muxed_srt);
    assert!(m_start.abs_diff(10) <= 1, "expected ~10 ms muxed start, got {m_start}");
    assert!(m_end.abs_diff(90) <= 1, "expected ~90 ms muxed end, got {m_end}");
    assert_eq!(m_text, "Pineapple");
}

#[test]
fn pty_reencode_second_audio_track_with_real_sidecar() {
    let Some(core) = common::core_binary() else {
        return;
    };
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let Some(encoder) = common::encode_binary() else {
        return;
    };
    if !common::ffmpeg_has_encoder("libopus") {
        common::skip_or_fail("ffmpeg with libopus encoder not available on PATH");
        return;
    }
    if !common::tool_available("ffprobe", &["-version"]) {
        common::skip_or_fail("ffprobe not available on PATH");
        return;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let f440 = dir.path().join("440.flac");
    let f880 = dir.path().join("880.flac");
    run_ffmpeg_fixture(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=2", "-ac", "2", "-c:a", "flac"],
        &f440,
        "build 440.flac",
    );
    run_ffmpeg_fixture(
        &["-f", "lavfi", "-i", "sine=f=880:r=48000:d=2", "-ac", "2", "-c:a", "flac"],
        &f880,
        "build 880.flac",
    );

    let pair_mkv = dir.path().join("Pair.mkv");
    run_tool_stdout(
        &mkvmerge,
        &[
            "-q",
            "--disable-track-statistics-tags",
            "-o",
            pair_mkv.to_str().unwrap(),
            "--language",
            "0:eng",
            f440.to_str().unwrap(),
            "--language",
            "0:jpn",
            f880.to_str().unwrap(),
        ],
        Duration::from_secs(15),
        "build Pair.mkv fixture",
    );

    let pair_mka = dir.path().join("Pair.mka");
    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[pair_mkv.to_str().unwrap()],
        &[("MTX_ENCODE", encoder.to_str().unwrap())],
    );
    session.wait_for_plain("Pair.mkv", Duration::from_secs(10));
    session.wait_until("initial raw mode", Duration::from_secs(5), PtySession::term_is_raw);

    // Exclude first track (`Space`), move to second (`Down`), open Encode (`r`).
    let mark = session.raw_len();
    session.write_bytes(b" \x1b[Br");
    session.wait_until("re-encode dialog with libopus", Duration::from_secs(5), |s| {
        let plain = s.plain_since(mark);
        plain.contains("re-encode") && plain.contains("libopus")
    });

    // Jump Home from preselected `flac` to `libopus` and start encode (`Enter`), then wait for installation.
    let mark = session.raw_len();
    session.write_bytes(b"\x1b[H\r");
    session.wait_for_plain_since(
        mark,
        "re-encoded — the new track is in place, the original is unselected",
        Duration::from_secs(45),
    );

    // Mux to Pair.mka.
    let mark = session.raw_len();
    session.write_bytes(b"m");
    session.wait_until("Pair.mka mux finished", Duration::from_secs(15), |s| {
        pair_mka.is_file() && s.plain_since(mark).contains("muxing finished")
    });

    session.write_bytes(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).success());
    assert!(session.term_is_cooked());

    let info: serde_json::Value = serde_json::from_str(&run_tool_stdout(
        &mkvmerge,
        &["-J", pair_mka.to_str().unwrap()],
        Duration::from_secs(10),
        "identify Pair.mka",
    ))
    .expect("Pair.mka identify json");
    let tracks = info["tracks"].as_array().expect("tracks array");
    assert_eq!(tracks.len(), 1, "expected 1 output track in Pair.mka: {info}");
    assert_eq!(tracks[0]["type"], "audio");
    assert_eq!(tracks[0]["properties"]["codec_id"], "A_OPUS");
    assert_eq!(tracks[0]["properties"]["language"], "jpn");

    let (ch, pcm) = common::decode_audio_stream_pcm(&pair_mka, "0:a:0");
    common::assert_dominant_tone(
        &pcm,
        ch,
        48_000.0,
        880.0,
        440.0,
        80_000,
        "pty reencode Pair.mka",
    );
}

#[test]
fn pty_slow_encoder_does_not_block_first_frame_and_r_waits_cleanly() {
    use std::os::unix::fs::PermissionsExt;

    let Some(core) = common::core_binary() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("Solo.wav");
    common::write_wav(&wav, 2_400);

    let ready_flag = dir.path().join("encoder.ready");
    let release_flag = dir.path().join("encoder.release");
    let enc_script = dir.path().join("slow-mtx-encode");
    let script = format!(
        r#"#!/usr/bin/env python3
import os, sys, json, time

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(body)}}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

while True:
    line = sys.stdin.readline()
    if not line:
        break
    if line.startswith("Content-Length:"):
        length = int(line.split(":")[1].strip())
        sys.stdin.readline()
        body = json.loads(sys.stdin.read(length))
        id = body.get("id")
        method = body.get("method")
        if method == "core.hello":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"protocol": 2, "version": "0.1.0", "capabilities": ["encode", "passthrough", "notifications", "stream-identity"]}}}})
        elif method == "encode.probe":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"available": True}}}})
        elif method == "encode.encoders":
            deadline = time.monotonic() + 10.0
            while not os.path.exists({release_flag:?}) and time.monotonic() < deadline:
                time.sleep(0.02)
            open({ready_flag:?}, "w").write("ready")
            send({{"jsonrpc": "2.0", "id": id, "result": {{"encoders": [{{"name": "libopus", "description": "Opus", "common": True, "lossless": False}}]}}}})
        elif method == "encode.source":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"channels": 2, "layout": "stereo", "bitrate": 1536000, "sampleRate": 48000, "sampleFormat": "s16", "bitsPerSample": 16, "lossless": True}}}})
        elif method == "core.shutdown":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"stopping": True}}}})
            break
"#,
        ready_flag = ready_flag.to_string_lossy(),
        release_flag = release_flag.to_string_lossy()
    );
    std::fs::write(&enc_script, script).expect("write slow encoder");
    std::fs::set_permissions(&enc_script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod slow encoder");

    let mut session = PtySession::spawn_tui(
        dir.path(),
        &core,
        &[wav.to_str().unwrap()],
        &[("MTX_ENCODE", enc_script.to_str().unwrap())],
    );

    session.wait_for_plain("Solo.wav", Duration::from_secs(10));
    assert!(
        !ready_flag.exists(),
        "frame 1 waited for slow encoder startup before rendering"
    );

    let mark = session.raw_len();
    session.write_bytes(b"r");
    session.wait_for_plain_since(mark, "inspecting audio", Duration::from_secs(5));
    std::fs::write(&release_flag, b"go").expect("write release flag");
    session.wait_until("re-encode dialog after background start", Duration::from_secs(5), |s| {
        s.plain_since(mark).contains("libopus")
    });
    assert!(ready_flag.exists(), "encoder ready flag missing after opening dialog");

    let close_mark = session.raw_len();
    session.write_bytes(b"\x1b");
    session.wait_for_plain_since(close_mark, "ctrl+u clear", Duration::from_secs(5));
    session.write_bytes(b"q");
    let status = session.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "expected clean exit, got {status:?}");
    assert!(session.term_is_cooked());
}

#[test]
fn pty_eof_without_sighup_exits_cleanly_and_reaps_children() {
    let Some(core) = common::core_binary() else {
        return;
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let qt_home = isolated_qt_home(dir.path());
    let core_pid_file = dir.path().join("core.pid");
    let enc_pid_file = dir.path().join("enc.pid");
    let core_wrap = write_pid_wrapper(dir.path(), "core-wrap", &core, &core_pid_file);
    let enc_script = common::write_scripted_encoder(
        dir.path(),
        &common::ScriptedEncoderOpts {
            pid_file: Some(&enc_pid_file),
            started_flag: None,
            mode_file: None,
            template_wav: None,
            release_flag: None,
        },
    );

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
    assert_eq!(rc, 0, "openpty failed");

    let slave_in = unsafe { libc::dup(slave) };
    let slave_out = unsafe { libc::dup(slave) };
    let slave_err = unsafe { libc::dup(slave) };
    assert!(slave_in >= 0 && slave_out >= 0 && slave_err >= 0);

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mkvtui"));
    cmd.args([
        "--isolated",
        "--no-measure",
        "--theme",
        "dark",
        "--core",
        core_wrap.to_str().unwrap(),
    ])
    .current_dir(dir.path())
    .env("CFFIXED_USER_HOME", &qt_home)
    .env("MTX_ENCODE", &enc_script)
    .env("TERM", "xterm-256color")
    .stdin(unsafe { Stdio::from_raw_fd(slave_in) })
    .stdout(unsafe { Stdio::from_raw_fd(slave_out) })
    .stderr(unsafe { Stdio::from_raw_fd(slave_err) });

    // Call setsid() WITHOUT TIOCSCTTY so closing master_fd delivers no SIGHUP.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(master);
            libc::close(slave);
            Ok(())
        });
    }

    let mut child = cmd.spawn().expect("spawn detached mkvtui");
    unsafe {
        libc::close(slave);
    }

    let output = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
    let sink = Arc::clone(&output);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    let reader = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while !stop_reader.load(Ordering::Relaxed) {
            let mut pfd = libc::pollfd {
                fd: master,
                events: libc::POLLIN | libc::POLLHUP,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
            if ready <= 0 {
                continue;
            }
            if (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0 {
                let n = unsafe { libc::read(master, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    break;
                }
                let (lock, cvar) = &*sink;
                let mut guard = lock.lock().unwrap();
                guard.extend_from_slice(&buf[..n as usize]);
                cvar.notify_all();
            }
        }
    });

    // Wait for the main event loop ("Tracks") and both sidecars before closing master.
    let deadline = Instant::now() + Duration::from_secs(10);
    {
        let (lock, cvar) = &*output;
        let mut guard = lock.lock().unwrap();
        while !String::from_utf8_lossy(&guard).contains("Tracks") {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for Tracks frame");
            let (next, _) = cvar.wait_timeout(guard, left.min(Duration::from_millis(50))).unwrap();
            guard = next;
        }
    }
    let core_pid = read_pid_file(&core_pid_file, Duration::from_secs(5));
    let enc_pid = read_pid_file(&enc_pid_file, Duration::from_secs(5));

    // Close PTY master without sending SIGHUP.
    stop.store(true, Ordering::Relaxed);
    let _ = reader.join();
    unsafe {
        libc::close(master);
    }

    let exit_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().expect("try_wait").is_some() {
            break;
        }
        if Instant::now() >= exit_deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("mkvtui did not exit after PTY master closed without SIGHUP");
        }
        thread::sleep(Duration::from_millis(20));
    }

    wait_pid_dead(core_pid, "core after PTY EOF", Duration::from_secs(5));
    wait_pid_dead(enc_pid, "encoder after PTY EOF", Duration::from_secs(5));
}

#[test]
fn pty_zero_coord_sgr_mouse_and_filtered_sequences_never_crash_or_exit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut session = PtySession::spawn(&["--keys"], [("TERM", "xterm-256color")], dir.path(), true);
    session.wait_for_plain("Press keys;", Duration::from_secs(5));

    // macOS Terminal.app emits 0-based SGR coordinates at top/left edges;
    // crossterm 0.28.1 panicked with `0u16 - 1` underflow on these.
    for seq in [
        b"\x1b[<35;0;0M".as_slice(),
        b"\x1b[<35;123;0M".as_slice(),
        b"\x1b[<32;0;27M".as_slice(),
    ] {
        session.write_bytes(seq);
    }
    // Rapid filtered private CSI sequences previously triggered empty-poll exits or hung.
    for _ in 0..20 {
        session.write_bytes(b"\x1b[?62;c");
    }
    for _ in 0..20 {
        session.write_bytes(b"\x1b[?0u");
    }
    for _ in 0..20 {
        session.write_bytes(b"\x1b[?999;1R");
    }

    let mark = session.raw_len();
    session.write_bytes(b"a");
    session.wait_for_plain_since(mark, "Char('a')", Duration::from_secs(5));
    session.write_bytes(b"q");
    let status = session.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "expected clean exit, got {status:?}");
    assert!(session.term_is_cooked(), "terminal must return to cooked mode");
}
