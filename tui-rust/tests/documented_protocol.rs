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

use mtx_tui::wire::{self, Method};
use serde_json::Value;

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
fn sent() -> Vec<(&'static str, Value)> {
    let as_json = |request: &dyn erased::Request| request.to_value();

    let mut props = serde_json::Map::new();
    props.insert("language".to_owned(), Value::String("de".to_owned()));
    let cover_choices = [
        Some(wire::CoverSource::Path {
            path: "Poster.png".to_owned(),
        }),
        Some(wire::CoverSource::Generate { generate: true }),
        None,
        None,
    ];

    vec![
        (wire::Hello::NAME, as_json(&wire::Hello { check_mkvmerge: true })),
        (wire::Shutdown::NAME, as_json(&wire::Shutdown {})),
        (wire::WholeState::NAME, as_json(&wire::WholeState {})),
        (
            wire::AddFiles::NAME,
            as_json(&wire::AddFiles {
                paths: vec!["a.mkv".to_owned()],
            }),
        ),
        (
            wire::AddAttachments::NAME,
            as_json(&wire::AddAttachments {
                paths: vec!["Poster.png".to_owned()],
            }),
        ),
        (
            wire::RemoveAttachments::NAME,
            as_json(&wire::RemoveAttachments {
                attachments: vec!["a0".to_owned()],
            }),
        ),
        (wire::CoverArtContext::NAME, as_json(&wire::CoverArtContext {})),
        (
            wire::PreviewCoverArt::NAME,
            as_json(&wire::PreviewCoverArt {
                choices: cover_choices.clone(),
            }),
        ),
        (
            wire::ApplyCoverArt::NAME,
            as_json(&wire::ApplyCoverArt {
                choices: cover_choices,
                preview: wire::CoverPlan {
                    names: [Some("cover.png".to_owned()), Some("small_cover.png".to_owned()), None, None],
                    renames: Vec::new(),
                },
            }),
        ),
        (
            wire::InstallEncodedTrack::NAME,
            as_json(&wire::InstallEncodedTrack { track: "t0", path: "encoded.mka" }),
        ),
        (
            wire::NewConfig::NAME,
            as_json(&wire::NewConfig {
                paths: vec!["a.mkv".to_owned()],
            }),
        ),
        (
            wire::AppendFiles::NAME,
            as_json(&wire::AppendFiles {
                paths: vec!["b.mkv".to_owned()],
                target: "f0".to_owned(),
            }),
        ),
        (
            wire::AppendOpenFiles::NAME,
            as_json(&wire::AppendOpenFiles {
                files: vec!["f1".to_owned()],
                target: "f0".to_owned(),
            }),
        ),
        (
            wire::UnappendFiles::NAME,
            as_json(&wire::UnappendFiles {
                files: vec!["f1".to_owned()],
            }),
        ),
        (
            wire::RemoveFiles::NAME,
            as_json(&wire::RemoveFiles {
                files: vec!["f0".to_owned()],
            }),
        ),
        (
            wire::OpenConfig::NAME,
            as_json(&wire::OpenConfig {
                path: "job.mtxcfg".to_owned(),
            }),
        ),
        (
            wire::SaveConfig::NAME,
            as_json(&wire::SaveConfig {
                path: "job.mtxcfg".to_owned(),
                persist_metadata: true,
            }),
        ),
        (
            wire::MoveFiles::NAME,
            as_json(&wire::MoveFiles {
                files: vec!["f0".to_owned()],
                direction: wire::Direction::Down,
                after_move: None,
            }),
        ),
        (
            wire::MoveTracks::NAME,
            as_json(&wire::MoveTracks {
                tracks: vec!["t0".to_owned()],
                direction: wire::Direction::Up,
                after_move: None,
            }),
        ),
        (wire::Undo::NAME, as_json(&wire::Undo {})),
        (wire::Redo::NAME, as_json(&wire::Redo {})),
        (
            wire::SetCopy::NAME,
            as_json(&wire::SetCopy {
                track: "t0".to_owned(),
                copy: true,
            }),
        ),
        (
            wire::SetCopyMany::NAME,
            as_json(&wire::SetCopyMany {
                tracks: vec!["t0".to_owned()],
                copy: false,
            }),
        ),
        (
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
            wire::SetTrack::NAME,
            as_json(&wire::SetTrack {
                tracks: vec!["t0".to_owned()],
                props,
            }),
        ),
        (
            wire::SetGlobal::NAME,
            as_json(&wire::SetGlobal {
                key: "destination".to_owned(),
                value: "o.mkv".to_owned(),
            }),
        ),
        (
            wire::Run::NAME,
            as_json(&wire::Run {
                overwrite: false,
                allow_incomplete: true,
            }),
        ),
        (wire::Abort::NAME, as_json(&wire::Abort {})),
        (wire::Measure::NAME, as_json(&wire::Measure {})),
        (
            <wire::Languages as Method>::NAME,
            as_json(&wire::Languages {
                query: "ger",
                limit: 40,
            }),
        ),
        (wire::FileTypes::NAME, as_json(&wire::FileTypes {})),
        (wire::TrackSchema::NAME, as_json(&wire::TrackSchema {})),
        (
            wire::ChaptersOf::NAME,
            as_json(&wire::ChaptersOf {
                file: "f0".to_owned(),
            }),
        ),
        (
            <wire::ViewAttachment as Method>::NAME,
            as_json(&wire::ViewAttachment {
                track: "t3".to_owned(),
                into: "/tmp/viewed",
            }),
        ),
        (
            <wire::EditTags as Method>::NAME,
            as_json(&wire::EditTags {
                track: "t4".to_owned(),
                into: "/tmp/editing",
            }),
        ),
        (
            wire::ReplaceMetadata::NAME,
            as_json(&wire::ReplaceMetadata {
                track: "t4".to_owned(),
                path: "/tmp/edited.xml".to_owned(),
            }),
        ),
        (wire::Probe::NAME, as_json(&wire::Probe {})),
        (wire::Encoders::NAME, as_json(&wire::Encoders {})),
        (
            wire::Source::NAME,
            as_json(&wire::Source {
                source: "a.mkv".to_owned(),
                track: 1,
            }),
        ),
        (
            wire::Encode::NAME,
            as_json(&wire::Encode {
                source: "a.mkv".to_owned(),
                track: 1,
                output: "b.mka".to_owned(),
                codec: Some("libopus".to_owned()),
                bitrate: Some("192k".to_owned()),
                duration_ms: None,
            }),
        ),
        (wire::AbortEncode::NAME, as_json(&wire::AbortEncode {})),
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

    for (method, params) in sent() {
        // Whichever document owns the method. The sidecar has its own protocol
        // and its own file, and `core.hello` is in both -- they are two servers
        // that happen to answer the same handshake.
        let promised = core.get(method).or_else(|| encoder.get(method));
        let Some((allowed, required)) = promised else {
            panic!("{method} is sent by this front-end and named in neither protocol document");
        };

        let keys: BTreeSet<String> = match &params {
            Value::Object(object) => object.keys().cloned().collect(),
            other => panic!("{method} serialised to {other}, which is not a parameter object"),
        };

        let invented: Vec<&String> = keys.difference(allowed).collect();
        assert!(
            invented.is_empty(),
            "{method} sends {invented:?}, which its document does not promise"
        );

        let missing: Vec<&String> = required.difference(&keys).collect();
        assert!(
            missing.is_empty(),
            "{method} leaves out {missing:?}, which its document says it takes"
        );
    }
}

#[test]
fn every_method_declared_is_a_method_checked() {
    // Coverage, so that adding a request and forgetting this test fails rather
    // than passing quietly. `SENT` comes from the same table that declares the
    // methods, so it cannot fall behind them.
    let sampled: BTreeSet<&str> = sent().into_iter().map(|(method, _)| method).collect();

    for method in wire::SENT {
        assert!(
            sampled.contains(method),
            "{method} is declared but not exercised in this file"
        );
    }
}
