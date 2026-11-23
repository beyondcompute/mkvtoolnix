//! A client for `mkvtoolnix-core serve`.
//!
//! One child process, one conversation. The design choice worth explaining is
//! that this uses **threads, not async**: there is exactly one pipe to talk to
//! and one request outstanding at a time. A writer thread keeps a full input
//! pipe from blocking the caller past its reply deadline.
//!
//! A reader thread owns the child's stdout and sorts every frame into one of
//! two channels by whether it carries an `id`. That sorting is the whole trick:
//! **notifications arrive interleaved with a reply in flight**, so a client that
//! read one frame and assumed it was the answer would mistake the first
//! `merge.progress` for the result of `merge.run`. Waiting for a reply means
//! waiting for one bearing *your own* id, and the notifications that pass on the
//! way are kept rather than dropped.
//!
//! The child's stderr is piped and drained on its own thread. Both halves of
//! that matter: inherited, the identification chatter the core writes would
//! scribble over the display; undrained, the child eventually blocks on a full
//! pipe.

use std::io::{BufReader, BufWriter};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::framing::{read_frame, write_frame, FramingError};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// The error object of a reply, whose two fields both carry meaning.
#[derive(Debug, serde::Deserialize)]
struct Failure {
    code: i64,
    message: String,
}

/// The JSON-RPC envelope, which is the *specification's* shape rather than this
/// protocol's -- which is why it is here and not in [`crate::wire`], the one
/// object in the crate assembled from anything other than a typed request.
///
/// An absent id makes it a notification, and that is the specification's own
/// distinction rather than a convenience of ours.
#[derive(serde::Serialize)]
struct Envelope<'a> {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    method: &'a str,
    params: Value,
}

/// A message with a method and no id: progress, output lines, anything the
/// server volunteers.
//
// Read by the integration tests today and by the event loop from M3; the fields
// are the protocol's shape rather than this binary's current needs.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Notification {
    pub method: String,
    pub params: Value,
}

/// An error the server reported, as opposed to one the transport did. The code
/// is kept because behaviour depends on it — `UnknownObject` means our cached
/// ids are stale and a refresh will fix it, whereas `InvalidParams` means this
/// client has a bug.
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

// notify(), take_notifications(), is_unknown_object() and the Protocol variant
// are used by the integration tests and by the event loop from M3. They are the
// client's interface rather than this binary's current needs.
#[allow(dead_code)]
#[derive(Debug)]
pub enum CallError {
    /// The server answered, and said no.
    Rpc(RpcError),
    /// The conversation is over: the child exited or the pipe broke. Kept
    /// separate from `Rpc` because it is not recoverable by trying something
    /// else, and separate from a timeout because a closed connection and a
    /// server gone quiet call for different responses.
    Disconnected(String),
    Timeout(String),
    Io(String),
    /// A reply that does not match the request, or is not shaped like a reply.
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
    /// True when the server rejected an object id, which is the recoverable
    /// case: our mirror is stale and re-reading the state fixes it.
    pub fn is_unknown_object(&self) -> bool {
        matches!(self, Self::Rpc(e) if e.code == -32001)
    }

    pub fn is_incomplete_input(&self) -> bool {
        matches!(self, Self::Rpc(e) if e.code == -32005)
    }
}

/// What the reader thread produces.
///
/// Two kinds, and they travel on two channels, which is the point. They used to
/// share one, and then whichever function happened to be reading it consumed
/// both -- so `call`, waiting for a reply, was the only thing that ever moved a
/// notification out of the channel, and a notification arriving while nothing
/// was outstanding sat there unread. A scan finishing while the user was not
/// typing changed nothing on screen.
///
/// Separate channels make that unrepresentable rather than merely fixed: `call`
/// cannot see a notification and `take_notifications` cannot see a reply,
/// because neither has a receiver that carries the other.
#[derive(Debug)]
enum Incoming {
    Reply {
        id: u64,
        outcome: Result<Value, RpcError>,
    },
    Note(Notification),
    /// The stream ended, cleanly or otherwise.
    Gone(String),
}

/// What can arrive on the reply channel. Deliberately *not* `Incoming`: a
/// channel typed to carry notifications lets a caller write an arm for one, and
/// then the question of who consumes it is back.
#[derive(Debug)]
enum Reply {
    Answer {
        id: u64,
        outcome: Result<Value, RpcError>,
    },
    /// The stream ended. On this channel because it is what a caller blocked on
    /// a reply has to be told; a notification receiver can simply run dry.
    Gone(String),
}

pub struct Client {
    child: Child,
    outgoing: Option<Sender<Vec<u8>>>,
    replies: Receiver<Reply>,
    notifications: Receiver<Notification>,
    #[allow(dead_code)]
    stderr: Arc<Mutex<Vec<String>>>,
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
            // Piped, not inherited: see the module comment.
            .stderr(Stdio::piped());

        for (key, value) in env {
            command.env(key, value);
        }

        let mut child = command.spawn().map_err(|e| CallError::Io(e.to_string()))?;

        let stdout = child.stdout.take().expect("stdout was requested");
        let stdin = child.stdin.take().expect("stdin was requested");
        let child_stderr = child.stderr.take().expect("stderr was requested");

        let (reply_sender, replies) = channel();
        let (note_sender, notifications) = channel();
        let (outgoing, outgoing_frames) = channel::<Vec<u8>>();

        let write_errors = reply_sender.clone();
        thread::spawn(move || {
            let mut stdin = BufWriter::new(stdin);
            for body in outgoing_frames {
                if let Err(error) = write_frame(&mut stdin, &body) {
                    let _ = write_errors.send(Reply::Gone(error.to_string()));
                    break;
                }
            }
        });

        // The one place that owns both channels, and so the one place that
        // decides which carries what.
        thread::spawn(move || {
            read_loop(BufReader::new(stdout), |incoming| match incoming {
                Incoming::Note(note) => note_sender.send(note).is_ok(),
                Incoming::Reply { id, outcome } => {
                    reply_sender.send(Reply::Answer { id, outcome }).is_ok()
                }
                Incoming::Gone(why) => reply_sender.send(Reply::Gone(why)).is_ok(),
            })
        });

        let stderr = Arc::new(Mutex::new(Vec::new()));
        let stderr_sink = Arc::clone(&stderr);
        thread::spawn(move || {
            use std::io::BufRead;
            for line in BufReader::new(child_stderr).lines().map_while(Result::ok) {
                let Ok(mut sink) = stderr_sink.lock() else {
                    continue;
                };
                // Bounded: the core is chatty during identification and this
                // would otherwise grow for the life of the session.
                if sink.len() >= 500 {
                    sink.remove(0);
                }
                sink.push(line);
            }
        });

        Ok(Self {
            child,
            outgoing: Some(outgoing),
            replies,
            notifications,
            stderr,
            next_id: 0,
        })
    }

    /// Sends one typed request and reads its typed answer.
    ///
    /// The way the application talks to either server. `call` below is the same
    /// conversation with the types taken off, which the protocol tests want and
    /// nothing else should: a `Value` built by hand is a message whose field
    /// names nothing checks, and two of those shipped as silent defects -- see
    /// [`crate::wire`].
    ///
    /// A reply that will not parse is `Protocol`, not `Io`: the pipe worked and
    /// the answer was not the one this method promises.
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

    /// Issues a request and waits for the reply bearing its id.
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
        // An unanswered edit might have reached the server. Close this
        // conversation instead of sending another request against stale state.
        self.outgoing.take();
        Err(error)
    }

    /// Sends a request with no id, which the server answers with silence.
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

    /// Whatever the server has volunteered since this was last called.
    ///
    /// Reads its own channel, so it cannot be starved by a call in progress and
    /// cannot swallow a reply.
    pub fn take_notifications(&mut self) -> Vec<Notification> {
        self.notifications.try_iter().collect()
    }

    /// Whatever the child last wrote to stderr. Worth showing when something
    /// fails: the core explains itself there.
    #[allow(dead_code)]
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Asks the server to stop, then makes sure it did.
    pub fn shutdown(&mut self) {
        self.shutdown_before(Instant::now() + SHUTDOWN_TIMEOUT);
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
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // A dropped client must not leave a child behind, however it was
        // dropped -- including by a panic unwinding past it.
        drop(self.outgoing.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads frames, classifies each, and hands it to `emit`. Returns when the
/// stream ends or `emit` says the other side is gone.
///
/// A sink rather than two senders, so that the split between replies and
/// notifications happens at the one call site that owns both channels -- and so
/// that a test can watch the classification in the order it happened, which two
/// channels cannot show.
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

        // The one classification that matters: an id means it answers something
        // we asked, no id means the server volunteered it.
        let outgoing = match message.get("id").and_then(Value::as_u64) {
            Some(id) => {
                let outcome = match message.get("error") {
                    // Parsed, not indexed. The two fields carry meaning --
                    // behaviour depends on the code, and `is_unknown_object`
                    // decides whether a refresh would fix things -- and reading
                    // them by hand meant an error object we could not understand
                    // became code 0 with "(no message)": a reply that says
                    // nothing, indistinguishable from a server that sent a code
                    // of zero. Unknown fields are still ignored, because
                    // JSON-RPC allows an error to carry `data` and neither of our
                    // servers does yet.
                    Some(error) => Err(match serde_json::from_value::<Failure>(error.clone()) {
                        Ok(failure) => RpcError {
                            code: failure.code,
                            message: failure.message,
                        },
                        // Still an error reply -- that much the envelope did say
                        // -- and now it says why it cannot say more, instead of
                        // inventing a code that other code reads for meaning.
                        Err(error) => RpcError {
                            code: 0,
                            message: format!("an error reply that could not be read: {error}"),
                        },
                    }),
                    // A reply with neither result nor error is a null result
                    // here, and every typed reply refuses it at `ask`. The
                    // transport does not know what shape was expected, so it is
                    // not the layer to complain in.
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                Incoming::Reply { id, outcome }
            }

            None => match message.get("method").and_then(Value::as_str) {
                Some(method) => Incoming::Note(Notification {
                    method: method.to_owned(),
                    params: message.get("params").cloned().unwrap_or(Value::Null),
                }),
                // Neither an id nor a method. Reporting rather than ignoring:
                // silently dropping frames is how a session desynchronises for
                // good.
                None => Incoming::Gone(format!("a frame with neither id nor method: {message}")),
            },
        };

        if !emit(outgoing) {
            return; // the client is gone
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

    /// Runs the reader over a crafted stream and returns how it classified each
    /// frame. Testing the reader directly is the only way to reach the cases a
    /// well-behaved server never produces.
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
        // The code drives behaviour -- UnknownObject means refresh, InvalidParams
        // means this client is wrong -- so losing it would flatten two very
        // different situations into one.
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
        // A well-behaved server cannot produce this while only one request is
        // outstanding, which is why `call`'s id check cannot be falsified by any
        // test that talks to the real core -- removing the check passes the whole
        // suite. It is defence against a future that pipelines requests, and
        // against a server bug. What *is* testable is that the reader reports the
        // id it actually saw rather than the one we hoped for, so the mismatch is
        // detectable at all.
        let messages = classify(&frame(r#"{"jsonrpc":"2.0","id":999,"result":null}"#));
        assert!(matches!(&messages[0], Incoming::Reply { id: 999, .. }));
    }

    #[test]
    fn a_frame_with_neither_id_nor_method_ends_the_session() {
        // Ignoring it would leave the client waiting for a reply that will never
        // come, with no explanation.
        //
        // Asserting on the *reason* rather than just on Gone: skipping the frame
        // also ends in Gone, because the stream then runs out. Only the message
        // distinguishes "the server sent something malformed" from "the server
        // finished", and those call for different responses.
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
}
