//! Drives the real `mkvtoolnix-core serve` through Rust `App` / `session` / `wire` seams.
//!
//! Raw protocol rules live in `tests/corpus/rpc.rb`; this suite verifies the
//! Rust front-end types, `session::apply` state/checkpoint updates, document
//! round-trips, and rendered `preview` output against the live server.

mod common;

use std::path::Path;

use serde_json::json;

use mkvtui::app::{Action, App, Direction, Focus, Pane};
use mkvtui::command::Request;
use mkvtui::document;
use mkvtui::layout::Layout;
use mkvtui::model::State;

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

fn generate_inputs(directory: &Path, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| {
            let path = directory.join(name);
            if name.ends_with(".wav") {
                common::write_wav(&path, 4_800);
            } else {
                common::write_srt(&path);
            }
            path.to_str().unwrap().to_owned()
        })
        .collect()
}

/// A tiny Matroska file with no statistics tags so `merge.measure` is needed.
fn matroska_without_statistics(mkvmerge: &Path, directory: &Path) -> String {
    let wav = generate_inputs(directory, &["Measured.wav"]);
    let target = directory.join("Measured.mkv");
    common::run_mkvmerge(
        mkvmerge,
        &target,
        &["--disable-track-statistics-tags", &wav[0]],
    );
    target.to_str().unwrap().to_owned()
}

#[test]
fn a_blocked_first_drag_step_does_not_absorb_an_earlier_edit() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["First.srt", "Second.srt"]);
        let opened = client.call("merge.new", json!({"paths": paths})).unwrap();
        let track = opened["tracks"][0]["id"].as_str().unwrap().to_owned();
        let titled = client
            .call(
                "merge.set",
                json!({"key": "title", "value": "Keep this title"}),
            )
            .unwrap();
        let mut app = App::new(serde_json::from_value(titled["state"].clone()).unwrap());
        let order_before: Vec<String> =
            app.state.tracks.iter().map(|t| t.id.clone()).collect();
        let mut encoder = None;
        let mut reordering = None;

        // First track cannot move further up: checkpoint stays None and earlier title edit is untouched.
        mkvtui::session::apply(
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
        assert_eq!(
            app.state
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<_>>(),
            order_before
        );
        assert_eq!(app.state.global.title, "Keep this title");

        // Moving down succeeds, allocates a checkpoint, and one Undo restores order without reverting title.
        mkvtui::session::apply(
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
        assert_ne!(
            app.state
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<_>>(),
            order_before
        );

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::Undo,
            &mut reordering,
        );
        assert_eq!(
            app.state
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<_>>(),
            order_before
        );
        assert_eq!(app.state.global.title, "Keep this title");
    });
}

#[test]
fn viewing_an_attachment_writes_a_file_this_side_can_open() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Silence.wav"]);
        let note = scratch.join("read me.txt");
        std::fs::write(&note, "a licence, as a font's attachment usually is\n").expect("a fixture");

        let source = scratch.join("Attached.mkv");
        common::run_mkvmerge(
            &mkvmerge,
            &source,
            &["--attach-file", note.to_str().unwrap(), &wav[0]],
        );

        let state = client
            .call("merge.addFiles", json!({ "paths": [ source.to_str().unwrap() ] }))
            .expect("adding should work");
        let state: State = serde_json::from_value(state).expect("the state should parse");

        let attachment = state
            .tracks
            .iter()
            .find(|track| track.is_attachment())
            .expect("the fixture should have an attachment row");
        assert!(!attachment.is_stream(), "an attachment is not a stream");

        let into = scratch.join("viewed");
        let viewable = client
            .ask(mkvtui::wire::ViewAttachment {
                track: attachment.id.clone(),
                into: into.to_str().unwrap(),
            })
            .expect("viewing should work");

        assert_eq!(viewable.kind, "text/plain");
        assert!(viewable.path.ends_with(".txt"), "unexpected path: {}", viewable.path);
        assert!(viewable.bytes > 0, "no bytes reported");

        let written = Path::new(&viewable.path);
        assert!(written.is_file(), "missing extracted file: {}", viewable.path);
        assert!(written.starts_with(&into), "written outside dir: {}", viewable.path);
        assert!(
            written.metadata().expect("stat").permissions().readonly(),
            "the file handed to the desktop is writable"
        );
    });
}

#[test]
fn a_measurement_arrives_without_polling_and_reaches_the_table() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let source = matroska_without_statistics(&mkvmerge, scratch);
        let state = client
            .call("merge.addFiles", json!({ "paths": [ source ] }))
            .expect("adding should work");

        let before: State = serde_json::from_value(state).expect("the state should parse");
        let track = before.tracks.first().expect("one track");
        assert!(track.size_in_bytes().is_none(), "fixture must lack size");
        assert_eq!(track.human_size(), "");

        let started = client.call("merge.measure", json!({})).expect("measuring");
        assert_eq!(started["started"].as_array().map(Vec::len), Some(1));

        // Wait passively for the unsolicited `merge.measured` notification without calling RPC.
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
        assert!(note.params["file"].is_string(), "missing file in {note:?}");
        assert!(
            note.params["tracks"]
                .as_object()
                .is_some_and(|tracks| !tracks.is_empty()),
            "missing tracks in {note:?}"
        );

        let after: State =
            serde_json::from_value(client.call("merge.state", json!({})).expect("merge.state"))
                .expect("the state should parse");
        let track = after.tracks.first().expect("one track");
        let measured = track
            .stream()
            .and_then(|stream| stream.measured_bytes())
            .expect("a byte count");
        assert!(
            (19_000..25_000).contains(&measured),
            "expected roughly the sample data, got {measured}"
        );
        assert_eq!(track.size_in_bytes(), Some(measured));

        let frame = mkvtui::preview::render_state(&after, &Layout::default(), 130, 12, 0);
        let human = track.human_size();
        assert!(!human.is_empty(), "the table should have a size to show");
        assert!(
            frame.contains(&human),
            "expected {human:?} in the table:\n{frame}"
        );
    });
}

#[test]
fn the_requests_the_app_sends_are_the_ones_the_core_answers() {
    with_core!(client, scratch, {
        let paths = generate_inputs(
            scratch,
            &["Part1.eng.wav", "Part2.eng.wav", "Extra.ger.srt"],
        );
        let reply = client
            .ask(mkvtui::wire::NewConfig {
                paths: vec![paths[0].clone()],
            })
            .expect("merge.new initial");
        let mut app = App::new(reply.state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mkvtui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        assert_eq!(app.state.files.len(), 1, "start files missing: {:?}", app.message());
        assert!(!app.state.undo.can, "starting files must not be undoable");
        assert!(!app.state.global.destination.is_empty(), "destination not derived");

        let first = app.state.files[0].id.clone();
        send(
            &mut app,
            Request::AppendFiles {
                paths: vec![paths[1].clone()],
                target: first,
            },
        );
        assert_eq!(app.state.files.len(), 2, "appended file missing: {:?}", app.message());
        assert!(app.state.files[1].appended);

        send(
            &mut app,
            Request::AddFiles {
                paths: vec![paths[2].clone()],
                attachments: Vec::new(),
            },
        );
        assert_eq!(app.state.files.len(), 3, "added file missing: {:?}", app.message());
        assert!(app.state.undo.can, "adding a file later should be undoable");

        let extra = app.state.files[2].id.clone();
        send(&mut app, Request::RemoveFiles { files: vec![extra] });
        assert_eq!(app.state.files.len(), 2, "file not removed: {:?}", app.message());

        let track = app.state.tracks[0].id.clone();
        send(
            &mut app,
            Request::SetTrack {
                tracks: vec![track.clone()],
                property: "language".to_owned(),
                value: json!("ger"),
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
            "unexpected language: {:?}",
            app.message()
        );

        let saved = scratch.join("from-the-tui.mtxcfg");
        let ids_before: Vec<String> = app.state.files.iter().map(|file| file.id.clone()).collect();
        send(
            &mut app,
            Request::SaveConfig {
                path: saved.to_string_lossy().into_owned(),
            },
        );
        assert!(saved.is_file(), "SaveConfig wrote no file");
        assert_eq!(
            app.state.files.iter().map(|file| file.id.clone()).collect::<Vec<_>>(),
            ids_before,
            "saving disturbed the open state"
        );

        send(
            &mut app,
            Request::OpenConfig {
                path: saved.to_string_lossy().into_owned(),
            },
        );
        assert_eq!(app.state.files.len(), 2, "OpenConfig lost files");
    });
}

#[test]
fn moving_a_file_keeps_the_cursor_on_it() {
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

        let parent = app.state.files[0].id.clone();
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::AppendFiles {
                paths: vec![paths[1].clone()],
                target: parent,
            },
            &mut reordering,
        );

        app.act(Action::Focus(Pane::Files));
        app.set_viewport(8, 8, 8, 8);
        assert_eq!(app.state.files.len(), 3);

        app.files.move_to(2, 3, 8);
        let carried = app.state.files[2].id.clone();

        let request = app.act(Action::Reorder(Direction::Up)).expect("a move");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, request, &mut reordering);

        assert_eq!(app.state.files[0].id, carried);
        assert_eq!(
            app.state.files.get(app.files.cursor()).map(|file| file.id.clone()),
            Some(carried),
            "the cursor let go of the file it moved"
        );
    });
}

#[test]
fn edited_chapters_and_tags_replace_source_metadata_and_survive_parking() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Rich.eng.wav"]);
        let chapters_in = scratch.join("in.txt");
        std::fs::write(
            &chapters_in,
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Original A\nCHAPTER02=00:00:00.400\nCHAPTER02NAME=Original B\n",
        )
        .expect("write chapters");
        let tags_in = scratch.join("authored.xml");
        std::fs::write(
            &tags_in,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tags><Tag><Targets/>\
             <Simple><Name>TITLE</Name><String>The Original</String></Simple></Tag></Tags>\n",
        )
        .expect("write tags");

        let source = scratch.join("ChapteredAndTagged.mkv");
        common::run_mkvmerge(
            &mkvmerge,
            &source,
            &[
                "--chapters",
                chapters_in.to_str().unwrap(),
                "--global-tags",
                tags_in.to_str().unwrap(),
                &wav[0],
            ],
        );

        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [ source.to_string_lossy() ] }))
                .expect("adding"),
        )
        .expect("the state should deserialise");
        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;

        // 1. Chapters replace via wire::ChaptersOf -> document -> Request::ReplaceMetadata.
        let chap_row = app
            .state
            .tracks
            .iter()
            .find(|track| track.is_chapters())
            .expect("chapters row")
            .clone();
        let file = chap_row.file.clone().expect("chapters file");
        let answer = client
            .ask(mkvtui::wire::ChaptersOf { file })
            .expect("chaptersOf");
        assert_eq!(answer.chapters.len(), 2);

        let text = document::write_chapters(&answer.chapters, answer.editions);
        let clean = document::read_chapters(&text.replace("Original A", "Renamed"))
            .expect("read chapters back");
        assert!(!clean.contains('#'), "note leaked into chapter text:\n{clean}");
        let chap_out = scratch.join("edited.txt");
        std::fs::write(&chap_out, &clean).expect("write edited chapters");

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::ReplaceMetadata {
                track: chap_row.id.clone(),
                path: chap_out.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );
        let options: Vec<String> = serde_json::from_value(
            client
                .call("merge.buildOptions", json!({}))
                .expect("buildOptions")["options"]
                .clone(),
        )
        .unwrap();
        assert!(options.iter().any(|o| o == "--no-chapters"), "{options:?}");
        assert!(
            options
                .windows(2)
                .any(|p| p[0] == "--chapters" && p[1] == chap_out.to_string_lossy()),
            "{options:?}"
        );
        let after_chap = app.state.tracks.iter().find(|t| t.id == chap_row.id).unwrap();
        assert!(after_chap.copy);
        assert!(after_chap.is_overridden());
        assert_eq!(after_chap.entries(), Some(2));
        assert_eq!(after_chap.replacement(), chap_out.to_string_lossy());

        // 2. Global tags replace via session::edit_tags -> Request::ReplaceMetadata + Undo/Redo + park check.
        let tags_row = app
            .state
            .tracks
            .iter()
            .find(|track| track.kind == "global-tags")
            .expect("global tags row")
            .clone();
        assert_eq!(
            app.state.tags_of(&tags_row),
            vec![("Title".to_owned(), "The Original".to_owned())]
        );
        let written =
            mkvtui::session::edit_tags(&mut client, tags_row.id.clone(), scratch).expect("editTags");
        let xml_text = std::fs::read_to_string(&written.path).expect("read XML");
        assert!(xml_text.contains("The Original"));
        let tags_out = scratch.join("edited.xml");
        std::fs::write(&tags_out, xml_text.replace("The Original", "The Edited One"))
            .expect("write edited tags");

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::ReplaceMetadata {
                track: tags_row.id.clone(),
                path: tags_out.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );
        let options: Vec<String> = serde_json::from_value(
            client
                .call("merge.buildOptions", json!({}))
                .expect("buildOptions")["options"]
                .clone(),
        )
        .unwrap();
        assert!(options.iter().any(|o| o == "--no-global-tags"), "{options:?}");
        assert!(
            options
                .windows(2)
                .any(|p| p[0] == "--global-tags" && p[1] == tags_out.to_string_lossy()),
            "{options:?}"
        );
        let rendered_tags_line = |app: &App| {
            mkvtui::preview::render_to_text(&app.state, &Layout::default(), 120, 20)
                .lines()
                .find(|line| line.contains("The Edited One"))
                .expect("edited tags should render")
                .to_owned()
        };
        assert!(rendered_tags_line(&app).contains('✓'));

        // Undo takes back only the tags replacement; Redo + SetCopy parking keeps override.
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        let options_undone: Vec<String> = serde_json::from_value(
            client.call("merge.buildOptions", json!({})).unwrap()["options"].clone(),
        )
        .unwrap();
        assert!(!options_undone.iter().any(|o| o == "--global-tags" || o == "--no-global-tags"));
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Redo, &mut reordering);

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetCopy {
                tracks: vec![tags_row.id.clone()],
                copy: false,
            },
            &mut reordering,
        );
        let parked = app.state.tracks.iter().find(|t| t.id == tags_row.id).unwrap();
        assert!(!parked.copy);
        assert!(parked.is_overridden());
        assert_eq!(parked.replacement(), tags_out.to_string_lossy());
        assert_eq!(
            app.state.tags_of(parked),
            vec![("Title".to_owned(), "The Edited One".to_owned())]
        );
        assert!(!rendered_tags_line(&app).contains('✓'));

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetCopy {
                tracks: vec![tags_row.id],
                copy: true,
            },
            &mut reordering,
        );
        assert!(rendered_tags_line(&app).contains('✓'));
    });
}

#[test]
fn a_column_edited_elsewhere_is_one_thing_to_take_back() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.eng.wav", "Two.eng.wav", "Three.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": paths }))
                .expect("adding"),
        )
        .expect("the state should deserialise");
        let schema = client
            .ask(mkvtui::wire::TrackSchema {})
            .expect("trackSchema")
            .properties;

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mkvtui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        let name = schema.into_iter().find(|p| p.key == "name").expect("name prop");
        let tracks: Vec<&mkvtui::model::Track> = app.state.tracks.iter().collect();
        assert_eq!(tracks.len(), 3);

        let text = document::write_column(&app.state, &name, &tracks);
        let typed = text
            .replace(&format!("{}: ", tracks[0].id), &format!("{}: First", tracks[0].id))
            .replace(&format!("{}: ", tracks[1].id), &format!("{}: Second", tracks[1].id));
        let edits = document::read_column(&typed, &name, &tracks).expect("read column");
        assert_eq!(edits.len(), 2);

        let ids: Vec<String> = tracks.iter().map(|track| track.id.clone()).collect();
        send(&mut app, Request::SetMany { edits, draft: None });

        let named = |app: &App, id: &str| {
            app.state
                .tracks
                .iter()
                .find(|track| track.id == id)
                .and_then(|track| track.stream())
                .map(|stream| stream.name().to_owned())
                .unwrap_or_default()
        };
        assert_eq!(named(&app, &ids[0]), "First", "{:?}", app.message());
        assert_eq!(named(&app, &ids[1]), "Second");
        assert_eq!(named(&app, &ids[2]), "");

        send(&mut app, Request::Undo);
        assert_eq!(named(&app, &ids[0]), "");
        assert_eq!(named(&app, &ids[1]), "");

        send(&mut app, Request::Redo);
        assert_eq!(named(&app, &ids[1]), "Second");
    });
}

#[test]
fn a_file_can_be_appended_onto_the_one_above_it() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["One.eng.wav", "Two.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": paths }))
                .expect("adding"),
        )
        .expect("the state should deserialise");

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;
        let mut send = |app: &mut App, request| {
            mkvtui::session::apply(&mut client, &mut encoder, app, request, &mut reordering);
        };

        assert_eq!(app.state.files.len(), 2);
        assert!(app.state.files.iter().all(|file| !file.appended));

        app.act(Action::Focus(Pane::Files));
        app.set_viewport(8, 8, 8, 8);
        assert_eq!(app.focus(), Focus::Files);
        app.files.move_to(1, 2, 8);

        let parent_id = app.state.files[0].id.clone();
        let second = app.state.files[1].clone();
        let request = app.act(Action::ToggleAppended);
        assert!(matches!(&request, Some(Request::Reappend { target, .. }) if *target == parent_id));
        send(&mut app, request.expect("a request"));

        let joined = app.state.files.iter().find(|f| f.appended).expect("appended file");
        assert_eq!(joined.appended_to.as_deref(), Some(parent_id.as_str()));
        assert_eq!(joined.file_name, second.file_name);
        let bound = |app: &App| {
            app.state
                .tracks
                .iter()
                .filter(|t| t.stream().is_some_and(|s| s.appended()))
                .count()
        };
        assert_eq!(bound(&app), 1);

        // Detach preserves file & status, and Undo re-appends cleanly.
        app.files.move_to(1, 2, 8);
        let back = app.act(Action::ToggleAppended);
        assert!(matches!(back, Some(Request::Detach { .. })));
        send(&mut app, back.expect("a request"));
        assert!(app.state.files.iter().all(|file| !file.appended));
        assert_eq!(bound(&app), 0);
        let said = app.message().unwrap_or_default().to_owned();
        assert!(said.contains("un-appended") && !said.contains("again"), "{said:?}");
        assert_eq!(app.state.undo.label, "un-appending");

        send(&mut app, Request::Undo);
        assert!(
            app.state
                .files
                .iter()
                .any(|f| f.appended_to.as_deref() == Some(parent_id.as_str()))
        );
    });
}

#[test]
fn subtitle_extraction_and_unselected_add_work_end_to_end() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let sub_in = scratch.join("input.srt");
        std::fs::write(&sub_in, "1\n00:00:01,000 --> 00:00:02,000\nExtracted line\n\n")
            .expect("write input srt");
        let audio = generate_inputs(scratch, &["Show.eng.wav"]);
        let source = scratch.join("Show.mkv");
        let built = std::process::Command::new(&mkvmerge)
            .args([
                "-q",
                "-o",
                source.to_str().unwrap(),
                audio[0].as_str(),
                "--language",
                "0:eng",
                sub_in.to_str().unwrap(),
            ])
            .status()
            .expect("run mkvmerge");
        assert!(built.success(), "mkvmerge fixture build failed: {built:?}");

        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [source.to_str().unwrap()] }))
                .expect("adding mkv"),
        )
        .expect("state");

        let mut app = App::new(state);
        app.set_viewport(8, 8, 8, 8);
        let sub_row = app
            .state
            .tracks
            .iter()
            .position(|t| t.kind == "subtitles")
            .expect("subtitle row");
        assert_eq!(
            app.state.tracks[sub_row].extractable_subtitle_extension(),
            Some("srt")
        );
        app.tracks.move_to(sub_row, app.rows().len(), 8);

        let mut encoder = None;
        let mut reordering = None;
        assert_eq!(app.act(Action::Extract), None);
        assert!(app.saving().is_some_and(|s| s.is_extract()));

        // Select `Extract & add` (`Tab` -> `Tab` -> `Right` -> `Enter`).
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Right, crossterm::event::KeyModifiers::NONE);
        let request = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("extract request");

        let expected_out = scratch.join("Show.en.srt");
        assert!(
            matches!(&request, Request::Extract { path, after: mkvtui::command::AfterExtract::AddUnselected, overwrite: false, .. } if path == expected_out.to_str().unwrap()),
            "unexpected extract request: {request:?}"
        );

        mkvtui::session::apply(&mut client, &mut encoder, &mut app, request, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for subtitle extraction"
            );
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let extracted = std::fs::read_to_string(&expected_out).expect("extracted srt written");
        assert!(extracted.contains("Extracted line"), "{extracted:?}");
        assert_eq!(app.state.files.len(), 2, "extracted subtitle should be added");
        let added_track = app
            .state
            .tracks
            .iter()
            .find(|t| t.file.as_deref() == Some(app.state.files[1].id.as_str()))
            .expect("added subtitle track");
        assert!(!added_track.copy, "added subtitle should start unselected");

        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        assert_eq!(app.state.files.len(), 1, "one undo removes added subtitle");
    });
}

#[test]
fn cli_once_opens_saved_mtxcfg_project() {
    let Some(core_bin) = common::core_binary() else {
        return;
    };

    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Alpha.srt", "Beta.srt"]);
        client.call("merge.new", json!({"paths": paths})).unwrap();
        let project = scratch.join("Saved Project.mtxcfg");
        client
            .call(
                "merge.save",
                json!({"path": project.to_str().unwrap(), "persistMetadata": false}),
            )
            .unwrap();

        let output = std::process::Command::new(env!("CARGO_BIN_EXE_mkvtui"))
            .arg("--core")
            .arg(&core_bin)
            .arg("--once")
            .arg(&project)
            .output()
            .expect("run mkvtui --once on .mtxcfg");

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "mkvtui --once failed on .mtxcfg: status={:?}\nstderr:\n{stderr}\nstdout:\n{stdout}",
            output.status.code()
        );
        assert!(
            stdout.contains("Alpha.srt") && stdout.contains("Beta.srt"),
            "rendered frame missing saved project files:\n{stdout}"
        );
    });
}

#[test]
fn cli_inspect_resolves_relative_mtxcfg_paths_and_renders_schema_options() {
    let Some(core_bin) = common::core_binary() else {
        return;
    };

    with_core!(client, scratch, {
        let srt = scratch.join("Rel.srt");
        common::write_srt(&srt);
        client
            .call("merge.new", json!({"paths": [srt.to_str().unwrap()]}))
            .unwrap();
        let state = client.call("merge.state", json!({})).unwrap();
        let tid = state["tracks"][0]["id"].as_str().unwrap();
        client
            .call("merge.setTrack", json!({"tracks": [tid], "props": {"delay": "-150"}}))
            .unwrap();

        let project = scratch.join("rel.mtxcfg");
        client
            .call(
                "merge.save",
                json!({"path": project.to_str().unwrap(), "persistMetadata": false}),
            )
            .unwrap();

        // Rewrite fileName and destination to relative paths inside the .mtxcfg (as `mkvtoolnix-core build` writes).
        let raw = std::fs::read_to_string(&project).unwrap();
        let abs_srt = srt.to_str().unwrap().replace('\\', "\\\\");
        let abs_dest = scratch.join("Rel.mks").to_str().unwrap().replace('\\', "\\\\");
        let rel_json = raw
            .replace(&abs_srt, "Rel.srt")
            .replace(&abs_dest, "rel_out.mks");
        std::fs::write(&project, rel_json).unwrap();

        let output = std::process::Command::new(env!("CARGO_BIN_EXE_mkvtui"))
            .current_dir(scratch)
            .arg("--core")
            .arg(&core_bin)
            .arg("--inspect")
            .arg("rel.mtxcfg")
            .output()
            .expect("run mkvtui --inspect rel.mtxcfg");

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "mkvtui --inspect failed: status={:?}\nstderr:\n{stderr}\nstdout:\n{stdout}",
            output.status.code()
        );
        assert!(
            stdout.contains("Rel.srt") && stdout.contains("Options:") && stdout.contains("-150"),
            "inspect output missed relative file or schema Options/delay:\n{stdout}"
        );
        assert!(
            !stdout.contains("missing"),
            "relative source file resolved inside scratch dir instead of caller CWD:\n{stdout}"
        );
    });
}

#[test]
fn set_many_preserves_editor_draft_on_rpc_error_and_cleans_up_on_success() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["Clip.eng.wav"]);
        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": paths }))
                .expect("add file"),
        )
        .expect("state");
        let track_id = state.tracks[0].id.clone();

        let mut app = App::new(state);
        let mut encoder = None;
        let mut reordering = None;

        let bad_dir = scratch.join("track-bad");
        std::fs::create_dir_all(&bad_dir).unwrap();
        let bad_draft = bad_dir.join("edited.txt");
        std::fs::write(&bad_draft, "language: not-a-valid-language-tag-12345\n").unwrap();

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetMany {
                edits: vec![mkvtui::document::Edit {
                    track: track_id.clone(),
                    property: "language".to_owned(),
                    value: serde_json::Value::String("not-a-valid-language-tag-12345".to_owned()),
                }],
                draft: Some(bad_draft.clone()),
            },
            &mut reordering,
        );

        assert!(
            bad_draft.is_file(),
            "failed merge.editTracks must preserve draft at {}",
            bad_draft.display()
        );
        let msg = app.message().unwrap_or_default();
        assert!(
            msg.contains("edits kept at") && msg.contains(&bad_draft.display().to_string()),
            "error notice should mention kept draft path, got {msg:?}"
        );

        let ok_dir = scratch.join("track-ok");
        std::fs::create_dir_all(&ok_dir).unwrap();
        let ok_draft = ok_dir.join("edited.txt");
        std::fs::write(&ok_draft, "name: Renamed\n").unwrap();

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetMany {
                edits: vec![mkvtui::document::Edit {
                    track: track_id.clone(),
                    property: "name".to_owned(),
                    value: serde_json::Value::String("Renamed".to_owned()),
                }],
                draft: Some(ok_draft.clone()),
            },
            &mut reordering,
        );

        assert!(
            !ok_draft.exists() && !ok_dir.exists(),
            "successful merge.editTracks must clean up temporary draft and parent dir"
        );
        assert_eq!(
            app.state.tracks[0]
                .stream()
                .map(|s| s.name())
                .unwrap_or_default(),
            "Renamed"
        );
    });
}

#[test]
fn external_chapters_xml_import_retry_undo_redo_and_remove_against_core() {
    with_core!(client, scratch, {
        let wav = scratch.join("clip.wav");
        common::write_wav(&wav, 4_800);

        let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("examples");
        let ch1 = scratch.join("example-chapters-1.xml");
        let ch2 = scratch.join("example-chapters-2.xml");
        std::fs::copy(examples.join("example-chapters-1.xml"), &ch1).expect("copy ex1");
        std::fs::copy(examples.join("example-chapters-2.xml"), &ch2).expect("copy ex2");

        let mut app = App::starting_from(
            State::default(),
            Some(format!("{}/", scratch.display())),
        );
        app.knows_media(mkvtui::session::media_extensions(&mut client));
        let mut encoder = None;
        let mut reordering = None;

        app.act(Action::Open);
        let mark_by_name = |app: &mut App, name: &str| {
            let idx = app
                .opening()
                .unwrap()
                .matches()
                .iter()
                .position(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("missing {name} in open dialog"));
            app.point_in_opening(idx);
            app.key_in_opening(crossterm::event::KeyCode::Char(' '), crossterm::event::KeyModifiers::NONE);
        };

        mark_by_name(&mut app, "clip.wav");
        mark_by_name(&mut app, "example-chapters-1.xml");
        mark_by_name(&mut app, "example-chapters-2.xml");

        let failed_req = app
            .key_in_opening(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("Enter commits AddFiles");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, failed_req, &mut reordering);

        // Two chapter XMLs are rejected atomically, keeping Open + all 3 marks intact.
        let field = app.opening().expect("Open must remain open after 2-chapters error");
        assert_eq!(field.marked(), 3);
        assert!(
            field
                .error()
                .is_some_and(|msg| msg.contains("Only one external chapter file")),
            "unexpected error: {:?}",
            field.error()
        );
        assert!(app.state.files.is_empty());

        let diagnostic = &app.messages().last().expect("full refusal in log").text;
        assert!(diagnostic.contains(ch1.to_str().unwrap()) && diagnostic.contains(ch2.to_str().unwrap()));
        assert!(!field.error().unwrap().contains('\n'));

        // Unmark example-chapters-1.xml and retry -> adds WAV + standalone chapters in one undo step.
        mark_by_name(&mut app, "example-chapters-1.xml");
        assert_eq!(app.opening().unwrap().marked(), 2);
        let ok_req = app
            .key_in_opening(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("Enter retries AddFiles");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, ok_req, &mut reordering);

        assert!(app.opening().is_none(), "Open must close on success");
        assert_eq!(app.state.files.len(), 1);
        let chap = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_external_chapters())
            .expect("standalone chapters row");
        assert_eq!(chap.entries(), Some(2));
        assert!(chap.chapters_path().is_some_and(|p| p.ends_with("example-chapters-2.xml")));
        assert!(
            app.message().is_some_and(|m| m.contains("imported")),
            "expected import notice, got {:?}",
            app.message()
        );

        // Undo removes both WAV and standalone chapters; Redo restores both.
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        assert!(app.state.files.is_empty());
        assert!(!app.state.tracks.iter().any(|t| t.is_chapters()));

        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Redo, &mut reordering);
        assert_eq!(app.state.files.len(), 1);
        assert!(app.state.tracks.iter().any(|t| t.is_external_chapters()));

        // Selecting standalone chapters and pressing ClearCell (`Ctrl+U`) removes it, Undo restores it.
        let chap_idx = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|i| app.state.track(i))
                    .is_some_and(|t| t.is_external_chapters())
            })
            .expect("chapters row in app.rows()");
        app.act(Action::Focus(Pane::Tracks));
        while app.current_track().map(|t| t.id.as_str()) != Some("chapters") {
            let step = if chap_idx > app.tracks.cursor() {
                Direction::Down
            } else {
                Direction::Up
            };
            app.act(Action::MoveCursor(step));
        }
        let remove_req = app.act(Action::ClearCell).expect("Ctrl+U removes standalone chapters");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, remove_req, &mut reordering);
        assert!(!app.state.tracks.iter().any(|t| t.is_chapters()));

        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        assert!(app.state.tracks.iter().any(|t| t.is_external_chapters()));
    });
}

#[test]
fn chapter_errors_keep_the_reason_visible_and_full_paths_in_the_log() {
    with_core!(client, scratch, {
        let wav = scratch.join("movie.wav");
        common::write_wav(&wav, 4_800);
        let xml = scratch.join("good.xml");
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/example-chapters-1.xml");
        std::fs::copy(example, &xml).unwrap();
        let dir = scratch.join("long-directory-name-".repeat(6));
        std::fs::create_dir(&dir).unwrap();
        let bad = dir.join("bad.xml");
        std::fs::write(&bad, "<?xml version=\"1.0\"?><Chapters>").unwrap();
        let state = client.call("merge.new", json!({"paths": [wav, xml]})).unwrap();
        let mut app = App::new(serde_json::from_value(state).unwrap());
        app.act(Action::Open);
        let path = bad.to_str().unwrap();
        let add = Request::AddFiles { paths: vec![path.into()], attachments: vec![] };
        mkvtui::session::apply(&mut client, &mut None, &mut app, add, &mut None);
        let inline = app.opening().unwrap().error().unwrap();
        assert!(inline.starts_with("Invalid XML at position") && inline.contains("bad.xml"), "{inline}");
        assert!(app.messages().last().unwrap().text.contains(path));
        app.key_in_opening(crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
        std::fs::write(
            &bad,
            r#"<?xml version="1.0"?><Chapters><EditionEntry><ChapterAtom/></EditionEntry></Chapters>"#,
        )
        .unwrap();
        let edit = Request::ReplaceMetadata { track: "chapters".into(), path: path.into() };
        mkvtui::session::apply(&mut client, &mut None, &mut app, edit, &mut None);
        assert_eq!(app.state.global.chapters, xml.to_str().unwrap());
        let logged = &app.messages().last().unwrap().text;
        assert!(logged.contains("edits kept at") && logged.contains(path));
        let screen = mkvtui::preview::Preview::from_app(app).render(100, 24).lines().join("\n");
        assert!(screen.contains("ChapterTimeStart") && screen.contains("bad.xml"), "{screen}");
    });
}

#[test]
fn extracts_embedded_attachment_raw_bytes_and_extracts_and_imports_chapters_against_core() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };

    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Clip.wav"]);
        let raw_bytes = b"\x00\x01\xffRAW_PAYLOAD\x02\x03".to_vec();
        let raw_in = scratch.join("payload.bin");
        std::fs::write(&raw_in, &raw_bytes).expect("write payload");
        let ex2 = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/example-chapters-2.xml");

        let source = scratch.join("Clip.mkv");
        common::run_mkvmerge(
            &mkvmerge,
            &source,
            &[
                "--chapters",
                ex2.to_str().unwrap(),
                "--attachment-mime-type",
                "application/octet-stream",
                "--attach-file",
                raw_in.to_str().unwrap(),
                &wav[0],
            ],
        );
        std::fs::remove_file(&raw_in).expect("remove source payload fixture so extraction creates it fresh");

        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [source.to_str().unwrap()] }))
                .expect("add Clip.mkv"),
        )
        .expect("state");

        let mut app = App::new(state);
        app.set_viewport(12, 8, 8, 8);
        let mut encoder = None;
        let mut reordering = None;

        // 1. Select embedded attachment row and extract raw bytes via `e`.
        let att_row = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| app.state.track(idx))
                    .is_some_and(|t| t.is_attachment() && !t.is_external_attachment())
            })
            .expect("embedded attachment row");
        app.tracks.move_to(att_row, app.rows().len(), 8);
        assert_eq!(app.act(Action::Extract), None);
        assert_eq!(app.saving().expect("extract attachment dialog").name(), "payload.bin");
        let att_req = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("Enter commits attachment extract");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, att_req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "attachment extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        // Default directory is `scratch`, where `payload.bin` already exists, or rename? Wait: `payload.bin` wasn't an open source file, AND it existed in `scratch`, so Enter popped Confirm overwrite!
        // Confirm overwrite cleanly or extract to a non-colliding filename if Confirm opened.
        if app.mode().confirming().is_some() {
            let confirm_req = app
                .key_in_confirm(crossterm::event::KeyCode::Char('y'), crossterm::event::KeyModifiers::NONE)
                .expect("y overwrites payload.bin");
            mkvtui::session::apply(&mut client, &mut encoder, &mut app, confirm_req, &mut reordering);
            while app.activity() == mkvtui::app::Activity::Extracting {
                assert!(std::time::Instant::now() < deadline, "attachment extract timed out");
                let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        assert_eq!(std::fs::read(&raw_in).expect("extracted payload"), raw_bytes);

        // 2. Select embedded chapters row, extract + import via `Extract & add` -> becomes active standalone §+ chapters and deselects embedded chapters.
        let chap_row = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| app.state.track(idx))
                    .is_some_and(|t| t.is_chapters() && !t.is_external_chapters())
            })
            .expect("embedded chapters row");
        app.tracks.move_to(chap_row, app.rows().len(), 8);
        assert_eq!(app.act(Action::Extract), None);
        assert_eq!(app.saving().expect("extract chapters dialog").name(), "Clip.chapters.xml");
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Right, crossterm::event::KeyModifiers::NONE);
        let chap_req = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("Enter on Extract & add");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, chap_req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "chapters extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let extracted_xml = scratch.join("Clip.chapters.xml");
        assert!(extracted_xml.is_file(), "expected extracted Clip.chapters.xml");
        let standalone = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_external_chapters())
            .expect("extracted chapters imported as standalone row");
        assert_eq!(standalone.entries(), Some(2));
        let embedded_chap = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_chapters() && !t.is_external_chapters())
            .expect("embedded chapters row");
        assert!(!embedded_chap.copy, "embedded chapters should auto-deselect on Extract & add");

        // One undo reverts the imported standalone chapters + embedded chapter deselection.
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        assert!(!app.state.tracks.iter().any(|t| t.is_external_chapters()));
        assert!(app.state.tracks.iter().any(|t| t.is_chapters() && t.copy));
    });
}

#[test]
fn webm_chapter_warning_follows_destination_and_reappears_on_reopen() {
    with_core!(client, scratch, {
        let wav = scratch.join("movie.wav");
        common::write_wav(&wav, 4_800);
        let xml = scratch.join("hidden.xml");
        std::fs::write(
            &xml,
            r#"<?xml version="1.0"?><Chapters><EditionEntry><ChapterAtom>
                <ChapterTimeStart>00:00:00.000</ChapterTimeStart><ChapterFlagHidden>1</ChapterFlagHidden>
            </ChapterAtom></EditionEntry></Chapters>"#,
        )
        .unwrap();
        let state = client.call("merge.new", json!({"paths": [wav, xml]})).unwrap();
        let mut app = App::new(serde_json::from_value(state).unwrap());
        assert!(app.message().is_none());

        let set = Request::SetGlobal {
            key: "destination".into(),
            value: scratch.join("out.webm").to_str().unwrap().into(),
        };
        mkvtui::session::apply(&mut client, &mut None, &mut app, set, &mut None);
        let warning = app.message().unwrap().to_owned();
        assert!(warning.contains("WebM") && warning.contains("ChapterFlagHidden"));
        app.clear_message();
        app.adopt(serde_json::from_value(client.call("merge.state", json!({})).unwrap()).unwrap());
        assert!(app.message().is_none(), "refresh repeated a dismissed warning");
        mkvtui::session::apply(&mut client, &mut None, &mut app, Request::Undo, &mut None);
        assert!(app.state.global.webm_chapter_warning.is_none());
        mkvtui::session::apply(&mut client, &mut None, &mut app, Request::Redo, &mut None);
        assert_eq!(app.message(), Some(warning.as_str()));

        let path = scratch.join("saved.mtxcfg");
        client.call("merge.save", json!({"path": path})).unwrap();
        let reopened = client.call("merge.open", json!({"path": path})).unwrap();
        let fresh = App::new(serde_json::from_value(reopened).unwrap());
        let mut preview = mkvtui::preview::Preview::from_app(fresh);
        let screen = preview.render(100, 24).lines().join("\n");
        assert!(screen.contains(&warning), "{screen}");
        preview.app_mut().act(Action::MoveCursor(Direction::Down));
        assert!(preview.app().message().is_none());
        let properties = preview.render(100, 24).lines().join("\n");
        assert!(properties.contains("Warning") && properties.contains("ChapterFlagHidden"), "{properties}");
    });
}

#[test]
fn extract_and_add_orig_on_overridden_chapters_parks_edit_and_undo_restores_it() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };

    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Story.wav"]);
        let orig_xml = scratch.join("orig.xml");
        std::fs::write(
            &orig_xml,
            r#"<?xml version="1.0"?><Chapters><EditionEntry><ChapterAtom>
                <ChapterTimeStart>00:00:00.000</ChapterTimeStart>
                <ChapterDisplay><ChapterString>Original Act</ChapterString></ChapterDisplay>
            </ChapterAtom></EditionEntry></Chapters>"#,
        )
        .expect("write orig.xml");

        let source = scratch.join("Story.mkv");
        common::run_mkvmerge(
            &mkvmerge,
            &source,
            &["--chapters", orig_xml.to_str().unwrap(), &wav[0]],
        );

        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [source.to_str().unwrap()] }))
                .expect("add Story.mkv"),
        )
        .expect("state");

        let mut app = App::new(state);
        app.set_viewport(12, 8, 8, 8);
        let mut encoder = None;
        let mut reordering = None;

        let chap_id = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_chapters() && !t.is_external_chapters())
            .expect("embedded chapters track")
            .id
            .clone();

        let edited_path = scratch.join("edited_chapters.txt");
        std::fs::write(
            &edited_path,
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Edited First\nCHAPTER02=00:00:00.500\nCHAPTER02NAME=Edited Second\n",
        )
        .expect("write edited_chapters.txt");

        let replaced: State = serde_json::from_value(
            client
                .call(
                    "merge.replaceMetadata",
                    json!({ "track": chap_id, "path": edited_path.to_str().unwrap() }),
                )
                .expect("replaceMetadata"),
        )
        .expect("replaced state");
        app.adopt(replaced);

        let chap_row = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| app.state.track(idx))
                    .is_some_and(|t| t.is_chapters() && !t.is_external_chapters())
            })
            .expect("embedded chapters row");
        app.tracks.move_to(chap_row, app.rows().len(), 8);

        let overridden = app.current_track().expect("current chapters track");
        assert!(overridden.is_overridden());
        assert!(overridden.copy);
        assert_eq!(overridden.entries(), Some(2));
        assert_eq!(app.reads_as(Action::Extract), ("extract original", true));

        assert_eq!(app.act(Action::Extract), None);
        assert_eq!(
            app.saving().expect("extract dialog").extract_kind(),
            Some(&mkvtui::command::ExtractKind::Chapters { overridden: true })
        );
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        app.key_in_saving(crossterm::event::KeyCode::Right, crossterm::event::KeyModifiers::NONE);
        let req = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("Enter on Extract & add orig");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "chapters extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let extracted_xml = scratch.join("Story.chapters.xml");
        assert!(extracted_xml.is_file(), "expected extracted Story.chapters.xml");
        let xml_body = std::fs::read_to_string(&extracted_xml).expect("read extracted xml");
        assert!(xml_body.contains("Original Act"), "missing original chapter in {xml_body}");
        assert!(!xml_body.contains("Edited First"), "unexpected edited chapter in {xml_body}");

        let msg = app.message().expect("status message after Extract & add orig");
        assert!(
            msg.contains("replaced edited chapters with Story.chapters.xml") && msg.contains("u to undo"),
            "unexpected notice: {msg}"
        );
        assert!(!msg.contains("edited_chapters.txt"), "notice leaked scratch filename: {msg}");

        let standalone = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_external_chapters())
            .expect("imported standalone chapters row");
        assert!(standalone.copy);
        assert_eq!(standalone.entries(), Some(1));

        let parked = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_chapters() && !t.is_external_chapters())
            .expect("embedded chapters row");
        assert!(parked.is_overridden());
        assert_eq!(parked.entries(), Some(2));
        assert!(!parked.copy, "edited chapters should remain parked while §+ is active");

        let opts_after_import: Vec<String> = serde_json::from_value(
            client.call("merge.buildOptions", json!({})).expect("buildOptions")["options"].clone(),
        )
        .expect("options vec");
        assert!(opts_after_import.iter().any(|o| o.ends_with("Story.chapters.xml")), "{opts_after_import:?}");
        assert!(!opts_after_import.iter().any(|o| o.ends_with("edited_chapters.txt")), "{opts_after_import:?}");

        mkvtui::session::apply(&mut client, &mut encoder, &mut app, Request::Undo, &mut reordering);
        assert!(!app.state.tracks.iter().any(|t| t.is_external_chapters()));
        let restored = app
            .state
            .tracks
            .iter()
            .find(|t| t.is_chapters() && !t.is_external_chapters())
            .expect("restored embedded chapters row");
        assert!(restored.is_overridden());
        assert_eq!(restored.entries(), Some(2));
        assert!(restored.copy, "Undo should reactivate edited chapters");

        let opts_after_undo: Vec<String> = serde_json::from_value(
            client.call("merge.buildOptions", json!({})).expect("buildOptions")["options"].clone(),
        )
        .expect("options vec");
        assert!(opts_after_undo.iter().any(|o| o.ends_with("edited_chapters.txt")), "{opts_after_undo:?}");
        assert!(!opts_after_undo.iter().any(|o| o.ends_with("Story.chapters.xml")), "{opts_after_undo:?}");
    });
}

#[test]
fn save_and_extract_remember_accepted_paths_against_core() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let exports = scratch.join("exports");
        let subs_out = scratch.join("subs_out");
        std::fs::create_dir(&exports).expect("exports");
        std::fs::create_dir(&subs_out).expect("subs_out");

        let sub_in = scratch.join("en.srt");
        std::fs::write(&sub_in, "1\n00:00:01,000 --> 00:00:02,000\nHi\n\n").expect("srt");
        let audio = generate_inputs(scratch, &["Film.eng.wav"]);
        let with_sub = scratch.join("Film.mkv");
        let status = std::process::Command::new(&mkvmerge)
            .args([
                "-q",
                "-o",
                with_sub.to_str().unwrap(),
                audio[0].as_str(),
                "--language",
                "0:en",
                sub_in.to_str().unwrap(),
            ])
            .status()
            .expect("mkvmerge");
        assert!(status.success());

        let reply = client
            .ask(mkvtui::wire::NewConfig {
                paths: vec![with_sub.to_string_lossy().into_owned()],
            })
            .expect("merge.new with_sub");
        let mut app = App::new(reply.state);
        app.set_viewport(8, 8, 8, 8);
        let mut encoder = None;
        let mut reordering = None;

        // Save project into `exports/custom.mtxcfg`.
        let saved_cfg = exports.join("custom.mtxcfg");
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SaveConfig {
                path: saved_cfg.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );
        assert!(saved_cfg.is_file());

        // Reopening Save suggests `exports/` + `custom.mtxcfg`.
        app.act(Action::Save);
        assert_eq!(
            app.saving().unwrap().directory(),
            mkvtui::paths::with_separator(&exports)
        );
        assert_eq!(app.saving().unwrap().name(), "custom.mtxcfg");
        app.key_in_saving(crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);

        // Extract subtitle into `subs_out/custom.srt`.
        let sub_row = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| app.state.track(idx))
                    .is_some_and(|t| t.kind == "subtitles")
            })
            .expect("subtitle row");
        app.tracks.move_to(sub_row, app.rows().len(), 8);
        app.act(Action::Extract);
        assert!(app.paste_in_saving(&format!("{}/custom.srt\n", subs_out.display())));
        let req = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("extract request");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(subs_out.join("custom.srt").is_file());

        // Reopening Extract on the same source remembers `subs_out/`, while Save still suggests `exports/custom.mtxcfg`.
        app.act(Action::Extract);
        assert_eq!(
            app.saving().unwrap().directory(),
            mkvtui::paths::with_separator(&subs_out)
        );
        app.key_in_saving(crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);

        app.act(Action::Save);
        assert_eq!(
            app.saving().unwrap().directory(),
            mkvtui::paths::with_separator(&exports)
        );
        assert_eq!(app.saving().unwrap().name(), "custom.mtxcfg");
        app.key_in_saving(crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);

        // Opening the saved `.mtxcfg` in a fresh App remembers its path for Save too.
        let mut reopened = App::new(State::default());
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut reopened,
            Request::OpenConfig {
                path: saved_cfg.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );
        reopened.act(Action::Save);
        assert_eq!(
            reopened.saving().unwrap().directory(),
            mkvtui::paths::with_separator(&exports)
        );
        assert_eq!(reopened.saving().unwrap().name(), "custom.mtxcfg");
    });
}

#[cfg(unix)]
#[test]
fn extract_through_symlink_parent_traversal_targets_resolved_directory() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let other = scratch.join("other");
        let child = other.join("child");
        std::fs::create_dir_all(&child).expect("other/child");
        let link = scratch.join("link");
        std::os::unix::fs::symlink(&child, &link).expect("symlink");

        let top_picked = scratch.join("picked.srt");
        let other_picked = other.join("picked.srt");
        std::fs::write(&top_picked, "TOP SENTINEL\n").expect("write top picked");
        std::fs::write(&other_picked, "OTHER OLD\n").expect("write other picked");

        let sub_in = scratch.join("input.srt");
        std::fs::write(&sub_in, "1\n00:00:01,000 --> 00:00:02,000\nExtracted via symlink\n\n")
            .expect("write input srt");
        let audio = generate_inputs(scratch, &["Show.eng.wav"]);
        let source = scratch.join("Show.mkv");
        let built = std::process::Command::new(&mkvmerge)
            .args([
                "-q",
                "-o",
                source.to_str().unwrap(),
                audio[0].as_str(),
                "--language",
                "0:eng",
                sub_in.to_str().unwrap(),
            ])
            .status()
            .expect("run mkvmerge");
        assert!(built.success(), "mkvmerge fixture build failed: {built:?}");

        let state: State = serde_json::from_value(
            client
                .call("merge.addFiles", json!({ "paths": [source.to_str().unwrap()] }))
                .expect("adding mkv"),
        )
        .expect("state");

        let mut app = App::new(state);
        app.set_viewport(8, 8, 8, 8);
        let sub_row = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| app.state.track(idx))
                    .is_some_and(|t| t.kind == "subtitles")
            })
            .expect("subtitle row");
        app.tracks.move_to(sub_row, app.rows().len(), 8);

        let mut encoder = None;
        let mut reordering = None;

        // 1. Pasting `link/../picked.srt` lists `other/`, prompts overwrite, replaces `other/picked.srt`, leaves `top/picked.srt` untouched.
        assert_eq!(app.act(Action::Extract), None);
        let pasted = format!("{}/../picked.srt", link.display());
        assert!(app.paste_in_saving(&pasted));
        assert_eq!(
            std::fs::canonicalize(app.saving().unwrap().directory()).expect("canon dir"),
            std::fs::canonicalize(&other).expect("canon other")
        );
        assert!(app.saving().unwrap().matches().iter().any(|e| e.name == "picked.srt"));

        assert_eq!(
            app.key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE),
            None,
            "expected overwrite confirmation for existing other/picked.srt"
        );
        assert!(
            app.mode()
                .confirming()
                .is_some_and(|c| c.question().contains("picked.srt"))
        );
        let req = app
            .key_in_confirm(
                crossterm::event::KeyCode::Char('y'),
                crossterm::event::KeyModifiers::NONE,
            )
            .expect("extract overwrite request");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(
            std::fs::read_to_string(&other_picked)
                .expect("read other/picked.srt")
                .contains("Extracted via symlink")
        );
        assert_eq!(
            std::fs::read_to_string(&top_picked).expect("read top picked.srt"),
            "TOP SENTINEL\n"
        );

        // 2. When only `top/picked.srt` exists, `link/../picked.srt` does not prompt overwrite and never touches `top/picked.srt`.
        std::fs::remove_file(&other_picked).expect("remove other picked");
        assert_eq!(app.act(Action::Extract), None);
        assert!(app.paste_in_saving(&pasted));
        let fresh_req = app
            .key_in_saving(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE)
            .expect("fresh extract without overwrite prompt");
        mkvtui::session::apply(&mut client, &mut encoder, &mut app, fresh_req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(
            std::fs::read_to_string(&other_picked)
                .expect("read fresh other/picked.srt")
                .contains("Extracted via symlink")
        );
        assert_eq!(
            std::fs::read_to_string(&top_picked).expect("read top picked.srt"),
            "TOP SENTINEL\n"
        );
    });
}

#[test]
fn saved_subtitle_row_refuses_mismatched_track_after_in_place_remux_and_preserves_output() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let wavs = generate_inputs(scratch, &["Clip.eng.wav"]);
        let opus = scratch.join("clip.opus");
        let audio_input = if std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-i",
                wavs[0].as_str(),
                "-c:a",
                "libopus",
                opus.to_str().unwrap(),
            ])
            .status()
            .is_ok_and(|s| s.success())
        {
            opus.to_string_lossy().into_owned()
        } else {
            wavs[0].clone()
        };

        let sub_in = scratch.join("sub.srt");
        std::fs::write(&sub_in, "1\n00:00:01,000 --> 00:00:02,000\nOriginal\n\n")
            .expect("write sub");

        let source = scratch.join("movie.mkv");
        let shifted = scratch.join("shifted.mkv");
        assert!(
            std::process::Command::new(&mkvmerge)
                .args([
                    "-q",
                    "-o",
                    source.to_str().unwrap(),
                    &audio_input,
                    sub_in.to_str().unwrap(),
                ])
                .status()
                .expect("mkvmerge orig")
                .success()
        );
        assert!(
            std::process::Command::new(&mkvmerge)
                .args([
                    "-q",
                    "-o",
                    shifted.to_str().unwrap(),
                    &audio_input,
                    &audio_input,
                    sub_in.to_str().unwrap(),
                ])
                .status()
                .expect("mkvmerge shifted")
                .success()
        );

        let reply = client
            .ask(mkvtui::wire::NewConfig {
                paths: vec![source.to_string_lossy().into_owned()],
            })
            .expect("merge.new source");
        let mut app = App::new(reply.state);
        app.set_viewport(8, 8, 8, 8);
        let mut encoder = None;
        let mut reordering = None;
        let cfg_path = scratch.join("project.mtxcfg");
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SaveConfig {
                path: cfg_path.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );

        // Remux source in place with two audio tracks before the subtitle track, and seed existing `.srt`.
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::copy(&shifted, &source).expect("overwrite source in place");
        let dest_srt = scratch.join("existing.srt");
        std::fs::write(&dest_srt, "KEEP THIS SUBTITLE\n").expect("seed existing.srt");

        // Reopen project in a fresh App and try `Extract & add` on the saved SRT row.
        let mut reopened = App::new(State::default());
        reopened.set_viewport(8, 8, 8, 8);
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut reopened,
            Request::OpenConfig {
                path: cfg_path.to_string_lossy().into_owned(),
            },
            &mut reordering,
        );
        assert_eq!(reopened.state.files.len(), 1);
        assert!(!reopened.state.files[0].stale);

        let sub_row = reopened
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|idx| reopened.state.track(idx))
                    .is_some_and(|t| t.kind == "subtitles")
            })
            .expect("subtitle row");
        reopened.tracks.move_to(sub_row, reopened.rows().len(), 8);
        assert_eq!(reopened.act(Action::Extract), None);
        assert!(reopened.paste_in_saving(&format!("{}\n", dest_srt.display())));

        // Choose `Extract & add` (`Tab` -> `Tab` -> `Right` -> `Enter`), then confirm overwrite (`y`).
        reopened.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        reopened.key_in_saving(crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
        reopened.key_in_saving(
            crossterm::event::KeyCode::Right,
            crossterm::event::KeyModifiers::NONE,
        );
        assert_eq!(
            reopened.key_in_saving(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE
            ),
            None
        );
        assert!(
            reopened
                .mode()
                .confirming()
                .is_some_and(|c| c.question().contains("existing.srt"))
        );
        let req = reopened
            .key_in_confirm(
                crossterm::event::KeyCode::Char('y'),
                crossterm::event::KeyModifiers::NONE,
            )
            .expect("extract & add request");
        mkvtui::session::apply(&mut client, &mut encoder, &mut reopened, req, &mut reordering);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while reopened.activity() == mkvtui::app::Activity::Extracting {
            assert!(std::time::Instant::now() < deadline, "extract timed out");
            let _ = mkvtui::session::drain_notifications(&mut client, &mut reopened);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert_eq!(
            std::fs::read_to_string(&dest_srt).expect("read existing.srt"),
            "KEEP THIS SUBTITLE\n"
        );
        assert_eq!(
            reopened.state.files.len(),
            1,
            "failed extraction must add no new file/track row"
        );
    });
}

#[test]
fn properties_uid_arrives_as_decimal_string_for_tracks_and_embedded_attachments() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let wav = generate_inputs(scratch, &["Tone.wav"]);
        let note = scratch.join("attach.txt");
        std::fs::write(&note, "attachment\n").expect("write attachment");
        let mkv = scratch.join("with_uids.mkv");
        let status = std::process::Command::new(&mkvmerge)
            .args([
                "-q",
                "-o",
                mkv.to_str().unwrap(),
                &wav[0],
                "--attach-file",
                note.to_str().unwrap(),
            ])
            .status()
            .expect("run mkvmerge");
        assert!(status.success(), "mkvmerge fixture failed");

        let raw = client
            .call("merge.new", json!({ "paths": [mkv] }))
            .expect("merge.new with real Matroska file");
        let tracks = raw["tracks"].as_array().expect("tracks array");
        let audio_uid = tracks
            .iter()
            .find(|t| t["type"] == "audio")
            .and_then(|t| t["properties"]["uid"].as_str())
            .expect("audio properties.uid must be a JSON string");
        let att_uid = tracks
            .iter()
            .find(|t| t["type"] == "attachment")
            .and_then(|t| t["properties"]["uid"].as_str())
            .expect("attachment properties.uid must be a JSON string");
        assert!(
            !audio_uid.is_empty() && audio_uid.chars().all(|c| c.is_ascii_digit()),
            "unexpected audio properties.uid: {audio_uid}"
        );
        assert!(
            !att_uid.is_empty() && att_uid.chars().all(|c| c.is_ascii_digit()),
            "unexpected attachment properties.uid: {att_uid}"
        );

        let decoded: mkvtui::model::State =
            serde_json::from_value(raw).expect("State decodes decimal-string properties.uid");
        assert_eq!(decoded.files.len(), 1);
    });
}

#[cfg(unix)]
#[test]
fn scripted_core_disconnect_and_malformed_reply_on_add_files_fail_loudly() {
    use mkvtui::core::client::{CallError, Client};
    use mkvtui::session;
    use mkvtui::wire;

    let scratch = tempfile::tempdir().expect("scratch tempdir");
    let first_srt = scratch.path().join("First.srt");
    let second_srt = scratch.path().join("Second.srt");
    common::write_srt(&first_srt);
    common::write_srt(&second_srt);
    let first_str = first_srt.to_string_lossy().into_owned();
    let second_str = second_srt.to_string_lossy().into_owned();

    let baseline_state: State = {
        let Some(mut real) = common::connect_core(scratch.path()) else {
            return;
        };
        let raw = real
            .call("merge.new", json!({ "paths": [first_str] }))
            .expect("baseline merge.new");
        let state: State = serde_json::from_value(raw).expect("decode baseline state");
        real.shutdown();
        state
    };
    let state_sig = |s: &State| {
        (
            s.files
                .iter()
                .map(|f| (f.id.clone(), f.file_name.clone()))
                .collect::<Vec<_>>(),
            s.tracks
                .iter()
                .map(|t| (t.id.clone(), t.copy, t.file.clone()))
                .collect::<Vec<_>>(),
            s.global.destination.clone(),
            s.undo.can,
            s.redo.can,
        )
    };
    let baseline_sig = state_sig(&baseline_state);

    let read_one_frame_then = |name: &str, python_tail: &str| {
        let script = scratch.path().join(name);
        let body = format!(
            r#"#!/usr/bin/env python3
import sys

def read_frame():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    if length is None:
        return None
    return sys.stdin.buffer.read(length)

frame = read_frame()
if frame is None:
    sys.exit(1)
{python_tail}
"#
        );
        common::make_executable(&script, &body);
        script
    };

    // 1. Core disconnects immediately after receiving merge.addFiles.
    let disconnect_bin = read_one_frame_then("core-disconnect", "sys.exit(0)");
    {
        let mut client =
            Client::spawn(&disconnect_bin, &[], scratch.path()).expect("spawn disconnect stub");
        let err = client
            .ask(wire::AddFiles {
                paths: vec![second_str.clone()],
                select: None,
                attachments: vec![],
            })
            .expect_err("disconnect on merge.addFiles must fail loudly");
        assert!(
            matches!(err, CallError::Disconnected(_)),
            "expected Disconnected error, got {err:?}"
        );
        client.shutdown();
    }
    {
        let mut client = Client::spawn(&disconnect_bin, &[], scratch.path())
            .expect("spawn disconnect stub for session");
        let mut encoder = None;
        let mut reordering = None;
        let mut app = App::new(baseline_state.clone());
        session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::AddFiles {
                paths: vec![second_str.clone()],
                attachments: vec![],
            },
            &mut reordering,
        );
        assert_eq!(
            state_sig(&app.state),
            baseline_sig,
            "disconnect during addFiles must preserve baseline state"
        );
        assert!(
            app.notice().is_some_and(|n| n.is_alert()
                && n.text().contains("lost connection to the backend")),
            "expected disconnected alert notice, got {:?}",
            app.notice()
        );
        client.shutdown();
    }

    // 2. Corrupt JSON body on merge.addFiles.
    let corrupt_bin = read_one_frame_then(
        "core-corrupt",
        r#"payload = b"{corrupt json!"
sys.stdout.buffer.write(f"Content-Length: {len(payload)}\r\n\r\n".encode("ascii") + payload)
sys.stdout.buffer.flush()
sys.exit(0)"#,
    );
    {
        let mut client =
            Client::spawn(&corrupt_bin, &[], scratch.path()).expect("spawn corrupt stub");
        let err = client
            .ask(wire::AddFiles {
                paths: vec![second_str.clone()],
                select: None,
                attachments: vec![],
            })
            .expect_err("corrupt JSON reply on merge.addFiles must fail loudly");
        assert!(
            matches!(err, CallError::Disconnected(_) | CallError::Protocol(_)),
            "expected Disconnected or Protocol error on corrupt JSON, got {err:?}"
        );
        client.shutdown();
    }
    {
        let mut client = Client::spawn(&corrupt_bin, &[], scratch.path())
            .expect("spawn corrupt stub for session");
        let mut encoder = None;
        let mut reordering = None;
        let mut app = App::new(baseline_state.clone());
        session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::AddFiles {
                paths: vec![second_str.clone()],
                attachments: vec![],
            },
            &mut reordering,
        );
        assert_eq!(
            state_sig(&app.state),
            baseline_sig,
            "corrupt reply during addFiles must preserve baseline state"
        );
        assert!(
            app.notice().is_some_and(|n| n.is_alert()),
            "expected alert notice on corrupt JSON, got {:?}",
            app.notice()
        );
        client.shutdown();
    }

    // 3. Schema-invalid JSON-RPC result on merge.addFiles.
    let schema_bad_bin = read_one_frame_then(
        "core-bad-schema",
        r#"import json
payload = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"unexpected": True}}).encode("utf-8")
sys.stdout.buffer.write(f"Content-Length: {len(payload)}\r\n\r\n".encode("ascii") + payload)
sys.stdout.buffer.flush()
sys.exit(0)"#,
    );
    {
        let mut client =
            Client::spawn(&schema_bad_bin, &[], scratch.path()).expect("spawn schema-bad stub");
        let err = client
            .ask(wire::AddFiles {
                paths: vec![second_str.clone()],
                select: None,
                attachments: vec![],
            })
            .expect_err("schema-invalid reply on merge.addFiles must fail loudly");
        assert!(
            matches!(err, CallError::Protocol(_)),
            "expected Protocol error on bad result schema, got {err:?}"
        );
        client.shutdown();
    }
    {
        let mut client = Client::spawn(&schema_bad_bin, &[], scratch.path())
            .expect("spawn schema-bad stub for session");
        let mut encoder = None;
        let mut reordering = None;
        let mut app = App::new(baseline_state.clone());
        session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::AddFiles {
                paths: vec![second_str],
                attachments: vec![],
            },
            &mut reordering,
        );
        assert_eq!(
            state_sig(&app.state),
            baseline_sig,
            "schema-invalid reply during addFiles must preserve baseline state"
        );
        assert!(
            app.notice().is_some_and(|n| n.is_alert()
                && n.text().contains("unexpected backend response")),
            "expected protocol error alert notice, got {:?}",
            app.notice()
        );
        client.shutdown();
    }
}

#[test]
fn toggle_all_tags_works_for_one_and_two_global_tag_files_without_protocol_error() {
    let Some(mkvmerge) = common::mkvmerge_binary() else {
        return;
    };
    with_core!(client, scratch, {
        let wav = scratch.join("tone.wav");
        common::write_wav(&wav, 2_400);
        let tags_xml = scratch.join("global_tags.xml");
        std::fs::write(
            &tags_xml,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <Tags><Tag><Targets/><Simple><Name>TITLE</Name><String>Original</String></Simple></Tag></Tags>\n",
        )
        .expect("write global tags");

        let mkv1 = scratch.join("tagged_one.mkv");
        let mkv2 = scratch.join("tagged_two.mkv");
        common::run_mkvmerge(
            &mkvmerge,
            &mkv1,
            &[
                "--disable-track-statistics-tags",
                "--global-tags",
                tags_xml.to_str().unwrap(),
                wav.to_str().unwrap(),
            ],
        );
        std::fs::copy(&mkv1, &mkv2).expect("copy second tagged mkv");

        for paths in [
            vec![mkv1.to_string_lossy().into_owned()],
            vec![
                mkv1.to_string_lossy().into_owned(),
                mkv2.to_string_lossy().into_owned(),
            ],
        ] {
            let expected_count = paths.len();
            let reply = client
                .ask(mkvtui::wire::NewConfig { paths })
                .expect("merge.new tagged file(s)");
            let mut app = App::new(reply.state);
            let mut encoder = None;
            let mut reordering = None;

            let initial_tags: Vec<&mkvtui::model::Track> = app
                .state
                .tracks
                .iter()
                .filter(|t| t.is_tags_row())
                .collect();
            assert_eq!(initial_tags.len(), expected_count);
            assert!(initial_tags.iter().all(|t| t.copy));

            let req = app
                .act(Action::ToggleAllTags)
                .expect("ToggleAllTags must emit RPC request");
            mkvtui::session::apply(&mut client, &mut encoder, &mut app, req, &mut reordering);

            assert_eq!(
                app.notice(),
                None,
                "ToggleAllTags for {expected_count} file(s) raised unexpected notice"
            );
            assert!(
                app.state
                    .tracks
                    .iter()
                    .filter(|t| t.is_tags_row())
                    .all(|t| !t.copy),
                "all tags rows in App must be unchecked"
            );
            assert!(app.state.undo.can, "Undo should be available after ToggleAllTags");

            let live_after: State = serde_json::from_value(
                client.call("merge.state", json!({})).expect("merge.state"),
            )
            .expect("decode live state");
            assert!(
                live_after
                    .tracks
                    .iter()
                    .filter(|t| t.is_tags_row())
                    .all(|t| !t.copy),
                "all tags rows in live core must be unchecked"
            );

            mkvtui::session::apply(
                &mut client,
                &mut encoder,
                &mut app,
                Request::Undo,
                &mut reordering,
            );
            assert_eq!(app.notice(), None);
            assert!(
                app.state
                    .tracks
                    .iter()
                    .filter(|t| t.is_tags_row())
                    .all(|t| t.copy),
                "Undo must restore all tags ticks"
            );
            assert!(
                !app.state.undo.can,
                "exactly one Undo step should exhaust the undo stack"
            );
        }
    });
}

#[test]
fn verify_track_failures_block_encode_probe_and_run() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let log_path = scratch.path().join("encoder_calls.log");

    let enc_script = scratch.path().join("fake_encoder.py");
    common::make_executable(
        &enc_script,
        &format!(
            r#"#!/usr/bin/env python3
import json, sys

log_path = {log_path:?}

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.decode("ascii").partition(":")
        if k.lower() == "content-length":
            length = int(v.strip())
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def send(obj):
    raw = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(raw)}}\r\n\r\n".encode("ascii") + raw)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    rid = msg.get("id")
    if method in ("encode.source", "encode.run"):
        with open(log_path, "a", encoding="utf-8") as fh:
            fh.write(f"{{method}}\n")
    if rid is None:
        continue
    if method == "core.hello":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"protocol": 2, "version": "0.1.0", "capabilities": ["encode", "passthrough", "notifications"]}}}})
    elif method == "core.shutdown":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{}}}})
        break
    else:
        send({{"jsonrpc": "2.0", "id": rid, "result": {{}}}})
"#,
            log_path = log_path
        ),
    );

    let verify_log = scratch.path().join("verify_calls.log");
    let sample_mkv = scratch.path().join("sample.mkv");
    std::fs::write(&sample_mkv, b"placeholder").expect("write placeholder mkv");
    let sample_dest = scratch.path().join("sample.mka");

    let baseline_state = serde_json::json!({
        "files": [{ "id": "f0", "fileName": sample_mkv, "container": "Matroska" }],
        "tracks": [{
            "id": "t0",
            "type": "audio",
            "file": "f0",
            "trackId": 0,
            "codec": "FLAC",
            "language": "eng",
            "copy": true,
            "properties": { "audio_channels": 2, "audio_sampling_frequency": 48000 }
        }],
        "measuring": [],
        "muxing": false,
        "undo": {},
        "redo": {},
        "global": { "destination": sample_dest }
    });

    let cases: [(&str, serde_json::Value); 4] = [
        ("ok_false", serde_json::json!({ "result": { "ok": false } })),
        ("missing_ok", serde_json::json!({ "result": {} })),
        (
            "unknown_method",
            serde_json::json!({ "error": { "code": -32601, "message": "unknown method: merge.verifyTrack" } }),
        ),
        (
            "uid_mismatch",
            serde_json::json!({ "error": { "code": -32602, "message": "Track ID 0 changed (track UID mismatch)" } }),
        ),
    ];

    for (label, verify_reply) in cases {
        let _ = std::fs::remove_file(&log_path);
        let _ = std::fs::remove_file(&verify_log);
        let core_script = scratch.path().join(format!("fake_core_{label}.py"));
        let state_json = baseline_state.to_string();
        let verify_json = verify_reply.to_string();
        common::make_executable(
            &core_script,
            &format!(
                r#"#!/usr/bin/env python3
import json, sys

STATE = json.loads({state_json:?})
VERIFY_REPLY = json.loads({verify_json:?})
VERIFY_LOG = {verify_log:?}

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.decode("ascii").partition(":")
        if k.lower() == "content-length":
            length = int(v.strip())
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def send(obj):
    raw = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(raw)}}\r\n\r\n".encode("ascii") + raw)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    rid = msg.get("id")
    if rid is None:
        continue
    if method == "merge.state":
        send({{"jsonrpc": "2.0", "id": rid, "result": STATE}})
    elif method == "merge.verifyTrack":
        with open(VERIFY_LOG, "a", encoding="utf-8") as fh:
            fh.write(f"{{method}}\n")
        send({{"jsonrpc": "2.0", "id": rid, **VERIFY_REPLY}})
    elif method == "core.shutdown":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{}}}})
        break
    else:
        send({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32601, "message": "unexpected method"}}}})
"#,
                state_json = state_json,
                verify_json = verify_json,
                verify_log = verify_log,
            ),
        );

        let mut client =
            mkvtui::core::client::Client::spawn(&core_script, &[], scratch.path()).expect("spawn fake core");
        let mut encoder = Some(
            mkvtui::core::client::Client::spawn(&enc_script, &[], scratch.path()).expect("spawn fake encoder"),
        );

        let make_app = || {
            let init_state: State = serde_json::from_value(baseline_state.clone()).unwrap();
            let mut app = App::new(init_state);
            app.learn_encoders(mkvtui::app::Encoders::Ready(vec![mkvtui::app::Encoder {
                name: Some("libopus".to_owned()),
                description: "Opus".to_owned(),
                common: true,
                lossless: false,
            }]));
            app
        };

        let mut probe_app = make_app();
        let mut reordering = None;
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut probe_app,
            Request::ProbeSource { track: "t0".to_owned() },
            &mut reordering,
        );
        assert!(
            probe_app.notice().is_some_and(|n| n.is_alert()),
            "{label}: ProbeSource must set alert notice, got {:?}",
            probe_app.notice()
        );
        assert!(probe_app.encoding().is_none(), "{label}: ProbeSource must not open encode box");
        assert!(probe_app.pending_encode().is_none());

        let mut run_app = make_app();
        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut run_app,
            Request::Encode {
                track: "t0".to_owned(),
                spec: encode_protocol::EncodeSpec::Lossy {
                    codec: "libopus".to_owned(),
                    bitrate: Some("128k".to_owned()),
                    channels: encode_protocol::ChannelPlan::Keep,
                },
            },
            &mut reordering,
        );
        assert!(
            run_app.notice().is_some_and(|n| n.is_alert()),
            "{label}: Encode must set alert notice, got {:?}",
            run_app.notice()
        );
        assert!(run_app.pending_encode().is_none(), "{label}: Encode must not start pending encode");
        assert_eq!(
            std::fs::read_to_string(&verify_log).unwrap_or_default().lines().count(),
            2,
            "{label}: expected both ProbeSource and Encode to call merge.verifyTrack"
        );
        assert!(
            !log_path.exists(),
            "{label}: fake encoder should receive zero encode.source/encode.run requests, logged: {:?}",
            std::fs::read_to_string(&log_path)
        );

        if let Some(mut enc) = encoder.take() {
            enc.shutdown();
        }
        client.shutdown();
    }
}

#[test]
fn set_copy_malformed_applied_reply_fails_as_protocol_error() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let baseline_state = serde_json::json!({
        "global": {},
        "files": [{ "id": "f0", "fileName": "/tmp/sample.mkv" }],
        "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true }],
        "measuring": [],
        "muxing": false,
        "undo": {},
        "redo": {}
    });

    for (label, applied_value) in [
        ("scalar_bool", serde_json::json!(false)),
        ("wrong_len", serde_json::json!([false, true])),
    ] {
        let script = scratch.path().join(format!("fake_setcopy_{label}.py"));
        let state_json = baseline_state.to_string();
        let applied_json = applied_value.to_string();
        common::make_executable(
            &script,
            &format!(
                r#"#!/usr/bin/env python3
import json, sys

STATE = json.loads({state_json:?})
APPLIED = json.loads({applied_json:?})

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.decode("ascii").partition(":")
        if k.lower() == "content-length":
            length = int(v.strip())
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def send(obj):
    raw = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(raw)}}\r\n\r\n".encode("ascii") + raw)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    rid = msg.get("id")
    if rid is None:
        continue
    if method == "merge.setCopy":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"applied": APPLIED, "state": STATE}}}})
    elif method == "core.shutdown":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{}}}})
        break
    else:
        send({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32601, "message": "unexpected method"}}}})
"#,
                state_json = state_json,
                applied_json = applied_json,
            ),
        );

        let mut client = mkvtui::core::client::Client::spawn(&script, &[], scratch.path()).expect("spawn fake core");
        let mut encoder = None;
        let mut reordering = None;
        let init: State = serde_json::from_value(baseline_state.clone()).unwrap();
        let baseline_sig = format!("{init:?}");
        let mut app = App::new(init);

        mkvtui::session::apply(
            &mut client,
            &mut encoder,
            &mut app,
            Request::SetCopy {
                tracks: vec!["t0".to_owned()],
                copy: false,
            },
            &mut reordering,
        );
        assert_eq!(
            format!("{:?}", app.state),
            baseline_sig,
            "{label}: malformed merge.setCopy reply must preserve baseline state"
        );
        assert!(
            app.notice().is_some_and(|n| n.is_alert()
                && n.text().contains("unexpected backend response")),
            "{label}: expected protocol alert notice, got {:?}",
            app.notice()
        );
        client.shutdown();
    }
}

#[test]
fn incompatible_encoder_disables_reencoding_but_keeps_edit_and_mux_working() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let Some(mut client) = common::connect_core(scratch.path()) else {
        return;
    };

    let enc_script = scratch.path().join("old_mtx_encode.py");
    common::make_executable(
        &enc_script,
        r#"#!/usr/bin/env python3
import json, sys

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.decode("ascii").partition(":")
        if k.lower() == "content-length":
            length = int(v.strip())
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def send(obj):
    raw = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(raw)}\r\n\r\n".encode("ascii") + raw)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    rid = msg.get("id")
    if rid is None:
        continue
    if method == "core.hello":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocol": 1, "version": "0.1.0", "capabilities": ["encode"]}})
    elif method == "core.shutdown":
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopping": True}})
        break
    else:
        send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "unexpected method"}})
"#,
    );

    let (mut encoder, encoders) = mkvtui::encoder::start_with_binary(&enc_script, scratch.path());
    assert!(
        encoder.is_none(),
        "incompatible sidecar must be shut down and dropped"
    );
    assert!(
        matches!(
            encoders,
            mkvtui::app::Encoders::Incompatible(ref msg)
                if msg.contains("protocol 1") && msg.contains("protocol 2")
        ),
        "expected Encoders::Incompatible with protocol versions, got {encoders:?}"
    );

    let wav = scratch.path().join("tone.wav");
    common::write_wav(&wav, 2_400);
    let state = client
        .ask(mkvtui::wire::NewConfig {
            paths: vec![wav.to_string_lossy().into_owned()],
        })
        .expect("merge.new")
        .state;

    let mut app = App::new(state);
    app.learn_encoders(encoders);
    app.act(Action::Point(Pane::Tracks, Some(0)));
    assert_eq!(app.focus(), Focus::Tracks);

    // Re-encoding is disabled with an explanation, without breaking the session.
    assert_eq!(app.act(Action::Encode), None);
    assert!(app.encoding().is_none());
    assert!(
        app.message()
            .is_some_and(|m| m.contains("re-encoding disabled") && m.contains("protocol 1")),
        "expected disabled explanation, got {:?}",
        app.message()
    );

    // Editing and muxing continue to work normally.
    let audio_id = app.state.tracks[0].id.clone();
    let mut reordering = None;
    mkvtui::session::apply(
        &mut client,
        &mut encoder,
        &mut app,
        Request::SetTrack {
            tracks: vec![audio_id],
            property: "name".to_owned(),
            value: json!("Edited Without Encoder"),
        },
        &mut reordering,
    );

    let out_mka = scratch.path().join("out.mka");
    mkvtui::session::apply(
        &mut client,
        &mut encoder,
        &mut app,
        Request::SetGlobal {
            key: "destination".to_owned(),
            value: out_mka.to_string_lossy().into_owned(),
        },
        &mut reordering,
    );
    mkvtui::session::apply(
        &mut client,
        &mut encoder,
        &mut app,
        Request::Mux {
            overwrite: false,
            allow_incomplete: false,
        },
        &mut reordering,
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut finished_ok = false;
    while std::time::Instant::now() < deadline {
        for note in client.take_notifications() {
            if let Some(fin) = mkvtui::wire::payload::<mkvtui::wire::Finished>(&note)
                && fin.status == mkvtui::wire::Outcome::Ok
            {
                finished_ok = true;
            }
        }
        if finished_ok {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(finished_ok, "expected mux to finish Ok without encoder");

    let mkvmerge = common::mkvmerge_binary().expect("mkvmerge");
    let identified = std::process::Command::new(mkvmerge)
        .args(["-J"])
        .arg(&out_mka)
        .output()
        .expect("mkvmerge -J");
    assert!(identified.status.success());
    let json: serde_json::Value = serde_json::from_slice(&identified.stdout).unwrap();
    assert_eq!(
        json["tracks"][0]["properties"]["track_name"].as_str(),
        Some("Edited Without Encoder")
    );

    client.shutdown();
}

#[test]
fn cover_art_catalog_preview_and_apply_roundtrip_against_core() {
    use mkvtui::wire;

    // Valid minimal 1x1 red RGB PNG.
    const TINY_PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08, 0xd7, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00,
        0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];

    let scratch = tempfile::tempdir().expect("tempdir");
    let Some(mut client) = common::connect_core(scratch.path()) else {
        return;
    };

    let wav = scratch.path().join("song.wav");
    common::write_wav(&wav, 2_400);
    let first_cover = scratch.path().join("cover.png");
    let replacement_cover = scratch.path().join("poster.png");
    std::fs::write(&first_cover, TINY_PNG).expect("write first cover");
    std::fs::write(&replacement_cover, TINY_PNG).expect("write replacement cover");

    let added = client
        .ask(wire::AddFiles {
            paths: vec![wav.to_string_lossy().into_owned()],
            select: None,
            attachments: vec![first_cover.to_string_lossy().into_owned()],
        })
        .expect("add wav + cover.png");
    assert!(
        added.state.tracks.iter().any(|t| t.kind == "attachment" && t.name_display() == "cover.png"),
        "expected cover.png attachment in initial state"
    );

    let catalog = client
        .ask(wire::CoverArtContext {})
        .expect("merge.coverArt");
    assert_eq!(catalog.images.len(), 1);
    assert_eq!(catalog.images[0].name, "cover.png");
    assert!(
        matches!(catalog.slots[0], Some(wire::CoverSource::Image { .. })),
        "existing cover.png should populate slot 0: {:?}",
        catalog.slots
    );

    // Replace slot 0 with a new disk image so the preview includes a non-empty `renames` list.
    let choices = [
        Some(wire::CoverSource::Path {
            path: replacement_cover.to_string_lossy().into_owned(),
        }),
        None,
        None,
        None,
    ];
    let preview = client
        .ask(wire::PreviewCoverArt {
            choices: choices.clone(),
        })
        .expect("merge.previewCoverArt");
    assert_eq!(preview.names[0].as_deref(), Some("cover.png"));
    assert!(
        !preview.renames.is_empty(),
        "replacing existing cover.png must report a displaced rename: {preview:?}"
    );
    assert_eq!(preview.renames[0].from, "cover.png");

    let applied = client
        .ask(wire::ApplyCoverArt {
            choices,
            preview: preview.clone(),
        })
        .expect("merge.applyCoverArt");
    let att_names: Vec<String> = applied
        .tracks
        .iter()
        .filter(|t| t.kind == "attachment")
        .map(mkvtui::model::Track::name_display)
        .collect();
    assert!(
        att_names.iter().any(|n| n == "cover.png")
            && att_names.iter().any(|n| n == &preview.renames[0].to),
        "applied cover art should contain new cover.png and displaced rename: {att_names:?}"
    );
    assert!(applied.undo.can, "applyCoverArt must be undoable");

    let undone = client.ask(wire::Undo {}).expect("undo applyCoverArt");
    let undone_names: Vec<String> = undone
        .tracks
        .iter()
        .filter(|t| t.kind == "attachment")
        .map(mkvtui::model::Track::name_display)
        .collect();
    assert_eq!(undone_names, vec!["cover.png".to_owned()]);

    client.shutdown();
}
