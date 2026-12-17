//! Two-tier stateful property-based fuzzer driving production `runtime::Stage`
//! (`render`, `step_event`, `step_tick`, `Host`, `dispatch_actions_with`,
//! `language_key_with`) instead of a duplicate event loop:
//!
//! 1. `tui_stage_stub_host_invariants` (120 cases, pure in-memory + temp files):
//!    Exercises `Theme::{dark, light, plain}`, extreme resizes (`4x4..150x42`),
//!    all key modifiers (`CONTROL`, `SHIFT`, `CONTROL|SHIFT`, `ALT`, `SUPER`),
//!    `Press`/`Repeat`/`Release`, targeted/random mouse clicks & scrollbars,
//!    all modals (`Confirm`, `Opening`, `Saving`, `Encoding`, `CoverArt`,
//!    `Help`, `Entering`, `Choosing`), `Log::Viewer`, `StepTick` autoscroll,
//!    and async/fault events (`IncompleteInput`, `Disconnected`, `AsyncEncoded`).
//! 2. `tui_stage_live_core_invariants` (24 cases against one warm `mkvtoolnix-core`):
//!    Exercises real schema, real `MoveCheckpoint` drags across appended blocks
//!    (asserting monotonic drag sweeps never oscillate), real `Languages`,
//!    Undo/Redo, and `merge.validate`.

mod common;

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use mkvtui::app::{
    self, Anchor, App, Editing, Encoder, Encoders, Focus, Mode, Row, Source,
};
use mkvtui::command::Request;
use mkvtui::core::client::{CallError, Client};
use mkvtui::layout::Column;
use mkvtui::model::{Language, State};
use mkvtui::mouse;
use mkvtui::runtime::{CoreHost, FrameInfo, Host, Stage};
use mkvtui::session::{self, refused};
use mkvtui::theme::Theme;
use mkvtui::wire::{self, CoverCatalog, CoverImage, CoverPlan, CoverRename, CoverSource, Property};

// ---------------------------------------------------------------------------
// Test schemas & fixture states
// ---------------------------------------------------------------------------

fn prop(
    key: &str,
    label: &str,
    kind: &str,
    applies_to: &[&str],
    choices: &[&str],
    skip_when_appended: bool,
) -> Property {
    Property {
        key: key.to_owned(),
        label: label.to_owned(),
        kind: kind.to_owned(),
        applies_to: applies_to.iter().map(|s| (*s).to_owned()).collect(),
        choices: choices.iter().map(|s| (*s).to_owned()).collect(),
        hint: String::new(),
        skip_when_appended,
    }
}

fn test_schema() -> Vec<Property> {
    let media = &["video", "audio", "subtitles"];
    vec![
        prop("name", "Track name", "string", &["video", "audio", "subtitles", "attachment"], &[], true),
        prop("language", "Language", "language", media, &[], true),
        prop("default", "Default track", "bool", media, &[], true),
        prop("delay", "Delay (ms)", "unsigned", media, &[], false),
        prop("compression", "Compression", "enum", media, &["", "none", "zlib"], true),
        prop("tags", "Tags file", "path", media, &[], false),
    ]
}

fn default_encoders() -> Encoders {
    Encoders::Ready {
        encoders: vec![
            Encoder {
                name: Some("libopus".to_owned()),
                description: "Opus".to_owned(),
                common: true,
                lossless: false,
            },
            Encoder {
                name: Some("flac".to_owned()),
                description: "FLAC".to_owned(),
                common: true,
                lossless: true,
            },
            Encoder {
                name: Some("pcm_s16le".to_owned()),
                description: "PCM".to_owned(),
                common: false,
                lossless: true,
            },
        ],
        stream_identity: true,
    }
}

fn file_json(id: &str, path: &Path, container: &str, appended_to: Option<&str>, size: u64) -> Value {
    let mut obj = json!({
        "id": id,
        "fileName": path.to_string_lossy(),
        "container": container,
        "appended": appended_to.is_some(),
        "size": size,
        "properties": {}
    });
    if let Some(parent) = appended_to {
        obj["appendedTo"] = json!(parent);
    }
    obj
}

fn stream_track_json(
    id: &str,
    kind: &str,
    codec: &str,
    lang: &str,
    name: &str,
    copy: bool,
    default: bool,
    appended_to: Option<&str>,
    track_id: u64,
    file: &str,
    properties: Value,
) -> Value {
    let mut obj = json!({
        "id": id, "type": kind, "codec": codec, "language": lang, "name": name,
        "copy": copy, "enabled": true, "default": default, "forced": false,
        "appended": appended_to.is_some(), "trackId": track_id, "file": file, "properties": properties,
    });
    if let Some(parent) = appended_to {
        obj["appendedTo"] = json!(parent);
    }
    obj
}

fn rich_json_doc(dir: &Path) -> Value {
    let f0 = dir.join("Show.part1.mkv");
    let f1 = dir.join("Show.part2.mkv");
    let f2 = dir.join("commentary.eng.ac3");
    let dest = dir.join("Show.out.mkv");
    let mut sub = stream_track_json("t5", "subtitles", "SubRip/SRT", "eng", "English", true, false, None, 3, "f0", json!({}));
    sub["extractableExtension"] = json!("srt");
    json!({
        "global": {
            "destination": dest.to_string_lossy(),
            "title": "Show Title",
            "webm": false,
            "splitting": false,
            "chapters": ""
        },
        "undo": { "can": false, "label": "" },
        "redo": { "can": false, "label": "" },
        "files": [
            file_json("f0", &f0, "Matroska", None, 1_000_000),
            file_json("f1", &f1, "Matroska", Some("f0"), 800_000),
            file_json("f2", &f2, "AC-3", None, 50_000),
        ],
        "tracks": [
            stream_track_json("t0", "video", "AVC", "und", "Video 1", true, true, None, 0, "f0", json!({ "pixel_dimensions": "1920x1080" })),
            stream_track_json("t1", "video", "AVC", "und", "", true, false, Some("t0"), 0, "f1", json!({})),
            stream_track_json("t2", "audio", "AC-3", "eng", "Main Audio", true, true, None, 1, "f0", json!({ "audio_channels": 6, "audio_sampling_frequency": 48000 })),
            stream_track_json("t3", "audio", "AC-3", "eng", "Alt Stereo", false, false, None, 2, "f0", json!({ "audio_channels": 2, "audio_sampling_frequency": 48000 })),
            stream_track_json("t4", "audio", "AC-3", "deu", "Commentary", true, false, None, 0, "f2", json!({ "audio_channels": 2, "audio_sampling_frequency": 48000 })),
            sub,
            stream_track_json("t6", "buttons", "Buttons", "und", "", true, false, None, 4, "f0", json!({})),
            { "id": "t7", "type": "chapters", "codec": "", "language": "", "name": "", "copy": true, "enabled": true, "default": false, "forced": false, "appended": false, "file": "f0", "entries": 4, "properties": {} },
            { "id": "t8", "type": "tags", "codec": "", "language": "", "name": "", "copy": true, "enabled": true, "default": false, "forced": false, "appended": false, "file": "f0", "trackId": 1, "entries": 2, "properties": {} },
            { "id": "t9", "type": "attachment", "codec": "image/png", "language": "", "name": "cover.png", "copy": true, "file": "f0", "bytes": 128, "properties": {} },
            { "id": "t10", "type": "attachment", "codec": "image/jpeg", "language": "", "name": "gen_cover.jpg", "copy": true, "file": "f0", "bytes": 256, "properties": { "generatedCover": true } }
        ]
    })
}

fn flat_json_doc(dir: &Path) -> Value {
    let f0 = dir.join("FlatA.mkv");
    let f1 = dir.join("FlatB.wav");
    let dest = dir.join("FlatOut.mkv");
    let mut sub = stream_track_json("fl_t3", "subtitles", "ASS", "deu", "Subs", true, false, None, 2, "fl_f0", json!({}));
    sub["extractableExtension"] = json!("ass");
    json!({
        "global": { "destination": dest.to_string_lossy(), "title": "日本語タイトル", "webm": false, "splitting": false, "chapters": "" },
        "undo": { "can": false, "label": "" },
        "redo": { "can": false, "label": "" },
        "files": [
            file_json("fl_f0", &f0, "Matroska", None, 500_000),
            file_json("fl_f1", &f1, "WAV", None, 250_000),
        ],
        "tracks": [
            stream_track_json("fl_t0", "video", "HEVC", "eng", "日本語Video", true, true, None, 0, "fl_f0", json!({})),
            stream_track_json("fl_t1", "audio", "AAC", "jpn", "Audio 日本語", true, true, None, 1, "fl_f0", json!({ "audio_channels": 2, "audio_sampling_frequency": 48000 })),
            stream_track_json("fl_t2", "audio", "PCM", "eng", "WAV Track", false, false, None, 0, "fl_f1", json!({ "audio_channels": 2, "audio_sampling_frequency": 48000 })),
            sub,
            { "id": "fl_t4", "type": "attachment", "codec": "image/jpeg", "language": "", "name": "Cover.JPG", "copy": true, "file": "fl_f0", "bytes": 99, "properties": {} }
        ]
    })
}

fn stub_doc_variant(which: u8, dir: &Path) -> Value {
    match which % 4 {
        0 => rich_json_doc(dir),
        1 => flat_json_doc(dir),
        2 => {
            let f0 = dir.join("TagsOnly.mkv");
            json!({
                "global": { "destination": dir.join("tags_out.mkv").to_string_lossy(), "title": "Tags", "webm": false, "splitting": false },
                "undo": { "can": false, "label": "" },
                "redo": { "can": false, "label": "" },
                "files": [{ "id": "tg_f0", "fileName": f0.to_string_lossy(), "container": "Matroska", "appended": false, "size": 1000u64, "properties": {} }],
                "tracks": [
                    { "id": "tg_t0", "type": "global-tags", "file": "tg_f0", "entries": 2, "copy": true },
                    { "id": "tg_t1", "type": "attachment", "file": "tg_f0", "name": "cover.png", "codec": "image/png", "bytes": 64, "copy": true }
                ]
            })
        }
        _ => json!({
            "global": { "destination": "", "title": "", "webm": false, "splitting": false },
            "undo": { "can": false, "label": "" },
            "redo": { "can": false, "label": "" },
            "files": [],
            "tracks": []
        }),
    }
}

fn state_from_doc(doc: &Value) -> State {
    serde_json::from_value(doc.clone()).expect("valid stub State doc")
}

// ---------------------------------------------------------------------------
// StubHost (~110 LOC core of behavior, no complex append mirrors)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum StubAsync {
    AdoptVariant(u8),
    EncodeProgress(Option<u8>),
    EncodeFinishOk,
    EncodeFinishFailed,
    MuxProgress(u8),
    MuxFinishedOk,
    MuxFinishedFailed,
    ExtractProgress(Option<u8>),
    ExtractFinishedOk,
    ExtractFinishedFailed,
}

struct StubHost {
    dir: PathBuf,
    doc: Value,
    undo: Vec<Value>,
    redo: Vec<Value>,
    pending_async: VecDeque<StubAsync>,
    next_id: usize,
}

impl StubHost {
    fn new(dir: PathBuf, doc: Value) -> Self {
        Self {
            dir,
            doc,
            undo: Vec::new(),
            redo: Vec::new(),
            pending_async: VecDeque::new(),
            next_id: 100,
        }
    }

    fn sync_undo_flags(&mut self) {
        self.doc["undo"]["can"] = json!(!self.undo.is_empty());
        self.doc["redo"]["can"] = json!(!self.redo.is_empty());
    }

    fn push_undo(&mut self) {
        self.undo.push(self.doc.clone());
        self.redo.clear();
        self.sync_undo_flags();
    }

    fn adopt_doc(&mut self, application: &mut App) {
        self.sync_undo_flags();
        application.adopt(state_from_doc(&self.doc));
    }

    fn cover_catalog(&self) -> CoverCatalog {
        let mut images = Vec::new();
        if let Some(arr) = self.doc.get("tracks").and_then(|v| v.as_array()) {
            for t in arr {
                let is_att = t["type"].as_str() == Some("attachment");
                let codec = t["codec"].as_str().unwrap_or("");
                let is_gen = t["properties"]["generatedCover"].as_bool() == Some(true);
                if is_att && !is_gen && matches!(codec, "image/png" | "image/jpeg") {
                    let id = t["id"].as_str().unwrap_or("img").to_owned();
                    let name = t["name"].as_str().unwrap_or("cover.png").to_owned();
                    let p = if codec == "image/jpeg" {
                        self.dir.join("Cover.JPG")
                    } else {
                        self.dir.join("cover.png")
                    };
                    images.push(CoverImage {
                        id,
                        name,
                        path: Some(p.to_string_lossy().into_owned()),
                    });
                }
            }
        }
        let first_slot = images
            .first()
            .map(|img| CoverSource::Image {
                image: img.id.clone(),
            });
        if images.len() <= 1 {
            images.push(CoverImage {
                id: "extra_img".to_owned(),
                name: "Cover.JPG".to_owned(),
                path: Some(self.dir.join("Cover.JPG").to_string_lossy().into_owned()),
            });
        }
        CoverCatalog {
            images,
            slots: [first_slot, None, None, None],
        }
    }

    fn cover_plan(&self, editor: &mut mkvtui::cover_session::Editing) {
        editor.error = None;
        editor.plan = Some(CoverPlan {
            names: [
                Some("cover.png".to_owned()),
                Some("small_cover.png".to_owned()),
                Some("cover_land.jpg".to_owned()),
                None,
            ],
            renames: vec![
                CoverRename {
                    from: "old_cover_filename.png".to_owned(),
                    to: "cover.png".to_owned(),
                },
                CoverRename {
                    from: "alt_banner_image.jpg".to_owned(),
                    to: "cover_land.jpg".to_owned(),
                },
            ],
        });
    }
}

impl Host for StubHost {
    fn apply(
        &mut self,
        application: &mut App,
        request: Request,
        _reordering: &mut Option<wire::MoveCheckpoint>,
    ) {
        match request {
            Request::SetCopy { track, copy } => {
                self.push_undo();
                if let Some(arr) = self.doc["tracks"].as_array_mut() {
                    for t in arr {
                        if t["id"].as_str() == Some(track.as_str()) {
                            t["copy"] = json!(copy);
                        }
                    }
                }
                self.adopt_doc(application);
            }
            Request::SetCopyMany { tracks, copy } => {
                self.push_undo();
                let wanted: HashSet<String> = tracks.into_iter().collect();
                if let Some(arr) = self.doc["tracks"].as_array_mut() {
                    for t in arr {
                        if t["id"].as_str().is_some_and(|id| wanted.contains(id)) {
                            t["copy"] = json!(copy);
                        }
                    }
                }
                self.adopt_doc(application);
            }
            Request::SetGlobal { key, value } => {
                self.push_undo();
                self.doc["global"][key] = Value::String(value);
                self.adopt_doc(application);
            }
            Request::SetTrack {
                tracks,
                property,
                value,
            } => {
                let wanted: HashSet<String> = tracks.into_iter().collect();
                let before = self.doc.clone();
                let mut skipped = Vec::new();
                let mut mutated = false;
                if let Some(arr) = self.doc["tracks"].as_array_mut() {
                    for t in arr {
                        let Some(id) = t["id"].as_str().filter(|id| wanted.contains(*id)).map(str::to_owned) else {
                            continue;
                        };
                        let ok_kind = matches!(t["type"].as_str(), Some("video" | "audio" | "subtitles" | "buttons"));
                        let ok_append = !t["appended"].as_bool().unwrap_or(false) || property == "delay";
                        if ok_kind && ok_append {
                            mutated = true;
                            t[property.as_str()] = value.clone();
                        } else {
                            let reason = if ok_kind { "appended" } else { "type-mismatch" };
                            skipped.push(wire::Skipped { id, reason: reason.to_owned() });
                        }
                    }
                }
                if mutated {
                    self.undo.push(before);
                    self.redo.clear();
                }
                if let Some(msg) = refused(&skipped, &property) {
                    application.post(app::Severity::Refused, &msg, 1);
                    application.set_notice(msg);
                }
                self.adopt_doc(application);
            }
            Request::MoveTracks { .. } => {
                let flat_swap = self.doc["tracks"]
                    .as_array()
                    .is_some_and(|arr| arr.len() >= 2 && !arr.iter().any(|t| t["appended"].as_bool() == Some(true)));
                if flat_swap {
                    self.push_undo();
                    self.doc["tracks"].as_array_mut().unwrap().swap(0, 1);
                    self.adopt_doc(application);
                } else {
                    application.set_notice("stubbed host only swaps flat top-level tracks".to_owned());
                }
            }
            Request::MoveFiles { .. } => {
                application.set_notice("file move stubbed".to_owned());
            }
            Request::RemoveFiles { files } => {
                let has_appended = self.doc["files"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|f| f["appended"].as_bool() == Some(true)));
                if has_appended {
                    application.set_notice("stubbed remove skips appended trees".to_owned());
                    return;
                }
                let wanted: HashSet<String> = files.into_iter().collect();
                self.push_undo();
                for (key, field) in [("files", "id"), ("tracks", "file")] {
                    if let Some(arr) = self.doc[key].as_array_mut() {
                        arr.retain(|item| item[field].as_str().is_none_or(|id| !wanted.contains(id)));
                    }
                }
                self.adopt_doc(application);
            }
            Request::Undo => {
                if let Some(prev) = self.undo.pop() {
                    self.redo.push(self.doc.clone());
                    self.doc = prev;
                    self.adopt_doc(application);
                }
            }
            Request::Redo => {
                if let Some(next) = self.redo.pop() {
                    self.undo.push(self.doc.clone());
                    self.doc = next;
                    self.adopt_doc(application);
                }
            }
            Request::StartFrom { .. } | Request::AddFiles { .. } | Request::OpenConfig { .. } => {
                application.finish_opening();
                self.push_undo();
                let which = self.next_id % 3;
                self.next_id += 1;
                self.doc = stub_doc_variant(which as u8, &self.dir);
                self.adopt_doc(application);
            }
            Request::SaveConfig { path } => {
                application.set_notice(format!("saved {path}"));
            }
            Request::Mux {
                overwrite,
                allow_incomplete,
            } => {
                let has_excluded = self
                    .doc["tracks"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|t| t["copy"].as_bool() == Some(false)));
                if !allow_incomplete && has_excluded {
                    application.confirm_incomplete_mux(overwrite, None);
                } else {
                    self.doc["muxing"] = json!(true);
                    self.adopt_doc(application);
                    self.pending_async.push_back(StubAsync::MuxProgress(42));
                    self.pending_async.push_back(StubAsync::MuxFinishedOk);
                }
            }
            Request::Abort => {
                self.doc["muxing"] = json!(false);
                self.adopt_doc(application);
                application.clear_mux_progress();
                application.set_notice("muxing stopped".to_owned());
            }
            Request::ProbeSource { .. } => {
                application.open_encode(Source {
                    channels: Some(6),
                    bitrate_bps: Some(640_000),
                });
            }
            Request::Encode { track, .. } => {
                let out = self.dir.join(format!("enc_{}.mka", self.next_id));
                self.next_id += 1;
                application.start_encode(track, out.to_string_lossy().into_owned(), false);
                self.pending_async.push_back(StubAsync::EncodeProgress(Some(25)));
                self.pending_async.push_back(StubAsync::EncodeFinishOk);
            }
            Request::AbortEncode => {
                application.finish_encode();
            }
            Request::Extract { path, after, .. } => {
                application.start_extract(path, after);
                self.pending_async.push_back(StubAsync::ExtractProgress(Some(35)));
                self.pending_async.push_back(StubAsync::ExtractFinishedOk);
            }
            Request::AbortExtract => {
                application.finish_extract();
                application.set_notice("extraction stopped".to_owned());
            }
            Request::OpenCoverArt { track } => {
                let catalog = self.cover_catalog();
                if application.start_cover_art(catalog, &track) {
                    if let Some(editor) = application.cover_editor() {
                        self.cover_plan(editor);
                    }
                } else {
                    application.set_notice(
                        "That image is no longer available for cover art".to_owned(),
                    );
                }
            }
            Request::PreviewCoverArt => {
                if let Some(editor) = application.cover_editor() {
                    self.cover_plan(editor);
                }
            }
            Request::ApplyCoverArt => {
                application.finish_cover_art();
                self.adopt_doc(application);
                application.set_notice("updated cover art".to_owned());
            }
            _ => {}
        }
    }

    fn languages(&mut self, query: &str) -> Result<Vec<Language>, String> {
        let vocab = [
            ("eng", "English", true),
            ("deu", "German", true),
            ("fra", "French", true),
            ("jpn", "Japanese", true),
            ("spa", "Spanish", false),
            ("und", "Undetermined", false),
        ];
        let q = query.trim().to_ascii_lowercase();
        Ok(
            vocab
                .iter()
                .filter(|(tag, name, _)| {
                    q.is_empty()
                        || tag.contains(q.as_str())
                        || name.to_ascii_lowercase().contains(q.as_str())
                })
                .map(|&(tag, name, common)| Language {
                    tag: tag.to_owned(),
                    name: name.to_owned(),
                    common,
                })
                .collect(),
        )
    }

    fn externalize(&mut self, application: &mut App, request: Request) -> Option<Request> {
        match request {
            Request::Externalize(_) => {
                application.post(app::Severity::Refused, "stubbed $EDITOR", 1);
                application.set_notice("stubbed $EDITOR".to_owned());
                None
            }
            other => Some(other),
        }
    }

    fn view(&mut self, application: &mut App, request: Request) -> Option<Request> {
        match request {
            Request::View { .. } => {
                application.post(app::Severity::Refused, "stubbed desktop viewer", 1);
                application.set_notice("stubbed desktop viewer".to_owned());
                None
            }
            other => Some(other),
        }
    }

    fn drain(&mut self, application: &mut App) -> bool {
        let mut adopted = false;
        while let Some(ev) = self.pending_async.pop_front() {
            match ev {
                StubAsync::AdoptVariant(which) => {
                    self.doc = stub_doc_variant(which, &self.dir);
                    self.adopt_doc(application);
                    adopted = true;
                }
                StubAsync::EncodeProgress(pct) => {
                    application.note_encode_progress(pct);
                }
                StubAsync::EncodeFinishOk => {
                    if let Some(job) = application.finish_encode() {
                        self.next_id += 1;
                        let new_id = format!("t{}", self.next_id);
                        let default_file = self.doc["files"]
                            .as_array()
                            .and_then(|f| f.first())
                            .and_then(|f| f["id"].as_str())
                            .unwrap_or("f0")
                            .to_owned();
                        if let Some(arr) = self.doc["tracks"].as_array_mut() {
                            for t in arr.iter_mut() {
                                if t["id"].as_str() == Some(job.track.as_str()) {
                                    t["copy"] = json!(false);
                                }
                            }
                            arr.push(json!({
                                "id": new_id,
                                "type": "audio",
                                "codec": "Opus",
                                "language": "eng",
                                "name": "Re-encoded",
                                "copy": true,
                                "enabled": true,
                                "default": false,
                                "forced": false,
                                "appended": false,
                                "trackId": 0,
                                "file": default_file,
                                "properties": { "audio_channels": 2, "audio_sampling_frequency": 48000 }
                            }));
                        }
                        self.adopt_doc(application);
                        application.encoded(new_id, job.track);
                        adopted = true;
                    }
                }
                StubAsync::EncodeFinishFailed => {
                    application.finish_encode();
                    let msg = "re-encoding failed: simulated ffmpeg error".to_owned();
                    application.post(app::Severity::Failed, &msg, 1);
                    application.set_error(msg);
                }
                StubAsync::MuxProgress(pct) => {
                    application.note_mux_progress(Some(pct.min(100)));
                }
                StubAsync::MuxFinishedOk => {
                    self.doc["muxing"] = json!(false);
                    application.clear_mux_progress();
                    application.set_notice("muxing finished".to_owned());
                    self.adopt_doc(application);
                    adopted = true;
                }
                StubAsync::MuxFinishedFailed => {
                    self.doc["muxing"] = json!(false);
                    application.clear_mux_progress();
                    let msg = "muxing failed: simulated error".to_owned();
                    application.post(app::Severity::Failed, &msg, 1);
                    application.set_error(msg);
                    self.adopt_doc(application);
                    adopted = true;
                }
                StubAsync::ExtractProgress(pct) => {
                    application.note_extract_progress(pct);
                }
                StubAsync::ExtractFinishedOk => {
                    if let Some((path, after)) = application.finish_extract() {
                        application.set_notice(format!("extracted {path} ({after:?})"));
                    }
                }
                StubAsync::ExtractFinishedFailed => {
                    application.finish_extract();
                    let msg = "extraction failed: simulated error".to_owned();
                    application.post(app::Severity::Failed, &msg, 1);
                    application.set_error(msg);
                }
            }
        }
        adopted
    }
}

// ---------------------------------------------------------------------------
// Oracles (verified across Dark / Light / Plain & all terminal dimensions)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn assert_tui_invariants(
    stage: &Stage,
    frame_info: &FrameInfo,
    buf: &Buffer,
    last_event: Option<&Event>,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let app = &stage.app;
    let drawn = &stage.drawn;
    let panes = &frame_info.panes;
    let width = buf.area.width;
    let height = buf.area.height;

    // 1. Focus stays on visible/valid panes.
    if app.focus() == Focus::Files {
        prop_assert!(panes.files.is_some(), "{}: Focus::Files while files pane hidden", ctx);
    }
    if app.focus() == Focus::Properties {
        prop_assert!(panes.editor.is_some(), "{}: Focus::Properties while editor pane hidden", ctx);
        prop_assert!(app.current_track().is_some(), "{}: Focus::Properties without current track", ctx);
    }

    // 2. Cursors stay in bounds and never land on unselectable AttachmentsRule.
    let rows = app.rows();
    if !rows.is_empty() {
        prop_assert!(
            app.tracks.cursor() < rows.len(),
            "{}: tracks cursor {} >= {} rows",
            ctx,
            app.tracks.cursor(),
            rows.len()
        );
        prop_assert!(
            !matches!(rows[app.tracks.cursor()], Row::AttachmentsRule),
            "{}: tracks cursor landed on AttachmentsRule",
            ctx
        );
    }
    if !app.state.files.is_empty() {
        prop_assert!(
            app.files.cursor() < app.state.files.len(),
            "{}: files cursor {} >= {} files",
            ctx,
            app.files.cursor(),
            app.state.files.len()
        );
    }

    // 3. Anchor::Rows tracks survive in app.state.tracks (never dangling mode anchor).
    if let Anchor::Rows(ids) = app.mode().anchor() {
        for id in &ids {
            prop_assert!(
                app.state.tracks.iter().any(|t| t.id == *id),
                "{}: mode {:?} anchored to removed track {}",
                ctx,
                std::mem::discriminant(app.mode()),
                id
            );
        }
    }
    if let Mode::Entering(prompt) = app.mode()
        && prompt.what() == Editing::Property
    {
        prop_assert_eq!(app.focus(), Focus::Properties, "{}: Entering(Property) lost Properties focus", ctx);
        prop_assert!(app.property_here().is_some(), "{}: Entering(Property) has no property_here()", ctx);
    }

    // 4. Modals strip background panes/hints/bars cleanly.
    if app.mode().covers_the_panes() {
        prop_assert!(
            drawn.panes.tracks.is_none()
                && drawn.panes.files.is_none()
                && drawn.panes.editor.is_none(),
            "{}: modal leaked panes into Drawn",
            ctx
        );
        prop_assert!(drawn.hints.is_empty(), "{}: modal leaked hints", ctx);
        prop_assert!(drawn.bars.is_empty(), "{}: modal leaked bars", ctx);
    }

    // 5. Confirm dialog: positive button rects + negative border hit checks.
    if let Some(confirm) = &drawn.confirm {
        let a = confirm.area;
        for &(rect, answer) in &confirm.buttons {
            prop_assert!(rect.width >= 2 && rect.height == 1, "{}: bad confirm button {:?}", ctx, rect);
            prop_assert!(
                rect.x > a.x
                    && rect.x + rect.width < a.x + a.width
                    && rect.y > a.y
                    && rect.y < a.y + a.height.saturating_sub(1),
                "{}: confirm button {:?} escaped inner box {:?}",
                ctx,
                rect,
                a
            );
            prop_assert_eq!(buf[(rect.x, rect.y)].symbol(), "[", "{}: confirm button left", ctx);
            prop_assert_eq!(
                buf[(rect.x + rect.width - 1, rect.y)].symbol(),
                "]",
                "{}: confirm button right",
                ctx
            );
            prop_assert_eq!(confirm.hit(rect.x, rect.y), Some(Some(answer)));
        }
        if a.width >= 2 && a.height >= 2 {
            for bx in a.x..a.x + a.width {
                prop_assert_eq!(confirm.hit(bx, a.y), Some(None), "{}: confirm top border fired button", ctx);
                prop_assert_eq!(
                    confirm.hit(bx, a.y + a.height - 1),
                    Some(None),
                    "{}: confirm bottom border fired button",
                    ctx
                );
            }
            for by in a.y..a.y + a.height {
                prop_assert_eq!(confirm.hit(a.x, by), Some(None), "{}: confirm left border fired button", ctx);
                prop_assert_eq!(
                    confirm.hit(a.x + a.width - 1, by),
                    Some(None),
                    "{}: confirm right border fired button",
                    ctx
                );
            }
        }
    }

    // 6. PathBox dialog (Opening/Saving/CoverArt image picker): positive & border negative checks.
    if let Some(pb) = &drawn.path_box {
        let a = pb.area;
        for &(rect, field_idx) in &pb.fields {
            prop_assert!(
                rect.width > 0
                    && rect.height == 1
                    && rect.x > a.x
                    && rect.x + rect.width < a.x + a.width
                    && rect.y > a.y
                    && rect.y < a.y + a.height.saturating_sub(1),
                "{}: path_box field {:?} escaped inner box {:?}",
                ctx,
                rect,
                a
            );
            prop_assert_eq!(pb.hit_field(rect.x, rect.y), Some(field_idx));
        }
        for &(rect, row_idx) in &pb.rows {
            prop_assert!(
                rect.width > 0
                    && rect.height == 1
                    && rect.x > a.x
                    && rect.x + rect.width < a.x + a.width
                    && rect.y > a.y
                    && rect.y < a.y + a.height.saturating_sub(1),
                "{}: path_box row {:?} escaped inner box {:?}",
                ctx,
                rect,
                a
            );
            prop_assert_eq!(pb.hit(rect.x, rect.y), Some(Some(row_idx)));
        }
        for &(rect, action_idx) in &pb.buttons {
            prop_assert!(
                rect.width >= 2
                    && rect.height == 1
                    && rect.x > a.x
                    && rect.x + rect.width < a.x + a.width
                    && rect.y > a.y
                    && rect.y < a.y + a.height.saturating_sub(1),
                "{}: path_box button {:?} escaped inner box {:?}",
                ctx,
                rect,
                a
            );
            prop_assert_eq!(buf[(rect.x, rect.y)].symbol(), "[", "{}: path_box btn left", ctx);
            prop_assert_eq!(
                buf[(rect.x + rect.width - 1, rect.y)].symbol(),
                "]",
                "{}: path_box btn right",
                ctx
            );
            prop_assert_eq!(pb.hit(rect.x, rect.y), Some(Some(action_idx)));
        }
        if a.width >= 2 && a.height >= 2 {
            for bx in a.x..a.x + a.width {
                prop_assert_eq!(pb.hit(bx, a.y), Some(None), "{}: path_box top border hit", ctx);
                prop_assert_eq!(pb.hit(bx, a.y + a.height - 1), Some(None), "{}: path_box bottom border hit", ctx);
            }
            for by in a.y..a.y + a.height {
                prop_assert_eq!(pb.hit(a.x, by), Some(None), "{}: path_box left border hit", ctx);
                prop_assert_eq!(pb.hit(a.x + a.width - 1, by), Some(None), "{}: path_box right border hit", ctx);
            }
        }
    }

    // 7. Panes border hit-testing never maps a frame border to a row index.
    let check_pane_borders = |area: ratatui::layout::Rect| -> Result<(), TestCaseError> {
        if area.width >= 2 && area.height >= 2 {
            for bx in area.x..area.x + area.width {
                if let Some(h) = mouse::hit_drawn(&drawn.panes, bx, area.y) {
                    prop_assert!(h.row.is_none(), "{}: top border hit mapped to row {:?}", ctx, h.row);
                }
                if let Some(h) = mouse::hit_drawn(&drawn.panes, bx, area.y + area.height - 1) {
                    prop_assert!(h.row.is_none(), "{}: bottom border hit mapped to row {:?}", ctx, h.row);
                }
            }
            for by in area.y..area.y + area.height {
                if let Some(h) = mouse::hit_drawn(&drawn.panes, area.x, by) {
                    prop_assert!(h.row.is_none(), "{}: left border hit mapped to row {:?}", ctx, h.row);
                }
                if let Some(h) = mouse::hit_drawn(&drawn.panes, area.x + area.width - 1, by) {
                    prop_assert!(h.row.is_none(), "{}: right border hit mapped to row {:?}", ctx, h.row);
                }
            }
        }
        Ok(())
    };
    if let Some(f) = drawn.panes.files {
        check_pane_borders(f.area)?;
    }
    if let Some(t) = &drawn.panes.tracks {
        check_pane_borders(t.pane.area)?;
    }
    if let Some(e) = drawn.panes.editor {
        check_pane_borders(e.area)?;
    }

    // 8. Hint Spots stay inside panes.status, pairwise disjoint, and non-blank.
    for (i, spot) in drawn.hints.iter().enumerate() {
        prop_assert!(
            spot.area.x >= panes.status.x
                && spot.area.y >= panes.status.y
                && spot.area.x + spot.area.width <= panes.status.x + panes.status.width
                && spot.area.y + spot.area.height <= panes.status.y + panes.status.height,
            "{}: hint spot {:?} outside status {:?}",
            ctx,
            spot,
            panes.status
        );
        for other in &drawn.hints[i + 1..] {
            prop_assert!(
                !spot.area.intersects(other.area),
                "{}: overlapping hint spots {:?} and {:?}",
                ctx,
                spot,
                other
            );
        }
        let non_blank = (spot.area.y..spot.area.y + spot.area.height).any(|y| {
            (spot.area.x..spot.area.x + spot.area.width).any(|x| !buf[(x, y)].symbol().trim().is_empty())
        });
        prop_assert!(non_blank, "{}: blank hint spot {:?}", ctx, spot);
    }

    // 9. Minimum track row visibility when optional panes are shown.
    if (panes.files.is_some() || panes.editor.is_some() || panes.log.is_some())
        && height >= 2 + frame_info.layout.tracks_header.height() + 1 + panes.status.height
    {
        prop_assert!(
            frame_info.track_rows >= 1,
            "{}: track_rows={} while optional panes shown at {}x{}",
            ctx,
            frame_info.track_rows,
            width,
            height
        );
    }

    // 10. Status bar destination '→' check when visible (not covered by modal), height>=2, width>=20, idle.
    if !app.mode().covers_the_panes()
        && panes.status.height >= 2
        && panes.status.width >= 20
        && !app.state.muxing
        && !app.encode_progress().running()
        && (app.facts().destination().is_some_and(|d| !d.is_empty()) || app.focus() == Focus::Destination)
    {
        let y = panes.status.y + panes.status.height - 1;
        let bottom: String = (panes.status.x..panes.status.x + panes.status.width)
            .map(|x| buf[(x, y)].symbol())
            .collect();
        prop_assert!(
            bottom.contains('→'),
            "{}: 2-row status bar dropped destination arrow: {:?}",
            ctx,
            bottom
        );
    }

    // 11. Inline Language caret '▏' when Choosing + cursor visible + clipped Language rect non-empty.
    if let Mode::Choosing(_) = app.mode()
        && let Some(tracks) = &drawn.panes.tracks
    {
        let body = tracks.pane.body;
        let vis = tracks.pane.visible_rows();
        let rel = app.tracks.cursor().checked_sub(tracks.pane.offset);
        let lang_span = tracks
            .columns
            .iter()
            .find(|&&(x, w, col)| col == Column::Language && w >= 2 && x < body.x + body.width)
            .and_then(|&(x, w, _)| {
                let start = x.max(body.x);
                let end = (x + w).min(body.x + body.width);
                (end > start).then_some((start, end - start))
            });
        if let (Some(rel_row), Some((lx, lw))) = (rel, lang_span)
            && rel_row < vis
        {
            let cy = body.y + tracks.pane.header + rel_row as u16;
            if cy < body.y + body.height {
                let slice: String = (lx..lx + lw).map(|x| buf[(x, cy)].symbol()).collect();
                prop_assert!(
                    slice.contains('▏'),
                    "{}: Mode::Choosing missing caret in Language cell: {:?}",
                    ctx,
                    slice
                );
            }
        }
    }

    // 12. Entering(Name | Property) caret visibility across Dark/Light/Plain.
    if let Mode::Entering(prompt) = app.mode() {
        let field_rect = match prompt.what() {
            Editing::Name => drawn.panes.tracks.as_ref().and_then(|tracks| {
                let body = tracks.pane.body;
                let rel = app.tracks.cursor().checked_sub(tracks.pane.offset)?;
                if rel >= tracks.pane.visible_rows() {
                    return None;
                }
                let cy = body.y + tracks.pane.header + rel as u16;
                tracks
                    .columns
                    .iter()
                    .find(|&&(_, _, col)| col == Column::Name)
                    .and_then(|&(cx, cw, _)| {
                        let start = cx.max(body.x);
                        let end = (cx + cw).min(body.x + body.width);
                        (end > start && cy < body.y + body.height)
                            .then(|| ratatui::layout::Rect::new(start, cy, end - start, 1))
                    })
            }),
            Editing::Property => drawn.panes.editor.and_then(|ed| {
                let rel = app.property_cursor().checked_sub(ed.offset)?;
                if rel >= ed.visible_rows() || ed.body.width == 0 {
                    return None;
                }
                let cy = ed.body.y + rel as u16;
                let label_w = ed.body.width.min(18);
                let val_x = ed.body.x + label_w;
                let val_w = ed.body.width.saturating_sub(label_w);
                (val_w > 0 && cy < ed.body.y + ed.body.height)
                    .then(|| ratatui::layout::Rect::new(val_x, cy, val_w, 1))
            }),
        };
        if let Some(fr) = field_rect
            && fr.width >= 1
        {
            let styles: Vec<_> = (fr.x..fr.x + fr.width)
                .map(|x| {
                    let c = &buf[(x, fr.y)];
                    (c.fg, c.bg, c.modifier)
                })
                .collect();
            let has_rev = styles.iter().any(|s| s.2.contains(Modifier::REVERSED));
            prop_assert!(has_rev, "{}: Entering caret lost REVERSED in {:?}", ctx, fr);
            if fr.width >= 3 {
                let all_same = styles.windows(2).all(|w| w[0] == w[1]);
                prop_assert!(!all_same, "{}: Entering caret indistinct across {:?}: {:?}", ctx, fr, styles);
            }
        }
    }

    // 13. CoverArt modal: scan full frame for centered dialog; no orphan "Will rename" header; "Apply" renders at width >= 11.
    if let Mode::CoverArt(editor) = app.mode()
        && editor.picker.is_none()
        && width >= 11
        && height >= 6
    {
        let lines: Vec<String> = (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect();
        if let Some(pos) = lines.iter().position(|l| l.contains("Will rename")) {
            prop_assert!(
                pos + 1 < lines.len() && lines[pos + 1].contains('→'),
                "{}: orphan CoverArt 'Will rename' header without rename row: {:?}",
                ctx,
                lines
            );
        }
        if editor.dialog.at_apply() {
            prop_assert!(
                lines.iter().any(|l| l.contains("Apply")),
                "{}: CoverArt 'Apply' missing when focused on Apply at {}x{}: {:?}",
                ctx,
                width,
                height,
                lines
            );
        }
    }

    // 14. Scrollbar sanity.
    for bar in &drawn.bars {
        prop_assert!(
            bar.area.x < width
                && bar.area.y + bar.area.height <= height
                && bar.rows > 0
                && bar.total > bar.rows,
            "{}: invalid scrollbar {:?} at {}x{}",
            ctx,
            bar,
            width,
            height
        );
    }

    // 15. Wide-grapheme trailing placeholder cells must remain " ".
    for y in 0..height {
        for x in 0..width {
            let sym = buf[(x, y)].symbol();
            if sym.width() == 2 && x + 1 < width {
                prop_assert_eq!(
                    buf[(x + 1, y)].symbol(),
                    " ",
                    "{}: corrupt trailing cell after wide {:?} at ({},{})",
                    ctx,
                    sym,
                    x,
                    y
                );
            }
        }
    }

    // 16. Keyboard (non-Release) and MouseUp must leave drag state cleared.
    if matches!(
        last_event,
        Some(Event::Key(KeyEvent { kind, .. })) if *kind != KeyEventKind::Release
    ) || matches!(
        last_event,
        Some(Event::Mouse(MouseEvent { kind: MouseEventKind::Up(_), .. }))
    ) {
        prop_assert!(
            !stage.pointer.is_dragging() && stage.reordering.is_none(),
            "{}: stale drag/reordering left active after {:?}",
            ctx,
            last_event
        );
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Input event generator + targeted drawn hit resolution
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum FuzzStep {
    Resize(u16, u16),
    Key(KeyCode, KeyModifiers, KeyEventKind),
    RandomMouse(MouseEventKind, u16, u16),
    HitConfirm { border: bool, idx: usize },
    HitPathBox { kind: u8, idx: usize },
    HitHint(usize),
    HitBar(u8, usize),
    HitPaneRow { border: bool, pane: u8, row: usize },
    SurfaceFlow(u8),
    StepTick,
    InjectAsync(u8),
}

fn any_key() -> impl Strategy<Value = (KeyCode, KeyModifiers, KeyEventKind)> {
    let code = prop_oneof![
        Just(KeyCode::Up),
        Just(KeyCode::Down),
        Just(KeyCode::Left),
        Just(KeyCode::Right),
        Just(KeyCode::PageUp),
        Just(KeyCode::PageDown),
        Just(KeyCode::Home),
        Just(KeyCode::End),
        Just(KeyCode::Tab),
        Just(KeyCode::BackTab),
        Just(KeyCode::Enter),
        Just(KeyCode::Esc),
        Just(KeyCode::Backspace),
        Just(KeyCode::Delete),
        Just(KeyCode::Char(' ')),
        Just(KeyCode::Char('<')),
        Just(KeyCode::Char('>')),
        Just(KeyCode::Char('t')),
        Just(KeyCode::Char('f')),
        Just(KeyCode::Char('u')),
        Just(KeyCode::Char('U')),
        Just(KeyCode::Char('a')),
        Just(KeyCode::Char('e')),
        Just(KeyCode::Char('r')),
        Just(KeyCode::Char('c')),
        Just(KeyCode::Char('d')),
        Just(KeyCode::Char('m')),
        Just(KeyCode::Char('o')),
        Just(KeyCode::Char('s')),
        Just(KeyCode::Char('p')),
        Just(KeyCode::Char('x')),
        Just(KeyCode::Char('?')),
        Just(KeyCode::Char('l')),
        Just(KeyCode::Char('y')),
        Just(KeyCode::Char('n')),
        Just(KeyCode::Char('é')),
        Just(KeyCode::Char('日')),
        Just(KeyCode::Char('\u{0301}')),
    ];
    let mods = prop_oneof![
        18 => Just(KeyModifiers::NONE),
        2 => Just(KeyModifiers::CONTROL),
        2 => Just(KeyModifiers::SHIFT),
        1 => Just(KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        1 => Just(KeyModifiers::ALT),
        1 => Just(KeyModifiers::SUPER),
    ];
    let kind = prop_oneof![
        8 => Just(KeyEventKind::Press),
        2 => Just(KeyEventKind::Repeat),
        1 => Just(KeyEventKind::Release),
    ];
    (code, mods, kind)
}

fn any_step() -> impl Strategy<Value = FuzzStep> {
    let mouse_kind = prop_oneof![
        3 => Just(MouseEventKind::Down(MouseButton::Left)),
        2 => Just(MouseEventKind::Drag(MouseButton::Left)),
        2 => Just(MouseEventKind::Up(MouseButton::Left)),
        1 => Just(MouseEventKind::ScrollUp),
        1 => Just(MouseEventKind::ScrollDown),
    ];
    prop_oneof![
        2 => prop_oneof![(4u16..28, 4u16..14), (28u16..150, 12u16..42)]
            .prop_map(|(w, h)| FuzzStep::Resize(w, h)),
        8 => any_key().prop_map(|(c, m, k)| FuzzStep::Key(c, m, k)),
        3 => (mouse_kind, 0u16..150, 0u16..42)
            .prop_map(|(k, x, y)| FuzzStep::RandomMouse(k, x, y)),
        2 => (any::<bool>(), 0usize..8).prop_map(|(border, idx)| FuzzStep::HitConfirm { border, idx }),
        3 => (0u8..3, 0usize..12).prop_map(|(kind, idx)| FuzzStep::HitPathBox { kind, idx }),
        2 => (0usize..12).prop_map(FuzzStep::HitHint),
        1 => (0u8..4, 0usize..4).prop_map(|(k, i)| FuzzStep::HitBar(k, i)),
        3 => (any::<bool>(), 0u8..3, 0usize..16)
            .prop_map(|(border, pane, row)| FuzzStep::HitPaneRow { border, pane, row }),
        4 => (0u8..9).prop_map(FuzzStep::SurfaceFlow),
        1 => Just(FuzzStep::StepTick),
        2 => (0u8..11).prop_map(FuzzStep::InjectAsync),
    ]
}

fn mouse_event(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn resolve_targeted_event(step: &FuzzStep, stage: &Stage, w: u16, h: u16) -> Option<Event> {
    let d = &stage.drawn;
    let m = |k, x, y| Some(mouse_event(k, x, y));
    match *step {
        FuzzStep::Resize(..)
        | FuzzStep::StepTick
        | FuzzStep::InjectAsync(..)
        | FuzzStep::SurfaceFlow(..) => None,
        FuzzStep::Key(code, modifiers, kind) => {
            Some(Event::Key(KeyEvent::new_with_kind(code, modifiers, kind)))
        }
        FuzzStep::RandomMouse(kind, rx, ry) => m(kind, rx % w.max(1), ry % h.max(1)),
        FuzzStep::HitConfirm { border, idx } => d.confirm.as_ref().and_then(|c| {
            if border && c.area.width >= 2 && c.area.height >= 2 {
                m(MouseEventKind::Down(MouseButton::Left), c.area.x, c.area.y + (idx as u16 % c.area.height))
            } else if !c.buttons.is_empty() {
                let r = c.buttons[idx % c.buttons.len()].0;
                m(MouseEventKind::Down(MouseButton::Left), r.x, r.y)
            } else {
                None
            }
        }),
        FuzzStep::HitPathBox { kind, idx } => d.path_box.as_ref().and_then(|pb| match kind {
            0 if !pb.rows.is_empty() => {
                let r = pb.rows[idx % pb.rows.len()].0;
                m(MouseEventKind::Down(MouseButton::Left), r.x, r.y)
            }
            1 if !pb.buttons.is_empty() => {
                let r = pb.buttons[idx % pb.buttons.len()].0;
                m(MouseEventKind::Down(MouseButton::Left), r.x, r.y)
            }
            _ if pb.area.width >= 2 && pb.area.height >= 2 => {
                let mk = if idx.is_multiple_of(2) {
                    MouseEventKind::ScrollDown
                } else {
                    MouseEventKind::Down(MouseButton::Left)
                };
                m(mk, pb.area.x, pb.area.y)
            }
            _ => None,
        }),
        FuzzStep::HitHint(idx) => {
            if d.hints.is_empty() {
                None
            } else {
                let spot = d.hints[idx % d.hints.len()];
                m(MouseEventKind::Down(MouseButton::Left), spot.area.x, spot.area.y)
            }
        }
        FuzzStep::HitBar(k, idx) => {
            if d.bars.is_empty() {
                None
            } else {
                let bar = d.bars[idx % d.bars.len()];
                let (mk, dy) = match k % 3 {
                    0 => (MouseEventKind::Down(MouseButton::Left), bar.rows as u16 / 3),
                    1 => (MouseEventKind::Drag(MouseButton::Left), (bar.rows as u16 * 2) / 3),
                    _ => (MouseEventKind::Up(MouseButton::Left), bar.rows as u16 / 2),
                };
                m(mk, bar.area.x, bar.area.y + dy.min(bar.area.height.saturating_sub(1)))
            }
        }
        FuzzStep::HitPaneRow { border, pane, row } => {
            let box_opt = match pane % 3 {
                0 => d.panes.tracks.as_ref().map(|t| (t.pane, Some(t.columns.as_slice()))),
                1 => d.panes.files.map(|f| (f, None)),
                _ => d.panes.editor.map(|e| (e, None)),
            };
            box_opt.and_then(|(pb, cols)| {
                if border && pb.area.width >= 2 {
                    return m(MouseEventKind::Down(MouseButton::Left), pb.area.x, pb.area.y);
                }
                if pb.body.width == 0 || pb.visible_rows() == 0 {
                    return None;
                }
                let ry = pb.body.y + pb.header + (row as u16 % pb.visible_rows() as u16);
                let rx = cols
                    .and_then(|cs| cs.get(row % cs.len().max(1)).map(|c| c.0.min(pb.body.x + pb.body.width - 1)))
                    .unwrap_or(pb.body.x);
                m(MouseEventKind::Down(MouseButton::Left), rx, ry)
            })
        }
    }
}

#[derive(Default)]
struct StubCoverage {
    cases: usize,
    steps: usize,
    choosing: usize,
    entering: usize,
    confirming: usize,
    opening: usize,
    saving_destination: usize,
    saving_save: usize,
    saving_extract: usize,
    encoding: usize,
    cover_art: usize,
    helping: usize,
    log_viewer: usize,
    plain_theme: usize,
    hint_clicks: usize,
    bar_drags: usize,
    async_encoded: usize,
    extract_started: usize,
    extract_finished: usize,
    ticks: usize,
}

fn render_fresh(stage: &mut Stage, width: u16, height: u16) -> Result<(FrameInfo, Buffer), String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    let info = stage.render(&mut terminal)?;
    Ok((info, terminal.backend().buffer().clone()))
}

#[test]
#[ignore = "slow TUI fuzzer; run via `just test-fuzz` or `cargo test -- --include-ignored`"]
fn tui_stage_stub_host_invariants() {
    let tmp = tempfile::tempdir().expect("stub fuzzer tempdir");
    let dir = tmp.path().to_path_buf();
    std::fs::create_dir_all(dir.join(".hidden_dir")).expect("create hidden dir");
    std::fs::write(dir.join("sample.mkv"), b"mkv").expect("write sample.mkv");
    std::fs::write(dir.join("other.wav"), b"wav").expect("write other.wav");
    std::fs::write(dir.join("project.mtxcfg"), "{}").expect("write project.mtxcfg");
    std::fs::write(dir.join(".hidden_dir/sub.mtxcfg"), "{}").expect("write sub.mtxcfg");
    std::fs::write(dir.join("cover.png"), b"png").expect("write cover.png");
    std::fs::write(dir.join("Cover.JPG"), b"jpg").expect("write Cover.JPG");

    let (config, seed) = common::fuzz_config(file!(), "tui_stage_stub_host_invariants", 120, 256);
    let cases = config.cases;
    let mut runner = TestRunner::new(config);
    let strategy = (
        0u8..4,
        0u8..3,
        0u8..3,
        12u16..140,
        6u16..38,
        proptest::collection::vec(any_step(), 15..=50),
    );

    let cov = std::cell::RefCell::new(StubCoverage::default());
    let start = Instant::now();
    let result = runner.run(&strategy, |(doc_kind, theme_kind, caps_kind, init_w, init_h, steps)| {
        let mut c = cov.borrow_mut();
        c.cases += 1;

        let doc = stub_doc_variant(doc_kind, &dir);
        let mut app = App::starting_from(
            state_from_doc(&doc),
            Some(dir.to_string_lossy().into_owned()),
        );
        app.learn_schema(test_schema());
        app.learn_encoders(default_encoders());
        app.learn_cover_art(true);
        app.learn_desktop(true);
        let (can_extract, can_sub) = match caps_kind % 3 {
            0 => (true, true),
            1 => (false, true),
            _ => (false, false),
        };
        app.learn_extract(can_extract);
        app.learn_extract_subtitle(can_sub);

        let theme = match theme_kind % 3 {
            0 => Theme::dark(),
            1 => Theme::light(),
            _ => {
                c.plain_theme += 1;
                Theme::plain()
            }
        };

        let mut stage = Stage::new(app, theme);
        let mut host = StubHost::new(dir.clone(), doc);
        let (mut width, mut height) = (init_w, init_h);

        let (info, buf) = render_fresh(&mut stage, width, height)
            .map_err(|e| TestCaseError::fail(format!("initial render failed: {e}")))?;
        assert_tui_invariants(&stage, &info, &buf, None, "initial")?;

        for (step_idx, step) in steps.into_iter().enumerate() {
            c.steps += 1;
            let ctx = format!("step {step_idx} ({step:?}) @ {width}x{height} theme={theme_kind}");
            let mut last_event = None;

            match &step {
                FuzzStep::Resize(w, h) => {
                    width = *w;
                    height = *h;
                    stage.step_event(Event::Resize(width, height), &mut host);
                }
                FuzzStep::StepTick => {
                    c.ticks += 1;
                    let _ = stage.step_tick(&mut host);
                }
                FuzzStep::SurfaceFlow(flow) => {
                    let press_key = |kc: KeyCode,
                                     stage: &mut Stage,
                                     host: &mut StubHost,
                                     last_event: &mut Option<Event>|
                     -> Result<(), TestCaseError> {
                        let ev = Event::Key(KeyEvent::new(kc, KeyModifiers::NONE));
                        *last_event = Some(ev.clone());
                        stage.step_event(ev, host);
                        let (info, buf) = render_fresh(stage, width, height)
                            .map_err(|e| TestCaseError::fail(format!("{ctx}: flow render failed: {e}")))?;
                        assert_tui_invariants(stage, &info, &buf, last_event.as_ref(), &ctx)
                    };
                    let move_to_row = |target: usize,
                                       stage: &mut Stage,
                                       host: &mut StubHost,
                                       last_event: &mut Option<Event>|
                     -> Result<(), TestCaseError> {
                        let limit = stage.app.rows().len() + 2;
                        for _ in 0..limit {
                            let cur = stage.app.tracks.cursor();
                            if cur == target {
                                break;
                            }
                            let kc = if cur < target { KeyCode::Down } else { KeyCode::Up };
                            press_key(kc, stage, host, last_event)?;
                        }
                        Ok(())
                    };
                    let move_to_cell = |target: Column,
                                        stage: &mut Stage,
                                        host: &mut StubHost,
                                        last_event: &mut Option<Event>|
                     -> Result<(), TestCaseError> {
                        let rank = |col: Option<Column>| match col {
                            Some(Column::Copy) => 0,
                            Some(Column::Language) => 1,
                            Some(Column::Default) => 2,
                            Some(Column::Forced) => 3,
                            Some(Column::Enabled) => 4,
                            Some(Column::Name) => 5,
                            _ => 0,
                        };
                        for _ in 0..10 {
                            if stage.app.focus() != Focus::Tracks {
                                press_key(KeyCode::Char('t'), stage, host, last_event)?;
                                continue;
                            }
                            if stage.app.cell().map(|c| c.column()) == Some(target) {
                                break;
                            }
                            let kc = if rank(stage.app.cell().map(|c| c.column())) < rank(Some(target)) {
                                KeyCode::Right
                            } else {
                                KeyCode::Left
                            };
                            press_key(kc, stage, host, last_event)?;
                        }
                        Ok(())
                    };

                    for _ in 0..3 {
                        if matches!(stage.app.mode(), Mode::Browsing) {
                            break;
                        }
                        press_key(KeyCode::Esc, &mut stage, &mut host, &mut last_event)?;
                    }
                    if !matches!(stage.app.mode(), Mode::Browsing) {
                        continue;
                    }

                    match flow % 9 {
                        0 => {
                            // Mode::Choosing
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            if let Some(target) = stage.app.rows().iter().position(|r| {
                                matches!(r, Row::Stream(i) if stage.app.state.track(*i).is_some_and(|t| {
                                    t.is_stream()
                                        && !t.stream().is_some_and(|s| s.appended())
                                        && t.kind != "buttons"
                                }))
                            }) {
                                move_to_row(target, &mut stage, &mut host, &mut last_event)?;
                                move_to_cell(Column::Language, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Enter, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Char('e'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        1 => {
                            // Mode::Entering(Name)
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            if let Some(target) = stage.app.rows().iter().position(|r| {
                                matches!(r, Row::Stream(i) if stage.app.state.track(*i).is_some_and(|t| {
                                    t.is_stream()
                                        && !t.stream().is_some_and(|s| s.appended())
                                        && t.kind != "buttons"
                                }))
                            }) {
                                move_to_row(target, &mut stage, &mut host, &mut last_event)?;
                                move_to_cell(Column::Name, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Enter, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Char('A'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        2 => {
                            // Mode::Entering(Property)
                            press_key(KeyCode::Char('p'), &mut stage, &mut host, &mut last_event)?;
                            if stage.app.focus() == Focus::Properties {
                                press_key(KeyCode::Enter, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Char('1'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        3 => {
                            // Mode::Confirming (via excluded track -> incomplete mux or overwrite)
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            if stage.app.facts().can_mux() {
                                let all_copied = stage.app.state.tracks.iter().all(|t| t.copy);
                                if all_copied && stage.app.state.tracks.len() >= 2 {
                                    press_key(KeyCode::Char(' '), &mut stage, &mut host, &mut last_event)?;
                                }
                                press_key(KeyCode::Char('m'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        4 => {
                            // Mode::Encoding
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            if let Some(target) = stage.app.rows().iter().position(|r| {
                                matches!(r, Row::Stream(i) if stage.app.state.track(*i).is_some_and(|t| {
                                    t.kind == "audio"
                                        && t.stream().is_some_and(|s| !s.appended())
                                        && !stage.app.state.tracks.iter().any(|o| {
                                            o.stream().and_then(|s| s.appended_to()) == Some(t.id.as_str())
                                        })
                                }))
                            }) {
                                move_to_row(target, &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Char('r'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        5 => {
                            // Mode::CoverArt
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            if let Some(target) = stage.app.rows().iter().position(|r| {
                                matches!(r, Row::Stream(i) if stage.app.state.track(*i).is_some_and(mkvtui::model::Track::is_cover_image))
                            }) {
                                move_to_row(target, &mut stage, &mut host, &mut last_event)?;
                                if stage.app.current_track().is_some_and(|t| !t.copy) {
                                    press_key(KeyCode::Char(' '), &mut stage, &mut host, &mut last_event)?;
                                }
                                press_key(KeyCode::Char('c'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                        6 => {
                            // Log::Viewer
                            if stage.app.messages().is_empty() {
                                host.pending_async.push_back(StubAsync::MuxFinishedFailed);
                                let _ = stage.step_tick(&mut host);
                            }
                            press_key(KeyCode::Char('l'), &mut stage, &mut host, &mut last_event)?;
                            press_key(KeyCode::Up, &mut stage, &mut host, &mut last_event)?;
                            press_key(KeyCode::Down, &mut stage, &mut host, &mut last_event)?;
                        }
                        7 => {
                            // Mode::Saving(Extract) via `e` -> optional Enter to run extraction
                            press_key(KeyCode::Char('t'), &mut stage, &mut host, &mut last_event)?;
                            let rows_len = stage.app.rows().len();
                            for row_idx in 0..rows_len {
                                move_to_row(row_idx, &mut stage, &mut host, &mut last_event)?;
                                if stage.app.extractable().is_some() {
                                    press_key(KeyCode::Char('e'), &mut stage, &mut host, &mut last_event)?;
                                    if matches!(stage.app.mode(), Mode::Saving(s) if s.is_extract()) {
                                        c.saving_extract += 1;
                                        if c.steps.is_multiple_of(2) {
                                            press_key(KeyCode::Enter, &mut stage, &mut host, &mut last_event)?;
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                        _ => {
                            // Mode::Saving(Destination via `d` + `Enter`, or Save via `s`)
                            if c.saving_destination <= c.saving_save {
                                press_key(KeyCode::Char('d'), &mut stage, &mut host, &mut last_event)?;
                                press_key(KeyCode::Enter, &mut stage, &mut host, &mut last_event)?;
                            } else {
                                press_key(KeyCode::Char('s'), &mut stage, &mut host, &mut last_event)?;
                            }
                        }
                    }
                }
                FuzzStep::InjectAsync(code) => {
                    let item = match code % 11 {
                        0..=1 => StubAsync::AdoptVariant(code.wrapping_add(1)),
                        2 => StubAsync::EncodeProgress(Some(75)),
                        3 => {
                            c.async_encoded += 1;
                            StubAsync::EncodeFinishOk
                        }
                        4 => StubAsync::EncodeFinishFailed,
                        5 => StubAsync::MuxProgress(88),
                        6 => StubAsync::MuxFinishedOk,
                        7 => StubAsync::MuxFinishedFailed,
                        8 => StubAsync::ExtractProgress(Some(60)),
                        9 => {
                            c.extract_finished += 1;
                            StubAsync::ExtractFinishedOk
                        }
                        _ => {
                            c.extract_finished += 1;
                            StubAsync::ExtractFinishedFailed
                        }
                    };
                    host.pending_async.push_back(item);
                    let _ = stage.step_tick(&mut host);
                }
                other => {
                    if matches!(other, FuzzStep::HitHint(_)) && !stage.drawn.hints.is_empty() {
                        c.hint_clicks += 1;
                    }
                    if matches!(other, FuzzStep::HitBar(..)) && !stage.drawn.bars.is_empty() {
                        c.bar_drags += 1;
                    }
                    if let Some(ev) = resolve_targeted_event(other, &stage, width, height) {
                        last_event = Some(ev.clone());
                        stage.step_event(ev, &mut host);
                    }
                }
            }

            let (info, buf) = render_fresh(&mut stage, width, height)
                .map_err(|e| TestCaseError::fail(format!("{ctx}: render failed: {e}")))?;

            match stage.app.mode() {
                Mode::Choosing(_) => c.choosing += 1,
                Mode::Entering(_) => c.entering += 1,
                Mode::Confirming(_) => c.confirming += 1,
                Mode::Opening(_) => c.opening += 1,
                Mode::Saving(saving) => {
                    if saving.is_destination() {
                        c.saving_destination += 1;
                    } else if saving.is_extract() {
                        c.saving_extract += 1;
                    } else {
                        c.saving_save += 1;
                    }
                }
                Mode::Encoding(_) => c.encoding += 1,
                Mode::CoverArt(_) => c.cover_art += 1,
                Mode::Help(_) => c.helping += 1,
                Mode::Browsing => {}
            }
            if matches!(stage.app.activity(), app::Activity::Extracting) {
                c.extract_started += 1;
            }
            if matches!(stage.app.log(), app::Log::Viewer { .. }) {
                c.log_viewer += 1;
            }

            assert_tui_invariants(
                &stage,
                &info,
                &buf,
                last_event.as_ref(),
                &ctx,
            )?;
        }

        Ok(())
    });

    let c = cov.into_inner();
    eprintln!(
        "tui_fuzzer(stub): cases={} seed={} elapsed={:.2}s steps={} \
         modes(choose={}, enter={}, confirm={}, open={}, save_dest={}, save_cfg={}, save_ext={}, encode={}, cover={}, help={}, log={}) \
         events(plain={}, hints={}, bars={}, async_enc={}, ext_run={}, ext_fin={}, ticks={})",
        c.cases,
        seed,
        start.elapsed().as_secs_f64(),
        c.steps,
        c.choosing,
        c.entering,
        c.confirming,
        c.opening,
        c.saving_destination,
        c.saving_save,
        c.saving_extract,
        c.encoding,
        c.cover_art,
        c.helping,
        c.log_viewer,
        c.plain_theme,
        c.hint_clicks,
        c.bar_drags,
        c.async_encoded,
        c.extract_started,
        c.extract_finished,
        c.ticks,
    );

    if let Err(err) = result {
        panic!(
            "tui_stage_stub_host_invariants failed (reproduce with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}):\n{err}"
        );
    }

    if cases >= 16 {
        assert!(c.saving_destination > 0, "expected Mode::Saving(Destination) coverage");
        assert!(c.saving_save > 0, "expected Mode::Saving(Save) coverage");
        assert!(c.saving_extract > 0, "expected Mode::Saving(Extract) coverage");
        assert!(c.extract_started > 0, "expected active extraction coverage");
        assert!(c.extract_finished > 0, "expected finished extraction coverage");
    }

    if cases >= 24 {
        assert!(c.choosing > 0, "expected Choosing coverage");
        assert!(c.entering > 0, "expected Entering coverage");
        assert!(c.confirming > 0, "expected Confirming coverage");
        assert!(c.opening > 0, "expected Opening coverage");
        assert!(c.encoding > 0, "expected Encoding coverage");
        assert!(c.cover_art > 0, "expected CoverArt coverage");
        assert!(c.helping > 0, "expected Help coverage");
        assert!(c.log_viewer > 0, "expected Log::Viewer coverage");
        assert!(c.plain_theme > 0, "expected Plain theme coverage");
        assert!(c.hint_clicks > 0, "expected hint_clicks coverage");
        assert!(c.ticks > 0, "expected StepTick coverage");
    }
}

// ---------------------------------------------------------------------------
// Tier 2: Warm live mkvtoolnix-core Stage integration fuzzer
// ---------------------------------------------------------------------------

fn build_live_fixtures() -> Option<(tempfile::TempDir, Vec<String>)> {
    let mkvmerge = common::mkvmerge_binary()?;
    let dir = tempfile::tempdir().expect("live tui_fuzzer fixtures");

    let wav_for = |name: &str| {
        let p = dir.path().join(name);
        common::write_wav(&p, 4800);
        p
    };

    let c1 = wav_for("Clip.001.wav");
    let c2 = wav_for("Clip.002.wav");
    let srt = dir.path().join("Sub.ger.srt");
    common::write_srt(&srt);

    let video = common::repo_root().join("tests/corpus/fixtures/bitdepth-avc-8.h264");
    let va = wav_for("multi-audio.wav");
    let live_sub = dir.path().join("live_sub.srt");
    common::write_srt(&live_sub);
    let cover_png = dir.path().join("cover.png");
    std::fs::write(
        &cover_png,
        [
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08,
            0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d,
            0xb0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ],
    )
    .expect("write live cover.png");
    let chapters = dir.path().join("live_chapters.txt");
    std::fs::write(
        &chapters,
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Intro\n",
    )
    .expect("write live chapters");
    let mkv = dir.path().join("Multi.mkv");
    common::run_mkvmerge(
        &mkvmerge,
        &mkv,
        &[
            "--attachment-name",
            "cover.png",
            "--attach-file",
            cover_png.to_str().unwrap(),
            "--chapters",
            chapters.to_str().unwrap(),
            video.to_str().unwrap(),
            va.to_str().unwrap(),
            live_sub.to_str().unwrap(),
        ],
    );

    let paths = vec![
        mkv.to_string_lossy().into_owned(),
        c1.to_string_lossy().into_owned(),
        c2.to_string_lossy().into_owned(),
        srt.to_string_lossy().into_owned(),
    ];
    Some((dir, paths))
}

struct DragSpyHost<'a> {
    inner: CoreHost<'a>,
    move_dirs: Vec<bool>,
}

impl Host for DragSpyHost<'_> {
    fn apply(
        &mut self,
        application: &mut App,
        request: Request,
        reordering: &mut Option<wire::MoveCheckpoint>,
    ) {
        match &request {
            Request::MoveTracks { up, .. } | Request::MoveFiles { up, .. } => {
                self.move_dirs.push(*up);
            }
            _ => {}
        }
        self.inner.apply(application, request, reordering);
    }

    fn languages(&mut self, query: &str) -> Result<Vec<Language>, String> {
        self.inner.languages(query)
    }

    fn drain(&mut self, application: &mut App) -> bool {
        self.inner.drain(application)
    }
}

#[derive(Clone, Debug)]
enum LiveStep {
    Key(KeyCode, KeyModifiers),
    HintClick(usize),
    PaneClick(u8, usize),
    MonotonicDrag { pane: u8, start_row: usize, down: bool, span: usize },
    Resize(u16, u16),
}

fn live_step_strategy() -> impl Strategy<Value = LiveStep> {
    let key = prop_oneof![
        Just((KeyCode::Up, KeyModifiers::NONE)),
        Just((KeyCode::Down, KeyModifiers::NONE)),
        Just((KeyCode::Left, KeyModifiers::NONE)),
        Just((KeyCode::Right, KeyModifiers::NONE)),
        Just((KeyCode::Tab, KeyModifiers::NONE)),
        Just((KeyCode::Char(' '), KeyModifiers::NONE)),
        Just((KeyCode::Char('e'), KeyModifiers::NONE)),
        Just((KeyCode::Char('r'), KeyModifiers::NONE)),
        Just((KeyCode::Char('x'), KeyModifiers::NONE)),
        Just((KeyCode::Char('s'), KeyModifiers::NONE)),
        Just((KeyCode::Char('d'), KeyModifiers::NONE)),
        Just((KeyCode::Enter, KeyModifiers::NONE)),
        Just((KeyCode::Esc, KeyModifiers::NONE)),
        Just((KeyCode::Char('u'), KeyModifiers::NONE)),
        Just((KeyCode::Char('U'), KeyModifiers::SHIFT)),
        Just((KeyCode::Char('u'), KeyModifiers::CONTROL)),
        Just((KeyCode::Char('c'), KeyModifiers::NONE)),
        Just((KeyCode::Char('p'), KeyModifiers::CONTROL)),
        Just((KeyCode::Char('n'), KeyModifiers::CONTROL)),
    ];
    prop_oneof![
        6 => key.prop_map(|(c, m)| LiveStep::Key(c, m)),
        2 => (0usize..8).prop_map(LiveStep::HintClick),
        2 => (0u8..3, 0usize..8).prop_map(|(p, r)| LiveStep::PaneClick(p, r)),
        2 => (0u8..2, 0usize..4, any::<bool>(), 1usize..=4).prop_map(|(pane, start_row, down, span)| {
            LiveStep::MonotonicDrag { pane, start_row, down, span }
        }),
        1 => (70u16..130, 18u16..36).prop_map(|(w, h)| LiveStep::Resize(w, h)),
    ]
}

#[test]
#[ignore = "slow TUI fuzzer; run via `just test-fuzz` or `cargo test -- --include-ignored`"]
fn tui_stage_live_core_invariants() {
    let Some((_fixture_dir, fixtures)) = build_live_fixtures() else {
        return;
    };
    let scratch = tempfile::tempdir().expect("live scratch");
    let Some(mut client) = common::connect_core(scratch.path()) else {
        return;
    };

    let schema = client
        .ask(wire::TrackSchema {})
        .map(|s| s.properties)
        .unwrap_or_default();
    let media_exts = session::media_extensions(&mut client);

    let (config, seed) = common::fuzz_config(file!(), "tui_stage_live_core_invariants", 24, 128);
    let cases = config.cases;
    let mut runner = TestRunner::new(config);
    let strategy = (
        0u8..2,
        proptest::collection::vec(live_step_strategy(), 6..=18),
    );

    let client_cell = std::cell::RefCell::new(client);
    let mut encoder: Option<Client> = None;
    let enc_cell = std::cell::RefCell::new(&mut encoder);
    let total_steps = std::cell::Cell::new(0usize);
    let total_drags = std::cell::Cell::new(0usize);
    let start = Instant::now();

    let result = runner.run(&strategy, |(variant, steps)| {
        let mut c_ref = client_cell.borrow_mut();
        let mut e_ref = enc_cell.borrow_mut();
        if c_ref.is_disconnected() {
            *c_ref = common::connect_core(scratch.path()).expect("respawn mkvtoolnix-core");
        }
        // Ensure any background mux triggered in an earlier case is aborted & drained before merge.new
        // (under ASan/TSan, mkvmerge + 200ms stop poll + teardown easily exceeds 400ms).
        let mut aborted = false;
        let mut drained = false;
        for _ in 0..1200 {
            let st = c_ref.ask(wire::WholeState {}).map_err(|e| {
                TestCaseError::fail(common::format_client_error(
                    "merge.state before new failed",
                    &mut c_ref,
                    &e,
                ))
            })?;
            if !st.muxing {
                drained = true;
                break;
            }
            if !aborted {
                let _ = c_ref.ask(wire::Abort {});
                aborted = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            let _ = c_ref.take_notifications();
        }
        prop_assert!(drained, "background mux did not drain after merge.abort within 12s");
        let paths: Vec<String> = if variant == 0 {
            fixtures.clone()
        } else {
            vec![fixtures[0].clone(), fixtures[3].clone()]
        };
        let state = c_ref
            .ask(wire::NewConfig { paths })
            .map_err(|e| {
                TestCaseError::fail(common::format_client_error(
                    "merge.new failed",
                    &mut c_ref,
                    &e,
                ))
            })?
            .state;

        let mut app = App::starting_from(state, Some(scratch.path().to_string_lossy().into_owned()));
        app.learn_schema(schema.clone());
        app.knows_media(media_exts.clone());
        app.learn_cover_art(true);
        app.learn_encoders(default_encoders());
        app.learn_extract(true);
        app.learn_extract_subtitle(true);

        let mut stage = Stage::new(app, Theme::dark());
        let (mut w, mut h) = (100u16, 28u16);
        let (info, buf) = render_fresh(&mut stage, w, h)
            .map_err(|e| TestCaseError::fail(format!("live initial render failed: {e}")))?;
        assert_tui_invariants(&stage, &info, &buf, None, "live initial")?;

        let mut host = DragSpyHost {
            inner: CoreHost {
                client: &mut c_ref,
                encoder: *e_ref,
            },
            move_dirs: Vec::new(),
        };

        for (step_idx, step) in steps.into_iter().enumerate() {
            total_steps.set(total_steps.get() + 1);
            let ctx = format!("live step {step_idx} ({step:?})");
            let mut last_event = None;

            match step {
                LiveStep::Resize(nw, nh) => {
                    w = nw;
                    h = nh;
                    stage.step_event(Event::Resize(w, h), &mut host);
                }
                LiveStep::Key(code, modifiers) => {
                    let ev = Event::Key(KeyEvent::new(code, modifiers));
                    last_event = Some(ev.clone());
                    stage.step_event(ev, &mut host);
                }
                LiveStep::HintClick(idx) => {
                    if !stage.drawn.hints.is_empty() {
                        let s = stage.drawn.hints[idx % stage.drawn.hints.len()];
                        let ev = mouse_event(MouseEventKind::Down(MouseButton::Left), s.area.x, s.area.y);
                        last_event = Some(ev.clone());
                        stage.step_event(ev, &mut host);
                    }
                }
                LiveStep::PaneClick(p, r) => {
                    let targeted = FuzzStep::HitPaneRow {
                        border: false,
                        pane: p,
                        row: r,
                    };
                    if let Some(ev) = resolve_targeted_event(&targeted, &stage, w, h) {
                        last_event = Some(ev.clone());
                        stage.step_event(ev, &mut host);
                    }
                }
                LiveStep::MonotonicDrag {
                    pane,
                    start_row,
                    down,
                    span,
                } => {
                    if stage.app.mode().owns_the_keyboard() {
                        continue;
                    }
                    let pb = match pane % 2 {
                        0 => stage.drawn.panes.tracks.as_ref().map(|t| t.pane),
                        _ => stage.drawn.panes.files,
                    };
                    if let Some(pb) = pb
                        && pb.visible_rows() >= 2
                        && pb.body.width > 0
                    {
                        total_drags.set(total_drags.get() + 1);
                        host.move_dirs.clear();
                        let vis = pb.visible_rows();
                        let y0 = pb.body.y + pb.header + (start_row % vis) as u16;
                        let x = pb.body.x;
                        stage.step_event(
                            mouse_event(MouseEventKind::Down(MouseButton::Left), x, y0),
                            &mut host,
                        );
                        let _ = render_fresh(&mut stage, w, h);
                        for d in 1..=span as u16 {
                            let y = if down {
                                (y0 + d).min(pb.body.y + pb.header + vis as u16 - 1)
                            } else {
                                y0.saturating_sub(d).max(pb.body.y + pb.header)
                            };
                            stage.step_event(
                                mouse_event(MouseEventKind::Drag(MouseButton::Left), x, y),
                                &mut host,
                            );
                            let _ = render_fresh(&mut stage, w, h);
                        }
                        let ev_up = mouse_event(MouseEventKind::Up(MouseButton::Left), x, y0);
                        last_event = Some(ev_up.clone());
                        stage.step_event(ev_up, &mut host);

                        let expected_up = !down;
                        prop_assert!(
                            host.move_dirs.iter().all(|&up| up == expected_up),
                            "{}: drag oscillation! monotonic down={} emitted move_dirs={:?}",
                            ctx,
                            down,
                            host.move_dirs
                        );
                    }
                }
            }

            if host.inner.client.is_disconnected() {
                return Err(TestCaseError::fail(common::format_client_error(
                    &format!("{ctx}: mkvtoolnix-core crashed/disconnected"),
                    host.inner.client,
                    &CallError::Disconnected("child exited".into()),
                )));
            }

            let (info, buf) = render_fresh(&mut stage, w, h)
                .map_err(|e| TestCaseError::fail(format!("{ctx}: render failed: {e}")))?;
            assert_tui_invariants(
                &stage,
                &info,
                &buf,
                last_event.as_ref(),
                &ctx,
            )?;
        }

        let valid = host
            .inner
            .client
            .call("merge.validate", json!({}))
            .map_err(|e| {
                TestCaseError::fail(common::format_client_error(
                    "merge.validate failed",
                    host.inner.client,
                    &e,
                ))
            })?;
        prop_assert_eq!(valid["ok"].as_bool(), Some(true), "live session left invalid structure: {}", valid);

        Ok(())
    });

    client_cell.into_inner().shutdown();

    eprintln!(
        "tui_fuzzer(live_core): cases={} seed={} elapsed={:.2}s steps={} monotonic_drags={}",
        cases,
        seed,
        start.elapsed().as_secs_f64(),
        total_steps.get(),
        total_drags.get(),
    );

    if let Err(err) = result {
        panic!(
            "tui_stage_live_core_invariants failed (reproduce with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}):\n{err}"
        );
    }
}

#[test]
fn tui_fuzzer_deterministic_saving_and_extract_purposes() {
    use mkvtui::app::{Action, Activity};

    let tmp = tempfile::tempdir().expect("deterministic saving tempdir");
    let dir = tmp.path().to_path_buf();
    let doc = rich_json_doc(&dir);

    let make_stage = |can_extract: bool, can_sub: bool| {
        let mut app = App::starting_from(
            state_from_doc(&doc),
            Some(dir.to_string_lossy().into_owned()),
        );
        app.learn_schema(test_schema());
        app.learn_encoders(default_encoders());
        app.learn_cover_art(true);
        app.learn_desktop(true);
        app.learn_extract(can_extract);
        app.learn_extract_subtitle(can_sub);
        let stage = Stage::new(app, Theme::dark());
        let host = StubHost::new(dir.clone(), doc.clone());
        (stage, host)
    };

    let move_to_track_id = |target_id: &str, stage: &mut Stage, host: &mut StubHost| {
        if let Some(req) = stage.app.act(Action::Focus(mkvtui::app::Pane::Tracks)) {
            host.apply(&mut stage.app, req, &mut stage.reordering);
        }
        let target_row = stage
            .app
            .rows()
            .iter()
            .position(|r| {
                r.track()
                    .and_then(|i| stage.app.state.track(i))
                    .is_some_and(|t| t.id == target_id)
            })
            .expect("target row present");
        for _ in 0..(stage.app.rows().len() + 2) {
            let cur = stage.app.tracks.cursor();
            if cur == target_row {
                break;
            }
            let dir_mv = if cur < target_row {
                app::Direction::Down
            } else {
                app::Direction::Up
            };
            if let Some(req) = stage.app.act(Action::MoveCursor(dir_mv)) {
                host.apply(&mut stage.app, req, &mut stage.reordering);
            }
        }
        assert_eq!(stage.app.tracks.cursor(), target_row);
    };

    // 1. General extract + subtitle enabled: Destination ('d'), Save ('s'), and Extract ('x')
    //    on subtitle (t5), attachment (t9), and chapters (t7) open their respective Saving dialogs.
    {
        let (mut stage, mut host) = make_stage(true, true);
        let mut terminal = Terminal::new(TestBackend::new(100, 28)).expect("backend");

        assert!(stage.app.act(Action::EditDestination).is_none());
        match stage.app.mode() {
            Mode::Saving(s) => assert!(s.is_destination() && !s.is_extract()),
            other => panic!("expected Destination saving dialog, got {:?}", std::mem::discriminant(other)),
        }
        stage.step_event(Event::Key(KeyEvent::from(KeyCode::Esc)), &mut host);
        assert!(matches!(stage.app.mode(), Mode::Browsing));

        assert!(stage.app.act(Action::Save).is_none());
        match stage.app.mode() {
            Mode::Saving(s) => assert!(!s.is_destination() && !s.is_extract()),
            other => panic!("expected Save config dialog, got {:?}", std::mem::discriminant(other)),
        }
        stage.step_event(Event::Key(KeyEvent::from(KeyCode::Esc)), &mut host);
        assert!(matches!(stage.app.mode(), Mode::Browsing));

        for (track_id, expect_extract_and_add) in [("t5", true), ("t7", true), ("t9", false)] {
            move_to_track_id(track_id, &mut stage, &mut host);
            assert!(stage.app.act(Action::Extract).is_none());
            match stage.app.mode() {
                Mode::Saving(s) => {
                    assert!(s.is_extract(), "expected extract mode on {track_id}");
                    assert!(!s.is_destination());
                    assert_eq!(s.has_extract_and_add(), expect_extract_and_add);
                }
                other => panic!("expected Extract saving dialog on {track_id}, got {:?}", std::mem::discriminant(other)),
            }
            // Confirming starts async extraction; progress & finish return to Idle cleanly.
            stage.step_event(Event::Key(KeyEvent::from(KeyCode::Enter)), &mut host);
            assert_eq!(stage.app.activity(), Activity::Extracting);
            stage.step_tick(&mut host);
            assert_eq!(stage.app.activity(), Activity::Idle);
            stage.render(&mut terminal).expect("render after extract");
        }

        // Abort while extracting clears active extraction cleanly.
        move_to_track_id("t5", &mut stage, &mut host);
        assert!(stage.app.act(Action::Extract).is_none());
        stage.step_event(Event::Key(KeyEvent::from(KeyCode::Enter)), &mut host);
        assert_eq!(stage.app.activity(), Activity::Extracting);
        if let Some(req) = stage.app.act(Action::Extract) {
            assert!(matches!(req, Request::AbortExtract));
            host.apply(&mut stage.app, req, &mut stage.reordering);
        } else {
            panic!("Action::Extract while Extracting must emit Request::AbortExtract");
        }
        assert_eq!(stage.app.activity(), Activity::Idle);
    }

    // 2. Subtitle-only capability: subtitle (t5) opens Saving(Extract); attachment (t9) and
    //    chapters (t7) refuse without entering Saving.
    {
        let (mut stage, mut host) = make_stage(false, true);
        move_to_track_id("t5", &mut stage, &mut host);
        assert!(stage.app.act(Action::Extract).is_none());
        assert!(matches!(stage.app.mode(), Mode::Saving(s) if s.is_extract()));
        stage.step_event(Event::Key(KeyEvent::from(KeyCode::Esc)), &mut host);

        for denied in ["t7", "t9"] {
            move_to_track_id(denied, &mut stage, &mut host);
            assert!(stage.app.act(Action::Extract).is_none());
            assert!(
                matches!(stage.app.mode(), Mode::Browsing),
                "{denied} should stay in Browsing without general extract capability"
            );
        }
    }

    // 3. Disabled capabilities: subtitle, chapters, and attachment all decline cleanly.
    {
        let (mut stage, mut host) = make_stage(false, false);
        for denied in ["t5", "t7", "t9"] {
            move_to_track_id(denied, &mut stage, &mut host);
            assert!(stage.app.act(Action::Extract).is_none());
            assert!(
                matches!(stage.app.mode(), Mode::Browsing),
                "{denied} should not open Saving when extraction capabilities are false"
            );
        }
    }
}
