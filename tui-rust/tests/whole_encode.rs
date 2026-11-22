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

use mtx_tui::app::{self, Action, App};
use mtx_tui::core::client::Client;
use mtx_tui::model::State;

use crossterm::event::KeyCode;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("a repository root")
        .to_path_buf()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("mtx-whole-encode-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("a scratch directory");
    path
}

/// A file with two audio tracks, so that "the right one was replaced" is a
/// question with a wrong answer available -- and with chapters, so that "only
/// the track came back" is one too.
///
/// The chapters are what ffmpeg's defaults hand to anything reading the file:
/// a re-encode of one audio track used to produce a file carrying the whole
/// list, which then went into the mux beside the original that still had it.
fn a_file(at: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = at.join("source.mka");

    let chapters = at.join("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\n\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Opening\n\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Middle\n",
    )
    .ok()?;

    let made = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
        ])
        .arg("-i")
        .arg(&chapters)
        .args([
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
        ])
        .arg(&path)
        .status()
        .ok()?;

    made.success().then_some(path)
}

struct Harness {
    core: Client,
    encoder: Option<Client>,
    app: App,
    reordering: Option<mtx_tui::wire::MoveCheckpoint>,
}

impl Harness {
    fn start(name: &str) -> Option<(Self, std::path::PathBuf)> {
        let core_binary = root().join("src/mkvtoolnix-core/mkvtoolnix-core");
        if !core_binary.is_file() {
            eprintln!("skipping: mkvtoolnix-core is not built (rake apps:core)");
            return None;
        }

        let scratch = scratch(name);
        let source = a_file(&scratch)?;

        let config = scratch.join("prefs.ini");
        let environment = [
            ("MTXCORE_TEST_MODE", "1"),
            ("MKVTOOLNIX_GUI_STATE_DIR", scratch.to_str().unwrap_or("")),
            ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap_or("")),
        ];

        let mut core = Client::spawn(&core_binary, &environment, &scratch).ok()?;
        let (encoder, encoders) = mtx_tui::encoder::start(&scratch);

        if encoders.ready().is_none() {
            eprintln!("skipping: {:?}", encoders.why());
            return None;
        }

        // Through the same declaration the application uses, and typed on the way
        // back. A hand-built request here would be a mirror: it could keep
        // working while the app's own spelling drifted, which is how two defects
        // survived a green suite.
        let state: State = core
            .ask(mtx_tui::wire::AddFiles {
                paths: vec![source.to_string_lossy().into_owned()],
            })
            .ok()?;

        let mut app = App::new(state);
        app.learn_encoders(encoders);

        Some((
            Self {
                core,
                encoder,
                app,
                reordering: None,
            },
            scratch,
        ))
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
            mtx_tui::session::apply(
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
            mtx_tui::session::apply(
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
            mtx_tui::session::drain_encoder(&mut self.core, &mut self.encoder, &mut self.app);
            mtx_tui::session::drain_notifications(&mut self.core, &mut self.app);

            if self.app.pending_encode().is_none() {
                return;
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        panic!(
            "the encode never finished; last message: {:?}",
            self.app.message
        );
    }

    fn track(&self, id: &str) -> &mtx_tui::model::Track {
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
    let Some((mut harness, scratch)) = Harness::start("replaces") else {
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
        harness.app.message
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
        .and_then(|setup| setup.choices().get(setup.at()).and_then(|c| c.name.clone()))
        .expect("a named encoder");

    let setup = harness.app.encoding().expect("the box is still open");
    assert!(setup.takes_bitrate(), "this encoder should offer a rate");

    // The ladder is walked sideways, through the real key path -- which is the
    // half of this that a unit test on `Encode` cannot reach.
    let was = harness.app.encoding().expect("the box").bitrate();
    harness.key(KeyCode::Left);
    let stepped = harness.app.encoding().expect("the box").bitrate();
    assert!(
        stepped < was,
        "left did not move along the ladder: {was}k then {stepped}k"
    );

    // The codec asked for is still the codec chosen. Reaching the rate used to
    // drag the selection to the bottom of the list, so this ran `libmp3lame`
    // when `libopus` was picked -- and nothing here noticed, because the old
    // version of this test committed without ever asking.
    assert_eq!(
        harness
            .app
            .encoding()
            .and_then(|setup| setup.choices().get(setup.at()).and_then(|c| c.name.clone())),
        Some(wanted),
        "choosing the rate changed the codec"
    );

    // And one enter runs it, from wherever the cursor is -- with the codec that
    // was asked for, which is the part that was silently wrong.
    harness.key(KeyCode::Enter);
    assert!(
        harness.app.encoding().is_none(),
        "the box stayed open: {:?}",
        harness.app.message
    );

    harness.settle();

    // What a user looks at, in order.
    assert!(
        harness.app.state.tracks.len() > before,
        "nothing was added: {:?}",
        harness.app.message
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
                harness.app.message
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

    // Two undos put the ticks back where they were.
    //
    // `merge.addFiles` clears the undo stack, so the file itself cannot be
    // taken back -- but the choice of which track goes into the output can, and
    // that is the part worth changing your mind about. One `u` used to restore
    // the original and leave the substitute ticked as well: both in the output.
    for _ in 0..2 {
        harness.act(Action::Undo);
    }

    assert!(
        harness.track(&original).copy,
        "undo did not put the original back"
    );
    assert!(
        !harness.track(&made).copy,
        "undo left the substitute ticked as well"
    );
    assert!(
        harness.track(&other).copy,
        "undo disturbed a track it had nothing to do with"
    );

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn a_refused_encode_leaves_the_configuration_alone() {
    let Some((mut harness, scratch)) = Harness::start("refused") else {
        return;
    };
    let source = scratch.join("source.mka");

    let original = harness.onto_audio(0);
    let before = harness.app.state.tracks.len();

    harness.act(Action::Encode);
    harness.key(KeyCode::Down);
    harness.key(KeyCode::Enter);

    // The source goes away between choosing and running, so ffmpeg starts and
    // fails rather than being refused up front -- which is the case that would
    // leave a half-applied configuration.
    //
    // This used to type a bitrate ffmpeg rejects. That is no longer reachable:
    // the bitrate is a ladder built from the source's own channel count and
    // capped at its own rate, so there is no bad value to type. A test losing
    // its way of provoking a failure because the failure became impossible is
    // the right kind of test breakage.
    std::fs::remove_file(&source).expect("the source went away");

    harness.key(KeyCode::Enter);
    harness.settle();

    assert_eq!(
        harness.app.state.tracks.len(),
        before,
        "a failed encode added something"
    );
    assert!(
        harness.track(&original).copy,
        "a failed encode unticked the original"
    );
    assert!(
        harness
            .app
            .message
            .as_deref()
            .is_some_and(|text| text.contains("failed")),
        "a failed encode said: {:?}",
        harness.app.message
    );

    let _ = std::fs::remove_dir_all(&scratch);
}
