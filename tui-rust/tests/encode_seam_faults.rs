#![cfg(unix)]
//! 3-way `Stage` + real `mkvtoolnix-core` + scripted `mtx-encode` seam fault-injection tests.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use mtx_tui::app::{Action, App, Encoder, Encoders, Encoding, Pane};
use mtx_tui::command::Request;
use mtx_tui::core::client::Client;
use mtx_tui::model::State;
use mtx_tui::runtime::{CoreHost, Host, Stage};
use mtx_tui::theme::Theme;
use mtx_tui::wire;

struct Harness {
    dir: tempfile::TempDir,
    core: Client,
    encoder: Option<Client>,
    stage: Stage,
    terminal: Terminal<TestBackend>,
    mode_path: PathBuf,
    started_flag: PathBuf,
    release_flag: PathBuf,
}

impl Harness {
    fn setup(sources: &[&str]) -> Option<Self> {
        common::core_binary()?;
        let dir = tempfile::tempdir().expect("tempdir");
        let core = common::connect_core(dir.path())?;

        let mut source_paths = Vec::with_capacity(sources.len());
        for name in sources {
            let p = dir.path().join(name);
            common::write_wav(&p, 2_400);
            source_paths.push(p.to_string_lossy().into_owned());
        }

        let template_wav = dir.path().join("encoded_template.wav");
        common::write_wav(&template_wav, 2_400);

        let mode_path = dir.path().join("run.mode");
        let started_flag = dir.path().join("encode.started");
        let release_flag = dir.path().join("encode.release");
        let enc_script = dir.path().join("scripted-mtx-encode");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, shutil, sys, threading

mode_path = {:?}
template_wav = {:?}
started_flag = {:?}
release_flag = {:?}

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(body)}}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

abort_evt = threading.Event()

def worker(output_path):
    mode = open(mode_path).read().strip()
    if mode.startswith("gate_") or mode == "immediate_ok":
        os.makedirs(os.path.dirname(output_path), exist_ok=True)
        shutil.copyfile(template_wav, output_path)
    send({{"jsonrpc": "2.0", "method": "encode.progress", "params": {{"percent": 50}}}})
    if mode.startswith("gate_"):
        open(started_flag, "w").write("1")
        while not os.path.exists(release_flag) and not abort_evt.is_set():
            abort_evt.wait(0.02)
    if abort_evt.is_set() and mode == "gate_abort":
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "aborted"}}}})
        return
    if mode == "gate_crash":
        os._exit(137)
    if mode == "gate_malformed":
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "bogus"}}}})
        return
    send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "ok"}}}})

while True:
    headers = {{}}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b":", 1)
        headers[k.strip().lower()] = int(v.strip())
    body = json.loads(sys.stdin.buffer.read(headers[b"content-length"]))
    rid = body.get("id")
    method = body.get("method")
    params = body.get("params") or {{}}
    if method == "encode.source":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"channels": 2, "bitrate": 1536000, "durationMs": 2000}}}})
    elif method == "encode.run":
        abort_evt.clear()
        if os.path.exists(started_flag):
            os.remove(started_flag)
        output_path = params["output"]
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"started": True}}}})
        threading.Thread(target=worker, args=(output_path,), daemon=True).start()
    elif method == "encode.abort":
        abort_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
    elif method == "core.shutdown":
        abort_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
        break
"#,
            mode_path.to_string_lossy(),
            template_wav.to_string_lossy(),
            started_flag.to_string_lossy(),
            release_flag.to_string_lossy(),
        );
        std::fs::write(&enc_script, script).expect("write scripted encoder");
        std::fs::set_permissions(&enc_script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod scripted encoder");

        let encoder = Client::spawn(&enc_script, &[], dir.path()).expect("spawn scripted encoder");
        let mut core = core;
        let state: State = core
            .ask(wire::NewConfig {
                paths: source_paths,
            })
            .expect("merge.new initial sources");
        let mut app = App::new(state);
        app.learn_encoders(Encoders::Ready(vec![Encoder {
            name: Some("libopus".to_owned()),
            description: "Opus".to_owned(),
            common: true,
            lossless: false,
        }]));
        let mut stage = Stage::new(app, Theme::dark());
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("test backend");
        stage.render(&mut terminal).expect("initial render");

        Some(Self {
            dir,
            core,
            encoder: Some(encoder),
            stage,
            terminal,
            mode_path,
            started_flag,
            release_flag,
        })
    }

    fn set_mode(&self, mode: &str) {
        let _ = std::fs::remove_file(&self.started_flag);
        let _ = std::fs::remove_file(&self.release_flag);
        std::fs::write(&self.mode_path, mode).expect("write run.mode");
    }

    fn release(&self) {
        std::fs::write(&self.release_flag, "1").expect("write release flag");
    }

    fn act(&mut self, action: Action) {
        if let Some(req) = self.stage.app.act(action) {
            let mut host = CoreHost {
                client: &mut self.core,
                encoder: &mut self.encoder,
            };
            host.apply(&mut self.stage.app, req, &mut self.stage.reordering);
        }
        self.stage.render(&mut self.terminal).expect("render");
    }

    fn confirm_encode(&mut self) {
        self.act(Action::Encode);
        assert!(self.stage.app.encoding().is_some(), "encode box did not open");
        if let Some(req) = self
            .stage
            .app
            .key_in_encode(KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
        {
            let mut host = CoreHost {
                client: &mut self.core,
                encoder: &mut self.encoder,
            };
            host.apply(&mut self.stage.app, req, &mut self.stage.reordering);
        }
        self.stage.render(&mut self.terminal).expect("render");
    }

    fn wait_started(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            {
                let mut host = CoreHost {
                    client: &mut self.core,
                    encoder: &mut self.encoder,
                };
                self.stage.step_tick(&mut host);
            }
            if self.started_flag.exists() && self.stage.app.encoding.running() {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!("timed out waiting for scripted encode to enter active wait");
    }

    fn pump_until(&mut self, label: &str, timeout: Duration, mut pred: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            {
                let mut host = CoreHost {
                    client: &mut self.core,
                    encoder: &mut self.encoder,
                };
                self.stage.step_tick(&mut host);
            }
            self.stage.render(&mut self.terminal).expect("render");
            if pred(self) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!(
            "timed out waiting for {label}; encoding={:?} pending={:?} message={:?}",
            self.stage.app.encoding,
            self.stage.app.pending_encode(),
            self.stage.app.message
        );
    }
}

#[test]
fn closing_source_file_during_inflight_encode_recovers_cleanly() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    h.set_mode("gate_ok");
    h.confirm_encode();
    h.wait_started();

    // Remove the sole source file while the encode worker is still running.
    h.act(Action::Focus(Pane::Files));
    h.act(Action::CloseFile);
    assert!(h.stage.app.state.files.is_empty(), "file should be removed");
    assert!(h.stage.app.pending_encode().is_some());

    h.release();
    h.pump_until("stale encode settled", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });

    assert_eq!(h.stage.app.encoding, Encoding::Idle);
    assert!(
        h.stage
            .app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("could not be confirmed")),
        "expected installation refusal message, got {:?}",
        h.stage.app.message
    );
    assert!(h.stage.app.state.tracks.is_empty());

    // Core remains healthy after recovering from `-32001`.
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.files.len(), 1);
    let _ = h.dir.path();
}

#[test]
fn undo_removing_target_file_during_inflight_encode_recovers_cleanly() {
    let Some(mut h) = Harness::setup(&["FileA.wav"]) else {
        return;
    };
    let file_b = h.dir.path().join("FileB.wav");
    common::write_wav(&file_b, 2_400);
    let added = h
        .core
        .ask(wire::AddFiles {
            paths: vec![file_b.to_string_lossy().into_owned()],
        })
        .expect("add FileB");
    h.stage.app.adopt(added);
    h.stage.render(&mut h.terminal).expect("render");

    // Move track cursor onto FileB's audio track (second track) and start encode.
    h.act(Action::MoveCursor(mtx_tui::app::Direction::Down));
    let target_track = h.stage.app.current_track().expect("FileB track").id.clone();
    assert!(
        h.stage.app.state.tracks[1].id == target_track,
        "expected cursor on FileB's audio track"
    );

    h.set_mode("gate_ok");
    h.confirm_encode();
    h.wait_started();

    // Undo removing FileB while its encode is still running.
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.files.len(), 1, "undo should remove FileB");

    h.release();
    h.pump_until("undo-invalidated encode settled", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });

    assert_eq!(h.stage.app.encoding, Encoding::Idle);
    assert!(
        h.stage
            .app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("could not be confirmed")),
        "expected installation failure message, got {:?}",
        h.stage.app.message
    );
    assert_eq!(h.stage.app.state.files.len(), 1);
    assert!(h.stage.app.state.files[0].file_name.ends_with("FileA.wav"));
}

#[test]
fn encoder_crash_mid_encode_resets_stage_and_preserves_core() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    h.set_mode("gate_crash");
    h.confirm_encode();
    h.wait_started();

    h.release();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if h.encoder.as_mut().is_some_and(Client::is_disconnected) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        h.encoder.as_mut().is_some_and(Client::is_disconnected),
        "crashed encoder did not disconnect"
    );

    h.pump_until("crash reset", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });

    assert_eq!(h.stage.app.encoding, Encoding::Idle);
    assert!(
        h.stage
            .app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("exited unexpectedly")),
        "expected crash notice, got {:?}",
        h.stage.app.message
    );

    // Core stays completely usable after encoder dies.
    let copy_before = h.stage.app.state.tracks[0].copy;
    h.act(Action::ToggleCopy);
    assert_ne!(h.stage.app.state.tracks[0].copy, copy_before);
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.tracks[0].copy, copy_before);
}

#[test]
fn busy_encode_guard_and_malformed_finish_leave_stage_usable() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    h.set_mode("gate_malformed");
    h.confirm_encode();
    h.wait_started();

    // Busy guard refuses a second concurrent Request::Encode without clobbering pending_encode.
    let track_id = h.stage.app.state.tracks[0].id.clone();
    let pending_before = h.stage.app.pending_encode().cloned();
    {
        let mut host = CoreHost {
            client: &mut h.core,
            encoder: &mut h.encoder,
        };
        host.apply(
            &mut h.stage.app,
            Request::Encode {
                track: track_id,
                codec: Some("libopus".to_owned()),
                bitrate: None,
            },
            &mut h.stage.reordering,
        );
    }
    assert_eq!(
        h.stage.app.message.as_deref(),
        Some("an encode is already running")
    );
    assert_eq!(h.stage.app.pending_encode().cloned(), pending_before);

    h.release();
    h.pump_until("malformed completion handled", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });

    assert_eq!(h.stage.app.encoding, Encoding::Idle);
    assert!(
        h.stage
            .app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("unreadable completion")),
        "expected unreadable completion notice, got {:?}",
        h.stage.app.message
    );
    assert!(h.stage.app.state.tracks[0].copy);
}

#[test]
fn abort_inflight_encode_then_start_second_encode_succeeds() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    let orig_id = h.stage.app.state.tracks[0].id.clone();

    h.set_mode("gate_abort");
    h.confirm_encode();
    h.wait_started();

    // Pressing Encode while active sends Request::AbortEncode.
    h.act(Action::Encode);
    h.pump_until("encode aborted", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });
    assert_eq!(h.stage.app.encoding, Encoding::Idle);
    assert_eq!(h.stage.app.message.as_deref(), Some("re-encoding stopped"));
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == orig_id)
            .is_some_and(|t| t.copy),
        "aborted encode must leave original track ticked"
    );

    // A second encode immediately afterward completes and installs cleanly.
    h.set_mode("immediate_ok");
    h.confirm_encode();
    h.pump_until("second encode installed", Duration::from_secs(5), |this| {
        this.stage.app.pending_encode().is_none() && !this.stage.app.encoding.running()
    });

    let rep = h
        .stage
        .app
        .state
        .tracks
        .iter()
        .find(|t| h.stage.app.made_from(&t.id) == Some(orig_id.as_str()))
        .expect("replacement track should be installed beside original");
    assert!(rep.copy, "replacement should be ticked");
    assert!(
        !h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == orig_id)
            .unwrap()
            .copy,
        "original should be unticked after replacement installs"
    );
}
