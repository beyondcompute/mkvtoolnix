//! Every request this front-end sends, against the documents that promise them.
//!
//! The third side of a triangle. `tests/corpus/rpc.rb` checks the documents
//! against what the core reads; `against_the_real_core.rs` sends the
//! application's own requests to the real core; and this checks what the
//! application sends against what the documents promise -- which is the side that
//! was missing when `merge.appendFiles` was sent a `to` that nothing reads and
//! `merge.removeFiles` an `ids` that had been renamed.
//!
//! No compiler can reach across a process boundary. Between them these three
//! leave nowhere for a name to differ quietly.

use std::collections::{BTreeMap, BTreeSet};

use mtx_tui::core::client::{CallError, Notification};
use mtx_tui::wire::{self, Method, Note};
use serde_json::{Value, json};

/// What a document promises each method takes: every name, and the required ones.
///
/// Read from the tables -- `` `merge.appendFiles {paths?, files?, target}` `` -- where a
/// trailing `?` marks one that may be left out.
fn promised(markdown: &str) -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let mut promised: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();

    for row in markdown.lines().filter(|line| line.starts_with("| `")) {
        let Some(method) = row.split('`').nth(1) else {
            continue;
        };
        let (name, parameters) = match method.split_once(" {") {
            Some((name, rest)) => (name, rest.trim_end_matches('}')),
            None => (method.trim(), ""),
        };

        if !name.contains('.') {
            continue;
        }

        let entry = promised.entry(name.trim().to_owned()).or_default();
        for parameter in parameters
            .split(',')
            .map(str::trim)
            .filter(|parameter| !parameter.is_empty())
        {
            let optional = parameter.ends_with('?');
            let parameter = parameter.trim_end_matches('?').to_owned();

            if !optional {
                entry.1.insert(parameter.clone());
            }
            entry.0.insert(parameter);
        }
    }

    promised
}

fn document(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("doc/frontend-decoupling")
        .join(name);

    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// One of every request the application sends, filled in enough to serialise.
///
/// The values are arbitrary; the field *names* are the subject. Anything sent to
/// either server belongs here, and the coverage assertion below is what says so
/// when it does not.
fn sent() -> Vec<(&'static str, &'static str, Value)> {
    let as_json = |request: &dyn erased::Request| request.to_value();

    let mut props = serde_json::Map::new();
    props.insert("language".to_owned(), Value::String("de".to_owned()));
    let cover_choices = [
        Some(wire::CoverSource::Path {
            path: "Poster.png".to_owned(),
        }),
        Some(wire::CoverSource::Generate { generate: true }),
        Some(wire::CoverSource::Path {
            path: "Back.png".to_owned(),
        }),
        Some(wire::CoverSource::Generate { generate: false }),
    ];

    vec![
        ("Hello", wire::Hello::NAME, as_json(&wire::Hello { check_mkvmerge: true })),
        ("Shutdown", wire::Shutdown::NAME, as_json(&wire::Shutdown {})),
        ("WholeState", wire::WholeState::NAME, as_json(&wire::WholeState {})),
        (
            "AddFiles",
            wire::AddFiles::NAME,
            as_json(&wire::AddFiles {
                paths: vec!["a.mkv".to_owned()],
            }),
        ),
        (
            "AddAttachments",
            wire::AddAttachments::NAME,
            as_json(&wire::AddAttachments {
                paths: vec!["Poster.png".to_owned()],
            }),
        ),
        (
            "RemoveAttachments",
            wire::RemoveAttachments::NAME,
            as_json(&wire::RemoveAttachments {
                attachments: vec!["a0".to_owned()],
            }),
        ),
        ("CoverArtContext", wire::CoverArtContext::NAME, as_json(&wire::CoverArtContext {})),
        (
            "PreviewCoverArt",
            wire::PreviewCoverArt::NAME,
            as_json(&wire::PreviewCoverArt {
                choices: cover_choices.clone(),
            }),
        ),
        (
            "ApplyCoverArt",
            wire::ApplyCoverArt::NAME,
            as_json(&wire::ApplyCoverArt {
                choices: cover_choices,
                preview: wire::CoverPlan {
                    names: [
                        Some("cover.png".to_owned()),
                        Some("small_cover.png".to_owned()),
                        Some("cover_back.png".to_owned()),
                        Some("small_cover_back.png".to_owned()),
                    ],
                    renames: Vec::new(),
                },
            }),
        ),
        (
            "InstallEncodedTrack<'_>",
            wire::InstallEncodedTrack::NAME,
            as_json(&wire::InstallEncodedTrack { track: "t0", path: "encoded.mka" }),
        ),
        (
            "NewConfig",
            wire::NewConfig::NAME,
            as_json(&wire::NewConfig {
                paths: vec!["a.mkv".to_owned()],
            }),
        ),
        (
            "AppendFiles",
            wire::AppendFiles::NAME,
            as_json(&wire::AppendFiles {
                paths: vec!["b.mkv".to_owned()],
                target: "f0".to_owned(),
            }),
        ),
        (
            "AppendOpenFiles",
            wire::AppendOpenFiles::NAME,
            as_json(&wire::AppendOpenFiles {
                files: vec!["f1".to_owned()],
                target: "f0".to_owned(),
            }),
        ),
        (
            "UnappendFiles",
            wire::UnappendFiles::NAME,
            as_json(&wire::UnappendFiles {
                files: vec!["f1".to_owned()],
            }),
        ),
        (
            "RemoveFiles",
            wire::RemoveFiles::NAME,
            as_json(&wire::RemoveFiles {
                files: vec!["f0".to_owned()],
            }),
        ),
        (
            "OpenConfig",
            wire::OpenConfig::NAME,
            as_json(&wire::OpenConfig {
                path: "job.mtxcfg".to_owned(),
            }),
        ),
        (
            "SaveConfig",
            wire::SaveConfig::NAME,
            as_json(&wire::SaveConfig {
                path: "job.mtxcfg".to_owned(),
                persist_metadata: true,
            }),
        ),
        (
            "MoveFiles",
            wire::MoveFiles::NAME,
            as_json(&wire::MoveFiles {
                files: vec!["f0".to_owned()],
                direction: wire::Direction::Down,
                after_move: Some(wire::MoveCheckpoint::new("cp1")),
            }),
        ),
        (
            "MoveTracks",
            wire::MoveTracks::NAME,
            as_json(&wire::MoveTracks {
                tracks: vec!["t0".to_owned()],
                direction: wire::Direction::Up,
                after_move: Some(wire::MoveCheckpoint::new("cp2")),
            }),
        ),
        ("Undo", wire::Undo::NAME, as_json(&wire::Undo {})),
        ("Redo", wire::Redo::NAME, as_json(&wire::Redo {})),
        (
            "SetCopy",
            wire::SetCopy::NAME,
            as_json(&wire::SetCopy {
                track: "t0".to_owned(),
                copy: true,
            }),
        ),
        (
            "SetCopyMany",
            wire::SetCopyMany::NAME,
            as_json(&wire::SetCopyMany {
                tracks: vec!["t0".to_owned()],
                copy: false,
            }),
        ),
        (
            "EditTracks",
            wire::EditTracks::NAME,
            as_json(&wire::EditTracks {
                edits: vec![
                    wire::TrackEdit::Copy {
                        track: "t0".to_owned(),
                        copy: false,
                    },
                    wire::TrackEdit::Property {
                        track: "t1".to_owned(),
                        key: "language".to_owned(),
                        value: Value::String("de".to_owned()),
                    },
                ],
            }),
        ),
        (
            "SetTrack",
            wire::SetTrack::NAME,
            as_json(&wire::SetTrack {
                tracks: vec!["t0".to_owned()],
                props,
            }),
        ),
        (
            "SetGlobal",
            wire::SetGlobal::NAME,
            as_json(&wire::SetGlobal {
                key: "destination".to_owned(),
                value: "o.mkv".to_owned(),
            }),
        ),
        (
            "Run",
            wire::Run::NAME,
            as_json(&wire::Run {
                overwrite: false,
                allow_incomplete: true,
            }),
        ),
        ("Abort", wire::Abort::NAME, as_json(&wire::Abort {})),
        ("Measure", wire::Measure::NAME, as_json(&wire::Measure {})),
        (
            "Languages<'_>",
            <wire::Languages as Method>::NAME,
            as_json(&wire::Languages {
                query: "ger",
                limit: 40,
            }),
        ),
        ("FileTypes", wire::FileTypes::NAME, as_json(&wire::FileTypes {})),
        ("TrackSchema", wire::TrackSchema::NAME, as_json(&wire::TrackSchema {})),
        (
            "ChaptersOf",
            wire::ChaptersOf::NAME,
            as_json(&wire::ChaptersOf {
                file: "f0".to_owned(),
            }),
        ),
        (
            "ViewAttachment<'_>",
            <wire::ViewAttachment as Method>::NAME,
            as_json(&wire::ViewAttachment {
                track: "t3".to_owned(),
                into: "/tmp/viewed",
            }),
        ),
        (
            "EditTags<'_>",
            <wire::EditTags as Method>::NAME,
            as_json(&wire::EditTags {
                track: "t4".to_owned(),
                into: "/tmp/editing",
            }),
        ),
        (
            "ReplaceMetadata",
            wire::ReplaceMetadata::NAME,
            as_json(&wire::ReplaceMetadata {
                track: "t4".to_owned(),
                path: "/tmp/edited.xml".to_owned(),
            }),
        ),
        ("Probe", wire::Probe::NAME, as_json(&wire::Probe {})),
        ("Encoders", wire::Encoders::NAME, as_json(&wire::Encoders {})),
        (
            "Source",
            wire::Source::NAME,
            as_json(&wire::Source {
                source: "a.mkv".to_owned(),
                track: 1,
                audio_index: Some(0),
            }),
        ),
        (
            "Encode",
            wire::Encode::NAME,
            as_json(&wire::Encode {
                source: "a.mkv".to_owned(),
                track: 1,
                audio_index: Some(0),
                output: "b.mka".to_owned(),
                codec: Some("libopus".to_owned()),
                bitrate: Some("192k".to_owned()),
                duration_ms: Some(10_000),
            }),
        ),
        ("AbortEncode", wire::AbortEncode::NAME, as_json(&wire::AbortEncode {})),
    ]
}

/// Serialising through a trait object, so the list above can hold requests of
/// different types without a macro or twenty repetitions of `to_value`.
mod erased {
    pub trait Request {
        fn to_value(&self) -> serde_json::Value;
    }

    impl<T: serde::Serialize> Request for T {
        fn to_value(&self) -> serde_json::Value {
            serde_json::to_value(self).expect("a request should serialise")
        }
    }
}

#[test]
fn every_request_sends_the_parameters_its_document_promises() {
    let core = promised(&document("protocol.md"));
    let encoder = promised(&document("encode-protocol.md"));

    for (request, method, params) in sent() {
        // Whichever document owns the method. The sidecar has its own protocol
        // and its own file, and `core.hello` is in both -- they are two servers
        // that happen to answer the same handshake.
        let promised = core.get(method).or_else(|| encoder.get(method));
        let Some((allowed, required)) = promised else {
            panic!("{request} ({method}) is sent by this front-end and named in neither protocol document");
        };

        let keys: BTreeSet<String> = match &params {
            Value::Object(object) => object.keys().cloned().collect(),
            other => panic!("{request} ({method}) serialised to {other}, which is not a parameter object"),
        };

        let invented: Vec<&String> = keys.difference(allowed).collect();
        assert!(
            invented.is_empty(),
            "{request} ({method}) sends {invented:?}, which its document does not promise"
        );

        let missing: Vec<&String> = required.difference(&keys).collect();
        assert!(
            missing.is_empty(),
            "{request} ({method}) leaves out {missing:?}, which its document says it takes"
        );
    }
}

#[test]
fn every_method_declared_is_a_method_checked() {
    // Coverage, so that adding a request and forgetting this test fails rather
    // than passing quietly. `SENT_REQUESTS` comes from the same table that declares the
    // methods, so it cannot fall behind them.
    let sampled: BTreeSet<(&str, &str)> = sent()
        .into_iter()
        .map(|(request, method, _)| (request, method))
        .collect();

    for &(request, method) in wire::SENT_REQUESTS {
        assert!(
            sampled.contains(&(request, method)),
            "{request} ({method}) is declared but not exercised in this file"
        );
    }

    assert_eq!(
        sampled.len(),
        wire::SENT_REQUESTS.len(),
        "sent() contains requests not in wire::SENT_REQUESTS"
    );
}

fn documented_notifications(markdown: &str) -> BTreeSet<String> {
    let mut notes = BTreeSet::new();
    let mut in_section = false;
    for line in markdown.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            in_section = heading.trim() == "Notifications";
            continue;
        }
        if !in_section || !line.starts_with("| `") {
            continue;
        }
        if let Some(name) = line.split('`').nth(1).map(str::trim)
            && name.contains('.')
        {
            notes.insert(name.to_owned());
        }
    }
    notes
}

#[test]
fn every_handled_notification_is_documented_and_typed() {
    let mut documented = documented_notifications(&document("protocol.md"));
    documented.extend(documented_notifications(&document("encode-protocol.md")));

    for &name in wire::RECEIVED_NOTES {
        assert!(
            documented.contains(name),
            "handled notification {name:?} is missing from protocol docs ({documented:?})"
        );
    }

    let note = |method: &str, params: Value| Notification {
        method: method.to_owned(),
        params,
    };

    let progress: wire::Progress =
        wire::payload(&note(wire::Progress::NAME, json!({ "percent": 42 }))).expect("progress");
    assert_eq!(progress.percent, Some(42));
    assert_eq!(
        wire::payload::<wire::Progress>(&note(wire::Progress::NAME, json!({})))
            .expect("progress without percent")
            .percent,
        None
    );

    let line: wire::Line = wire::payload(&note(
        wire::Line::NAME,
        json!({ "text": "Muxing", "kind": "info" }),
    ))
    .expect("line");
    assert_eq!((line.text.as_str(), line.kind.as_str()), ("Muxing", "info"));
    assert!(wire::payload::<wire::Line>(&note(wire::Line::NAME, json!({ "kind": "info" }))).is_none());

    let finished: wire::Finished = wire::payload(&note(
        wire::Finished::NAME,
        json!({
            "status": "warnings",
            "exitCode": 1,
            "warnings": 2,
            "errors": 0,
            "recoveredIncompleteInput": true
        }),
    ))
    .expect("finished");
    assert_eq!(finished.status, wire::Outcome::Warnings);
    assert_eq!(finished.warnings, 2);
    assert!(finished.recovered_incomplete_input);

    let measured: wire::Measured =
        wire::payload(&note(wire::Measured::NAME, json!({ "file": "f0" }))).expect("measured");
    assert_eq!(measured.file, "f0");
    assert!(wire::payload::<wire::Measured>(&note(wire::Measured::NAME, json!({}))).is_none());

    let enc_progress: wire::EncodeProgress = wire::payload(&note(
        wire::EncodeProgress::NAME,
        json!({ "percent": 50, "outTimeMs": 1200 }),
    ))
    .expect("encode.progress");
    assert_eq!((enc_progress.percent, enc_progress.out_time_ms), (Some(50), Some(1200)));

    let enc_done: wire::EncodeFinished = wire::payload(&note(
        wire::EncodeFinished::NAME,
        json!({ "status": "ok", "output": "out.mka", "bytes": 123 }),
    ))
    .expect("encode.finished ok");
    assert_eq!((enc_done.status, enc_done.bytes), (wire::EncodeOutcome::Ok, Some(123)));
    assert!(wire::payload::<wire::EncodeFinished>(&note(wire::EncodeFinished::NAME, json!({}))).is_none());
}

fn minimal_state_json() -> Value {
    json!({
        "global": {},
        "files": [],
        "tracks": [],
        "measuring": [],
        "muxing": false,
        "undo": { "can": false, "label": "" },
        "redo": { "can": false, "label": "" }
    })
}

fn assert_protocol_err<T: std::fmt::Debug>(res: Result<T, CallError>, label: &str) {
    assert!(
        matches!(res, Err(CallError::Protocol(_))),
        "{label}: expected CallError::Protocol, got {res:?}"
    );
}

#[test]
fn every_documented_reply_shape_decodes_in_wire_types() {
    let state = minimal_state_json();

    let hello = wire::Hello::decode_reply(
        json!({ "protocol": 1, "version": "104.0", "capabilities": ["merge"] }),
    )
    .expect("core.hello");
    assert_eq!(hello.protocol, 1);
    assert_protocol_err(
        wire::Hello::decode_reply(json!({ "version": "104.0", "capabilities": [] })),
        "core.hello missing protocol",
    );

    assert!(wire::WholeState::decode_reply(state.clone()).is_ok());
    let mut bad_state = state.clone();
    bad_state.as_object_mut().unwrap().remove("measuring");
    assert_protocol_err(wire::WholeState::decode_reply(bad_state), "state missing measuring");

    let repl = wire::InstallEncodedTrack::decode_reply(json!({ "track": "t1", "state": state }))
        .expect("merge.installEncodedTrack");
    assert_eq!(repl.details.track, "t1");
    assert_protocol_err(
        wire::InstallEncodedTrack::decode_reply(json!({ "state": state })),
        "installEncodedTrack missing track",
    );

    assert!(wire::MoveFiles::decode_reply({
        let mut s = state.clone();
        s["moved"] = json!(true);
        s["moveCheckpoint"] = json!("cp1");
        s
    })
    .is_ok());

    let edit_reply = wire::SetTrack::decode_reply(json!({
        "applied": [{ "id": "t0", "language": "de" }],
        "skipped": [{ "id": "t1", "reason": "type-mismatch" }],
        "state": state
    }))
    .expect("merge.setTrack");
    assert_eq!(edit_reply.details.skipped[0].reason, "type-mismatch");
    assert_protocol_err(
        wire::SetTrack::decode_reply(json!({ "applied": [], "state": state })),
        "setTrack missing skipped",
    );

    assert!(wire::SetCopy::decode_reply(json!({ "applied": true, "state": state })).is_ok());
    assert!(wire::SetGlobal::decode_reply(json!({ "key": "title", "value": "x", "state": state })).is_ok());
    assert!(wire::Run::decode_reply(json!({ "started": true, "state": state })).is_ok());
    assert!(wire::Abort::decode_reply(json!({ "stopping": true, "state": state })).is_ok());

    assert!(wire::Languages::decode_reply(json!({
        "languages": [{ "tag": "en", "name": "English", "common": true }]
    }))
    .is_ok());
    assert_protocol_err(wire::Languages::decode_reply(json!({})), "prefs.languages missing list");

    assert!(wire::FileTypes::decode_reply(json!({
        "types": [{ "title": "Matroska", "extensions": ["mkv"] }]
    }))
    .is_ok());
    assert_protocol_err(wire::FileTypes::decode_reply(json!({})), "prefs.fileTypes missing list");

    assert!(wire::TrackSchema::decode_reply(json!({
        "properties": [{ "key": "name", "label": "Track name", "kind": "string", "appliesTo": ["audio"] }]
    }))
    .is_ok());
    assert_protocol_err(wire::TrackSchema::decode_reply(json!({})), "trackSchema missing properties");

    assert!(wire::ChaptersOf::decode_reply(json!({
        "chapters": [{ "at": "00:00:00.000", "name": "Intro", "edition": 1 }],
        "editions": 1
    }))
    .is_ok());
    assert_protocol_err(
        wire::ChaptersOf::decode_reply(json!({ "chapters": [] })),
        "chaptersOf missing editions",
    );

    assert!(wire::ViewAttachment::decode_reply(json!({
        "path": "/tmp/a.txt",
        "kind": "text/plain",
        "bytes": 12
    }))
    .is_ok());
    assert_protocol_err(
        wire::ViewAttachment::decode_reply(json!({ "path": "/tmp/a.txt", "bytes": 12 })),
        "viewAttachment missing kind",
    );

    assert!(wire::CoverArtContext::decode_reply(json!({
        "images": [{ "id": "i0", "name": "cover.png", "path": "/tmp/cover.png" }],
        "slots": [null, null, null, null]
    }))
    .is_ok());
    assert_protocol_err(
        wire::CoverArtContext::decode_reply(json!({ "images": [] })),
        "coverArt missing slots",
    );

    assert!(wire::PreviewCoverArt::decode_reply(json!({
        "names": ["cover.png", null, null, null],
        "renames": [{ "from": "a.png", "to": "b.png" }]
    }))
    .is_ok());
    assert_protocol_err(
        wire::PreviewCoverArt::decode_reply(json!({ "names": [null, null, null, null] })),
        "previewCoverArt missing renames",
    );

    assert!(wire::EditTags::decode_reply(json!({ "path": "/tmp/tags.xml" })).is_ok());
    assert_protocol_err(wire::EditTags::decode_reply(json!({})), "editTags missing path");

    assert!(wire::Probe::decode_reply(json!({ "available": true, "version": "7.0", "path": "/usr/bin/ffmpeg" })).is_ok());
    assert!(wire::Probe::decode_reply(json!({ "available": false })).is_ok());
    assert_protocol_err(wire::Probe::decode_reply(json!({})), "encode.probe missing available");

    assert!(wire::Encoders::decode_reply(json!({
        "encoders": [{ "name": "flac", "description": "FLAC", "common": true, "lossless": true }]
    }))
    .is_ok());
    assert_protocol_err(wire::Encoders::decode_reply(json!({})), "encode.encoders missing list");

    let bare = wire::Source::decode_reply(json!({ "channels": 2, "bitrate": 128000 }))
        .expect("optional encode.source fields default to None");
    assert_eq!((bare.channels, bare.bitrate, bare.duration_ms), (Some(2), Some(128000), None));
    assert_protocol_err(
        wire::Source::decode_reply(json!({ "channels": "stereo" })),
        "encode.source wrong channel type",
    );
}
