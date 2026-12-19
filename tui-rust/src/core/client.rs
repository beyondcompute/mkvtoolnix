//! Client for `mkvtoolnix-core serve` and `mtx-encode serve`.
//!
//! Uses dedicated reader, writer, and stderr threads per child process:
//! - The writer thread prevents a full stdin pipe from blocking the caller past its deadline.
//! - The reader thread splits incoming frames into separate reply (`id` present) and
//!   notification (`id` absent) channels so notifications interleaved with in-flight
//!   requests are queued without starving or being swallowed.
//! - The stderr thread drains and bounds child stderr so chatter neither scribbles
//!   over the TUI nor blocks the child on a full pipe.

use std::io::{BufReader, BufWriter};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::framing::{read_frame, write_frame, FramingError};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
// Must exceed mux_runner.cpp's 10s SIGINT escalation window so quitting the
// TUI does not SIGKILL the core while mkvmerge is still finalizing cues.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, serde::Deserialize)]
struct Failure {
    code: i64,
    message: String,
}

/// JSON-RPC 2.0 request/notification envelope (`id` is omitted for notifications).
#[derive(serde::Serialize)]
struct Envelope<'a> {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    method: &'a str,
    params: Value,
}

/// Server notification (frame with `method` and no `id`).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Notification {
    pub method: String,
    pub params: Value,
}

/// JSON-RPC error returned by the server.
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum CallError {
    /// The server returned a JSON-RPC error object.
    Rpc(RpcError),
    /// The child exited or the pipe closed.
    Disconnected(String),
    Timeout(String),
    Io(String),
    /// A reply that does not match the request id or expected schema.
    Protocol(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rpc(e) => write!(f, "{e}"),
            Self::Disconnected(m) => write!(f, "disconnected: {m}"),
            Self::Timeout(method) => {
                write!(f, "timed out waiting for {method}; the request may have run")
            }
            Self::Io(m) => write!(f, "io error: {m}"),
            Self::Protocol(m) => write!(f, "protocol error: {m}"),
        }
    }
}

impl std::error::Error for CallError {}

#[allow(dead_code)]
impl CallError {
    /// True when the server rejected a stale object id (`-32001`), recoverable by refetching state.
    pub fn is_unknown_object(&self) -> bool {
        matches!(self, Self::Rpc(e) if e.code == -32001)
    }

    pub fn is_incomplete_input(&self) -> bool {
        matches!(self, Self::Rpc(e) if e.code == -32005)
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::Rpc(e) => e.message.clone(),
            Self::Disconnected(m) => format!("lost connection to the backend: {m}"),
            Self::Timeout(method) => format!("timed out waiting for {method}"),
            Self::Io(m) => m.clone(),
            Self::Protocol(m) => format!("unexpected backend response: {m}"),
        }
    }
}

/// Classified frame emitted by the reader loop before routing to reply or notification channels.
#[derive(Debug)]
enum Incoming {
    Reply {
        id: u64,
        outcome: Result<Value, RpcError>,
    },
    Note(Notification),
    Gone(String),
}

/// Item sent over the reply channel (separate from `Notification` so callers waiting
/// on a reply never consume notifications).
#[derive(Debug)]
enum Reply {
    Answer {
        id: u64,
        outcome: Result<Value, RpcError>,
    },
    Gone(String),
}

pub struct Client {
    child: Child,
    outgoing: Option<Sender<Vec<u8>>>,
    replies: Receiver<Reply>,
    notifications: Receiver<Notification>,
    #[allow(dead_code)]
    stderr: Arc<Mutex<Vec<String>>>,
    io_gone: Arc<std::sync::atomic::AtomicBool>,
    next_id: u64,
}

impl Client {
    /// Spawns `binary serve` with the given environment overrides.
    pub fn spawn(
        binary: &std::path::Path,
        env: &[(&str, &str)],
        working_dir: &std::path::Path,
    ) -> Result<Self, CallError> {
        let mut command = Command::new(binary);
        command
            .arg("serve")
            .current_dir(working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for (key, value) in env {
            command.env(key, value);
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Place RPC sidecars (`mkvtoolnix-core`, `mtx-encode`) in their own process
            // group so terminal-generated SIGINT while `$EDITOR` holds cooked mode only
            // reaches the foreground editor and never kills the backend session.
            command.process_group(0);
        }

        let mut child = command.spawn().map_err(|e| CallError::Io(e.to_string()))?;

        let stdout = child.stdout.take().expect("stdout was requested");
        let stdin = child.stdin.take().expect("stdin was requested");
        let child_stderr = child.stderr.take().expect("stderr was requested");

        let (reply_sender, replies) = channel();
        let (note_sender, notifications) = channel();
        let (outgoing, outgoing_frames) = channel::<Vec<u8>>();

        let io_gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let write_gone = Arc::clone(&io_gone);
        let write_errors = reply_sender.clone();
        thread::spawn(move || {
            let mut stdin = BufWriter::new(stdin);
            for body in outgoing_frames {
                if let Err(error) = write_frame(&mut stdin, &body) {
                    write_gone.store(true, std::sync::atomic::Ordering::Release);
                    let _ = write_errors.send(Reply::Gone(error.to_string()));
                    break;
                }
            }
        });

        let read_gone = Arc::clone(&io_gone);
        thread::spawn(move || {
            read_loop(BufReader::new(stdout), |incoming| match incoming {
                Incoming::Note(note) => note_sender.send(note).is_ok(),
                Incoming::Reply { id, outcome } => {
                    reply_sender.send(Reply::Answer { id, outcome }).is_ok()
                }
                Incoming::Gone(why) => reply_sender.send(Reply::Gone(why)).is_ok(),
            });
            read_gone.store(true, std::sync::atomic::Ordering::Release);
        });

        let stderr = Arc::new(Mutex::new(Vec::new()));
        let stderr_sink = Arc::clone(&stderr);
        thread::spawn(move || {
            drain_stderr(child_stderr, &stderr_sink);
        });

        Ok(Self {
            child,
            outgoing: Some(outgoing),
            replies,
            notifications,
            stderr,
            io_gone,
            next_id: 0,
        })
    }

    /// Sends a typed request and decodes its typed reply, aborting early if `cancel` turns true.
    pub fn ask_with_cancel<M: crate::wire::Method>(
        &mut self,
        request: M,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<M::Reply, CallError> {
        let params = serde_json::to_value(&request).map_err(crate::wire::misshapen)?;
        let reply = self.call_before_cancel(
            M::NAME,
            params,
            Instant::now() + REQUEST_TIMEOUT,
            cancel,
        )?;
        M::decode_reply(reply)
    }

    fn call_before_cancel(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Value, CallError> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            self.outgoing.take();
            return Err(CallError::Disconnected("cancelled".to_owned()));
        }

        self.next_id += 1;
        let id = self.next_id;

        let request = Envelope {
            jsonrpc: "2.0",
            id: Some(id),
            method,
            params,
        };
        self.send(request)?;

        let error = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self
                .replies
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(Reply::Answer { id: got, outcome }) if got == id => {
                    return outcome.map_err(CallError::Rpc);
                }
                Ok(Reply::Answer { id: got, .. }) => {
                    break CallError::Protocol(format!(
                        "expected reply {id} to {method}, received {got}"
                    ));
                }
                Ok(Reply::Gone(why)) => break CallError::Disconnected(why),
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.load(std::sync::atomic::Ordering::Acquire) {
                        break CallError::Disconnected("cancelled".to_owned());
                    }
                    if Instant::now() >= deadline {
                        break CallError::Timeout(method.into());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    break CallError::Disconnected("the reader thread stopped".into());
                }
            }
        };
        self.outgoing.take();
        Err(error)
    }

    /// Sends a typed request and decodes its typed reply.
    pub fn ask<M: crate::wire::Method>(&mut self, request: M) -> Result<M::Reply, CallError> {
        self.ask_with_timeout(request, REQUEST_TIMEOUT)
    }

    pub fn ask_with_timeout<M: crate::wire::Method>(
        &mut self,
        request: M,
        timeout: Duration,
    ) -> Result<M::Reply, CallError> {
        self.ask_before(request, Instant::now() + timeout)
    }

    fn ask_before<M: crate::wire::Method>(
        &mut self,
        request: M,
        deadline: Instant,
    ) -> Result<M::Reply, CallError> {
        let params = serde_json::to_value(&request).map_err(crate::wire::misshapen)?;
        let reply = self.call_before(M::NAME, params, deadline)?;

        M::decode_reply(reply)
    }

    /// Issues an untyped JSON-RPC request and waits for the reply bearing its id.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        self.call_before(method, params, Instant::now() + REQUEST_TIMEOUT)
    }

    fn call_before(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CallError> {
        self.next_id += 1;
        let id = self.next_id;

        let request = Envelope {
            jsonrpc: "2.0",
            id: Some(id),
            method,
            params,
        };
        self.send(request)?;

        let error = match self
            .replies
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Reply::Answer { id: got, outcome }) if got == id => {
                return outcome.map_err(CallError::Rpc);
            }
            Ok(Reply::Answer { id: got, .. }) => {
                CallError::Protocol(format!("expected reply {id} to {method}, received {got}"))
            }
            Ok(Reply::Gone(why)) => CallError::Disconnected(why),
            Err(RecvTimeoutError::Timeout) => CallError::Timeout(method.into()),
            Err(RecvTimeoutError::Disconnected) => {
                CallError::Disconnected("the reader thread stopped".into())
            }
        };
        // Close the session after a timeout/protocol error so subsequent calls cannot race an in-flight edit.
        self.outgoing.take();
        Err(error)
    }

    /// Sends a JSON-RPC notification (no `id`, no reply).
    #[allow(dead_code)]
    pub fn notify(&mut self, method: &str, params: Value) -> Result<(), CallError> {
        self.send(Envelope {
            jsonrpc: "2.0",
            id: None,
            method,
            params,
        })
    }

    fn send(&self, request: Envelope<'_>) -> Result<(), CallError> {
        let body = serde_json::to_vec(&request).map_err(|e| CallError::Io(e.to_string()))?;
        let outgoing = self
            .outgoing
            .as_ref()
            .ok_or_else(|| CallError::Disconnected("the session is closed".into()))?;
        outgoing
            .send(body)
            .map_err(|_| CallError::Disconnected("the server input is closed".into()))
    }

    /// Drains all queued notifications received since the last call.
    pub fn take_notifications(&mut self) -> Vec<Notification> {
        self.notifications.try_iter().collect()
    }

    /// Returns whether the child process has exited, its reader/writer stopped, or the outgoing pipe is closed.
    pub fn is_disconnected(&mut self) -> bool {
        if self.outgoing.is_none() || self.io_gone.load(std::sync::atomic::Ordering::Acquire) {
            return true;
        }
        matches!(self.child.try_wait(), Ok(Some(_)) | Err(_))
    }

    /// Returns the buffered tail of the child's stderr.
    #[allow(dead_code)]
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn force_kill_group(&mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id();
            if pid > 0 {
                // Kill the sidecar's entire process group (`process_group(0)` in `spawn`)
                // so child `mkvmerge` / `ffmpeg` processes cannot outlive the sidecar.
                unsafe {
                    libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Requests graceful shutdown, killing the child if it does not exit before `SHUTDOWN_TIMEOUT`.
    pub fn shutdown(&mut self) {
        self.shutdown_before(Instant::now() + SHUTDOWN_TIMEOUT);
    }

    /// Closes stdin immediately and kills the process group if it does not exit before `timeout`.
    pub fn shutdown_fast(&mut self, timeout: Duration) {
        drop(self.outgoing.take());
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    self.force_kill_group();
                    break;
                }
            }
        }
    }

    fn shutdown_before(&mut self, deadline: Instant) {
        let _ = self.ask_before(crate::wire::Shutdown {}, deadline);
        self.outgoing.take();

        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    self.force_kill_group();
                    break;
                }
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Close stdin first so the child sees EOF and can clean up its own children/staging dirs.
        drop(self.outgoing.take());
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    self.force_kill_group();
                    return;
                }
            }
        }
    }
}

const MAX_STDERR_LINE_BYTES: usize = 64 * 1024;
const MAX_STDERR_LINES: usize = 500;

/// Drains child stderr line-by-line, lossily decoding UTF-8 so non-UTF-8 bytes never
/// abort the drain loop and SIGPIPE the child, and keeping a bounded tail of lines.
pub(crate) fn drain_stderr<R: std::io::Read>(input: R, sink: &Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead, Read};

    let mut reader = BufReader::new(input);
    let mut buf = Vec::new();

    loop {
        buf.clear();
        match reader
            .by_ref()
            .take(MAX_STDERR_LINE_BYTES as u64)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) => break,
            Ok(_) => {
                if !buf.ends_with(b"\n") && buf.len() >= MAX_STDERR_LINE_BYTES {
                    let mut discard = Vec::new();
                    loop {
                        discard.clear();
                        match reader.by_ref().take(1024).read_until(b'\n', &mut discard) {
                            Ok(0) => break,
                            Ok(_) if discard.ends_with(b"\n") => break,
                            Ok(_) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }
                }

                while buf.ends_with(b"\n") || buf.ends_with(b"\r") {
                    buf.pop();
                }

                let line = String::from_utf8_lossy(&buf).into_owned();
                let Ok(mut guarded) = sink.lock() else {
                    continue;
                };
                if guarded.len() >= MAX_STDERR_LINES {
                    guarded.remove(0);
                }
                guarded.push(line);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// Reads framed JSON-RPC messages and emits classified `Incoming` items until EOF or receiver drop.
fn read_loop<R: std::io::BufRead>(mut input: R, mut emit: impl FnMut(Incoming) -> bool) {
    loop {
        let frame = match read_frame(&mut input) {
            Ok(frame) => frame,
            Err(FramingError::Closed) => {
                emit(Incoming::Gone("the server closed the connection".into()));
                return;
            }
            Err(error) => {
                emit(Incoming::Gone(error.to_string()));
                return;
            }
        };

        let message: Value = match serde_json::from_slice(&frame) {
            Ok(message) => message,
            Err(error) => {
                emit(Incoming::Gone(format!("unparseable frame: {error}")));
                return;
            }
        };

        let outgoing = match message.get("id").and_then(Value::as_u64) {
            Some(id) => {
                let outcome = match message.get("error") {
                    Some(error) => Err(match serde_json::from_value::<Failure>(error.clone()) {
                        Ok(failure) => RpcError {
                            code: failure.code,
                            message: failure.message,
                        },
                        Err(error) => RpcError {
                            code: 0,
                            message: format!("an error reply that could not be read: {error}"),
                        },
                    }),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                Incoming::Reply { id, outcome }
            }

            None => match message.get("method").and_then(Value::as_str) {
                Some(method) => Incoming::Note(Notification {
                    method: method.to_owned(),
                    params: message.get("params").cloned().unwrap_or(Value::Null),
                }),
                None => Incoming::Gone(format!("a frame with neither id nor method: {message}")),
            },
        };

        let gone = matches!(outgoing, Incoming::Gone(_));
        if !emit(outgoing) || gone {
            return; // the client is gone or the stream terminated
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[cfg(unix)]
    #[test]
    fn a_child_that_never_reads_cannot_block_a_request_or_shutdown() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("silent-core");
        std::fs::write(&binary, "#!/bin/sh\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

        let mut client = Client::spawn(&binary, &[], dir.path()).unwrap();
        let started = Instant::now();
        let reply = client.call_before(
            "test.mutation",
            Value::String("x".repeat(1024 * 1024)),
            started + Duration::from_millis(50),
        );
        assert!(matches!(reply, Err(CallError::Timeout(method)) if method == "test.mutation"));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(matches!(
            client.call("test.next", serde_json::json!({})),
            Err(CallError::Disconnected(_))
        ));
        client.shutdown_before(Instant::now() + Duration::from_millis(50));
        assert!(client.child.try_wait().unwrap().is_some());

        let mut client = Client::spawn(&binary, &[], dir.path()).unwrap();
        let started = Instant::now();
        client.shutdown_before(started + Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(client.child.try_wait().unwrap().is_some());
    }

    fn classify(stream: &str) -> Vec<Incoming> {
        let mut seen = Vec::new();
        read_loop(Cursor::new(stream.as_bytes().to_vec()), |incoming| {
            seen.push(incoming);
            true
        });
        seen
    }

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    #[test]
    fn an_id_makes_it_a_reply_and_no_id_makes_it_a_notification() {
        let stream = format!(
            "{}{}",
            frame(r#"{"jsonrpc":"2.0","id":7,"result":{"ok":true}}"#),
            frame(r#"{"jsonrpc":"2.0","method":"merge.progress","params":{"percent":50}}"#)
        );

        let messages = classify(&stream);

        assert!(
            matches!(
                &messages[0],
                Incoming::Reply {
                    id: 7,
                    outcome: Ok(_)
                }
            ),
            "a frame with an id is a reply"
        );
        assert!(
            matches!(&messages[1], Incoming::Note(n) if n.method == "merge.progress"),
            "a frame without one is a notification"
        );
    }

    #[test]
    fn an_error_reply_keeps_its_code() {
        let messages = classify(&frame(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"no such track: t9"}}"#,
        ));

        match &messages[0] {
            Incoming::Reply {
                outcome: Err(error),
                ..
            } => {
                assert_eq!(error.code, -32001);
                assert!(error.message.contains("t9"));
            }
            other => panic!("expected an error reply, got {other:?}"),
        }
    }

    #[test]
    fn a_reply_bearing_an_unexpected_id_is_still_delivered_as_that_id() {
        let messages = classify(&frame(r#"{"jsonrpc":"2.0","id":999,"result":null}"#));
        assert!(matches!(&messages[0], Incoming::Reply { id: 999, .. }));
    }

    #[test]
    fn a_frame_with_neither_id_nor_method_ends_the_session() {
        let messages = classify(&frame(r#"{"jsonrpc":"2.0","params":{}}"#));

        match &messages[0] {
            Incoming::Gone(why) => assert!(
                why.contains("neither id nor method"),
                "the reason should name the malformed frame, got {why:?}"
            ),
            other => panic!("expected the session to end, got {other:?}"),
        }
    }

    #[test]
    fn end_of_stream_is_reported_once() {
        let messages = classify("");
        assert_eq!(messages.len(), 1);
        assert!(matches!(&messages[0], Incoming::Gone(_)));
    }

    #[test]
    fn non_utf8_stderr_lines_are_drained_cleanly_through_eof() {
        let mut data = Vec::new();
        data.extend_from_slice(b"valid line 1\n");
        data.extend_from_slice(b"invalid \xff\xfe bytes\n");
        data.extend_from_slice(b"valid line 2 with \r\n");
        data.extend_from_slice(b"final line without newline \x80");

        let sink = Arc::new(Mutex::new(Vec::new()));
        drain_stderr(Cursor::new(data), &sink);

        let lines = sink.lock().unwrap().clone();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "valid line 1");
        assert!(lines[1].contains("invalid "));
        assert!(lines[1].contains("bytes"));
        assert_eq!(lines[2], "valid line 2 with ");
        assert!(lines[3].starts_with("final line without newline"));
    }
}
