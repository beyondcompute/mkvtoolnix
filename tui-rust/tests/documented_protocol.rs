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

use mkvtui::wire::{self, Method};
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

macro_rules! entry {
    ($label:expr, $ty:ty, $val:expr) => {
        (
            $label,
            <$ty as Method>::NAME,
            serde_json::to_value(&$val).expect("a request should serialise"),
        )
    };
}

macro_rules! empty_entries {
    ($out:expr, $($ty:ident),+ $(,)?) => {
        $( $out.push(entry!(stringify!($ty), wire::$ty, wire::$ty {})); )+
    };
}

/// One of every request the application sends, filled in enough to serialise.
fn sent() -> Vec<(&'static str, &'static str, Value)> {
    let mut props = serde_json::Map::new();
    props.insert("language".to_owned(), Value::String("de".to_owned()));
    let cover_choices = [
        Some(wire::CoverSource::Path { path: "Poster.png".to_owned() }),
        Some(wire::CoverSource::Generate { generate: true }),
        Some(wire::CoverSource::Path { path: "Back.png".to_owned() }),
        Some(wire::CoverSource::Generate { generate: false }),
    ];

    let mut items = vec![
        entry!("Hello", wire::Hello, wire::Hello { check_mkvmerge: true }),
        entry!(
            "AddFiles",
            wire::AddFiles,
            wire::AddFiles {
                paths: vec!["a.mkv".to_owned()],
                select: Some(false),
                attachments: vec!["Poster.png".to_owned()],
            }
        ),
        entry!(
            "AddAttachments",
            wire::AddAttachments,
            wire::AddAttachments { paths: vec!["Poster.png".to_owned()] }
        ),
        entry!(
            "RemoveAttachments",
            wire::RemoveAttachments,
            wire::RemoveAttachments { attachments: vec!["a0".to_owned()] }
        ),
        entry!(
            "PreviewCoverArt",
            wire::PreviewCoverArt,
            wire::PreviewCoverArt { choices: cover_choices.clone() }
        ),
        entry!(
            "ApplyCoverArt",
            wire::ApplyCoverArt,
            wire::ApplyCoverArt {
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
            }
        ),
        entry!(
            "VerifyTrack<'_>",
            wire::VerifyTrack,
            wire::VerifyTrack { track: "t0" }
        ),
        entry!(
            "InstallEncodedTrack<'_>",
            wire::InstallEncodedTrack,
            wire::InstallEncodedTrack { track: "t0", path: "encoded.mka" }
        ),
        entry!("NewConfig", wire::NewConfig, wire::NewConfig { paths: vec!["a.mkv".to_owned()] }),
        entry!(
            "AppendFiles",
            wire::AppendFiles,
            wire::AppendFiles { paths: vec!["b.mkv".to_owned()], target: "f0".to_owned() }
        ),
        entry!(
            "AppendOpenFiles",
            wire::AppendOpenFiles,
            wire::AppendOpenFiles { files: vec!["f1".to_owned()], target: "f0".to_owned() }
        ),
        entry!("UnappendFiles", wire::UnappendFiles, wire::UnappendFiles { files: vec!["f1".to_owned()] }),
        entry!("RemoveFiles", wire::RemoveFiles, wire::RemoveFiles { files: vec!["f0".to_owned()] }),
        entry!("OpenConfig", wire::OpenConfig, wire::OpenConfig { path: "job.mtxcfg".to_owned() }),
        entry!(
            "SaveConfig",
            wire::SaveConfig,
            wire::SaveConfig { path: "job.mtxcfg".to_owned(), persist_metadata: true }
        ),
        entry!(
            "MoveFiles",
            wire::MoveFiles,
            wire::MoveFiles {
                files: vec!["f0".to_owned()],
                direction: wire::Direction::Down,
                after_move: Some(wire::MoveCheckpoint::new("cp1")),
            }
        ),
        entry!(
            "MoveTracks",
            wire::MoveTracks,
            wire::MoveTracks {
                tracks: vec!["t0".to_owned()],
                direction: wire::Direction::Up,
                after_move: Some(wire::MoveCheckpoint::new("cp2")),
            }
        ),
        entry!("SetCopy", wire::SetCopy, wire::SetCopy { tracks: vec!["t0".to_owned()], copy: true }),
        entry!(
            "EditTracks",
            wire::EditTracks,
            wire::EditTracks {
                edits: vec![
                    wire::TrackEdit::Copy { track: "t0".to_owned(), copy: false },
                    wire::TrackEdit::Property {
                        track: "t1".to_owned(),
                        key: "language".to_owned(),
                        value: Value::String("de".to_owned()),
                    },
                ],
            }
        ),
        entry!("SetTrack", wire::SetTrack, wire::SetTrack { tracks: vec!["t0".to_owned()], props }),
        entry!(
            "SetGlobal",
            wire::SetGlobal,
            wire::SetGlobal { key: "destination".to_owned(), value: "o.mkv".to_owned() }
        ),
        entry!("Run", wire::Run, wire::Run { overwrite: false, allow_incomplete: true }),
        entry!(
            "Extract",
            wire::Extract,
            wire::Extract {
                track: "t2".to_owned(),
                path: "out.srt".to_owned(),
                overwrite: false,
            }
        ),
        entry!("Languages<'_>", wire::Languages, wire::Languages { query: "ger", limit: 40 }),
        entry!("ChaptersOf", wire::ChaptersOf, wire::ChaptersOf { file: "f0".to_owned() }),
        entry!(
            "ViewAttachment<'_>",
            wire::ViewAttachment,
            wire::ViewAttachment { track: "t3".to_owned(), into: "/tmp/viewed" }
        ),
        entry!(
            "EditTags<'_>",
            wire::EditTags,
            wire::EditTags { track: "t4".to_owned(), into: "/tmp/editing" }
        ),
        entry!(
            "ReplaceMetadata",
            wire::ReplaceMetadata,
            wire::ReplaceMetadata { track: "t4".to_owned(), path: "/tmp/edited.xml".to_owned() }
        ),
        entry!(
            "Source",
            wire::Source,
            wire::Source {
                source: "a.mkv".to_owned(),
                selector: wire::TrackSelector::MpegPs {
                    stream_id: 0xbd,
                    sub_stream_id: Some(0x80),
                },
            }
        ),
        entry!(
            "Encoders",
            wire::Encoders,
            wire::Encoders { detailed: true }
        ),
        entry!(
            "Encode",
            wire::Encode,
            wire::Encode {
                source: "a.mkv".to_owned(),
                selector: wire::TrackSelector::MpegPs {
                    stream_id: 0xbd,
                    sub_stream_id: Some(0x80),
                },
                output: "b.mka".to_owned(),
                spec: wire::EncodeSpec::transcode(
                    wire::CodecName::parse("libopus").unwrap(),
                    Some(wire::Bitrate::parse("192k").unwrap()),
                    wire::ChannelPlan::Downmix(wire::DownmixTarget::Stereo),
                )
                .unwrap(),
                duration_ms: std::num::NonZeroU64::new(10_000),
            }
        ),
    ];

    empty_entries!(
        items,
        Shutdown,
        WholeState,
        CoverArtContext,
        Undo,
        Redo,
        Abort,
        AbortExtract,
        Measure,
        FileTypes,
        TrackSchema,
        Probe,
        AbortEncode,
    );

    items
}

#[test]
fn every_request_sends_the_parameters_its_document_promises() {
    let core = promised(&document("protocol.md"));
    let encoder = promised(&document("encode-protocol.md"));

    for (request, method, params) in sent() {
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
fn every_handled_notification_is_documented() {
    let mut documented = documented_notifications(&document("protocol.md"));
    documented.extend(documented_notifications(&document("encode-protocol.md")));

    for &name in wire::RECEIVED_NOTES {
        assert!(
            documented.contains(name),
            "handled notification {name:?} is missing from protocol docs ({documented:?})"
        );
    }
}

fn object_keys(value: &Value, label: &str) -> BTreeSet<String> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("{label} must serialise as a JSON object, got {value}"))
        .keys()
        .cloned()
        .collect()
}

#[test]
fn nested_request_and_reply_shapes_match_protocol_contracts() {
    let apply = serde_json::to_value(wire::ApplyCoverArt {
        choices: [
            Some(wire::CoverSource::Image { image: "a0".to_owned() }),
            Some(wire::CoverSource::Generate { generate: true }),
            Some(wire::CoverSource::Path { path: "Back.png".to_owned() }),
            None,
        ],
        preview: wire::CoverPlan {
            names: [
                Some("cover.png".to_owned()),
                Some("small_cover.png".to_owned()),
                Some("cover_back.png".to_owned()),
                None,
            ],
            renames: vec![wire::CoverRename {
                from: "cover.png".to_owned(),
                to: "old_cover.png".to_owned(),
            }],
        },
    })
    .expect("serialise ApplyCoverArt");

    assert_eq!(
        object_keys(&apply["preview"], "ApplyCoverArt.preview"),
        BTreeSet::from(["names".to_owned(), "renames".to_owned()])
    );
    assert_eq!(
        object_keys(&apply["preview"]["renames"][0], "CoverRename"),
        BTreeSet::from(["from".to_owned(), "to".to_owned()])
    );
    assert_eq!(
        object_keys(&apply["choices"][0], "CoverSource::Image"),
        BTreeSet::from(["image".to_owned()])
    );
    assert_eq!(
        object_keys(&apply["choices"][1], "CoverSource::Generate"),
        BTreeSet::from(["generate".to_owned()])
    );
    assert_eq!(
        object_keys(&apply["choices"][2], "CoverSource::Path"),
        BTreeSet::from(["path".to_owned()])
    );

    // Roundtrip a core reply payload through CoverCatalog and CoverPlan to catch field drift.
    let catalog: wire::CoverCatalog = serde_json::from_value(serde_json::json!({
        "images": [{ "id": "a0", "name": "cover.png", "path": "/tmp/cover.png" }],
        "slots": [{ "image": "a0" }, null, null, null]
    }))
    .expect("deserialise CoverCatalog");
    assert_eq!(catalog.images.len(), 1);
    assert_eq!(catalog.images[0].id, "a0");
    assert_eq!(catalog.images[0].name, "cover.png");
    assert_eq!(catalog.images[0].path.as_deref(), Some("/tmp/cover.png"));

    let plan: wire::CoverPlan = serde_json::from_value(serde_json::json!({
        "names": ["cover.png", null, null, null],
        "renames": [{ "from": "cover.png", "to": "cover (2).png" }]
    }))
    .expect("deserialise CoverPlan");
    assert_eq!(plan.renames.len(), 1);
    assert_eq!(plan.renames[0].from, "cover.png");
    assert_eq!(plan.renames[0].to, "cover (2).png");

    let edits = serde_json::to_value(wire::EditTracks {
        edits: vec![
            wire::TrackEdit::Copy { track: "t0".to_owned(), copy: false },
            wire::TrackEdit::Property {
                track: "t1".to_owned(),
                key: "language".to_owned(),
                value: Value::String("de".to_owned()),
            },
        ],
    })
    .expect("serialise EditTracks");
    assert_eq!(
        object_keys(&edits["edits"][0], "TrackEdit::Copy"),
        BTreeSet::from(["kind".to_owned(), "track".to_owned(), "copy".to_owned()])
    );
    assert_eq!(
        object_keys(&edits["edits"][1], "TrackEdit::Property"),
        BTreeSet::from([
            "kind".to_owned(),
            "track".to_owned(),
            "key".to_owned(),
            "value".to_owned()
        ])
    );
}
