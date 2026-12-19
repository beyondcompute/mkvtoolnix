#![cfg(unix)]
//! 3-way `Stage` + real `mkvtoolnix-core` + scripted `mtx-encode` seam fault-injection tests.

mod common;

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use mkvtui::app::{Action, App, Direction, Encoder, Encoders, Encoding, Pane};
use mkvtui::command::Request;
use mkvtui::core::client::Client;
use mkvtui::model::State;
use mkvtui::runtime::{CoreHost, Host, Stage};
use mkvtui::theme::Theme;
use mkvtui::wire;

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
        let dir = tempfile::tempdir().expect("tempdir");
        let core = common::connect_core(dir.path())?;

        let source_paths: Vec<String> = sources
            .iter()
            .map(|name| {
                let p = dir.path().join(name);
                common::write_wav(&p, 2_400);
                p.to_string_lossy().into_owned()
            })
            .collect();

        let template_wav = dir.path().join("encoded_template.wav");
        common::write_wav(&template_wav, 2_400);

        let mode_path = dir.path().join("run.mode");
        let started_flag = dir.path().join("encode.started");
        let release_flag = dir.path().join("encode.release");
        let enc_script = common::write_scripted_encoder(
            dir.path(),
            &common::ScriptedEncoderOpts {
                pid_file: None,
                started_flag: Some(&started_flag),
                mode_file: Some(&mode_path),
                template_wav: Some(&template_wav),
                release_flag: Some(&release_flag),
            },
        );

        let encoder = Client::spawn(&enc_script, &[], dir.path()).expect("spawn scripted encoder");
        let mut core = core;
        let state: State = core
            .ask(wire::NewConfig { paths: source_paths })
            .expect("merge.new initial sources")
            .state;
        let mut app = App::new(state);
        app.learn_encoders(Encoders::Ready(vec![Encoder::codec(
            "libopus", "Opus", true, false, None,
        )]));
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

    fn apply(&mut self, req: Request) {
        let mut host = CoreHost {
            client: &mut self.core,
            encoder: &mut self.encoder,
        };
        host.apply(&mut self.stage.app, req, &mut self.stage.reordering);
        self.stage.render(&mut self.terminal).expect("render");
    }

    fn tick(&mut self) {
        let mut host = CoreHost {
            client: &mut self.core,
            encoder: &mut self.encoder,
        };
        self.stage.step_tick(&mut host);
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
            self.apply(req);
        } else {
            self.stage.render(&mut self.terminal).expect("render");
        }
    }

    fn confirm_encode(&mut self) {
        self.act(Action::Encode);
        assert!(
            self.stage.app.encoding().is_some(),
            "encode box did not open (focus={:?}, selected={:?}, notice={:?})",
            self.stage.app.focus(),
            self.stage.app.selected(),
            self.stage.app.notice()
        );
        if let Some(req) = self
            .stage
            .app
            .key_in_encode(KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
        {
            self.apply(req);
        } else {
            self.stage.render(&mut self.terminal).expect("render");
        }
    }

    fn start_gated(&mut self, mode: &str) {
        self.set_mode(mode);
        self.confirm_encode();
        self.pump_until("scripted encode started", |this| {
            this.started_flag.exists() && this.stage.app.encode_progress().running()
        });
    }

    fn settle(&mut self, label: &str) {
        self.pump_until(label, |this| {
            this.stage.app.pending_encode().is_none()
                && !this.stage.app.encode_progress().running()
        });
    }

    fn pump_until(&mut self, label: &str, mut pred: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            self.tick();
            self.stage.render(&mut self.terminal).expect("render");
            if pred(self) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!(
            "timed out waiting for {label}; encoding={:?} pending={:?} message={:?}",
            self.stage.app.encode_progress(),
            self.stage.app.pending_encode(),
            self.stage.app.message()
        );
    }
}

#[test]
fn removing_target_via_undo_or_close_during_inflight_encode_recovers_cleanly() {
    let Some(mut h) = Harness::setup(&["FileA.wav"]) else {
        return;
    };
    let file_b = h.dir.path().join("FileB.wav");
    common::write_wav(&file_b, 2_400);
    let added = h
        .core
        .ask(wire::AddFiles {
            paths: vec![file_b.to_string_lossy().into_owned()],
            select: None,
            attachments: Vec::new(),
        })
        .expect("add FileB")
        .state;
    h.stage.app.adopt(added);
    h.stage.render(&mut h.terminal).expect("render");

    // Encode FileB's track, then remove FileB via Undo while the encode is in flight.
    h.act(Action::MoveCursor(Direction::Down));
    assert_eq!(
        h.stage.app.current_track().map(|t| t.id.as_str()),
        Some(h.stage.app.state.tracks[1].id.as_str()),
        "expected cursor on FileB's audio track"
    );
    h.start_gated("gate_ok");
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.files.len(), 1, "undo should remove FileB");

    h.release();
    h.settle("undo-invalidated encode settled");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert!(
        h.stage
            .app
            .message()
            .is_some_and(|m| m.contains("could not be confirmed")),
        "expected installation failure message, got {:?}",
        h.stage.app.message()
    );
    assert!(h.stage.app.state.files[0].file_name.ends_with("FileA.wav"));

    // Encode remaining FileA track, then close FileA directly while the encode is in flight.
    h.start_gated("gate_ok");
    h.act(Action::Focus(Pane::Files));
    h.act(Action::CloseFile);
    assert!(h.stage.app.state.files.is_empty(), "file should be removed");
    assert!(h.stage.app.pending_encode().is_some());

    h.release();
    h.settle("close-invalidated encode settled");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert!(
        h.stage
            .app
            .message()
            .is_some_and(|m| m.contains("could not be confirmed")),
        "expected installation refusal message, got {:?}",
        h.stage.app.message()
    );
    assert!(h.stage.app.state.tracks.is_empty());

    // Core remains healthy after both stale `-32001` recoveries.
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.files.len(), 1);
}

#[test]
fn encoder_crash_mid_encode_resets_stage_and_preserves_core() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    h.start_gated("gate_crash");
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

    h.settle("crash reset");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert!(
        h.stage
            .app
            .message()
            .is_some_and(|m| m.contains("exited unexpectedly")),
        "expected crash notice, got {:?}",
        h.stage.app.message()
    );

    // Core stays completely usable after encoder dies.
    let copy_before = h.stage.app.state.tracks[0].copy;
    h.act(Action::ToggleCopy);
    assert_ne!(h.stage.app.state.tracks[0].copy, copy_before);
    h.act(Action::Undo);
    assert_eq!(h.stage.app.state.tracks[0].copy, copy_before);
}

#[test]
fn busy_guard_failed_encode_and_malformed_finish_leave_stage_usable() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    h.start_gated("gate_malformed");

    // Busy guard refuses a second concurrent Request::Encode without clobbering pending_encode.
    let track_id = h.stage.app.state.tracks[0].id.clone();
    let pending_before = h.stage.app.pending_encode().cloned();
    h.apply(Request::Encode {
        track: track_id,
        spec: encode_protocol::EncodeSpec::transcode(
            encode_protocol::CodecName::parse("libopus").unwrap(),
            None,
            encode_protocol::ChannelPlan::Keep,
        )
        .unwrap(),
    });
    assert_eq!(h.stage.app.message(), Some("an encode is already running"));
    assert_eq!(h.stage.app.pending_encode().cloned(), pending_before);

    h.release();
    h.settle("malformed completion handled");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert!(
        h.stage
            .app
            .message()
            .is_some_and(|m| m.contains("unreadable completion")),
        "expected unreadable completion notice, got {:?}",
        h.stage.app.message()
    );
    assert!(h.stage.app.state.tracks[0].copy);

    // Failed encode leaves configuration untouched and surfaces the encoder's failure reason.
    let tracks_before = h.stage.app.state.tracks.len();
    h.start_gated("gate_failed");
    h.release();
    h.settle("failed encode handled");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert_eq!(h.stage.app.state.tracks.len(), tracks_before);
    assert!(h.stage.app.state.tracks[0].copy);
    assert!(
        h.stage
            .app
            .message()
            .is_some_and(|m| m.contains("injected encode failure")),
        "expected failure reason, got {:?}",
        h.stage.app.message()
    );
}

#[test]
fn abort_inflight_encode_then_start_second_encode_succeeds() {
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    let orig_id = h.stage.app.state.tracks[0].id.clone();

    h.start_gated("gate_abort");
    // Pressing Encode while active sends Request::AbortEncode.
    h.act(Action::Encode);
    h.settle("encode aborted");
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert_eq!(h.stage.app.message(), Some("re-encoding stopped"));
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
    h.settle("second encode installed");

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

#[test]
fn late_abort_refusal_installs_completed_encode_in_both_orders_and_disconnect_clears_busy() {
    for mode in [
        "gate_late_abort_finished_first",
        "gate_late_abort_refusal_first",
    ] {
        let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
            return;
        };
        let orig_id = h.stage.app.state.tracks[0].id.clone();

        h.start_gated(mode);
        let expected_output = h
            .stage
            .app
            .pending_encode()
            .expect("pending job before abort")
            .output
            .clone();
        if mode == "gate_late_abort_finished_first" {
            h.release();
        }
        // User presses Stop just as the sidecar finishes/publishes -> -32011 refusal.
        h.act(Action::Encode);
        h.settle(mode);

        assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
        assert!(h.stage.app.pending_encode().is_none());
        assert!(
            std::path::Path::new(&expected_output).is_file(),
            "{mode}: published file missing at {expected_output}"
        );

        let replacements: Vec<_> = h
            .stage
            .app
            .state
            .tracks
            .iter()
            .filter(|t| h.stage.app.made_from(&t.id) == Some(orig_id.as_str()))
            .collect();
        assert_eq!(
            replacements.len(),
            1,
            "{mode}: expected exactly one replacement track (message={:?})",
            h.stage.app.message()
        );
        assert!(replacements[0].copy, "{mode}: replacement must be ticked");
        assert!(
            !h.stage
                .app
                .state
                .tracks
                .iter()
                .find(|t| t.id == orig_id)
                .unwrap()
                .copy,
            "{mode}: original must be unticked"
        );

        // Single Undo removes the replacement and re-enables the original track cleanly.
        h.act(Action::Undo);
        assert!(
            h.stage
                .app
                .state
                .tracks
                .iter()
                .find(|t| t.id == orig_id)
                .is_some_and(|t| t.copy),
            "{mode}: undo should re-tick original"
        );
        assert_eq!(h.stage.app.state.tracks.len(), 1);
    }

    // Genuine disconnect during abort clears busy state cleanly and keeps the original track.
    let Some(mut h) = Harness::setup(&["Solo.wav"]) else {
        return;
    };
    let orig_id = h.stage.app.state.tracks[0].id.clone();
    h.start_gated("gate_abort_disconnect");
    h.act(Action::Encode);
    assert_eq!(h.stage.app.encode_progress(), Encoding::Idle);
    assert!(h.stage.app.pending_encode().is_none());
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == orig_id)
            .is_some_and(|t| t.copy),
        "disconnect on abort must keep original ticked"
    );
    let copy_before = h.stage.app.state.tracks[0].copy;
    h.act(Action::ToggleCopy);
    assert_ne!(h.stage.app.state.tracks[0].copy, copy_before);
}

#[cfg(unix)]
#[test]
fn two_alike_tracks_late_abort_installs_intended_payload_once_and_inflight_swap_refuses_cleanly() {
    let Some(mut h) = Harness::setup(&["AlikeA.wav", "AlikeB.wav"]) else {
        return;
    };

    // Write a distinct non-zero 2400-frame WAV payload into encoded_template.wav so we can prove
    // exact payload installation on the intended track only.
    let template_path = h.dir.path().join("encoded_template.wav");
    {
        let pcm: Vec<u8> = std::iter::repeat_n(0x1234i16, 2_400 * 2)
            .flat_map(i16::to_le_bytes)
            .collect();
        let mut wav = Vec::with_capacity(44 + pcm.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&((36 + pcm.len()) as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&192_000u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&pcm);
        std::fs::write(&template_path, &wav).expect("write distinct template wav");
    }
    let expected_payload = std::fs::read(&template_path).expect("read template wav");

    let first_id = h.stage.app.state.tracks[0].id.clone();
    let second_id = h.stage.app.state.tracks[1].id.clone();
    for _ in 0..8 {
        if h.stage.app.selected().as_slice() == [second_id.as_str()] {
            break;
        }
        h.act(Action::MoveCursor(Direction::Down));
    }
    assert_eq!(
        h.stage.app.selected(),
        vec![second_id.clone()],
        "cursor should select the second alike audio track"
    );

    h.start_gated("gate_late_abort_finished_first");
    h.release();
    h.act(Action::Encode);
    h.settle("late abort on two alike tracks");

    assert_eq!(h.stage.app.state.files.len(), 3, "expected exactly 1 added file");
    assert_eq!(h.stage.app.state.tracks.len(), 3, "expected exactly 1 replacement track");
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == first_id)
            .is_some_and(|t| t.copy),
        "first alike track must stay copied and untouched"
    );
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == second_id)
            .is_some_and(|t| !t.copy),
        "second alike track must be replaced and unticked"
    );
    let installed_track = h
        .stage
        .app
        .state
        .tracks
        .iter()
        .find(|t| t.id != first_id && t.id != second_id)
        .expect("replacement track present");
    assert!(installed_track.copy, "replacement track must be enabled");
    let installed_file = h
        .stage
        .app
        .state
        .files
        .iter()
        .find(|f| installed_track.file.as_deref() == Some(f.id.as_str()))
        .expect("replacement file present");
    let actual_payload =
        std::fs::read(&installed_file.file_name).expect("read installed replacement payload");
    assert_eq!(
        actual_payload, expected_payload,
        "installed payload must match encoded_template.wav byte-for-byte"
    );

    // Part 2: In-flight Matroska swap before installEncodedTrack refuses cleanly, then valid
    // restore recovers in the same session.
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let wav_a = h.dir.path().join("swap_a.wav");
    let wav_b = h.dir.path().join("swap_b.wav");
    common::write_wav(&wav_a, 9_600);
    common::write_wav(&wav_b, 14_400);
    let orig_mkv = h.dir.path().join("inflight_orig.mkv");
    let swapped_mkv = h.dir.path().join("inflight_swapped.mkv");
    common::run_mkvmerge(
        &mkvmerge,
        &orig_mkv,
        &[wav_a.to_str().unwrap(), wav_b.to_str().unwrap()],
    );
    common::run_mkvmerge(
        &mkvmerge,
        &swapped_mkv,
        &[wav_b.to_str().unwrap(), wav_a.to_str().unwrap()],
    );
    let orig_bytes = std::fs::read(&orig_mkv).expect("read orig mkv");

    let reply = h
        .core
        .ask(wire::NewConfig {
            paths: vec![orig_mkv.to_string_lossy().into_owned()],
        })
        .expect("merge.new orig mkv");
    h.stage.app.adopt(reply.state);
    let mkv_track0 = h.stage.app.state.tracks[0].id.clone();
    h.act(Action::Point(Pane::Tracks, Some(0)));
    assert_eq!(h.stage.app.selected(), vec![mkv_track0.clone()]);

    let _ = std::fs::remove_file(&h.release_flag);
    h.start_gated("gate_ok");
    std::fs::copy(&swapped_mkv, &orig_mkv).expect("swap mkv during in-flight encode");
    h.release();
    h.settle("in-flight Matroska swap refusal before installEncodedTrack");

    assert!(
        h.stage
            .app
            .notice()
            .is_some_and(|n| n.is_alert() && n.text().contains("UID mismatch")),
        "expected UID mismatch alert notice, got {:?}",
        h.stage.app.notice()
    );
    assert_eq!(
        h.stage.app.state.files.len(),
        1,
        "refused installEncodedTrack must not add a replacement file"
    );
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == mkv_track0)
            .is_some_and(|t| t.copy),
        "refused installEncodedTrack must keep original track enabled"
    );

    // Same-session recovery after restoring the original container.
    std::fs::write(&orig_mkv, &orig_bytes).expect("restore orig mkv");
    let _ = std::fs::remove_file(&h.release_flag);
    h.start_gated("gate_ok");
    h.release();
    h.settle("valid Matroska recovery after restore");

    assert_eq!(
        h.stage.app.state.files.len(),
        2,
        "recovered encode in same session must install replacement file"
    );
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.id == mkv_track0)
            .is_some_and(|t| !t.copy),
        "recovered install must untick original track"
    );
    assert!(
        h.stage
            .app
            .state
            .tracks
            .iter()
            .any(|t| t.file.as_deref() != Some(h.stage.app.state.files[0].id.as_str()) && t.copy),
        "recovered replacement track must be enabled"
    );
}

#[test]
fn failed_load_all_encoders_rolls_back_widen_and_crash_retires_sidecar() {
    let Some(mut h) = Harness::setup(&["tone.wav"]) else {
        return;
    };
    h.stage.app.learn_encoders(Encoders::Ready(vec![
        Encoder::codec("libopus", "Opus", true, false, None),
        Encoder::codec("mp2", "MP2", false, false, None),
    ]));
    let track = h.stage.app.state.tracks[0].id.clone();
    h.apply(Request::ProbeSource { track: track.clone() });
    assert!(h.stage.app.encoding().is_some(), "encode modal should open");

    // 1. Failing `encode.encoders { detailed: true }` rolls back optimistic widen.
    h.set_mode("fail_detailed_encoders");
    assert!(h.stage.app.widen_encode());
    assert!(h.stage.app.encoding().unwrap().showing_all());
    h.apply(Request::LoadAllEncoders);
    assert!(
        !h.stage.app.encoding().unwrap().showing_all(),
        "failed LoadAllEncoders must roll back showing_all"
    );
    assert!(h.encoder.is_some(), "RPC error must keep healthy sidecar connected");

    // 2. Crashing sidecar during LoadAllEncoders evicts encoder, marks Lost, closes modal.
    h.set_mode("crash_detailed_encoders");
    assert!(h.stage.app.widen_encode());
    h.apply(Request::LoadAllEncoders);
    assert!(h.encoder.is_none(), "dead sidecar must be evicted from session");
    assert!(
        h.stage.app.encoding().is_none(),
        "dead sidecar must close open encode modal"
    );
    assert!(
        h.stage
            .app
            .no_encoder()
            .is_some_and(|why| why.contains("no longer running")),
        "expected Encoders::Lost diagnostic, got {:?}",
        h.stage.app.no_encoder()
    );
}
