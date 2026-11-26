//! Drives the real `mkvtoolnix-core serve` from Rust.
//!
//! The framing tests are pure and fast; these are the ones that would catch a
//! disagreement with the actual server. They are skipped with a message rather
//! than failed when the binary is not built, the same way `tests/corpus/*`
//! behaves, so `cargo test` is useful in a tree that has not run `rake`.

mod common;

use std::path::Path;

use serde_json::{json, Value};

use mtx_tui::layout::Layout;
use mtx_tui::model::State;

// Through the library, like any other consumer. It was a `#[path]` include of
// `src/core/client.rs`, which compiles a second copy of the type: the client this
// file drove and the client `session::apply` takes were different types with the
// same name, so the application's own code could not be called from here at all.
use mtx_tui::core::client::{CallError, Client};

macro_rules! with_core {
    ($client:ident, $scratch:ident, $body:block) => {{
        let dir = tempfile::tempdir().expect("a scratch directory");
        let $scratch = dir.path();
        if let Some(mut $client) = common::connect_core($scratch) {
            $body
            $client.shutdown();
        }
    }};
}

#[derive(Debug, PartialEq)]
struct Project {
    state: Value,
    argv: Value,
}

fn observe_history(client: &mut Client) -> (Project, [bool; 2]) {
    let mut state = client.call("merge.state", json!({})).unwrap();
    let fields = state.as_object_mut().unwrap();
    let available =
        ["undo", "redo"].map(|key| fields.remove(key).unwrap()["can"].as_bool().unwrap());
    let argv = client.call("merge.buildOptions", json!({})).unwrap();
    (Project { state, argv }, available)
}

#[test]
fn a_reversed_drag_can_continue_without_absorbing_a_file_close() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Alpha.wav", "Beta.wav", "Gamma.wav"]);
        let opened = client.call("merge.new", json!({"paths": paths})).unwrap();
        let first_file = opened["files"][0]["id"].as_str().unwrap().to_owned();

        let after_remove = client
            .call("merge.removeFiles", json!({"files": [first_file]}))
            .unwrap();
        let after_close = observe_history(&mut client).0;
        let moved_track = after_remove["tracks"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let mut checkpoint = None;
        for dir in ["down", "up", "down"] {
            let mut params = json!({"tracks": [&moved_track], "direction": dir});
            if let Some(cp) = &checkpoint {
                params["afterMove"] = json!(cp);
            }
            let reply = client.call("merge.moveTracks", params).unwrap();
            assert_eq!(reply["moved"], true, "expected move {dir} to advance");
            checkpoint = Some(
                reply["moveCheckpoint"]
                    .as_str()
                    .expect("moveCheckpoint string")
                    .to_owned(),
            );
        }

        let after_drag = observe_history(&mut client).0;
        assert_ne!(after_drag.state["tracks"], after_close.state["tracks"]);

        client.call("merge.undo", json!({})).unwrap();
        let (undone_drag, avail) = observe_history(&mut client);
        assert_eq!(undone_drag, after_close, "undo must reverse only the drag, not the file close");
        assert_eq!(avail, [true, true]);

        client.call("merge.undo", json!({})).unwrap();
        assert_eq!(
            client.call("merge.state", json!({})).unwrap()["files"]
                .as_array()
                .unwrap()
                .len(),
            3,
            "second undo must restore the closed file"
        );
    });
}

#[test]
fn a_blocked_first_drag_step_does_not_absorb_an_earlier_edit() {
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(
            scratch,
            &["Audio.wav", "First.srt", "Second.srt", "Appended.srt"],
        );
        let opened = client
            .call("merge.new", json!({"paths": &paths[..3]}))
            .unwrap();
        let parent = opened["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["fileName"] == paths[1])
            .unwrap();
        let appended = client
            .call(
                "merge.appendFiles",
                json!({"paths": [&paths[3]], "target": parent["id"]}),
            )
            .unwrap();
        let track = appended["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["appendedTo"].is_string())
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let titled = client
            .call(
                "merge.set",
                json!({"key": "title", "value": "Keep this title"}),
            )
            .unwrap();
        let before = observe_history(&mut client).0;
        let mut app = App::new(serde_json::from_value(titled["state"].clone()).unwrap());
        let mut encoder = None;
        let mut reordering = None;

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::MoveTracks {
                tracks: vec![track.clone()],
                up: true,
            },
            &mut reordering,
        );
        assert!(
            reordering.is_none(),
            "the blocked step started a drag's undo group"
        );
        assert_eq!(observe_history(&mut client).0, before);

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::MoveTracks {
                tracks: vec![track],
                up: false,
            },
            &mut reordering,
        );
        assert!(
            reordering.is_some(),
            "a successful move did not start the undo group"
        );
        assert_ne!(observe_history(&mut client).0, before);

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Undo,
            &mut reordering,
        );
        assert_eq!(observe_history(&mut client).0, before);
        assert_eq!(app.state.global.title, "Keep this title");
    });
}

#[test]
fn a_drag_cannot_absorb_an_edit_made_between_successful_steps() {
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.srt", "Two.srt", "Three.srt"]);
        let opened = client.call("merge.new", json!({"paths": paths})).unwrap();
        let track = opened["tracks"][0]["id"].as_str().unwrap().to_owned();
        let mut app = App::new(serde_json::from_value(opened).unwrap());
        let mut encoder = None;
        let mut reordering = None;
        let step = || Request::MoveTracks {
            tracks: vec![track.clone()],
            up: false,
        };

        mtx_tui::session::apply(&mut client, &mut encoder, &mut app, step(), &mut reordering);
        let after_first_move = observe_history(&mut client).0;
        assert!(reordering.is_some());
        client
            .call(
                "merge.set",
                json!({"key": "title", "value": "Keep this title"}),
            )
            .unwrap();
        let after_title = observe_history(&mut client).0;

        mtx_tui::session::apply(&mut client, &mut encoder, &mut app, step(), &mut reordering);
        assert_ne!(observe_history(&mut client).0, after_title);
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Undo,
            &mut reordering,
        );
        assert_eq!(observe_history(&mut client).0, after_title);
        assert_eq!(app.state.global.title, "Keep this title");

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Undo,
            &mut reordering,
        );
        assert_eq!(observe_history(&mut client).0, after_first_move);
    });
}

#[test]
fn an_invalid_encode_replacement_leaves_state_and_history_intact() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Audio.wav", "Subtitle.srt", "Encoded.wav"]);
        let old = client.call("merge.addFiles", json!({"paths": [&paths[0]]})).unwrap();
        let original = old["tracks"][0]["id"].as_str().unwrap();

        let type_err = client.ask(mtx_tui::wire::InstallEncodedTrack {
            track: original,
            path: &paths[1],
        });
        assert!(matches!(type_err, Err(CallError::Rpc(_))), "{type_err:?}");
        assert_eq!(client.call("merge.state", json!({})).unwrap(), old);

        let stale_err = client
            .ask(mtx_tui::wire::InstallEncodedTrack {
                track: "closed-track",
                path: &paths[2],
            })
            .expect_err("stale track id must be refused");
        assert!(stale_err.is_unknown_object(), "expected UnknownObject, got {stale_err}");
        assert_eq!(client.call("merge.state", json!({})).unwrap(), old);
    });
}

#[test]
fn an_unknown_method_is_an_error_the_session_survives() {
    with_core!(client, _scratch, {
        let error = client
            .call("nope.missing", json!({}))
            .expect_err("should be refused");
        assert!(
            matches!(&error, CallError::Rpc(e) if e.code == -32601),
            "got {error}"
        );

        // The connection must still work afterwards.
        client
            .call("core.hello", json!({}))
            .expect("the session should survive");
    });
}

#[test]
fn a_mux_can_be_stopped_while_it_runs() {
    with_core!(client, scratch, {
        // Big enough that it is still running when the abort arrives. A mux of
        // a few kilobytes finishes before anything could ask it to stop, which
        // is the shape of test that passes whatever the code does.
        let paths = generate_inputs(scratch, &["Long.eng.wav"]);
        client
            .call("merge.addFiles", json!({ "paths": paths }))
            .unwrap();

        let destination = scratch.join("STOPPED.mka");
        client
            .call(
                "merge.set",
                json!({ "key": "destination", "value": destination.to_str().unwrap() }),
            )
            .unwrap();

        client
            .call("merge.run", json!({}))
            .expect("the mux should start");

        // Waited until it has actually written something. Aborting the instant
        // it starts catches mkvmerge before it has opened the output, and its
        // handler bails out when there is no file yet -- so the stop is real
        // but there is nothing to inspect, and an assertion about the leftovers
        // would be asserting about a race.
        let mut seen = Vec::new();
        for _ in 0..300 {
            seen.extend(client.take_notifications());

            if seen
                .iter()
                .any(|note| note.method == "merge.progress" || note.method == "merge.finished")
            {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        // Asked, not slept on: the state is what says one is running.
        let running = client.call("merge.state", json!({})).unwrap()["muxing"].as_bool();
        if running != Some(true) {
            // It finished first, which a small input can legitimately do. There
            // is nothing to stop, and saying so is the documented answer.
            assert!(
                client.call("merge.abort", json!({})).is_err(),
                "aborting nothing should be refused"
            );
            return;
        }

        client
            .call("merge.abort", json!({}))
            .expect("abort should be accepted");

        let mut notes = seen;
        for _ in 0..300 {
            notes.extend(client.take_notifications());

            if notes.iter().any(|note| note.method == "merge.finished") {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let finished = notes
            .iter()
            .find(|note| note.method == "merge.finished")
            .expect("it should report finishing");
        let status = finished.params["status"].as_str();

        // "ok" is a legitimate race: mkvmerge may have finished between the
        // state answering and the kill landing. What must not happen is the
        // session staying stuck as if one were still running.
        assert!(
            matches!(status, Some("aborted") | Some("ok")),
            "unexpected status: {:?}",
            finished.params
        );

        assert_eq!(
            client.call("merge.state", json!({})).unwrap()["muxing"].as_bool(),
            Some(false),
            "nothing should be left running"
        );

        // And what it leaves behind is a file, not a stump. mkvmerge handles
        // SIGINT by sanitising what it has written -- rendering the cues,
        // filling in the duration, updating the EBML head -- so a stopped mux
        // produces a short file that plays. SIGKILL runs no handler, and would
        // leave something that looks finished and is not.
        // The destination is never a lie. A mux writes into a working directory
        // beside it and moves the result into place only on a clean finish, so
        // a stopped one leaves nothing there at all -- where before it left a
        // sanitised fragment that plays, and therefore looks finished.
        if status == Some("aborted") {
            assert!(
                !destination.exists(),
                "a stopped mux must not leave a file at the destination"
            );
        }

        // And no litter: the working directory goes with it.
        let leftovers: Vec<String> = std::fs::read_dir(scratch)
            .expect("the scratch directory")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".mkvtoolnix-core-"))
            .collect();

        assert!(
            leftovers.is_empty(),
            "the working directory should be gone: {leftovers:?}"
        );
    });
}

#[test]
fn notifications_arrive_interleaved_with_a_reply_in_flight() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["A.eng.wav"]);
        client
            .call("merge.addFiles", json!({ "paths": paths }))
            .unwrap();

        let destination = scratch.join("OUT.mka");
        client
            .call(
                "merge.set",
                json!({ "key": "destination", "value": destination.to_str().unwrap() }),
            )
            .unwrap();

        // merge.run answers at once and the mux runs on its own thread, so the
        // notifications arrive after the reply rather than during it. That is
        // still the case a naive client gets wrong -- it would read the first
        // merge.progress and mistake it for the result of whatever it asked
        // next.
        let started = client
            .call("merge.run", json!({}))
            .expect("the mux should start");
        assert_eq!(
            started["started"].as_bool(),
            Some(true),
            "expected it to report starting: {started}"
        );

        // Waited for by asking, not by sleeping: the state is what says whether
        // one is running, which is the whole reason it reports it.
        let mut notes = Vec::new();
        for _ in 0..600 {
            notes.extend(client.take_notifications());

            if notes.iter().any(|note| note.method == "merge.finished") {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let finished = notes
            .iter()
            .find(|note| note.method == "merge.finished")
            .expect("the mux should report finishing");
        assert_eq!(
            finished.params["status"].as_str(),
            Some("ok"),
            "expected a clean mux: {:?}",
            finished.params
        );

        assert_eq!(
            client.call("merge.state", json!({})).unwrap()["muxing"].as_bool(),
            Some(false),
            "and the state should say it is over"
        );

        let progress: Vec<i64> = notes
            .iter()
            .filter(|n| n.method == "merge.progress")
            .filter_map(|n| n.params["percent"].as_i64())
            .collect();

        assert!(
            !progress.is_empty(),
            "expected progress notifications, got {notes:?}"
        );
        assert!(
            progress.windows(2).all(|w| w[0] <= w[1]),
            "progress went backwards: {progress:?}"
        );
        assert!(
            progress.contains(&100),
            "expected to reach 100%: {progress:?}"
        );

        // And the file is really there.
        assert!(
            destination.is_file(),
            "the mux reported ok but wrote nothing"
        );
    });
}

#[test]
fn viewing_an_attachment_writes_a_file_this_side_can_open() {
    with_core!(client, scratch, {
        // The app↔core half of the View key: an attachment row's id goes out, a
        // path comes back, and the path is what `viewer::show` is handed. Both
        // ends have to agree about the request's shape and the reply's, which is
        // what this file is for -- the corpus scenario proves the core's
        // behaviour, and this proves we are asking for it correctly.
        let wav = generate_inputs(scratch, &["Silence.wav"]);
        let note = scratch.join("read me.txt");
        std::fs::write(&note, "a licence, as a font's attachment usually is\n").expect("a fixture");

        let source = scratch.join("Attached.mkv");
        let mkvmerge = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("src/mkvmerge");
        let built = std::process::Command::new(mkvmerge)
            .args(["-q", "-o"])
            .arg(&source)
            .arg("--attach-file")
            .arg(&note)
            .arg(&wav[0])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        assert!(built, "could not build the fixture (rake apps:mkvmerge)");

        let state = client
            .call(
                "merge.addFiles",
                json!({ "paths": [ source.to_str().unwrap() ] }),
            )
            .expect("adding should work");
        let state: State = serde_json::from_value(state).expect("the state should parse");

        let attachment = state
            .tracks
            .iter()
            .find(|track| track.is_attachment())
            .expect("the fixture should have an attachment row");

        // The predicate the key is gated on, answered by a real row rather than by
        // a fixture written here: `is_attachment` reads the kind the core sends,
        // and a test using its own string would not notice the core renaming it.
        assert!(!attachment.is_stream(), "an attachment is not a stream");

        let into = scratch.join("viewed");

        // Sent as the struct the program sends, not as hand-written JSON: that is
        // what makes this an app-against-core test rather than a test of my typing.
        // Written by hand first, and renaming the request's field then went
        // unnoticed here -- only the app-against-docs test objected.
        let viewable = client
            .ask(mtx_tui::wire::ViewAttachment {
                track: attachment.id.clone(),
                into: into.to_str().unwrap(),
            })
            .expect("viewing should work");

        // Text, and named `.txt` -- the core sniffed it. The extension is the
        // whole allowlist, so this is the assertion that the two sides agree about
        // what came back rather than that the bytes were copied.
        assert_eq!(
            viewable.kind, "text/plain",
            "unexpected kind: {}",
            viewable.kind
        );
        assert!(
            viewable.path.ends_with(".txt"),
            "unexpected path: {}",
            viewable.path
        );
        assert!(viewable.bytes > 0, "no bytes reported");

        let written = Path::new(&viewable.path);
        assert!(
            written.is_file(),
            "the path in the reply is not a file: {}",
            viewable.path
        );
        assert!(
            written.starts_with(&into),
            "written outside the directory asked for: {}",
            viewable.path
        );

        // Read-only, which is what makes the one-way trip visible rather than
        // something a user has to know. Checked here as well as in the corpus
        // because it is the reason this side never offers to read the file back.
        let readonly = written
            .metadata()
            .expect("the written file should stat")
            .permissions()
            .readonly();
        assert!(readonly, "the file handed to the desktop is writable");

        // A stream is refused, by name. The key is dark on one anyway, so this is
        // the second of the two answers rather than the only one -- and refusing
        // is not the same as failing, which is what the message has to convey.
        let refused = client.call(
            "merge.viewAttachment",
            json!({ "track": "t0", "into": into.to_str().unwrap() }),
        );
        let message = refused.expect_err("a stream should be refused").to_string();
        assert!(
            message.contains("not an attachment"),
            "unexpected refusal: {message}"
        );
    });
}

#[test]
fn a_measurement_reaches_the_table() {
    with_core!(client, scratch, {
        // A Matroska file with no statistics tags, which is what a file from
        // any other muxer looks like: mkvmerge writes them into everything it
        // produces, so this has to ask it not to.
        let source = matroska_without_statistics(scratch);

        let state = client
            .call("merge.addFiles", json!({ "paths": [ source ] }))
            .expect("adding should work");

        let before: State = serde_json::from_value(state).expect("the state should parse");
        let track = before.tracks.first().expect("one track");
        assert!(
            track.size_in_bytes().is_none(),
            "the fixture must carry no size of its own"
        );
        assert_eq!(track.human_size(), "", "so the table shows nothing for it");

        let started = client
            .call("merge.measure", json!({}))
            .expect("measuring should start");
        assert_eq!(
            started["started"].as_array().map(Vec::len),
            Some(1),
            "one file: {started}"
        );

        // Polled rather than waited on: the point is that the session keeps
        // answering while the scan runs, so asking it repeatedly *is* the test.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let after = loop {
            assert!(
                std::time::Instant::now() < deadline,
                "the measurement never arrived"
            );

            let value = client
                .call("merge.state", json!({}))
                .expect("the session should answer during a scan");
            let state: State = serde_json::from_value(value).expect("the state should parse");

            if state
                .tracks
                .first()
                .and_then(|track| track.stream())
                .and_then(|stream| stream.measured_bytes())
                .is_some()
            {
                break state;
            }

            std::thread::sleep(std::time::Duration::from_millis(50));
        };

        let track = after.tracks.first().expect("one track");
        let measured = track
            .stream()
            .and_then(|stream| stream.measured_bytes())
            .expect("a byte count");
        // 0.1 s of 48 kHz stereo 16-bit is 19,200 bytes of samples; the blocks
        // carry a little framing on top.
        assert!(
            (19_000..25_000).contains(&measured),
            "expected roughly the sample data, got {measured}"
        );
        assert_eq!(
            track.size_in_bytes(),
            Some(measured),
            "the measurement should stand in for the missing tag"
        );

        // And it reaches the screen, which is the part the protocol tests
        // cannot see.
        let frame = mtx_tui::preview::render_state(&after, &Layout::default(), 130, 12, 0);
        let human = track.human_size();
        assert!(!human.is_empty(), "the table should have a size to show");
        assert!(
            frame.contains(&human),
            "expected {human:?} in the table:\n{frame}"
        );
    });
}

#[test]
fn a_notification_arrives_without_being_asked_for() {
    // The bug this exists for: only `call` drained the channel, so a
    // notification that arrived while no request was outstanding sat unread --
    // and the previous test polled `merge.state` in a loop, so it was making
    // calls the whole time and never exercised this at all.
    //
    // So: no calls after the measurement starts. Nothing but waiting.
    with_core!(client, scratch, {
        let source = matroska_without_statistics(scratch);
        client
            .call("merge.addFiles", json!({ "paths": [ source ] }))
            .expect("adding should work");
        client
            .call("merge.measure", json!({}))
            .expect("measuring should start");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let note = loop {
            assert!(
                std::time::Instant::now() < deadline,
                "no notification arrived while the client sat idle"
            );

            if let Some(note) = client
                .take_notifications()
                .into_iter()
                .find(|note| note.method == "merge.measured")
            {
                break note;
            }

            std::thread::sleep(std::time::Duration::from_millis(50));
        };

        assert!(
            note.params["file"].is_string(),
            "the notification should name a file: {:?}",
            note.params
        );
        assert!(
            note.params["tracks"]
                .as_object()
                .is_some_and(|tracks| !tracks.is_empty()),
            "and carry the numbers: {:?}",
            note.params
        );
    });
}

/// The requests the application sends, sent by the application's own code.
///
/// Everything else in this file writes its own `json!`, which is the gap this
/// closes: a test written by reading the core proves that the *test* agrees with
/// the core. `merge.appendFiles` read `target` while `session::apply` sent `to`,
/// and `merge.removeFiles` read `ids` while it sent `files` -- so appending
/// answered "no such file: " and named none, and removing silently removed
/// nothing. Both were live for as long as they existed, under a suite that passed.
///
/// So this one goes through `session::apply`, with the spelling the application
/// actually uses. Anything a front-end can ask for belongs here for the same
/// reason -- a request nothing sends over the real wire is a request nobody has
/// tried.
#[test]
fn the_requests_the_app_sends_are_the_ones_the_core_answers() {
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(
            scratch,
            &["Part1.eng.wav", "Part2.eng.wav", "Extra.ger.srt"],
        );
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [ paths[0].clone() ] }))
                .expect("adding should work"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mtx_tui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        let first = app.state.files[0].id.clone();

        // Appended, not added: the file joins the one already open rather than
        // being muxed beside it, and the state says which by marking the track.
        send(
            &mut app,
            Request::AppendFiles {
                paths: vec![paths[1].clone()],
                target: first.clone(),
            },
        );

        assert_eq!(
            app.state.files.len(),
            2,
            "the appended file never arrived: {:?}",
            app.message
        );
        assert!(
            app.state.files[1].appended,
            "it arrived, but beside rather than appended"
        );

        // Added, for contrast, and then removed again -- which is the request
        // that used to answer ok and change nothing.
        send(
            &mut app,
            Request::AddFiles {
                paths: vec![paths[2].clone()],
            },
        );
        assert_eq!(
            app.state.files.len(),
            3,
            "the added file never arrived: {:?}",
            app.message
        );

        let extra = app.state.files[2].id.clone();
        send(&mut app, Request::RemoveFiles { files: vec![extra] });
        assert_eq!(
            app.state.files.len(),
            2,
            "the file was not removed: {:?}",
            app.message
        );

        // And an ordinary edit, since it travels the same way.
        let track = app.state.tracks[0].id.clone();
        send(
            &mut app,
            Request::SetTrack {
                tracks: vec![track.clone()],
                property: "language".to_owned(),
                value: serde_json::json!("ger"),
            },
        );

        let applied = app
            .state
            .tracks
            .iter()
            .find(|candidate| candidate.id == track)
            .expect("the track");
        assert_eq!(
            applied.stream().map(|stream| stream.language()),
            Some("de"),
            "the stored value should come back, not the requested one: {:?}",
            app.message
        );

        // And the non-mutating request: it must reach the writer, report
        // success without disturbing the state on screen, and produce a file
        // the core itself can open again.
        let saved = scratch.join("from-the-tui.mtxcfg");
        let ids_before: Vec<String> = app.state.files.iter().map(|file| file.id.clone()).collect();
        send(
            &mut app,
            Request::SaveConfig {
                path: saved.to_string_lossy().into_owned(),
            },
        );
        assert!(
            saved.is_file(),
            "the application's save request wrote no file"
        );
        assert_eq!(
            app.state
                .files
                .iter()
                .map(|file| file.id.clone())
                .collect::<Vec<_>>(),
            ids_before,
            "saving disturbed the open state"
        );

        send(
            &mut app,
            Request::OpenConfig {
                path: saved.to_string_lossy().into_owned(),
            },
        );
        assert_eq!(
            app.state.files.len(),
            2,
            "the saved configuration did not carry the open files"
        );
    });
}

#[test]
fn moving_a_file_keeps_the_cursor_on_it() {
    // A file moves by band position and carries whatever is appended to it, so
    // one step can cross two rows. The cursor stayed on the row *number*, which
    // is then some other file -- so the next press of the key, or the next motion
    // of a drag, reordered that one instead. The track list had always followed
    // its row by id; the files pane never did.
    use mtx_tui::app::{App, Direction, Pane};
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["A.eng.wav", "B.eng.wav", "C.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call(
                    "merge.addFiles",
                    json!({ "paths": [paths[0].clone(), paths[2].clone()] }),
                )
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;

        // The first file gets a child, which is what makes one step cross two
        // rows.
        let parent = app.state.files[0].id.clone();
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::AppendFiles {
                paths: vec![paths[1].clone()],
                target: parent,
            },
            &mut reordering,
        );

        app.act(mtx_tui::app::Action::Focus(Pane::Files));
        app.set_viewport(8, 8, 8, 8);
        assert_eq!(app.state.files.len(), 3, "expected two files and a child");

        // The last row, which is the second *band* member.
        app.files.move_to(2, 3, 8);
        let carried = app.state.files[2].id.clone();

        let request = app
            .act(mtx_tui::app::Action::Reorder(Direction::Up))
            .expect("a move");
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            request,
            &mut reordering,
        );

        // It went above the parent *and* its child -- two rows -- and the cursor
        // went with it.
        assert_eq!(
            app.state.files[0].id, carried,
            "the file did not move: {:?}",
            app.state.files
        );
        assert_eq!(
            app.state
                .files
                .get(app.files.cursor())
                .map(|file| file.id.clone()),
            Some(carried),
            "the cursor let go of the file it moved"
        );
    });
}

#[test]
fn edited_chapters_replace_the_ones_in_the_file_rather_than_joining_them() {
    // The whole chapters loop against the real core, with a string substitution
    // where the editor would be.
    //
    // The claim worth testing is the one that was measured rather than assumed:
    // mkvmerge takes chapters from the source *and* from --chapters, so both sets
    // reach the output -- two in the file plus one edited came out as three. The
    // row that supplied them has to stop being copied, and the atomic replacement
    // request owns both changes for exactly that reason.
    use mtx_tui::app::App;
    use mtx_tui::command::Request;
    use mtx_tui::document;

    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Chaptered.eng.wav"]);
        let simple = scratch.join("in.txt");
        std::fs::write(&simple, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Original A\nCHAPTER02=00:00:00.400\nCHAPTER02NAME=Original B\n")
            .expect("the chapter fixture should write");

        let source = scratch.join("Chaptered.mkv");
        let mkvmerge = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("src/mkvmerge");
        assert!(
            std::process::Command::new(mkvmerge)
                .args(["-q", "--chapters"])
                .arg(&simple)
                .arg("-o")
                .arg(&source)
                .arg(&wav[0])
                .status()
                .expect("mkvmerge should run")
                .success(),
            "the fixture did not mux"
        );

        let state: State = serde_json::from_value(
            client
                .call(
                    "merge.addFiles",
                    json!({ "paths": [ source.to_string_lossy() ] }),
                )
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;

        let row = app
            .state
            .tracks
            .iter()
            .find(|track| track.is_chapters())
            .expect("a chapters row")
            .clone();
        let file = row.file.clone().expect("the row should name its file");

        // Out of the file, into text, changed, back to a clean file. Asked before
        // the sender borrows the client, as the event loop does: the fetch has to
        // happen before the editor opens.
        let answer: mtx_tui::wire::Chapters = serde_json::from_value(
            client
                .call("merge.chaptersOf", json!({ "file": file }))
                .expect("chaptersOf"),
        )
        .expect("the chapters should deserialise");
        assert_eq!(
            answer.chapters.len(),
            2,
            "the fixture's chapters did not come back: {:?}",
            answer.chapters
        );

        let text = document::write_chapters(&answer.chapters, answer.editions);
        let clean = document::read_chapters(&text.replace("Original A", "Renamed"))
            .expect("should read back");
        assert!(
            !clean.contains('#'),
            "a note reached the file mkvmerge reads:\n{clean}"
        );

        let path = scratch.join("edited.txt");
        std::fs::write(&path, &clean).expect("the edited chapters should write");

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::ReplaceMetadata {
                track: row.id.clone(),
                path: path.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );

        // Both halves, and the second is the one that was measured: without it
        // the output carries both sets.
        let options: Vec<String> = serde_json::from_value(
            client
                .call("merge.buildOptions", json!({}))
                .expect("buildOptions")["options"]
                .clone(),
        )
        .expect("the options should deserialise");

        assert!(
            options.iter().any(|option| option == "--no-chapters"),
            "the file's own chapters are still copied: {options:?}"
        );
        assert!(
            options
                .windows(2)
                .any(|pair| pair[0] == "--chapters" && pair[1] == path.to_string_lossy()),
            "the edited chapters were not handed over: {options:?}"
        );

        // And the row says so, so the table is not claiming otherwise.
        let after = app
            .state
            .tracks
            .iter()
            .find(|track| track.id == row.id)
            .expect("the row should still be there");
        assert!(after.copy, "saving the chapters deselected them");
        assert!(after.is_overridden(), "the edit is not reported explicitly");
        assert_eq!(after.entries(), Some(2), "the effective count is not shown");
        assert_eq!(after.replacement(), path.to_string_lossy());
    });
}

#[test]
fn edited_tags_replace_a_row_rather_than_joining_it() {
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        // The tags half of the same round trip, and the same composition hazard:
        // a source's tags are copied while its row is ticked, and `--global-tags`
        // adds more. The application's metadata replacement is what must not
        // come apart.
        let wav = generate_inputs(scratch, &["Silence.wav"]);
        let authored = scratch.join("authored.xml");
        std::fs::write(
            &authored,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tags><Tag><Targets/>\
             <Simple><Name>TITLE</Name><String>The Original</String></Simple></Tag></Tags>\n",
        )
        .expect("a fixture");

        let source = scratch.join("Tagged.mkv");
        let mkvmerge = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("src/mkvmerge");
        assert!(
            std::process::Command::new(mkvmerge)
                .args(["-q", "-o"])
                .arg(&source)
                .arg("--global-tags")
                .arg(&authored)
                .arg(&wav[0])
                .status()
                .map(|status| status.success())
                .unwrap_or(false),
            "the fixture did not mux"
        );

        let state: State = serde_json::from_value(
            client
                .call(
                    "merge.addFiles",
                    json!({ "paths": [ source.to_string_lossy() ] }),
                )
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;

        let row = app
            .state
            .tracks
            .iter()
            .find(|track| track.kind == "global-tags")
            .expect("a global tags row")
            .clone();

        assert_eq!(
            app.state.tags_of(&row),
            vec![("Title".to_owned(), "The Original".to_owned())],
            "embedded global tags are absent before editing"
        );
        let original_screen = mtx_tui::preview::render_to_text(
            &app.state,
            &mtx_tui::layout::Layout::default(),
            120,
            20,
        );
        assert!(
            original_screen
                .lines()
                .any(|line| line.contains("The Original")),
            "the global-tag value is absent from the table:\n{original_screen}"
        );

        // The core writes the XML, because there is nothing this side could build it
        // from -- which is the difference from chapters, where the front-end renders
        // a structured answer.
        let written =
            mtx_tui::session::edit_tags(&mut client, row.id.clone(), scratch).expect("editTags");
        let text = std::fs::read_to_string(&written.path).expect("the XML should read");

        assert!(
            text.contains("The Original"),
            "the row's own tag did not come out:\n{text}"
        );

        // What the editor would have done.
        let path = scratch.join("edited.xml");
        std::fs::write(&path, text.replace("The Original", "The Edited One"))
            .expect("the edit should write");

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::ReplaceMetadata {
                track: row.id.clone(),
                path: path.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );

        let options: Vec<String> = serde_json::from_value(
            client
                .call("merge.buildOptions", json!({}))
                .expect("buildOptions")["options"]
                .clone(),
        )
        .expect("the options should deserialise");

        assert!(
            options.iter().any(|option| option == "--no-global-tags"),
            "the file's own tags are still copied: {options:?}"
        );
        assert!(
            options
                .windows(2)
                .any(|pair| pair[0] == "--global-tags" && pair[1] == path.to_string_lossy()),
            "the edited tags were not handed over: {options:?}"
        );

        // And the row says so, so the table is not claiming otherwise.
        let after = app
            .state
            .tracks
            .iter()
            .find(|track| track.id == row.id)
            .expect("the row should still be there");
        assert!(after.copy, "saving the tags deselected them");
        assert!(after.is_overridden(), "the edit is not reported explicitly");
        assert_eq!(after.entries(), Some(1), "the effective count is not shown");
        assert_eq!(after.replacement(), path.to_string_lossy());
        assert_eq!(
            app.state.tags_of(after),
            vec![("Title".to_owned(), "The Edited One".to_owned())],
            "the tags table would still show the source's values"
        );

        // This is the user-visible contract, through the real core and the same
        // in-memory renderer the TUI uses. Saving an edit must leave its row
        // checked; parking it must remove only the check, not the edited value.
        let rendered_tags_line = |app: &App| {
            mtx_tui::preview::render_to_text(
                &app.state,
                &mtx_tui::layout::Layout::default(),
                120,
                20,
            )
            .lines()
            .find(|line| line.contains("The Edited One"))
            .expect("the edited tags should be visible")
            .to_owned()
        };
        assert!(
            rendered_tags_line(&app).contains('✓'),
            "saving the edit visibly unchecked its row"
        );

        // One press of `u` takes back the atomic replacement.
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Undo,
            &mut reordering,
        );

        let options: Vec<String> = serde_json::from_value(
            client
                .call("merge.buildOptions", json!({}))
                .expect("buildOptions")["options"]
                .clone(),
        )
        .expect("the options should deserialise");

        assert!(
            !options
                .iter()
                .any(|option| (option == "--global-tags") || (option == "--no-global-tags")),
            "one undo did not take back the pair: {options:?}"
        );

        // Put the edit back, then exercise exactly the UI sequence that used to
        // destroy it: deselect, reselect. The visible copy bit is inclusion of
        // the effective metadata, not the embedded implementation bit.
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Redo,
            &mut reordering,
        );
        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetCopy {
                track: row.id.clone(),
                copy: false,
            },
            &mut reordering,
        );

        let parked = app
            .state
            .tracks
            .iter()
            .find(|track| track.id == row.id)
            .expect("the parked tags row");
        assert!(!parked.copy, "deselecting did not park the edit");
        assert!(parked.is_overridden(), "deselecting erased the edit");
        assert_eq!(parked.replacement(), path.to_string_lossy());
        assert_eq!(
            app.state.tags_of(parked),
            vec![("Title".to_owned(), "The Edited One".to_owned())]
        );
        let parked_line = rendered_tags_line(&app);
        assert!(
            !parked_line.contains('✓'),
            "the parked edit is still visibly checked: {parked_line}"
        );

        mtx_tui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetCopy {
                track: row.id.clone(),
                copy: true,
            },
            &mut reordering,
        );
        let reselected = app
            .state
            .tracks
            .iter()
            .find(|track| track.id == row.id)
            .expect("the reselected tags row");
        assert!(reselected.copy, "reselecting did not activate the edit");
        assert!(reselected.is_overridden(), "reselecting erased the edit");
        assert_eq!(reselected.replacement(), path.to_string_lossy());
        assert_eq!(
            app.state.tags_of(reselected),
            vec![("Title".to_owned(), "The Edited One".to_owned())]
        );
        assert!(
            rendered_tags_line(&app).contains('✓'),
            "reselecting the edit did not visibly restore its check"
        );
    });
}

#[test]
fn a_mixed_track_edit_commits_once_and_returns_the_resulting_state() {
    use mtx_tui::wire::{EditTracks, TrackEdit};

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.wav", "Two.wav"]);
        let initial = client.call("merge.new", json!({"paths": paths})).unwrap();
        let id = |row: usize| initial["tracks"][row]["id"].as_str().unwrap().to_owned();
        client
            .call("merge.set", json!({"key": "title", "value": "First edit"}))
            .unwrap();
        let before = observe_history(&mut client).0;
        let reply = client
            .ask(EditTracks {
                edits: vec![
                    TrackEdit::Property {
                        track: id(0),
                        key: "name".into(),
                        value: json!("Commentary"),
                    },
                    TrackEdit::Copy {
                        track: id(1),
                        copy: false,
                    },
                    TrackEdit::Property {
                        track: id(1),
                        key: "defaultDuration".into(),
                        value: json!("25p"),
                    },
                ],
            })
            .unwrap();
        assert_eq!(reply.details.applied.len(), 2);
        assert_eq!(reply.details.applied[0].id, id(0));
        assert_eq!(reply.details.applied[0].values["name"], "Commentary");
        assert_eq!(reply.details.applied[1].id, id(1));
        assert_eq!(reply.details.applied[1].values["copy"], false);
        assert_eq!(reply.details.skipped.len(), 1);
        assert_eq!(reply.details.skipped[0].reason, "type-mismatch");
        assert_eq!(reply.state.tracks[0].stream().unwrap().name(), "Commentary");
        assert!(!reply.state.tracks[1].copy);
        let after = observe_history(&mut client).0;
        client.call("merge.undo", json!({})).unwrap();
        assert_eq!(observe_history(&mut client), (before, [true, true]));
        client.call("merge.redo", json!({})).unwrap();
        assert_eq!(observe_history(&mut client), (after, [true, false]));
    });
}

#[test]
fn a_column_edited_elsewhere_is_one_thing_to_take_back() {
    // The whole round trip minus the editor: the core's schema, a real column
    // written out, text changed the way a person would change it, read back, and
    // applied. What the editor would have done is a string substitution here,
    // which is the only part of the loop a test cannot do for itself.
    //
    // The claim being tested is the one that decides whether this is usable at
    // all: sixteen lines changed is *one* press of `u`, not sixteen.
    use mtx_tui::app::App;
    use mtx_tui::command::Request;
    use mtx_tui::document;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.eng.wav", "Two.eng.wav", "Three.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": paths }))
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let schema: Vec<mtx_tui::wire::Property> = serde_json::from_value(
            client
                .call("merge.trackSchema", json!({}))
                .expect("the schema"),
        )
        .map(|schema: mtx_tui::wire::Schema| schema.properties)
        .expect("the schema should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mtx_tui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        let name = schema
            .iter()
            .find(|property| property.key == "name")
            .expect("a name property")
            .clone();
        let tracks: Vec<&mtx_tui::model::Track> = app.state.tracks.iter().collect();
        assert_eq!(
            tracks.len(),
            3,
            "expected a track per file: {:?}",
            app.state.tracks
        );

        // Out to text, changed, back in -- through the same two functions the
        // event loop uses.
        let text = document::write_column(&app.state, &name, &tracks);
        let typed = text
            .replace(
                &format!("{}: ", tracks[0].id),
                &format!("{}: First", tracks[0].id),
            )
            .replace(
                &format!("{}: ", tracks[1].id),
                &format!("{}: Second", tracks[1].id),
            );

        let edits =
            document::read_column(&typed, &name, &tracks).expect("what was typed should read back");
        assert_eq!(
            edits.len(),
            2,
            "two lines were changed, and the third was not: {edits:?}"
        );

        let ids: Vec<String> = tracks.iter().map(|track| track.id.clone()).collect();
        send(&mut app, Request::SetMany { edits });

        let named = |app: &App, id: &str| {
            app.state
                .tracks
                .iter()
                .find(|track| track.id == id)
                .and_then(|track| track.stream())
                .map(|stream| stream.name().to_owned())
                .unwrap_or_default()
        };

        assert_eq!(
            named(&app, &ids[0]),
            "First",
            "the first name did not take: {:?}",
            app.message
        );
        assert_eq!(
            named(&app, &ids[1]),
            "Second",
            "the second name did not take"
        );
        assert_eq!(
            named(&app, &ids[2]),
            "",
            "a line nobody touched was written anyway"
        );

        // The point of the whole exercise.
        send(&mut app, Request::Undo);
        assert_eq!(
            named(&app, &ids[0]),
            "",
            "one undo did not take back the first"
        );
        assert_eq!(
            named(&app, &ids[1]),
            "",
            "one undo took back only part of the session"
        );

        // And it says what it did, because the table is three rows of a list that
        // might be forty and "did that work" should not need scrolling.
        send(&mut app, Request::Redo);
        assert_eq!(named(&app, &ids[1]), "Second", "redo lost half the session");
    });
}

#[test]
fn the_files_a_session_starts_with_are_not_undoable() {
    // What the command line names is the configuration the session begins with,
    // not an edit to one -- there is nothing before it to go back to. `StartFrom`
    // is how that is said, and it goes out as `merge.new`, which clears the stack.
    //
    // Sent as an ordinary open instead, it lands on the stack and the first `u` of
    // a fresh session closes the file that was asked for. That is what this
    // catches: the request exists to be a different request.
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Start.eng.wav", "Also.eng.wav"]);

        let mut app = App::new(State::default());
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mtx_tui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        send(
            &mut app,
            Request::StartFrom {
                paths: paths.clone(),
            },
        );

        assert_eq!(
            app.state.files.len(),
            2,
            "the files should be open: {:?}",
            app.message
        );
        assert!(
            !app.state.undo.can,
            "the starting point is undoable: {:?}",
            app.state.undo
        );

        // And it is the whole opening, not a bare list of files: the destination is
        // derived, which is the part a second way of adding files would leave out.
        assert!(
            !app.state.global.destination.is_empty(),
            "the destination was not derived"
        );

        // A file opened afterwards is an edit like any other.
        send(
            &mut app,
            Request::AddFiles {
                paths: generate_inputs(scratch, &["Later.eng.wav"]),
            },
        );
        assert!(
            app.state.undo.can,
            "opening a file later should be undoable"
        );
    });
}

#[test]
fn a_file_can_be_appended_onto_the_one_above_it() {
    // The other direction, which was dark for a reason rather than an oversight:
    // this is a close and an open, and closing a file takes everything appended to
    // it. So it is offered only where nothing would be lost -- a file with no
    // appended files of its own -- and it joins the nearest top-level file above,
    // which is the only target a list makes obvious.
    use mtx_tui::app::{App, Focus};
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.eng.wav", "Two.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": paths.clone() }))
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mtx_tui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        assert_eq!(app.state.files.len(), 2, "expected two files side by side");
        assert!(
            app.state.files.iter().all(|file| !file.appended),
            "they should start unrelated"
        );

        // The second one, from the pane that names files.
        app.act(mtx_tui::app::Action::Focus(mtx_tui::app::Pane::Files));
        app.set_viewport(8, 8, 8, 8);
        assert_eq!(
            app.focus(),
            Focus::Files,
            "the files pane should hold the cursor"
        );
        app.files.move_to(1, 2, 8);

        let second = app.state.files[1].clone();
        let request = app.act(mtx_tui::app::Action::ToggleAppended);

        assert!(
            matches!(&request, Some(Request::Reappend { target, .. }) if *target == app.state.files[0].id),
            "the key aimed somewhere else: {request:?}"
        );

        send(&mut app, request.expect("a request"));

        // Two files still, and the second is now joined onto the first.
        assert_eq!(
            app.state.files.len(),
            2,
            "a file went missing: {:?}",
            app.message
        );

        let joined = app
            .state
            .files
            .iter()
            .find(|file| file.appended)
            .expect("an appended file");
        assert_eq!(
            joined.appended_to.as_deref(),
            Some(app.state.files[0].id.as_str())
        );
        assert_eq!(
            joined.file_name, second.file_name,
            "the file that joined is not the one that was chosen"
        );

        // And its track is bound to one of the parent's, which is what appending
        // means -- the flag on the file alone would not have said so.
        let bound = app
            .state
            .tracks
            .iter()
            .filter(|track| track.stream().is_some_and(|stream| stream.appended()))
            .count();
        assert_eq!(
            bound, 1,
            "its track follows nothing: {:?}",
            app.state.tracks
        );

        // Back the other way with the same key, which is the pair working.
        app.files.move_to(1, 2, 8);
        let back = app.act(mtx_tui::app::Action::ToggleAppended);
        assert!(
            matches!(back, Some(Request::Detach { .. })),
            "the key did not turn round: {back:?}"
        );

        send(&mut app, back.expect("a request"));
        assert!(
            app.state.files.iter().all(|file| !file.appended),
            "it is still appended: {:?}",
            app.state.files
        );
    });
}

#[test]
fn an_appended_file_can_be_stood_on_its_own() {
    // Sent by the application rather than by this test, so what is checked is what
    // the front-end really sends.
    //
    // The Qt GUI cannot do this at all -- appending is decided when a file is added
    // and its drag-and-drop refuses to change it -- so the core grew an operation
    // with no model to mirror. It used to be composed here instead, out of a close
    // and an open, and this test measured what that cost: the file came back as a
    // different object with its selections reset. It comes back as itself now, and
    // that is what these assertions are for.
    use mtx_tui::app::App;
    use mtx_tui::command::Request;

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Part1.eng.wav", "Part2.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [ paths[0].clone() ] }))
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mtx_tui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        let parent = app.state.files[0].id.clone();
        send(
            &mut app,
            Request::AppendFiles {
                paths: vec![paths[1].clone()],
                target: parent.clone(),
            },
        );

        let appended = app
            .state
            .files
            .iter()
            .find(|file| file.appended)
            .expect("the appended file")
            .clone();
        assert_eq!(
            appended.appended_to.as_deref(),
            Some(parent.as_str()),
            "the core should name the parent"
        );

        // Its track is a row of its own -- the table draws it as `↳audio` -- but it
        // is bound to a track of the parent's, which is what appending means and
        // what standing the file on its own has to undo.
        let bound = |app: &App| {
            app.state
                .tracks
                .iter()
                .filter(|track| track.stream().is_some_and(|stream| stream.appended()))
                .count()
        };

        assert_eq!(
            app.state.tracks.len(),
            2,
            "expected a row per track: {:?}",
            app.state.tracks
        );
        assert_eq!(
            bound(&app),
            1,
            "the appended file's track is not bound to the parent's"
        );

        // Unselected first, so that "the same file afterwards" is something this
        // can observe rather than assume. A selection is the cheapest fact that
        // only survives if the object does.
        let its_track = app
            .state
            .tracks
            .iter()
            .find(|track| track.file.as_deref() == Some(appended.id.as_str()))
            .map(|track| track.id.clone())
            .expect("the appended file's track");

        send(
            &mut app,
            Request::SetCopy {
                track: its_track.clone(),
                copy: false,
            },
        );
        assert!(
            app.state.tracks.iter().any(|track| !track.copy),
            "the fixture did not unselect anything: {:?}",
            app.state.tracks
        );

        send(
            &mut app,
            Request::Detach {
                file: appended.id.clone(),
            },
        );

        assert_eq!(
            app.state.files.len(),
            2,
            "the file should still be here: {:?}",
            app.message
        );
        assert!(
            app.state.files.iter().all(|file| !file.appended),
            "it is still appended: {:?}",
            app.state.files
        );
        assert!(
            app.state
                .files
                .iter()
                .all(|file| file.appended_to.is_none()),
            "a file with no parent still reports one"
        );

        // And its track is unbound now, where before it followed one of the
        // parent's -- which is the whole point of the operation, and the half a flag
        // on the file would not have told us.
        assert_eq!(
            app.state.tracks.len(),
            2,
            "a track went missing: {:?}",
            app.state.tracks
        );
        assert_eq!(
            bound(&app),
            0,
            "its track still follows the parent's: {:?}",
            app.state.tracks
        );

        // The same file, not a second reading of the same path. Both halves are
        // worth asserting: the id is what a front-end's cursor and any scan in
        // flight are holding, and the selection is what the reader chose. When
        // this was a close and an open it failed on both, and the status line had
        // to warn about it.
        assert!(
            app.state.files.iter().any(|file| file.id == appended.id),
            "it came back under a new id: {:?}",
            app.state.files
        );
        assert!(
            app.state
                .tracks
                .iter()
                .any(|track| track.id == its_track && !track.copy),
            "the unselected track was reset, so the file was read again: {:?}",
            app.state.tracks
        );

        // Which leaves the status line nothing to apologise for.
        let said = app.message.clone().unwrap_or_default();
        assert!(
            said.contains("un-appended"),
            "it did not say what happened: {said:?}"
        );
        assert!(
            !said.contains("again"),
            "it still warns about a cost it no longer has: {said:?}"
        );

        // And one press of `u` takes it back, where the close and the open were two
        // steps and the second `u` came as a surprise.
        assert_eq!(
            app.state.undo.label, "un-appending",
            "the step is not named after the gesture"
        );
        send(&mut app, Request::Undo);
        assert!(
            app.state
                .files
                .iter()
                .any(|file| file.appended_to.as_deref() == Some(parent.as_str())),
            "one undo did not put it back: {:?}",
            app.state.files
        );
    });
}

/// A tiny Matroska file that carries no statistics tags, so that measuring it
/// is the only way to learn its track's size.
fn matroska_without_statistics(directory: &Path) -> String {
    let wav = generate_inputs(directory, &["Measured.wav"]);
    let target = directory.join("Measured.mkv");

    let mkvmerge = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/mkvmerge");
    let ok = std::process::Command::new(mkvmerge)
        .args(["-q", "--disable-track-statistics-tags", "-o"])
        .arg(&target)
        .arg(&wav[0])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);

    assert!(ok, "could not build the fixture (rake apps:mkvmerge)");
    target.to_str().unwrap().to_owned()
}

/// A WAV of silence and an SRT, generated rather than checked in — the same
/// approach `tests/corpus/differential.rb` takes, and the core only ever sees
/// them through `mkvmerge --identify`.
fn generate_inputs(directory: &Path, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| {
            let path = directory.join(name);

            if name.ends_with(".wav") {
                // "Long" gets a minute of it, so a mux of it is still running
                // when something asks it to stop. Everything else stays small:
                // these run on every build.
                let samples = if name.starts_with("Long") {
                    48_000 * 60
                } else {
                    4_800usize
                }; // at 48 kHz, stereo, 16-bit
                common::write_wav(&path, samples);
            } else {
                std::fs::write(&path, "1\n00:00:01,000 --> 00:00:04,000\nText\n\n")
                    .expect("writing the srt");
            }

            path.to_str().unwrap().to_owned()
        })
        .collect()
}
