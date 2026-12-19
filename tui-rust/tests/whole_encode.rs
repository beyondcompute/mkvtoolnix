//! The re-encode feature, end to end, against everything real.
//!
//! Real core, real encoder sidecar, real ffmpeg, a real file, and the
//! front-end's own code driving all of it -- `App` for the keys, `session` for
//! the calls. No fakes anywhere: fakes are what let eleven defects through.
//!
//! Every one of those defects lived on a seam. The sidecar was looked for at a
//! path nothing builds to; the probe's reply was read as a field it does not
//! send; ffmpeg's legend was parsed as an encoder; the progress notification
//! needed a duration nobody sent; a stale message hid the bar; enter started
//! the job instead of asking the second question; and the finished file was
//! never placed. Not one is a logic error, and not one was reachable from a
//! unit test -- three of them because the code lived in `main`, the rest
//! because the other process was a fake that agreed with whatever was assumed.
//!
//! So this test asks the question a user asks: press the keys, wait, and look
//! at the table.

mod common;

use std::path::Path;
use std::process::Command;

use common::{assert_dominant_tone, check_dominant_tone, decode_audio_stream_pcm, tone_energy};
use mkvtui::app::{self, Action, App};
use mkvtui::core::client::Client;
use mkvtui::model::State;

use crossterm::event::KeyCode;

fn run_ffmpeg(args: &[&str], out: &Path, reason: &str) -> bool {
    let ok = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(args)
        .arg(out)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        common::skip_or_fail(reason);
    }
    ok
}

fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().expect("a scratch directory")
}

fn a_file(at: &Path) -> Option<std::path::PathBuf> {
    let path = at.join("source.mka");

    let chapters = at.join("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\n\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Opening\n\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Middle\n",
    )
    .expect("write chapters fixture");

    let chapters_arg = chapters
        .to_str()
        .expect("chapters fixture path is UTF-8");
    let args = [
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=48000:cl=stereo",
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=48000:cl=stereo",
        "-i",
        chapters_arg,
        "-t",
        "2",
        "-map",
        "0:a",
        "-map",
        "1:a",
        "-map_metadata",
        "2",
        "-c:a",
        "flac",
        "-metadata:s:a:0",
        "language=eng",
        "-metadata:s:a:1",
        "language=jpn",
    ];
    run_ffmpeg(&args, &path, "ffmpeg could not create source fixture").then_some(path)
}

struct Harness {
    core: Client,
    encoder: Option<Client>,
    app: App,
    reordering: Option<mkvtui::wire::MoveCheckpoint>,
}

impl Harness {
    fn start() -> Option<(Self, tempfile::TempDir)> {
        let scratch = scratch();
        let source = a_file(scratch.path())?;
        let harness = Self::start_with_source(scratch.path(), &source)?;
        Some((harness, scratch))
    }

    fn start_with_source(scratch: &Path, source: &Path) -> Option<Self> {
        let mut core = common::connect_core(scratch)?;
        let (encoder, encoders) = mkvtui::encoder::start(scratch);

        if encoders.ready().is_none() {
            common::skip_or_fail(&format!("{:?}", encoders.why()));
            return None;
        }

        // Through the same declaration the application uses, and typed on the way
        // back. A hand-built request here would be a mirror: it could keep
        // working while the app's own spelling drifted, which is how two defects
        // survived a green suite.
        let state: State = core
            .ask(mkvtui::wire::AddFiles {
                paths: vec![source.to_string_lossy().into_owned()],
                select: None,
                attachments: Vec::new(),
            })
            .expect("merge.addFiles succeeds")
            .state;

        let mut app = App::new(state);
        app.learn_encoders(encoders);

        Some(Self {
            core,
            encoder,
            app,
            reordering: None,
        })
    }

    /// Selects the preferred lossy encoder (`libopus` if available, else the first
    /// encoder taking a bitrate), starts the encode on the currently focused
    /// audio row, waits for completion + installation, and returns the installed
    /// replacement track ID.
    fn encode_focused_audio(&mut self, original: &str) -> String {
        self.act(Action::Encode);
        assert!(
            self.app.encoding().is_some(),
            "the encode box did not open: {:?}",
            self.app.message()
        );

        let mut target_index = None;
        if let Some(setup) = self.app.encoding() {
            target_index = setup
                .choices()
                .iter()
                .position(|c| c.name() == Some("libopus"))
                .or_else(|| {
                    setup.choices().iter().position(|c| {
                        c.rate_mode() == mkvtui::app::EncoderRateMode::VariableBitrate
                    })
                });
        }
        let target_index = target_index.expect("a lossy audio encoder");
        while self.app.encoding().is_some_and(|s| s.at() < target_index) {
            self.key(KeyCode::Down);
        }
        while self.app.encoding().is_some_and(|s| s.at() > target_index) {
            self.key(KeyCode::Up);
        }

        self.key(KeyCode::Enter);
        assert!(
            self.app.encoding().is_none(),
            "the encode box stayed open: {:?}",
            self.app.message()
        );

        self.settle();

        self.app
            .state
            .tracks
            .iter()
            .find(|track| self.app.made_from(&track.id) == Some(original))
            .map(|track| track.id.clone())
            .unwrap_or_else(|| {
                panic!(
                    "no track is recorded as derived from {original}: {:?}",
                    self.app.message()
                )
            })
    }

    fn mux_and_reidentify(&mut self, dest: Option<&std::path::Path>) -> serde_json::Value {
        if let Some(dest) = dest {
            let reply = self
                .core
                .ask(mkvtui::wire::SetGlobal {
                    key: "destination".to_owned(),
                    value: dest.to_string_lossy().into_owned(),
                })
                .expect("merge.set destination should succeed");
            self.app.adopt(reply.state);
        }

        let actual_dest = self.app.state.global.destination.clone();
        assert!(
            !actual_dest.is_empty(),
            "destination must be non-empty before merge.run"
        );

        self.app.clear_message();
        let started = self
            .core
            .ask(mkvtui::wire::Run {
                overwrite: false,
                allow_incomplete: false,
            })
            .expect("merge.run should succeed");
        self.app.adopt(started.state);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while self.app.state.muxing && std::time::Instant::now() < deadline {
            mkvtui::session::drain_notifications(&mut self.core, &mut self.app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        mkvtui::session::drain_notifications(&mut self.core, &mut self.app);

        assert!(
            !self.app.state.muxing,
            "mux timed out; message: {:?}",
            self.app.message()
        );
        assert!(
            matches!(
                self.app.message(),
                Some(msg) if msg == "muxing finished" || msg.contains("warning")
            ),
            "mux did not finish cleanly: {:?}",
            self.app.message()
        );

        let mkvmerge = common::mkvmerge_binary().expect("mkvmerge binary");
        let probed = Command::new(&mkvmerge)
            .args(["-J", &actual_dest])
            .output()
            .expect("mkvmerge -J should execute");
        assert!(
            probed.status.success(),
            "mkvmerge -J failed on {actual_dest}: {}",
            String::from_utf8_lossy(&probed.stderr)
        );
        serde_json::from_slice(&probed.stdout).expect("mkvmerge -J json")
    }

    /// The cursor onto the nth audio track of the table.
    fn onto_audio(&mut self, which: usize) -> String {
        let rows = self.app.rows().len();
        let mut seen = 0;

        for at in 0..rows {
            let audio = match self.app.rows()[at] {
                app::Row::Stream(index) => self
                    .app
                    .state
                    .track(index)
                    .filter(|track| track.kind == "audio"),
                _ => None,
            };

            if let Some(track) = audio {
                if seen == which {
                    let id = track.id.clone();
                    self.app.tracks.move_to(at, rows, rows);
                    return id;
                }
                seen += 1;
            }
        }

        panic!("no audio track {which} in the table");
    }

    fn act(&mut self, action: Action) {
        if let Some(request) = self.app.act(action) {
            mkvtui::session::apply(
                &mut self.core,
                &mut self.encoder,
                &mut self.app,
                request,
                &mut self.reordering,
            );
        }
    }

    fn key(&mut self, code: KeyCode) {
        if let Some(request) = self
            .app
            .key_in_encode(code, crossterm::event::KeyModifiers::NONE)
        {
            mkvtui::session::apply(
                &mut self.core,
                &mut self.encoder,
                &mut self.app,
                request,
                &mut self.reordering,
            );
        }
    }

    /// Pumps notifications until the encode finishes, as the event loop does.
    ///
    /// Waits on the pending job rather than on `encoding.running()`. A two
    /// second encode can finish before the first poll, so "it was running and
    /// then it was not" is a state this may never observe -- which is a race,
    /// and a test that races is a test that will lie eventually. The pending
    /// job is set when the encode is asked for and taken when it lands, so it
    /// is true for the whole interval rather than for an instant of it.
    fn settle(&mut self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);

        while std::time::Instant::now() < deadline {
            mkvtui::session::drain_encoder(&mut self.core, &mut self.encoder, &mut self.app);
            mkvtui::session::drain_notifications(&mut self.core, &mut self.app);

            if self.app.pending_encode().is_none() {
                return;
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        panic!(
            "the encode never finished; last message: {:?}",
            self.app.message()
        );
    }

    fn track(&self, id: &str) -> &mkvtui::model::Track {
        self.app
            .state
            .tracks
            .iter()
            .find(|track| track.id == id)
            .expect("the track is still listed")
    }

    fn position(&self, id: &str) -> usize {
        self.app
            .state
            .tracks
            .iter()
            .position(|track| track.id == id)
            .expect("the track is still listed")
    }
}

#[test]
fn re_encoding_a_track_replaces_it_in_the_table() {
    let Some((mut harness, _scratch)) = Harness::start() else {
        return;
    };

    // The *first* audio track, and there are two.
    //
    // Both halves of that matter. Two, so "it replaced an audio track" is not
    // enough to pass. The first, so the produced track -- which `addFiles`
    // appends to the end -- has to be walked up past the other one to reach its
    // place. Encoding the last track instead left the new one already adjacent,
    // and deleting the entire move loop still passed.
    let original = harness.onto_audio(0);
    let other = harness.onto_audio(1);
    harness.onto_audio(0);

    let before = harness.app.state.tracks.len();
    let chapters_before = harness
        .app
        .state
        .tracks
        .iter()
        .filter(|track| track.kind == "chapters")
        .count();
    assert_eq!(
        chapters_before, 1,
        "the fixture should be a film with chapters"
    );

    harness.act(Action::Encode);
    assert!(
        harness.app.encoding().is_some(),
        "the box did not open: {:?}",
        harness.app.message()
    );

    // Onto an encoder that has a rate to set. Which one that is depends on the
    // ffmpeg on this machine, so it is walked to rather than counted to -- the
    // list's first entry used to be a synthetic "copy" and no longer is.
    for _ in 0..20 {
        if harness
            .app
            .encoding()
            .is_some_and(|setup| setup.takes_bitrate())
        {
            break;
        }
        harness.key(KeyCode::Down);
    }

    let wanted = harness
        .app
        .encoding()
        .and_then(|setup| {
            setup
                .choices()
                .get(setup.at())
                .and_then(|c| c.name().map(str::to_owned))
        })
        .expect("a named encoder");

    let setup = harness.app.encoding().expect("the box is still open");
    assert!(setup.takes_bitrate(), "this encoder should offer a rate");

    // Enter the Bitrate panel via Right, step Up to a lower rung, then Enter to encode.
    let was = harness.app.encoding().expect("the box").bitrate();
    harness.key(KeyCode::Right);
    harness.key(KeyCode::Up);
    let stepped = harness.app.encoding().expect("the box").bitrate();
    assert!(
        stepped < was,
        "up in Bitrate did not move down the ladder: {was}k then {stepped}k"
    );

    // The codec asked for is still the codec chosen. Reaching the rate used to
    // drag the selection to the bottom of the list, so this ran `libmp3lame`
    // when `libopus` was picked -- and nothing here noticed, because the old
    // version of this test committed without ever asking.
    assert_eq!(
        harness.app.encoding().and_then(|setup| {
            setup
                .choices()
                .get(setup.at())
                .and_then(|c| c.name().map(str::to_owned))
        }),
        Some(wanted),
        "choosing the rate changed the codec"
    );

    // And one enter runs it, from wherever the cursor is -- with the codec that
    // was asked for, which is the part that was silently wrong.
    harness.key(KeyCode::Enter);
    assert!(
        harness.app.encoding().is_none(),
        "the box stayed open: {:?}",
        harness.app.message()
    );

    harness.settle();

    // What a user looks at, in order.
    assert!(
        harness.app.state.tracks.len() > before,
        "nothing was added: {:?}",
        harness.app.message()
    );

    let made = harness
        .app
        .state
        .tracks
        .iter()
        .find(|track| harness.app.made_from(&track.id) == Some(original.as_str()))
        .map(|track| track.id.clone())
        .unwrap_or_else(|| {
            panic!(
                "no track is recorded as derived from the one encoded: {:?}",
                harness.app.message()
            )
        });

    assert!(harness.track(&made).copy, "the new track is not ticked");
    assert!(
        !harness.track(&original).copy,
        "the original is still ticked"
    );
    assert!(harness.track(&other).copy, "the wrong track was unticked");

    assert_eq!(
        harness.position(&made),
        harness.position(&original) + 1,
        "the new track is not beside the one it replaces"
    );

    // And what came back is a track, not the film. ffmpeg copies chapters from
    // the input by default, so the produced file arrived with the whole list --
    // and since it joins the configuration *beside* the source, which still has
    // it, mkvmerge concatenates the two and writes both: four chapters out of a
    // two-chapter film.
    //
    // Counted in the configuration rather than in the file, because that is
    // where it does the damage and where a person would see it.
    let chapters_after = harness
        .app
        .state
        .tracks
        .iter()
        .filter(|track| track.kind == "chapters")
        .count();
    assert_eq!(
        chapters_after, chapters_before,
        "the encode brought the film's chapters back with the track"
    );

    // One row, and it is the track. A second row from the produced file is
    // something that came with it that should not have.
    // Two rows, and what the second one is matters. The produced file used to
    // arrive with three: the track, a tags row and a *global*-tags row holding
    // ffmpeg's file-level `ENCODER` stamp -- a claim about the eventual film,
    // which mkvmerge would have carried into the mux.
    //
    // What is left is the track and one tags row, which the matroska muxer
    // writes whatever it is told: the new track's DURATION, with the encoder
    // that made it. Both are true of the file in hand, which is the line -- what
    // came from somewhere else goes, what this file has to say stays.
    let kinds: Vec<&str> = harness
        .app
        .state
        .tracks
        .iter()
        .map(|track| track.kind.as_str())
        .collect();

    assert_eq!(
        harness.app.state.tracks.len(),
        before + 2,
        "the encode brought more than a track: {kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "global-tags").count(),
        1,
        "the produced file brought a global-tags row of its own: {kinds:?}"
    );

    let streams = kinds.iter().filter(|kind| **kind == "audio").count();
    assert_eq!(
        streams, 3,
        "the encode added something other than one audio track: {kinds:?}"
    );

    // One undo takes back the whole encoded installation: removing the produced
    // file/tracks and restoring the original tick in a single step.
    harness.act(Action::Undo);

    assert!(
        harness.track(&original).copy,
        "undo did not put the original back"
    );
    assert!(
        harness.app.state.tracks.iter().all(|track| track.id != made),
        "undo left the encoded replacement in the table"
    );
    assert!(
        harness.track(&other).copy,
        "undo disturbed a track it had nothing to do with"
    );
}

#[test]
fn mp4_divergent_track_id_edit_reorder_encode_and_mux() {
    let scratch = scratch();
    let srt = scratch.path().join("sub.srt");
    common::write_srt(&srt);
    let source = scratch.path().join("divergent.mp4");
    let srt_arg = srt.to_string_lossy().into_owned();
    let args = [
        "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.5",
        "-i", &srt_arg,
        "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono",
        "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo",
        "-t", "0.5",
        "-map", "0:v:0", "-map", "1:s:0", "-map", "2:a:0", "-map", "3:a:0",
        "-c:v", "mpeg4", "-c:s", "mov_text", "-c:a", "aac",
        "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=jpn",
        "-timecode", "01:00:00:00",
    ];
    if !run_ffmpeg(&args, &source, "ffmpeg could not create divergent mp4") {
        return;
    }

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &source) else {
        return;
    };

    // Audio tracks sit after video + mov_text (`track_id`s 2 and 3 vs 0-based `audio_index` 0 and 1).
    let eng_id = harness.onto_audio(0);
    let jpn_id = harness.onto_audio(1);
    assert!(
        harness.track(&jpn_id).track_id().unwrap_or(0) >= 3,
        "expected divergent track_id >= 3 on second audio stream"
    );

    // Reorder the second (stereo jpn) audio track above the first (mono eng),
    // and edit metadata on it before encoding.
    let moved = harness
        .core
        .ask(mkvtui::wire::MoveTracks {
            tracks: vec![jpn_id.clone()],
            direction: mkvtui::wire::Direction::Up,
            after_move: None,
        })
        .expect("moveTracks up should succeed");
    harness.app.adopt(moved.state);

    let mut props = serde_json::Map::new();
    props.insert(
        "name".to_owned(),
        serde_json::Value::String("Director Commentary".to_owned()),
    );
    props.insert(
        "language".to_owned(),
        serde_json::Value::String("de".to_owned()),
    );
    props.insert("commentary".to_owned(), serde_json::Value::Bool(true));
    props.insert("default".to_owned(), serde_json::Value::Bool(true));
    let edited = harness
        .core
        .ask(mkvtui::wire::SetTrack {
            tracks: vec![jpn_id.clone()],
            props,
        })
        .expect("setTrack should succeed");
    harness.app.adopt(edited.state);

    // Focus the moved & edited `jpn_id` row (now audio 0 in table order) and encode it.
    let focused = harness.onto_audio(0);
    assert_eq!(focused, jpn_id);
    let replacement = harness.encode_focused_audio(&jpn_id);

    // Replacement must inherit the edited metadata/flags while keeping original untouched-copy=false.
    let rep_track = harness.track(&replacement);
    assert!(rep_track.copy, "replacement should be ticked");
    assert!(!harness.track(&jpn_id).copy, "original should be unticked");
    assert!(harness.track(&eng_id).copy, "other audio must stay ticked");
    let rep_stream = rep_track.stream().expect("stream");
    assert_eq!(rep_stream.name(), "Director Commentary");
    assert_eq!(rep_stream.language(), "de");
    assert!(rep_stream.default());
    assert!(rep_track.settings.commentary);

    // Run real mkvmerge via merge.run and inspect the muxed container.
    let out_mkv = scratch.path().join("muxed.mkv");
    let probed = harness.mux_and_reidentify(Some(&out_mkv));
    let out_tracks = probed["tracks"].as_array().expect("tracks array");
    let audio_tracks: Vec<&serde_json::Value> = out_tracks
        .iter()
        .filter(|t| t["type"].as_str() == Some("audio"))
        .collect();
    assert_eq!(
        audio_tracks.len(),
        2,
        "expected exactly 2 audio tracks in output: {out_tracks:?}"
    );
    assert_eq!(
        out_tracks
            .iter()
            .filter(|t| t["type"].as_str() == Some("video"))
            .count(),
        1
    );
    assert_eq!(
        out_tracks
            .iter()
            .filter(|t| t["type"].as_str() == Some("subtitles"))
            .count(),
        1
    );

    let first_audio = audio_tracks[0];
    let second_audio = audio_tracks[1];
    assert_eq!(
        first_audio["properties"]["audio_channels"].as_u64(),
        Some(2),
        "reordered+encoded stereo stream should remain 2ch (not mono eng): {first_audio:?}"
    );
    assert!(
        first_audio["codec"]
            .as_str()
            .is_some_and(|c| c != "AAC"),
        "encoded track should no longer be AAC: {first_audio:?}"
    );
    assert_eq!(
        first_audio["properties"]["track_name"].as_str(),
        Some("Director Commentary")
    );
    assert_eq!(
        first_audio["properties"]["language"].as_str(),
        Some("ger")
    );
    assert_eq!(
        first_audio["properties"]["flag_commentary"].as_bool(),
        Some(true)
    );
    assert_eq!(
        first_audio["properties"]["default_track"].as_bool(),
        Some(true)
    );
    assert_eq!(
        second_audio["properties"]["audio_channels"].as_u64(),
        Some(1),
        "untouched eng stream must remain mono: {second_audio:?}"
    );
}

#[cfg(unix)]
#[test]
fn gnarly_readonly_symlink_path_encode_and_mux() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct RestorePerms(std::path::PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    let scratch = scratch();
    let ro_dir = scratch.path().join("real/sub/ro");
    let other_dir = scratch.path().join("real/sub/other");
    std::fs::create_dir_all(&ro_dir).expect("ro dir");
    std::fs::create_dir_all(&other_dir).expect("other dir");
    let link = scratch.path().join("link");
    symlink(&other_dir, &link).expect("symlink");

    let real_source = ro_dir.join("-odd @name #1.mkv");
    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo",
            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono",
            "-t", "0.4", "-map", "0:a", "-map", "1:a", "-c:a", "flac",
        ],
        &real_source,
        "ffmpeg could not create gnarly mkv",
    ) {
        return;
    }

    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod 0o555");
    let _restore = RestorePerms(ro_dir.clone());

    let symlink_source =
        mkvtui::paths::absolutize(&link.join("../ro/-odd @name #1.mkv").to_string_lossy());
    let Some(mut harness) = Harness::start_with_source(scratch.path(), Path::new(&symlink_source))
    else {
        return;
    };

    let original = harness.onto_audio(0);
    let replacement = harness.encode_focused_audio(&original);
    let replacement_file = harness
        .track(&replacement)
        .file
        .as_deref()
        .and_then(|fid| harness.app.state.files.iter().find(|f| f.id == fid))
        .map(|f| std::path::PathBuf::from(&f.file_name))
        .expect("replacement file path");

    // On non-root Unix, read-only source dir must route the encoded file into fallback dir.
    assert_ne!(
        replacement_file.parent(),
        Some(ro_dir.as_path()),
        "encoded output should not be written in read-only source dir"
    );

    let writable_dest = scratch.path().join("gnarly_out.mkv");
    let probed = harness.mux_and_reidentify(Some(&writable_dest));
    let audio_tracks: Vec<&serde_json::Value> = probed["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .filter(|t| t["type"].as_str() == Some("audio"))
        .collect();
    assert_eq!(audio_tracks.len(), 2, "expected 2 audio tracks in gnarly mux");

    let _ = std::fs::remove_file(&replacement_file);
}

#[test]
fn near_name_max_utf8_stem_encode_and_mux() {
    let scratch = scratch();
    // 82 * 'é' = 164 NFC bytes (246 NFD bytes on APFS) + ".mkv" (4B) = 250 NFD bytes <= 255.
    let stem = "é".repeat(82);
    let source = scratch.path().join(format!("{stem}.mkv"));
    if !run_ffmpeg(
        &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.3", "-c:a", "flac"],
        &source,
        "ffmpeg could not create long utf8 mkv",
    ) {
        return;
    }

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &source) else {
        return;
    };

    let original = harness.onto_audio(0);
    let _replacement = harness.encode_focused_audio(&original);

    // Let core choose the auto-derived unique destination and verify it fits NAME_MAX even on NFD APFS.
    let auto_dest = harness.app.state.global.destination.clone();
    let dest_name = Path::new(&auto_dest)
        .file_name()
        .and_then(|n| n.to_str())
        .expect("valid UTF-8 destination name");
    assert!(
        dest_name.len() <= 240,
        "auto destination exceeded 240 bytes: {}",
        dest_name.len()
    );

    let probed = harness.mux_and_reidentify(None);
    assert_eq!(
        probed["tracks"].as_array().map_or(0, Vec::len),
        1,
        "expected 1 muxed audio track at {auto_dest}"
    );
}

#[test]
fn incompatible_lossless_alac_on_71_refuses_and_keeps_project_intact() {
    let scratch = scratch();
    let source = scratch.path().join("seven_one.mka");
    if !run_ffmpeg(
        &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=7.1", "-t", "0.2", "-c:a", "flac"],
        &source,
        "ffmpeg could not create 7.1 flac fixture",
    ) {
        return;
    }

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &source) else {
        return;
    };

    harness.act(Action::Encode);
    let setup = harness.app.encoding().expect("encoding dialog opens");
    let alac_index = setup
        .choices()
        .iter()
        .position(|c| c.name() == Some("alac"));
    let Some(alac_index) = alac_index else {
        common::skip_or_fail("no alac encoder in ffmpeg build");
        return;
    };
    while harness.app.encoding().is_some_and(|s| s.at() < alac_index) {
        harness.key(KeyCode::Down);
    }
    while harness.app.encoding().is_some_and(|s| s.at() > alac_index) {
        harness.key(KeyCode::Up);
    }
    let alac_setup = harness.app.encoding().expect("encoding dialog still open");
    assert_eq!(
        alac_setup.active_channel_options(),
        vec![
            encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Surround51),
            encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Stereo),
            encode_protocol::ChannelPlan::Downmix(encode_protocol::DownmixTarget::Mono),
        ],
        "TUI must omit impossible keep (8 ch) on alac for 7.1 input"
    );
    assert_eq!(
        alac_setup.selected_plan(),
        mkvtui::app::SelectedPlan::Plan(encode_protocol::ChannelPlan::Downmix(
            encode_protocol::DownmixTarget::Surround51
        ))
    );

    // Even when a caller bypasses the TUI and sends `ChannelPlan::Keep`, the sidecar still refuses.
    let orig_id = harness.app.state.tracks[0].id.clone();
    let track_count_before = harness.app.state.tracks.len();
    harness.app.stop_encoding();
    mkvtui::session::apply(
        &mut harness.core,
        &mut harness.encoder,
        &mut harness.app,
        mkvtui::command::Request::Encode {
            track: orig_id.clone(),
            spec: encode_protocol::EncodeSpec::no_bitrate(
                encode_protocol::CodecName::parse("alac").unwrap(),
                encode_protocol::ChannelPlan::Keep,
            ),
        },
        &mut None,
    );
    assert!(
        harness.app.pending_encode().is_none(),
        "refused encode stayed pending"
    );
    assert!(
        harness
            .app
            .message()
            .is_some_and(|m| m.contains("refused") && m.contains("7.1")),
        "expected layout refusal banner, got {:?}",
        harness.app.message()
    );
    assert_eq!(harness.app.state.tracks.len(), track_count_before);
    assert!(harness.track(&orig_id).copy, "original track should remain ticked");
}

#[test]
fn vob_mpeg_ps_encodes_requested_track_by_stream_identity_and_after_reorder() {
    let scratch = scratch();
    let vob = scratch.path().join("two.vob");
    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=330:r=48000:d=1",
            "-f", "lavfi", "-i", "sine=f=880:r=48000:d=1",
            "-map", "0:a:0", "-map", "1:a:0",
            "-c:a:0", "mp2", "-ac:a:0", "1", "-b:a:0", "192k",
            "-c:a:1", "ac3", "-ac:a:1", "2", "-b:a:1", "384k",
            "-f", "vob",
        ],
        &vob,
        "ffmpeg could not create two.vob",
    ) {
        return;
    }

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &vob) else {
        return;
    };

    assert_eq!(
        harness.app.state.files[0].container_id,
        "MPEG program stream",
        "expected stable containerId for MPEG-PS"
    );
    // Simulate a non-English display catalog (e.g. German) to prove stream identity
    // does not rely on `container` remaining English.
    harness.app.state.files[0].container = "MPEG-Programmdatenstrom".to_owned();
    assert!(
        harness.app.state.files[0].requires_stream_identity(),
        "expected MPEG program stream identity even with localized container {:?}",
        harness.app.state.files[0].container
    );

    // mkvmerge sorts AC-3 (0xbd/0x80, 880 Hz stereo) before MP2 (0xc0, 330 Hz mono),
    // opposite of ffmpeg's packet-discovery order.
    let ac3_id = harness.onto_audio(0);
    let mp2_id = harness.onto_audio(1);
    assert_eq!(
        harness.track(&ac3_id).properties.get("stream_id").and_then(|v| v.as_u64()),
        Some(0xbd)
    );
    assert_eq!(
        harness.track(&ac3_id).properties.get("sub_stream_id").and_then(|v| v.as_u64()),
        Some(0x80)
    );
    assert_eq!(
        harness.track(&mp2_id).properties.get("stream_id").and_then(|v| v.as_u64()),
        Some(0xc0)
    );

    // Encode core audio(0) (AC-3 880 Hz stereo) and verify replacement carries 880 Hz stereo.
    harness.onto_audio(0);
    let rep_ac3 = harness.encode_focused_audio(&ac3_id);
    assert_eq!(harness.position(&rep_ac3), harness.position(&ac3_id) + 1);
    assert!(!harness.track(&ac3_id).copy);
    assert!(harness.track(&mp2_id).copy);

    let rep_ac3_file = harness
        .track(&rep_ac3)
        .file
        .as_deref()
        .and_then(|fid| harness.app.state.files.iter().find(|f| f.id == fid))
        .map(|f| std::path::PathBuf::from(&f.file_name))
        .expect("replacement ac3 file path");
    let (ch_ac3, pcm_ac3) = decode_audio_stream_pcm(&rep_ac3_file, "0:a:0");
    assert_eq!(ch_ac3, 2, "expected 2 channels for encoded AC-3 track");
    let e880 = tone_energy(&pcm_ac3, ch_ac3, 48_000.0, 880.0);
    let e330 = tone_energy(&pcm_ac3, ch_ac3, 48_000.0, 330.0);
    assert!(
        e880 > e330 * 10.0,
        "core track 0 (AC-3) encoded wrong stream! e880={e880} e330={e330}"
    );

    // Single Undo restores original AC-3 tick and removes replacement file.
    harness.act(Action::Undo);
    assert!(harness.track(&ac3_id).copy);
    assert!(harness.app.state.tracks.iter().all(|t| t.id != rep_ac3));

    // Reorder MP2 above AC-3, encode MP2 (330 Hz mono), mux, and verify 330 Hz mono in output MKV.
    let moved = harness
        .core
        .ask(mkvtui::wire::MoveTracks {
            tracks: vec![mp2_id.clone()],
            direction: mkvtui::wire::Direction::Up,
            after_move: None,
        })
        .expect("moveTracks up");
    harness.app.adopt(moved.state);
    assert_eq!(harness.onto_audio(0), mp2_id);

    let rep_mp2 = harness.encode_focused_audio(&mp2_id);
    assert_eq!(harness.position(&rep_mp2), harness.position(&mp2_id) + 1);
    assert!(!harness.track(&mp2_id).copy);
    assert!(harness.track(&ac3_id).copy);

    let out_mkv = scratch.path().join("vob_muxed.mkv");
    let probed = harness.mux_and_reidentify(Some(&out_mkv));
    let audio_tracks: Vec<&serde_json::Value> = probed["tracks"]
        .as_array()
        .expect("tracks array")
        .iter()
        .filter(|t| t["type"].as_str() == Some("audio"))
        .collect();
    assert_eq!(audio_tracks.len(), 2, "expected 2 muxed audio tracks: {audio_tracks:?}");
    assert_eq!(audio_tracks[0]["properties"]["audio_channels"].as_u64(), Some(1));
    assert_eq!(audio_tracks[1]["properties"]["audio_channels"].as_u64(), Some(2));

    let (ch_mux0, pcm_mux0) = decode_audio_stream_pcm(&out_mkv, "0:a:0");
    assert_eq!(ch_mux0, 1);
    let e330_mux0 = tone_energy(&pcm_mux0, ch_mux0, 48_000.0, 330.0);
    let e880_mux0 = tone_energy(&pcm_mux0, ch_mux0, 48_000.0, 880.0);
    assert!(
        e330_mux0 > e880_mux0 * 10.0,
        "muxed encoded MP2 track carried wrong tone! e330={e330_mux0} e880={e880_mux0}"
    );
}

fn first_video_audio_packet_pts_s(path: &Path) -> (f64, f64) {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=index,codec_type:packet=stream_index,pts_time",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .expect("ffprobe should run");
    assert!(
        out.status.success(),
        "ffprobe failed on {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).expect("ffprobe json");
    let mut video_idx = None;
    let mut audio_idx = None;
    for stream in info["streams"].as_array().expect("streams array") {
        let idx = stream["index"].as_u64();
        match stream["codec_type"].as_str() {
            Some("video") if video_idx.is_none() => video_idx = idx,
            Some("audio") if audio_idx.is_none() => audio_idx = idx,
            _ => {}
        }
    }
    let video_idx = video_idx.expect("video stream");
    let audio_idx = audio_idx.expect("audio stream");

    let mut first_video = None;
    let mut first_audio = None;
    for pkt in info["packets"].as_array().expect("packets array") {
        let Some(si) = pkt["stream_index"].as_u64() else {
            continue;
        };
        let Some(pts) = pkt["pts_time"].as_str().and_then(|s| s.parse::<f64>().ok()) else {
            continue;
        };
        if si == video_idx && first_video.is_none() {
            first_video = Some(pts);
        } else if si == audio_idx && first_audio.is_none() {
            first_audio = Some(pts);
        }
        if first_video.is_some() && first_audio.is_some() {
            break;
        }
    }
    (
        first_video.expect("first video packet pts"),
        first_audio.expect("first audio packet pts"),
    )
}

#[test]
fn reencode_preserves_audio_sync_offset_and_does_not_double_single_container_offset() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };

    let scratch = scratch();
    let vid_0s = scratch.path().join("video_0s.mkv");
    let raw_flac = scratch.path().join("raw.flac");
    let audio_2s = scratch.path().join("audio_2s.mka");
    let single_0_2 = scratch.path().join("single_0_2.mkv");

    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "color=c=black:s=64x64:d=3:r=25", "-c:v", "libx264",
        ],
        &vid_0s,
        "ffmpeg could not create video_0s.mkv",
    ) {
        return;
    }
    if !run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=1", "-c:a", "flac"],
        &raw_flac,
        "ffmpeg could not create raw.flac",
    ) {
        return;
    }

    common::run_mkvmerge(
        &mkvmerge,
        &audio_2s,
        &["--sync", "0:2000", raw_flac.to_str().unwrap()],
    );
    common::run_mkvmerge(
        &mkvmerge,
        &single_0_2,
        &[
            vid_0s.to_str().unwrap(),
            "--sync",
            "0:2000",
            raw_flac.to_str().unwrap(),
        ],
    );

    // Part 1: separate 0s video + 2s FLAC track (baseline direct mux vs re-encode + install).
    let Some(mut harness) = Harness::start_with_source(scratch.path(), &vid_0s) else {
        return;
    };
    let added = harness
        .core
        .ask(mkvtui::wire::AddFiles {
            paths: vec![audio_2s.to_string_lossy().into_owned()],
            select: None,
            attachments: Vec::new(),
        })
        .expect("add audio_2s.mka")
        .state;
    harness.app.adopt(added);

    let direct_out = scratch.path().join("direct.mkv");
    harness.mux_and_reidentify(Some(&direct_out));
    let (dir_v, dir_a) = first_video_audio_packet_pts_s(&direct_out);
    assert!(dir_v.abs() < 0.05, "direct video start expected ~0s, got {dir_v}");
    assert!((dir_a - 2.0).abs() < 0.05, "direct audio start expected ~2s, got {dir_a}");

    let audio_id = harness.onto_audio(0);
    let rep_id = harness.encode_focused_audio(&audio_id);
    assert!(!harness.track(&audio_id).copy);
    assert!(harness.track(&rep_id).copy);

    let reenc_out = scratch.path().join("reencoded.mkv");
    harness.mux_and_reidentify(Some(&reenc_out));
    let (enc_v, enc_a) = first_video_audio_packet_pts_s(&reenc_out);
    assert!(enc_v.abs() < 0.05, "re-encoded video start expected ~0s, got {enc_v}");
    assert!(
        (enc_a - 2.0).abs() < 0.05,
        "re-encoded audio lost 2s sync offset: expected ~2s, got {enc_a}"
    );

    // Undo restores original; setting +500ms user delay then re-encoding composes to ~2.5s.
    harness.act(Action::Undo);
    let edited = harness
        .core
        .ask(mkvtui::wire::SetTrack {
            tracks: vec![audio_id.clone()],
            props: serde_json::json!({ "delay": "500" }).as_object().unwrap().clone(),
        })
        .expect("set delay 500ms");
    harness.app.adopt(edited.state);
    harness.onto_audio(0);
    let rep_delayed_id = harness.encode_focused_audio(&audio_id);
    assert_eq!(harness.track(&rep_delayed_id).settings.delay, "500");

    let delayed_out = scratch.path().join("delayed.mkv");
    harness.mux_and_reidentify(Some(&delayed_out));
    let (del_v, del_a) = first_video_audio_packet_pts_s(&delayed_out);
    assert!(del_v.abs() < 0.05, "delayed video start expected ~0s, got {del_v}");
    assert!(
        (del_a - 2.5).abs() < 0.05,
        "expected composed 2.5s audio offset, got {del_a}"
    );

    // Part 2: single-container MKV with 0s video + 2s audio must stay at ~2s (never doubled to 4s).
    let Some(mut single_harness) = Harness::start_with_source(scratch.path(), &single_0_2) else {
        return;
    };
    let single_audio_id = single_harness.onto_audio(0);
    single_harness.encode_focused_audio(&single_audio_id);
    let single_out = scratch.path().join("single_reencoded.mkv");
    single_harness.mux_and_reidentify(Some(&single_out));
    let (sin_v, sin_a) = first_video_audio_packet_pts_s(&single_out);
    assert!(sin_v.abs() < 0.05, "single-container video start expected ~0s, got {sin_v}");
    assert!(
        (sin_a - 2.0).abs() < 0.05,
        "single-container audio expected ~2s (not doubled to 4s), got {sin_a}"
    );
}

#[test]
fn mpeg_ts_encodes_requested_track_by_pid_when_mkvmerge_drops_earlier_audio() {
    let scratch = scratch();
    let ts = scratch.path().join("opus_ac3.ts");
    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
            "-f", "lavfi", "-i", "sine=f=880:r=44100:d=1",
            "-map", "0:a:0", "-map", "1:a:0",
            "-c:a:0", "libopus", "-ac:a:0", "1",
            "-c:a:1", "ac3", "-ac:a:1", "2", "-b:a:1", "192k",
            "-f", "mpegts",
        ],
        &ts,
        "ffmpeg could not create opus+ac3 .ts fixture",
    ) {
        return;
    }

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &ts) else {
        return;
    };

    // mkvmerge drops unsupported Opus (PID 0x100) and surfaces only AC-3 (PID 0x101) as audio(0),
    // while ffmpeg lists Opus first (#0:0) and AC-3 second (#0:1).
    let audio_tracks: Vec<&mkvtui::model::Track> = harness
        .app
        .state
        .tracks
        .iter()
        .filter(|t| t.kind == "audio")
        .collect();
    assert_eq!(audio_tracks.len(), 1, "expected only AC-3 in mkvmerge state");
    assert_eq!(harness.app.state.files[0].container_id, "MPEG transport stream");
    let ac3_id = harness.onto_audio(0);
    let rep_id = harness.encode_focused_audio(&ac3_id);

    let rep_file = harness
        .track(&rep_id)
        .file
        .as_deref()
        .and_then(|fid| harness.app.state.files.iter().find(|f| f.id == fid))
        .map(|f| std::path::PathBuf::from(&f.file_name))
        .expect("replacement ac3 path");
    let (ch, pcm) = decode_audio_stream_pcm(&rep_file, "0:a:0");
    assert_eq!(ch, 2, "must encode stereo AC-3 PID rather than mono Opus PID");
    let e880 = tone_energy(&pcm, ch, 48_000.0, 880.0);
    let e440 = tone_energy(&pcm, ch, 48_000.0, 440.0);
    assert!(
        e880 > e440 * 10.0,
        "MPEG-TS re-encode encoded wrong PID! e880={e880} e440={e440}"
    );
}

#[test]
fn matroska_swap_refuses_before_probe_and_before_encode() {
    let scratch = scratch();
    let two_tones = scratch.path().join("two_tones.mkv");
    let swapped = scratch.path().join("swapped.mkv");

    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
            "-f", "lavfi", "-i", "sine=f=880:r=48000:d=1",
            "-map", "0:a:0", "-map", "1:a:0",
            "-c:a", "flac",
        ],
        &two_tones,
        "ffmpeg could not create two_tones.mkv",
    ) {
        return;
    }
    if !run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=880:r=48000:d=1",
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
            "-map", "0:a:0", "-map", "1:a:0",
            "-c:a", "flac",
        ],
        &swapped,
        "ffmpeg could not create swapped.mkv",
    ) {
        return;
    }

    let orig_bytes = std::fs::read(&two_tones).expect("read original two_tones.mkv");
    let swapped_bytes = std::fs::read(&swapped).expect("read swapped.mkv");

    let Some(mut harness) = Harness::start_with_source(scratch.path(), &two_tones) else {
        return;
    };

    let t0_id = harness.onto_audio(0);

    // 1. Swap file on disk BEFORE Action::Encode (before probing): must refuse before mtx-encode runs.
    std::fs::write(&two_tones, &swapped_bytes).expect("swap two_tones.mkv before probe");
    harness.act(Action::Encode);
    assert!(
        harness.app.encoding().is_none(),
        "swapped Matroska file must not open encode dialog"
    );
    let msg = harness.app.message().unwrap_or_default();
    assert!(
        msg.contains("UID mismatch") || msg.contains("reopen"),
        "expected binding mismatch alert before probe, got {msg:?}"
    );

    // 2. Restore original file, open encode dialog (probing 440 Hz), then swap BEFORE confirming encode.
    std::fs::write(&two_tones, &orig_bytes).expect("restore two_tones.mkv before dialog");
    harness.onto_audio(0);
    harness.act(Action::Encode);
    assert!(
        harness.app.encoding().is_some(),
        "expected encode dialog to open on matching Matroska file: {:?}",
        harness.app.message()
    );

    std::fs::write(&two_tones, &swapped_bytes).expect("swap two_tones.mkv before encode confirm");
    harness.key(crossterm::event::KeyCode::Enter);
    assert!(
        harness.app.pending_encode().is_none(),
        "swapped Matroska file must not start mtx-encode"
    );
    let confirm_msg = harness.app.message().unwrap_or_default();
    assert!(
        confirm_msg.contains("UID mismatch") || confirm_msg.contains("reopen"),
        "expected binding mismatch alert before encode, got {confirm_msg:?}"
    );

    // 3. Restore original file and complete re-encode of t0: decoded PCM must carry 440 Hz, never 880 Hz.
    std::fs::write(&two_tones, &orig_bytes).expect("restore two_tones.mkv for final encode");
    harness.onto_audio(0);
    let rep_id = harness.encode_focused_audio(&t0_id);
    let rep_file = harness
        .track(&rep_id)
        .file
        .as_deref()
        .and_then(|fid| harness.app.state.files.iter().find(|f| f.id == fid))
        .map(|f| std::path::PathBuf::from(&f.file_name))
        .expect("replacement audio path");
    let (ch, pcm) = decode_audio_stream_pcm(&rep_file, "0:a:0");
    assert_dominant_tone(&pcm, ch, 48_000.0, 440.0, 880.0, 24_000, "matroska_swap final t0");
}

#[test]
fn two_tone_differential_reencode_move_edit_and_reopen() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    let scratch = scratch();
    let f440 = scratch.path().join("t440.flac");
    let f880 = scratch.path().join("t880.flac");
    if !run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=2", "-ac", "2", "-c:a", "flac"],
        &f440,
        "ffmpeg could not create t440.flac",
    ) || !run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=880:r=48000:d=2", "-ac", "2", "-c:a", "flac"],
        &f880,
        "ffmpeg could not create t880.flac",
    ) {
        return;
    }

    let source = scratch.path().join("paired_two_tones.mkv");
    let mkv_st = Command::new(&mkvmerge)
        .args([
            "-q",
            "-o",
            source.to_str().unwrap(),
            "--language", "0:eng",
            "--track-name", "0:Eng 440",
            f440.to_str().unwrap(),
            "--language", "0:jpn",
            "--track-name", "0:Jpn 880",
            f880.to_str().unwrap(),
        ])
        .status()
        .expect("run mkvmerge for two tones");
    assert!(mkv_st.success(), "mkvmerge failed for two_tones fixture");

    // Verify independent detector identifies each stream and rejects silent-tail truncation.
    let (ch0, pcm0) = decode_audio_stream_pcm(&source, "0:a:0");
    assert_dominant_tone(&pcm0, ch0, 48_000.0, 440.0, 880.0, 80_000, "fixture stream 0");
    let (ch1, pcm1) = decode_audio_stream_pcm(&source, "0:a:1");
    assert_dominant_tone(&pcm1, ch1, 48_000.0, 880.0, 440.0, 80_000, "fixture stream 1");
    let mut half_silent = pcm0.clone();
    let half_start = (half_silent.len() / (2 * ch0)) * ch0;
    half_silent[half_start..].fill(0.0);
    assert!(
        check_dominant_tone(&half_silent, ch0, 48_000.0, 440.0, 880.0, 80_000, "silent tail").is_err(),
        "late-window silence check must reject truncated audio tail"
    );

    let mut reopened_saved: Option<(std::path::PathBuf, f64, f64, String, String)> = None;
    for (idx, wanted_hz, other_hz, label, move_up) in [
        (0usize, 440.0, 880.0, "Edited English 440", false),
        (1usize, 880.0, 440.0, "Edited Japanese 880", true),
    ] {
        let Some(mut harness) = Harness::start_with_source(scratch.path(), &source) else {
            return;
        };
        let audio_ids: Vec<String> = harness
            .app
            .state
            .tracks
            .iter()
            .filter(|t| t.kind == "audio")
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(audio_ids.len(), 2);
        let target_id = audio_ids[idx].clone();
        let other_id = audio_ids[1 - idx].clone();

        // Exclude the non-selected track, rename the selected one, and move it past the sibling.
        let r1 = harness
            .core
            .ask(mkvtui::wire::SetCopy {
                tracks: vec![other_id],
                copy: false,
            })
            .expect("exclude sibling audio track");
        harness.app.adopt(r1.state);

        let mut props = serde_json::Map::new();
        props.insert("name".to_owned(), serde_json::json!(label));
        let r2 = harness
            .core
            .ask(mkvtui::wire::SetTrack {
                tracks: vec![target_id.clone()],
                props,
            })
            .expect("rename target track");
        harness.app.adopt(r2.state);

        let r3 = harness
            .core
            .ask(mkvtui::wire::MoveTracks {
                tracks: vec![target_id.clone()],
                direction: if move_up {
                    mkvtui::wire::Direction::Up
                } else {
                    mkvtui::wire::Direction::Down
                },
                after_move: None,
            })
            .expect("move target track");
        let moved_audio_ids: Vec<String> = r3
            .state
            .tracks
            .iter()
            .filter(|t| t.kind == "audio")
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(
            moved_audio_ids,
            vec![audio_ids[1].clone(), audio_ids[0].clone()],
            "MoveTracks (move_up={move_up}) must exchange the two audio rows"
        );
        harness.app.adopt(r3.state);

        // Move TUI cursor onto `target_id` after the row move, encode it, and check the installed file.
        let cursor_row = harness
            .app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|ti| harness.app.state.track(ti))
                    .is_some_and(|t| t.id == target_id)
            })
            .expect("target row after move");
        harness.app.tracks.move_to(cursor_row, harness.app.rows().len(), 10);
        let rep_id = harness.encode_focused_audio(&target_id);
        let rep_file = harness
            .track(&rep_id)
            .file
            .as_deref()
            .and_then(|fid| harness.app.state.files.iter().find(|f| f.id == fid))
            .map(|f| std::path::PathBuf::from(&f.file_name))
            .expect("installed replacement file");
        let (rep_ch, rep_pcm) = decode_audio_stream_pcm(&rep_file, "0:a:0");
        assert_dominant_tone(
            &rep_pcm,
            rep_ch,
            48_000.0,
            wanted_hz,
            other_hz,
            80_000,
            &format!("installed replacement {wanted_hz} Hz"),
        );
        let rep_probe = Command::new(&mkvmerge)
            .args(["-J", rep_file.to_str().unwrap()])
            .output()
            .expect("probe replacement audio codec_id");
        assert!(rep_probe.status.success(), "mkvmerge -J replacement failed");
        let rep_json: serde_json::Value =
            serde_json::from_slice(&rep_probe.stdout).expect("parse replacement -J json");
        let rep_codec_id = rep_json["tracks"][0]["properties"]["codec_id"]
            .as_str()
            .expect("replacement codec_id")
            .to_owned();
        assert_ne!(
            rep_codec_id, "A_FLAC",
            "replacement must be re-encoded rather than original A_FLAC"
        );

        let cfg_path = scratch.path().join(format!("moved_{idx}.mtxcfg"));
        harness
            .core
            .ask(mkvtui::wire::SaveConfig {
                path: cfg_path.to_string_lossy().into_owned(),
                persist_metadata: true,
            })
            .expect("save project after move+encode");
        if idx == 0 {
            reopened_saved = Some((
                cfg_path,
                wanted_hz,
                other_hz,
                label.to_owned(),
                rep_codec_id.clone(),
            ));
        }

        let out_path = scratch.path().join(format!("direct_mux_{idx}.mkv"));
        let out_json = harness.mux_and_reidentify(Some(&out_path));
        assert_eq!(out_json["tracks"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            out_json["tracks"][0]["properties"]["track_name"].as_str(),
            Some(label)
        );
        assert_eq!(
            out_json["tracks"][0]["properties"]["codec_id"].as_str(),
            Some(rep_codec_id.as_str())
        );
        let (mux_ch, mux_pcm) = decode_audio_stream_pcm(&out_path, "0:a:0");
        assert_dominant_tone(
            &mux_pcm,
            mux_ch,
            48_000.0,
            wanted_hz,
            other_hz,
            80_000,
            &format!("direct mux {wanted_hz} Hz"),
        );
    }

    // Reopen saved moved+encoded project in a fresh session and confirm identical mux output & metadata.
    let (saved_cfg, wanted_hz, other_hz, label, rep_codec_id) = reopened_saved.expect("saved cfg");
    let mut core2 = common::connect_core(scratch.path()).expect("connect second core");
    let state2 = core2
        .ask(mkvtui::wire::OpenConfig {
            path: saved_cfg.to_string_lossy().into_owned(),
        })
        .expect("reopen saved project");
    let (enc2, encoders2) = mkvtui::encoder::start(scratch.path());
    let mut app2 = App::new(state2);
    app2.learn_encoders(encoders2);
    let mut harness2 = Harness {
        core: core2,
        encoder: enc2,
        app: app2,
        reordering: None,
    };
    let reopen_out = scratch.path().join("reopened_mux.mkv");
    let reopen_json = harness2.mux_and_reidentify(Some(&reopen_out));
    assert_eq!(reopen_json["tracks"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        reopen_json["tracks"][0]["properties"]["track_name"].as_str(),
        Some(label.as_str())
    );
    assert_eq!(
        reopen_json["tracks"][0]["properties"]["codec_id"].as_str(),
        Some(rep_codec_id.as_str())
    );
    let (re_ch, re_pcm) = decode_audio_stream_pcm(&reopen_out, "0:a:0");
    assert_dominant_tone(
        &re_pcm,
        re_ch,
        48_000.0,
        wanted_hz,
        other_hz,
        80_000,
        "reopened mux 440 Hz",
    );
}

#[test]
fn reencode_downmix_51_to_stereo_and_71_to_51_through_tui() {
    let scratch = scratch();
    let src_71 = scratch.path().join("source71.mka");
    if !run_ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=7.1",
            "-t",
            "1",
            "-c:a",
            "flac",
        ],
        &src_71,
        "ffmpeg could not create 7.1 FLAC fixture",
    ) {
        return;
    }

    let drive_downmix = |harness: &mut Harness, codec_name: &str, expected_ch: u64, dest: &Path| {
        let track_id = harness
            .app
            .state
            .tracks
            .iter()
            .find(|t| t.kind == "audio")
            .expect("audio track")
            .id
            .clone();

        harness.act(Action::Encode);
        assert!(harness.app.encoding().is_some(), "encode dialog did not open");

        if !harness
            .app
            .encoding()
            .expect("dialog")
            .choices()
            .iter()
            .any(|c| c.name() == Some(codec_name))
        {
            harness.key(KeyCode::Char('a'));
        }
        let target = harness
            .app
            .encoding()
            .expect("dialog")
            .choices()
            .iter()
            .position(|c| c.name() == Some(codec_name))
            .unwrap_or_else(|| panic!("{codec_name} encoder not available"));
        while harness.app.encoding().is_some_and(|s| s.at() < target) {
            harness.key(KeyCode::Down);
        }
        while harness.app.encoding().is_some_and(|s| s.at() > target) {
            harness.key(KeyCode::Up);
        }

        // Navigate to the Channels panel (first `Down` picks 5.1 on 7.1, stereo on 5.1, mono on stereo).
        harness.key(KeyCode::Right);
        if harness
            .app
            .encoding()
            .expect("dialog")
            .panel()
            != mkvtui::app::EncodePanel::Channels
        {
            harness.key(KeyCode::Right);
        }
        assert_eq!(
            harness.app.encoding().expect("dialog").panel(),
            mkvtui::app::EncodePanel::Channels
        );
        harness.key(KeyCode::Down);
        assert_eq!(
            harness
                .app
                .encoding()
                .expect("dialog")
                .effective_channels(),
            Some(expected_ch as u16)
        );

        harness.key(KeyCode::Enter);
        harness.settle();
        assert!(
            harness
                .app
                .state
                .tracks
                .iter()
                .any(|t| harness.app.made_from(&t.id) == Some(track_id.as_str())),
            "replacement track was not installed: {:?}",
            harness.app.message()
        );

        let mux_json = harness.mux_and_reidentify(Some(dest));
        assert_eq!(
            mux_json["tracks"][0]["properties"]["audio_channels"].as_u64(),
            Some(expected_ch),
            "muxed audio_channels mismatch: {mux_json}"
        );
    };

    // 7.1 -> 5.1 through TUI using FLAC.
    let Some(mut h1) = Harness::start_with_source(scratch.path(), &src_71) else {
        return;
    };
    let out_51 = scratch.path().join("muxed_51.mkv");
    drive_downmix(&mut h1, "flac", 6, &out_51);

    // 5.1 -> stereo through TUI using libopus.
    let Some(mut h2) = Harness::start_with_source(scratch.path(), &out_51) else {
        return;
    };
    let out_20 = scratch.path().join("muxed_20.mkv");
    drive_downmix(&mut h2, "libopus", 2, &out_20);

    // stereo -> mono through TUI using libopus.
    let Some(mut h3) = Harness::start_with_source(scratch.path(), &out_20) else {
        return;
    };
    let out_10 = scratch.path().join("muxed_10.mkv");
    drive_downmix(&mut h3, "libopus", 1, &out_10);
}
