//! Lockstep differential property-based fuzzer comparing `mkvtoolnix-core`
//! against `model-harness session` (the real upstream Qt `SourceFileModel` and
//! `TrackModel` compiled offscreen without modifying upstream GUI files).
//!
//! For each generated sequence of operations (`new`, `add`, `append`, `remove`,
//! `moveFiles`, `moveTracks`, `canDrop`) starting from varied initial sessions
//! (multi-track MKVs with chapters/tags/attachments, numeric sequences,
//! name-opposes-type ordering, and empty sessions), both processes are driven
//! in lockstep with isolated Qt caches and copies of
//! `tests/corpus/profiles/default.ini`:
//! - After every structural mutation, both save `.mtxcfg`, IDs/paths are
//!   normalised per `tests/corpus/normalise.rb`, and exact JSON equality is
//!   asserted.
//! - On every `canDrop` query, `merge.canDrop` is compared against Qt
//!   `TrackModel::canDropMimeData` (with real `QItemSelectionModel`).

mod common;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use serde_json::{Map, Value, json};

use mkvtui::core::client::Client;

const TAB_ONLY_KEYS: &[&str] = &[
    "destination",
    "destinationAuto",
    "destinationUniquenessSuffix",
];
const SCALAR_ID_KEYS: &[&str] = &["objectID", "appendedTo"];
const LIST_ID_KEYS: &[&str] = &["trackOrder", "appendedTracks"];

fn default_ini_path() -> PathBuf {
    common::repo_root().join("tests/corpus/profiles/default.ini")
}

fn setup_profile_env(base_scratch: &Path, name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let scratch = base_scratch.join(name);
    let qt_home = scratch.join(".qttest");
    std::fs::create_dir_all(&qt_home).expect("create isolated qt cache dir");
    let config = scratch.join("prefs.ini");
    std::fs::copy(default_ini_path(), &config).expect("copy tests/corpus/profiles/default.ini");
    (scratch, qt_home, config)
}

fn connect_core(base_scratch: &Path) -> Option<Client> {
    let scratch = base_scratch.join("core");
    std::fs::create_dir_all(&scratch).expect("create core scratch dir");
    common::connect_core_with_profile(&scratch, Some(&default_ini_path()))
}

struct HarnessSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    dead: bool,
}

impl HarnessSession {
    fn spawn(base_scratch: &Path) -> Option<Self> {
        let binary = common::harness_binary()?;
        let (scratch, qt_home, config) = setup_profile_env(base_scratch, "harness");
        let mut child = Command::new(&binary)
            .arg("session")
            .current_dir(&scratch)
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("MTXCORE_TEST_MODE", "1")
            .env("CFFIXED_USER_HOME", &qt_home)
            .env("XDG_CACHE_HOME", &qt_home)
            .env("MKVTOOLNIX_GUI_STATE_DIR", &scratch)
            .env("MKVTOOLNIX_GUI_CONFIG_FILE", &config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("model-harness session should start");

        let stdin = child.stdin.take().expect("harness stdin");
        let stdout = BufReader::new(child.stdout.take().expect("harness stdout"));
        let stderr = child.stderr.take().expect("harness stderr");
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(64)));
        let tail_ref = Arc::clone(&stderr_tail);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut guard = tail_ref.lock().expect("stderr tail lock");
                if guard.len() >= 64 {
                    guard.pop_front();
                }
                guard.push_back(line);
            }
        });
        Some(Self {
            child,
            stdin,
            stdout,
            stderr_tail,
            dead: false,
        })
    }

    fn is_dead(&mut self) -> bool {
        self.dead || matches!(self.child.try_wait(), Ok(Some(_)) | Err(_))
    }

    fn format_stderr_tail(&self) -> String {
        if self.dead {
            thread::sleep(Duration::from_millis(50));
        }
        let guard = self.stderr_tail.lock().expect("stderr tail lock");
        if guard.is_empty() {
            String::new()
        } else {
            let joined: Vec<&str> = guard.iter().map(String::as_str).collect();
            format!("; stderr tail:\n{}", joined.join("\n"))
        }
    }

    fn call(&mut self, req: Value) -> Result<Value, String> {
        let mut payload = serde_json::to_string(&req).expect("serialize harness request");
        payload.push('\n');
        if let Err(e) = self
            .stdin
            .write_all(payload.as_bytes())
            .and_then(|()| self.stdin.flush())
        {
            self.dead = true;
            return Err(format!(
                "failed to write to model-harness: {e}{}",
                self.format_stderr_tail()
            ));
        }

        let mut line = String::new();
        let n = match self.stdout.read_line(&mut line) {
            Ok(n) => n,
            Err(e) => {
                self.dead = true;
                return Err(format!(
                    "failed to read from model-harness: {e}{}",
                    self.format_stderr_tail()
                ));
            }
        };
        if n == 0 {
            self.dead = true;
            return Err(format!(
                "model-harness session closed stdout unexpectedly{}",
                self.format_stderr_tail()
            ));
        }

        let reply: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(e) => {
                self.dead = true;
                return Err(format!(
                    "invalid JSON from model-harness ({line:?}): {e}{}",
                    self.format_stderr_tail()
                ));
            }
        };
        if reply["ok"].as_bool() == Some(true) {
            Ok(reply)
        } else {
            Err(reply["error"]
                .as_str()
                .unwrap_or("unknown model-harness error")
                .to_string())
        }
    }
}

impl Drop for HarnessSession {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"op\":\"quit\"}\n");
        let _ = self.stdin.flush();
        let _ = self.child.wait();
    }
}

struct Fixtures {
    _dir: tempfile::TempDir,
    fixtures_dir: PathBuf,
    /// Ordered pool matching tests/corpus/differential.rb fixture styles:
    /// 0: Multi.mkv, 1: Other.mkv,
    /// 2: Clip.001.wav, 3: Clip.002.wav, 4: Clip.003.wav,
    /// 5: Sub.001.srt, 6: Sub.002.srt,
    /// 7: Show.eng.wav, 8: Show.ger.srt, 9: Alpha.ger.srt
    media: Vec<String>,
    work_dir: PathBuf,
}

fn build_mkv_fixture(mkvmerge: &Path, dir: &Path, name: &str) -> String {
    let base = name.trim_end_matches(".mkv");
    let video = common::repo_root().join("tests/corpus/fixtures/bitdepth-avc-8.h264");
    assert!(
        video.is_file(),
        "missing corpus fixture {}",
        video.display()
    );

    let wav_path = dir.join(format!("{base}-audio.wav"));
    common::write_wav(&wav_path, 4800);

    let chap_path = dir.join(format!("{base}-chapters.txt"));
    std::fs::write(
        &chap_path,
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Intro\nCHAPTER02=00:00:01.000\nCHAPTER02NAME=Part 1\n",
    )
    .expect("write chapters");

    let tags_path = dir.join(format!("{base}-tags.xml"));
    std::fs::write(
        &tags_path,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE Tags SYSTEM \"matroskatags.dtd\">\n<Tags><Tag><Simple><Name>TITLE</Name><String>Fixture</String></Simple></Tag></Tags>\n",
    )
    .expect("write tags");

    let att_path = dir.join(format!("{base}-attachment.txt"));
    std::fs::write(&att_path, "deterministic embedded attachment\n").expect("write attachment");

    let out_path = dir.join(name);
    common::run_mkvmerge(
        mkvmerge,
        &out_path,
        &[
            video.to_str().unwrap(),
            wav_path.to_str().unwrap(),
            "--chapters",
            chap_path.to_str().unwrap(),
            "--global-tags",
            tags_path.to_str().unwrap(),
            "--attach-file",
            att_path.to_str().unwrap(),
            "--attachment-name",
            "attachment.txt",
            "--attachment-mime-type",
            "text/plain",
        ],
    );
    out_path.to_string_lossy().into_owned()
}

fn build_fixtures() -> Option<Fixtures> {
    let mkvmerge = common::mkvmerge_binary()?;
    let dir = tempfile::tempdir().expect("fixtures tempdir");
    let fixtures_dir = dir.path().join("media");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&fixtures_dir).expect("create media dir");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let mut media = vec![
        build_mkv_fixture(&mkvmerge, &fixtures_dir, "Multi.mkv"),
        build_mkv_fixture(&mkvmerge, &fixtures_dir, "Other.mkv"),
    ];
    for wav_name in ["Clip.001.wav", "Clip.002.wav", "Clip.003.wav"] {
        let p = fixtures_dir.join(wav_name);
        common::write_wav(&p, 4800);
        media.push(p.to_string_lossy().into_owned());
    }
    for srt_name in ["Sub.001.srt", "Sub.002.srt"] {
        let p = fixtures_dir.join(srt_name);
        common::write_srt(&p);
        media.push(p.to_string_lossy().into_owned());
    }
    let show_wav = fixtures_dir.join("Show.eng.wav");
    common::write_wav(&show_wav, 4800);
    media.push(show_wav.to_string_lossy().into_owned());
    for srt_name in ["Show.ger.srt", "Alpha.ger.srt"] {
        let p = fixtures_dir.join(srt_name);
        common::write_srt(&p);
        media.push(p.to_string_lossy().into_owned());
    }

    Some(Fixtures {
        _dir: dir,
        fixtures_dir,
        media,
        work_dir,
    })
}

fn parse_id_u64(val: &Value) -> Option<u64> {
    match val {
        Value::Number(n) => n.as_u64(),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<u64>().ok()
        }
        _ => None,
    }
}

fn strip_and_replace_paths(val: &Value, fixture_prefix: &str) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if TAB_ONLY_KEYS.contains(&k.as_str()) {
                    continue;
                }
                out.insert(k.clone(), strip_and_replace_paths(v, fixture_prefix));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|v| strip_and_replace_paths(v, fixture_prefix))
                .collect(),
        ),
        Value::String(s) => Value::String(s.replace(fixture_prefix, "${TMP}")),
        other => other.clone(),
    }
}

fn collect_object_ids(val: &Value, id_map: &mut HashMap<u64, String>) {
    match val {
        Value::Object(map) => {
            if let Some(raw_id) = map.get("objectID").and_then(parse_id_u64) {
                let next_idx = id_map.len();
                id_map
                    .entry(raw_id)
                    .or_insert_with(|| format!("<obj{next_idx}>"));
            }
            for v in map.values() {
                collect_object_ids(v, id_map);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_object_ids(v, id_map);
            }
        }
        _ => {}
    }
}

fn tokenise_ids(val: &Value, id_map: &HashMap<u64, String>) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let mapped = if SCALAR_ID_KEYS.contains(&k.as_str()) {
                    parse_id_u64(v)
                        .and_then(|id| id_map.get(&id))
                        .map(|tok| Value::String(tok.clone()))
                        .unwrap_or_else(|| v.clone())
                } else if LIST_ID_KEYS.contains(&k.as_str()) {
                    match v {
                        Value::Array(arr) => Value::Array(
                            arr.iter()
                                .map(|el| {
                                    parse_id_u64(el)
                                        .and_then(|id| id_map.get(&id))
                                        .map(|tok| Value::String(tok.clone()))
                                        .unwrap_or_else(|| el.clone())
                                })
                                .collect(),
                        ),
                        other => tokenise_ids(other, id_map),
                    }
                } else {
                    tokenise_ids(v, id_map)
                };
                out.insert(k.clone(), mapped);
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            Value::Array(arr.iter().map(|v| tokenise_ids(v, id_map)).collect())
        }
        other => other.clone(),
    }
}

fn normalise_mtxcfg(path: &Path, fixture_prefix: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| format!("invalid mtxcfg JSON {}: {e}", path.display()))?;
    let cleaned = strip_and_replace_paths(&raw, fixture_prefix);
    let mut id_map = HashMap::new();
    collect_object_ids(&cleaned, &mut id_map);
    Ok(tokenise_ids(&cleaned, &id_map))
}

fn first_json_diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(ma), Value::Object(mb)) => {
            for k in ma.keys() {
                if !mb.contains_key(k) {
                    return Some(format!(
                        "{path}.{k}: present in core ({}) but missing in harness",
                        ma[k]
                    ));
                }
            }
            for k in mb.keys() {
                if !ma.contains_key(k) {
                    return Some(format!(
                        "{path}.{k}: missing in core but present in harness ({})",
                        mb[k]
                    ));
                }
            }
            for k in ma.keys() {
                if let Some(d) = first_json_diff(&ma[k], &mb[k], &format!("{path}.{k}")) {
                    return Some(d);
                }
            }
            None
        }
        (Value::Array(aa), Value::Array(ab)) => {
            if aa.len() != ab.len() {
                return Some(format!(
                    "{path}: array length differs (core={}, harness={})",
                    aa.len(),
                    ab.len()
                ));
            }
            for (i, (va, vb)) in aa.iter().zip(ab.iter()).enumerate() {
                if let Some(d) = first_json_diff(va, vb, &format!("{path}[{i}]")) {
                    return Some(d);
                }
            }
            None
        }
        _ if a != b => Some(format!("{path}: core={a} vs harness={b}")),
        _ => None,
    }
}

#[derive(Clone, Debug)]
struct FileEntry {
    id: String,
    spec: String,
    appended: bool,
    parent_id: Option<String>,
}

#[derive(Clone, Debug)]
struct TrackEntry {
    id: String,
    spec: String,
    appended: bool,
    kind: String,
    is_regular: bool,
    top_idx: Option<usize>,
    parent_top_idx: Option<usize>,
    pos_in_parent: usize,
    mux_this: bool,
    file_id: String,
}

struct AddressMaps {
    files: Vec<FileEntry>,
    tracks: Vec<TrackEntry>,
}

fn build_address_maps(state: &Value) -> AddressMaps {
    let mut files = Vec::new();
    let mut top_file_idx = 0usize;
    let mut top_file_idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut app_file_counts: HashMap<String, usize> = HashMap::new();

    for f in state["files"].as_array().expect("files array") {
        let id = f["id"].as_str().expect("file id").to_string();
        let appended = f["appended"].as_bool().unwrap_or(false);
        let (spec, parent_id) = if !appended {
            let idx = top_file_idx;
            top_file_idx += 1;
            top_file_idx_by_id.insert(id.clone(), idx);
            (idx.to_string(), None)
        } else {
            let parent_id = f["appendedTo"].as_str().expect("file appendedTo");
            let parent_idx = top_file_idx_by_id[parent_id];
            let count = app_file_counts.entry(parent_id.to_string()).or_insert(0);
            let s = format!("{parent_idx}.{count}");
            *count += 1;
            (s, Some(parent_id.to_string()))
        };
        files.push(FileEntry {
            id,
            spec,
            appended,
            parent_id,
        });
    }

    let mut tracks = Vec::new();
    let mut top_track_idx = 0usize;
    let mut current_parent_idx: Option<usize> = None;
    let mut app_track_idx = 0usize;

    for t in state["tracks"].as_array().expect("tracks array") {
        let kind = t["type"].as_str().unwrap_or("").to_string();
        if kind == "attachment" {
            continue;
        }
        let id = t["id"].as_str().expect("track id").to_string();
        let is_regular = matches!(kind.as_str(), "video" | "audio" | "subtitles" | "buttons");
        let appended = is_regular && t["appended"].as_bool().unwrap_or(false);
        let mux_this = t["copy"].as_bool().unwrap_or(false);
        let file_id = t["file"].as_str().unwrap_or("").to_string();
        let (spec, top_idx, parent_top_idx, pos_in_parent) = if !appended {
            let idx = top_track_idx;
            top_track_idx += 1;
            current_parent_idx = Some(idx);
            app_track_idx = 0;
            (idx.to_string(), Some(idx), None, 0)
        } else {
            let parent_idx = current_parent_idx.expect("appended track follows parent track");
            let pos = app_track_idx;
            app_track_idx += 1;
            (format!("{parent_idx}.{pos}"), None, Some(parent_idx), pos)
        };
        tracks.push(TrackEntry {
            id,
            spec,
            appended,
            kind,
            is_regular,
            top_idx,
            parent_top_idx,
            pos_in_parent,
            mux_this,
            file_id,
        });
    }

    AddressMaps { files, tracks }
}

/// Returns true if removing `chosen` files triggers upstream Qt's buggy
/// pre-removal redistribution order (`SourceFileModel::removeFiles()` calls
/// `reDistributeAppendedTracksForFileRemoval` before `removeTracks`), which can
/// attach surviving appended tracks onto a track/file about to be destroyed or
/// assert when no regular tracks survive (documented bug #4).
fn triggers_known_qt_remove_redistribute_bug(maps: &AddressMaps, chosen: &[usize]) -> bool {
    let mut files_to_remove: HashSet<&str> =
        chosen.iter().map(|&i| maps.files[i].id.as_str()).collect();
    for f in &maps.files {
        if f.parent_id
            .as_deref()
            .is_some_and(|p| files_to_remove.contains(p))
        {
            files_to_remove.insert(f.id.as_str());
        }
    }

    let top_track_file: HashMap<usize, &str> = maps
        .tracks
        .iter()
        .filter(|t| !t.appended)
        .map(|t| (t.top_idx.expect("top_idx"), t.file_id.as_str()))
        .collect();

    let redistribute_needed = maps.tracks.iter().any(|t| {
        t.appended
            && !files_to_remove.contains(t.file_id.as_str())
            && files_to_remove.contains(top_track_file[&t.parent_top_idx.expect("parent_top_idx")])
    });
    if !redistribute_needed {
        return false;
    }

    let first_top = maps.tracks.iter().find(|t| !t.appended);
    let first_top_bad = match first_top {
        None => true,
        Some(t) => !t.is_regular || files_to_remove.contains(t.file_id.as_str()),
    };

    let last_regular = maps.tracks.iter().rfind(|t| !t.appended && t.is_regular);
    let last_regular_bad = match last_regular {
        None => true,
        Some(t) => files_to_remove.contains(t.file_id.as_str()),
    };

    let no_surviving_regular = !maps
        .tracks
        .iter()
        .any(|t| !t.appended && t.is_regular && !files_to_remove.contains(t.file_id.as_str()));

    first_top_bad || last_regular_bad || no_surviving_regular
}

/// Returns true if moving `chosen` tracks in direction `up` would exercise one
/// of the three documented upstream Qt `TrackModel` bugs that `mkvtoolnix-core`
/// intentionally avoids (see `doc/frontend-decoupling/decisions.md`).
fn triggers_known_qt_track_mover_bug(tracks: &[TrackEntry], chosen: &[usize], up: bool) -> bool {
    let selected_top_parents: HashSet<usize> = chosen
        .iter()
        .filter_map(|&i| {
            let t = &tracks[i];
            (!t.appended && t.is_regular).then_some(t.top_idx?)
        })
        .collect();

    let mut moving_appended: Vec<usize> = chosen
        .iter()
        .copied()
        .filter(|&i| {
            let t = &tracks[i];
            t.appended
                && !selected_top_parents.contains(&t.parent_top_idx.expect("parent_top_idx"))
        })
        .collect();

    if moving_appended.is_empty() {
        return false;
    }

    // Bug #3: TrackModel::sortTracks() only records rows[track] and omits
    // rows[track->m_appendedTo], so unselected parents default to 0 when
    // sorting appended tracks across multiple parents.
    let distinct_parents: HashSet<usize> = moving_appended
        .iter()
        .map(|&i| tracks[i].parent_top_idx.expect("parent_top_idx"))
        .collect();
    if distinct_parents.len() >= 2 {
        return true;
    }

    // Simulate regular top-level moves first (both Qt and core process them
    // before appended tracks via sortTracks's band ordering).
    let mut top_tracks: Vec<(usize, String, bool)> = tracks
        .iter()
        .filter(|t| !t.appended)
        .map(|t| (t.top_idx.expect("top_idx"), t.kind.clone(), t.mux_this))
        .collect();

    let mut moving_top: Vec<usize> = selected_top_parents.iter().copied().collect();
    moving_top.sort_unstable();
    if !up {
        moving_top.reverse();
    }

    let dir: isize = if up { -1 } else { 1 };
    let mut blocked_top: HashSet<usize> = HashSet::new();
    for orig_top in moving_top {
        let cur = top_tracks
            .iter()
            .position(|(oid, _, _)| *oid == orig_top)
            .expect("top track present");
        let tgt = cur as isize + dir;
        if tgt < 0
            || (tgt as usize) >= top_tracks.len()
            || blocked_top.contains(&top_tracks[tgt as usize].0)
        {
            blocked_top.insert(orig_top);
        } else {
            top_tracks.swap(cur, tgt as usize);
        }
    }

    // Simulate appended tracks under the single unselected parent.
    let parent_orig_top = tracks[moving_appended[0]]
        .parent_top_idx
        .expect("parent_top_idx");
    let mut children: Vec<usize> = tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.appended && t.parent_top_idx == Some(parent_orig_top))
        .map(|(idx, _)| idx)
        .collect();

    moving_appended.sort_unstable_by_key(|&i| tracks[i].pos_in_parent);
    if !up {
        moving_appended.reverse();
    }

    let mut blocked_children: HashSet<usize> = HashSet::new();
    for ci in moving_appended {
        let cur = children
            .iter()
            .position(|&idx| idx == ci)
            .expect("appended child present");
        let tgt = cur as isize + dir;
        if tgt >= 0 && (tgt as usize) < children.len() {
            // Bug #1: Qt omits couldNotBeMoved[track] = true when cross-parent
            // migration fails, letting adjacent siblings pass through.
            if blocked_children.contains(&children[tgt as usize]) {
                return true;
            }
            children.swap(cur, tgt as usize);
        } else {
            let p_cur = top_tracks
                .iter()
                .position(|(oid, _, _)| *oid == parent_orig_top)
                .expect("parent still at top level");
            let mut migrated = false;
            let mut row = p_cur as isize + dir;
            while row >= 0 && (row as usize) < top_tracks.len() {
                if top_tracks[row as usize].1 == tracks[ci].kind {
                    // Bug #2: Qt leaves track->m_muxThis stale on cross-parent
                    // migration whereas core syncs it to otherParent->m_muxThis.
                    if tracks[ci].mux_this != top_tracks[row as usize].2 {
                        return true;
                    }
                    children.remove(cur);
                    migrated = true;
                    break;
                }
                row += dir;
            }
            if !migrated {
                blocked_children.insert(ci);
            }
        }
    }

    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedSequence {
    mode: u8,
    prefix: String,
    suffix: String,
    number: u32,
}

fn parse_sequence_basename(file_name: &str) -> Option<ParsedSequence> {
    if let Some(rest) = file_name.strip_prefix("GOPR")
        && let Some(first) = rest.chars().next()
        && first.is_ascii_digit()
    {
        return Some(ParsedSequence {
            mode: 1,
            prefix: "GP".to_owned(),
            suffix: rest.to_owned(),
            number: 0,
        });
    }

    let end = file_name.trim_end_matches(|c: char| !c.is_ascii_digit());
    if end.len() == file_name.len() || end.is_empty() {
        return None;
    }
    let suffix = &file_name[end.len()..];
    let digit_start = end
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |idx| idx + 1);
    let prefix = &end[..digit_start];
    let number = end[digit_start..].parse::<u32>().ok()?;
    Some(ParsedSequence {
        mode: 0,
        prefix: prefix.to_owned(),
        suffix: suffix.to_owned(),
        number,
    })
}

fn path_insert_priority(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".mkv") {
        0
    } else if lower.ends_with(".wav") {
        1
    } else if lower.ends_with(".srt") {
        2
    } else {
        3
    }
}

fn track_priorities_of(path: &str) -> &'static [usize] {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".mkv") {
        &[0, 1, 3]
    } else if lower.ends_with(".wav") {
        &[1]
    } else if lower.ends_with(".srt") {
        &[2]
    } else {
        &[3]
    }
}

#[derive(PartialEq, Eq)]
struct BatchLayout {
    files_by_priority: Vec<(String, Vec<String>)>,
    tracks_by_band: [Vec<String>; 4],
}

fn batch_layout(mut groups: Vec<(String, Vec<String>)>) -> BatchLayout {
    let mut tracks_by_band: [Vec<String>; 4] = Default::default();
    for (head, _) in &groups {
        for &band in track_priorities_of(head) {
            tracks_by_band[band].push(head.clone());
        }
    }
    groups.sort_by_key(|(head, _)| path_insert_priority(head));
    BatchLayout {
        files_by_priority: groups,
        tracks_by_band,
    }
}

fn simulate_qt_add_batch(paths: &[&str]) -> BatchLayout {
    let mut ordered: Vec<&str> = paths.to_vec();
    // Matches `Fixtures::media` natural order for ASCII fixture names (`Clip.001` < `Clip.002` < `Clip.003`, etc.).
    ordered.sort_unstable();

    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut prev_seq: Option<ParsedSequence> = None;

    for &path in &ordered {
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
            .to_owned();
        let seq = parse_sequence_basename(&name);
        let follows = matches!((&seq, &prev_seq), (Some(cur), Some(prev))
            if cur.mode == prev.mode
                && cur.prefix == prev.prefix
                && cur.suffix == prev.suffix
                && prev.number.checked_add(1) == Some(cur.number));

        if follows && !groups.is_empty() {
            groups.last_mut().expect("non-empty").1.push(name);
            prev_seq = seq;
            continue;
        }

        groups.push((name, Vec::new()));
        prev_seq = seq;
    }

    batch_layout(groups)
}

fn simulate_core_add_batch(paths: &[&str]) -> BatchLayout {
    use std::collections::BTreeMap;

    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    struct BucketKey {
        dir: String,
        mode: u8,
        prefix: String,
        suffix: String,
    }

    let mut buckets: BTreeMap<BucketKey, BTreeMap<u32, Vec<(usize, String)>>> = BTreeMap::new();
    let mut groups: Vec<(usize, String, Vec<String>)> = Vec::new();

    for (idx, &path) in paths.iter().enumerate() {
        let p = Path::new(path);
        let dir = p
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
            .to_owned();
        if let Some(seq) = parse_sequence_basename(&name) {
            buckets
                .entry(BucketKey {
                    dir,
                    mode: seq.mode,
                    prefix: seq.prefix,
                    suffix: seq.suffix,
                })
                .or_default()
                .entry(seq.number)
                .or_default()
                .push((idx, name));
        } else {
            groups.push((idx, name, Vec::new()));
        }
    }

    let mut flush_run = |run: &[(u32, Vec<(usize, String)>)]| {
        let unambiguous = run.len() >= 2 && run.iter().all(|(_, entries)| entries.len() == 1);
        if unambiguous {
            let slot = run.iter().map(|(_, e)| e[0].0).min().unwrap_or(0);
            let mut iter = run.iter().map(|(_, e)| e[0].1.clone());
            let head = iter.next().expect("non-empty");
            groups.push((slot, head, iter.collect()));
        } else {
            for (_, entries) in run {
                for (slot, name) in entries {
                    groups.push((*slot, name.clone(), Vec::new()));
                }
            }
        }
    };

    for (_key, by_number) in buckets {
        let mut run: Vec<(u32, Vec<(usize, String)>)> = Vec::new();
        for (number, entries) in by_number {
            if let Some((prev_num, _)) = run.last()
                && prev_num.checked_add(1) != Some(number)
            {
                flush_run(&run);
                run.clear();
            }
            run.push((number, entries));
        }
        if !run.is_empty() {
            flush_run(&run);
        }
    }

    groups.sort_unstable_by_key(|(slot, _, _)| *slot);
    let ordered: Vec<(String, Vec<String>)> = groups
        .into_iter()
        .map(|(_, head, children)| (head, children))
        .collect();
    batch_layout(ordered)
}

/// Returns true if `AddBatch` exercises the deliberate divergence where
/// `mkvtoolnix-core` preserves caller input order for unrelated inputs and
/// scopes sequence reconstruction to unique same-directory runs at the earliest
/// member's slot, whereas upstream Qt naturally sorts the entire batch first.
fn triggers_deliberate_core_input_order_divergence(paths: &[&str]) -> bool {
    paths.len() > 1 && simulate_qt_add_batch(paths) != simulate_core_add_batch(paths)
}

#[derive(Clone, Copy, Debug)]
enum InitKind {
    MultiAudioSub,
    MultiAndOther,
    SequenceAndSingles,
    NameOpposesType,
    Empty,
}

impl InitKind {
    fn paths<'a>(&self, f: &'a Fixtures) -> Vec<&'a str> {
        let idxs: &[usize] = match self {
            Self::MultiAudioSub => &[0, 7, 8],
            Self::MultiAndOther => &[0, 1, 7],
            Self::SequenceAndSingles => &[2, 3, 4, 8],
            Self::NameOpposesType => &[9, 1, 7],
            Self::Empty => &[],
        };
        idxs.iter().map(|&i| f.media[i].as_str()).collect()
    }
}

#[derive(Clone, Debug)]
enum DropTarget {
    Root,
    Track(usize),
}

#[derive(Clone, Debug)]
enum Action {
    NewSession {
        init: InitKind,
    },
    AddBatch {
        media_idxs: Vec<usize>,
    },
    AppendPaths {
        target_idx: usize,
        prefer_appended_target: bool,
        media_idxs: Vec<usize>,
    },
    RemoveFiles {
        idxs: Vec<usize>,
        reversed: bool,
    },
    MoveFiles {
        idxs: Vec<usize>,
        up: bool,
        reversed: bool,
    },
    MoveTracks {
        idxs: Vec<usize>,
        up: bool,
        reversed: bool,
    },
    CanDrop {
        idxs: Vec<usize>,
        target: DropTarget,
        reversed: bool,
    },
}

#[derive(Default, Debug)]
struct Coverage {
    cases: usize,
    comparisons: usize,
    new_session: usize,
    add_batch: usize,
    append_paths: usize,
    remove_files: usize,
    move_files: usize,
    move_tracks: usize,
    can_drop: usize,
    reversed_selections: usize,
    appended_targets: usize,
    candrop_allowed: usize,
    candrop_denied: usize,
    skipped_qt_move_quirks: usize,
    skipped_qt_remove_quirks: usize,
    skipped_core_order_divergence: usize,
}

fn pick_unique_indices(len: usize, raw: &[usize], reversed: bool) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut picked = Vec::new();
    for &r in raw {
        let idx = r % len;
        if seen.insert(idx) {
            picked.push(idx);
        }
    }
    if reversed {
        picked.reverse();
    }
    picked
}

fn init_kind_strategy() -> impl Strategy<Value = InitKind> {
    prop_oneof![
        Just(InitKind::MultiAudioSub),
        Just(InitKind::MultiAndOther),
        Just(InitKind::SequenceAndSingles),
        Just(InitKind::NameOpposesType),
        Just(InitKind::Empty),
    ]
}

fn action_strategy() -> impl Strategy<Value = Action> {
    let media_idx = 0usize..10usize;
    prop_oneof![
        3 => prop::collection::vec(media_idx.clone(), 1..=3)
            .prop_map(|media_idxs| Action::AddBatch { media_idxs }),
        3 => (0usize..32usize, any::<bool>(), prop::collection::vec(media_idx.clone(), 1..=2))
            .prop_map(|(target_idx, prefer_appended_target, media_idxs)| Action::AppendPaths {
                target_idx,
                prefer_appended_target,
                media_idxs,
            }),
        2 => (prop::collection::vec(0usize..32usize, 1..=2), any::<bool>())
            .prop_map(|(idxs, reversed)| Action::RemoveFiles { idxs, reversed }),
        4 => (
            prop::collection::vec(0usize..32usize, 1..=3),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(|(idxs, up, reversed)| Action::MoveFiles { idxs, up, reversed }),
        4 => (
            prop::collection::vec(0usize..64usize, 1..=3),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(|(idxs, up, reversed)| Action::MoveTracks { idxs, up, reversed }),
        4 => (
            prop::collection::vec(0usize..64usize, 1..=3),
            prop_oneof![Just(DropTarget::Root), (0usize..64usize).prop_map(DropTarget::Track)],
            any::<bool>(),
        )
            .prop_map(|(idxs, target, reversed)| Action::CanDrop {
                idxs,
                target,
                reversed,
            }),
        1 => init_kind_strategy().prop_map(|init| Action::NewSession { init }),
    ]
}

fn assert_configs_equal(
    core: &mut Client,
    harness: &mut HarnessSession,
    fixtures: &Fixtures,
    seq: usize,
    ctx: &str,
    history: &[String],
    cov: &mut Coverage,
) -> Result<(), TestCaseError> {
    let core_cfg = fixtures.work_dir.join(format!("core_{seq}.mtxcfg"));
    let harness_cfg = fixtures.work_dir.join(format!("harness_{seq}.mtxcfg"));
    let core_path = core_cfg.to_str().unwrap();
    let harness_path = harness_cfg.to_str().unwrap();

    core.call("merge.save", json!({ "path": core_path }))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("{ctx}: core merge.save failed"),
                core,
                &e,
            ))
        })?;
    harness
        .call(json!({ "op": "save", "path": harness_path }))
        .map_err(|e| TestCaseError::fail(format!("{ctx}: harness save failed: {e}")))?;

    let prefix = fixtures.fixtures_dir.to_str().unwrap();
    let norm_core = normalise_mtxcfg(&core_cfg, prefix)
        .map_err(|e| TestCaseError::fail(format!("{ctx}: {e}")))?;
    let norm_harness = normalise_mtxcfg(&harness_cfg, prefix)
        .map_err(|e| TestCaseError::fail(format!("{ctx}: {e}")))?;

    let _ = std::fs::remove_file(&core_cfg);
    let _ = std::fs::remove_file(&harness_cfg);

    cov.comparisons += 1;
    if let Some(diff) = first_json_diff(&norm_core, &norm_harness, "$") {
        return Err(TestCaseError::fail(format!(
            "DIFFERENTIAL MISMATCH at {ctx}: {diff}\nAction trace:\n{}",
            history.join("\n")
        )));
    }
    Ok(())
}

fn run_case(
    fixtures: &Fixtures,
    core: &mut Client,
    harness: &mut HarnessSession,
    init: InitKind,
    actions: &[Action],
    cov: &mut Coverage,
) -> Result<(), TestCaseError> {
    let mut seq = 0usize;
    let init_paths = init.paths(fixtures);
    let mut history = vec![format!("0: Init({init:?}, paths={})", init_paths.len())];

    core.call("merge.new", json!({ "paths": init_paths }))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                "init core merge.new failed",
                core,
                &e,
            ))
        })?;
    harness
        .call(json!({ "op": "new", "paths": init_paths }))
        .map_err(|e| TestCaseError::fail(format!("init harness new failed: {e}")))?;
    assert_configs_equal(core, harness, fixtures, seq, "init", &history, cov)?;

    for (step, action) in actions.iter().enumerate() {
        let state = core.call("merge.state", json!({})).map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("step {step}: merge.state failed"),
                core,
                &e,
            ))
        })?;
        let maps = build_address_maps(&state);
        seq += 1;
        let ctx = format!("step {step} ({action:?})");

        match action {
            Action::NewSession { init } => {
                let paths = init.paths(fixtures);
                history.push(format!("{} : NewSession({init:?})", step + 1));
                core.call("merge.new", json!({ "paths": paths }))
                    .map_err(|e| {
                        TestCaseError::fail(common::format_client_error(
                            &format!("{ctx}: core failed"),
                            core,
                            &e,
                        ))
                    })?;
                harness
                    .call(json!({ "op": "new", "paths": paths }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.new_session += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::AddBatch { media_idxs } => {
                let paths: Vec<&str> = media_idxs
                    .iter()
                    .map(|&i| fixtures.media[i % fixtures.media.len()].as_str())
                    .collect();
                if triggers_deliberate_core_input_order_divergence(&paths) {
                    cov.skipped_core_order_divergence += 1;
                    continue;
                }
                let names: Vec<String> = paths
                    .iter()
                    .filter_map(|p| Path::new(p).file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect();
                history.push(format!("{} : AddBatch({names:?})", step + 1));
                core.call("merge.addFiles", json!({ "paths": paths }))
                    .map_err(|e| {
                        TestCaseError::fail(common::format_client_error(
                            &format!("{ctx}: core failed"),
                            core,
                            &e,
                        ))
                    })?;
                harness
                    .call(json!({ "op": "add", "paths": paths }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.add_batch += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::AppendPaths {
                target_idx,
                prefer_appended_target,
                media_idxs,
            } => {
                if maps.files.is_empty() {
                    continue;
                }
                let appended_pool: Vec<&FileEntry> =
                    maps.files.iter().filter(|f| f.appended).collect();
                let target = if *prefer_appended_target && !appended_pool.is_empty() {
                    cov.appended_targets += 1;
                    appended_pool[*target_idx % appended_pool.len()]
                } else {
                    &maps.files[*target_idx % maps.files.len()]
                };
                if target.appended && !*prefer_appended_target {
                    cov.appended_targets += 1;
                }
                let paths: Vec<&str> = media_idxs
                    .iter()
                    .map(|&i| fixtures.media[i % fixtures.media.len()].as_str())
                    .collect();
                let names: Vec<String> = paths
                    .iter()
                    .filter_map(|p| Path::new(p).file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect();
                history.push(format!(
                    "{} : AppendPaths(target={}, paths={names:?})",
                    step + 1,
                    target.spec
                ));
                core.call(
                    "merge.appendFiles",
                    json!({ "target": target.id, "paths": paths }),
                )
                .map_err(|e| {
                    TestCaseError::fail(common::format_client_error(
                        &format!("{ctx}: core failed"),
                        core,
                        &e,
                    ))
                })?;
                harness
                    .call(json!({ "op": "append", "target": target.spec, "paths": paths }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.append_paths += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::RemoveFiles { idxs, reversed } => {
                if maps.files.is_empty() {
                    continue;
                }
                let chosen = pick_unique_indices(maps.files.len(), idxs, *reversed);
                if triggers_known_qt_remove_redistribute_bug(&maps, &chosen) {
                    cov.skipped_qt_remove_quirks += 1;
                    continue;
                }
                if *reversed && chosen.len() > 1 {
                    cov.reversed_selections += 1;
                }
                let ids: Vec<&str> = chosen.iter().map(|&i| maps.files[i].id.as_str()).collect();
                let specs: Vec<&str> = chosen.iter().map(|&i| maps.files[i].spec.as_str()).collect();
                history.push(format!("{} : RemoveFiles(specs={specs:?})", step + 1));
                core.call("merge.removeFiles", json!({ "files": ids }))
                    .map_err(|e| {
                        TestCaseError::fail(common::format_client_error(
                            &format!("{ctx}: core failed"),
                            core,
                            &e,
                        ))
                    })?;
                harness
                    .call(json!({ "op": "remove", "files": specs }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.remove_files += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::MoveFiles { idxs, up, reversed } => {
                if maps.files.is_empty() {
                    continue;
                }
                let chosen = pick_unique_indices(maps.files.len(), idxs, *reversed);
                if *reversed && chosen.len() > 1 {
                    cov.reversed_selections += 1;
                }
                if chosen.iter().any(|&i| maps.files[i].appended) {
                    cov.appended_targets += 1;
                }
                let dir = if *up { "up" } else { "down" };
                let ids: Vec<&str> = chosen.iter().map(|&i| maps.files[i].id.as_str()).collect();
                let specs: Vec<&str> = chosen.iter().map(|&i| maps.files[i].spec.as_str()).collect();
                history.push(format!(
                    "{} : MoveFiles(dir={dir}, specs={specs:?})",
                    step + 1
                ));
                core.call(
                    "merge.moveFiles",
                    json!({ "files": ids, "direction": dir }),
                )
                .map_err(|e| {
                    TestCaseError::fail(common::format_client_error(
                        &format!("{ctx}: core failed"),
                        core,
                        &e,
                    ))
                })?;
                harness
                    .call(json!({ "op": "moveFiles", "files": specs, "direction": dir }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.move_files += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::MoveTracks { idxs, up, reversed } => {
                if maps.tracks.is_empty() {
                    continue;
                }
                let chosen = pick_unique_indices(maps.tracks.len(), idxs, *reversed);
                if triggers_known_qt_track_mover_bug(&maps.tracks, &chosen, *up) {
                    cov.skipped_qt_move_quirks += 1;
                    continue;
                }
                if *reversed && chosen.len() > 1 {
                    cov.reversed_selections += 1;
                }
                if chosen.iter().any(|&i| maps.tracks[i].appended) {
                    cov.appended_targets += 1;
                }
                let dir = if *up { "up" } else { "down" };
                let ids: Vec<&str> = chosen.iter().map(|&i| maps.tracks[i].id.as_str()).collect();
                let specs: Vec<&str> = chosen
                    .iter()
                    .map(|&i| maps.tracks[i].spec.as_str())
                    .collect();
                history.push(format!(
                    "{} : MoveTracks(dir={dir}, specs={specs:?})",
                    step + 1
                ));
                core.call(
                    "merge.moveTracks",
                    json!({ "tracks": ids, "direction": dir }),
                )
                .map_err(|e| {
                    TestCaseError::fail(common::format_client_error(
                        &format!("{ctx}: core failed"),
                        core,
                        &e,
                    ))
                })?;
                harness
                    .call(json!({ "op": "moveTracks", "tracks": specs, "direction": dir }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;
                cov.move_tracks += 1;
                assert_configs_equal(core, harness, fixtures, seq, &ctx, &history, cov)?;
            }
            Action::CanDrop {
                idxs,
                target,
                reversed,
            } => {
                if maps.tracks.is_empty() {
                    continue;
                }
                let chosen = pick_unique_indices(maps.tracks.len(), idxs, *reversed);
                if *reversed && chosen.len() > 1 {
                    cov.reversed_selections += 1;
                }
                if chosen.iter().any(|&i| maps.tracks[i].appended) {
                    cov.appended_targets += 1;
                }
                let ids: Vec<&str> = chosen.iter().map(|&i| maps.tracks[i].id.as_str()).collect();
                let specs: Vec<&str> = chosen
                    .iter()
                    .map(|&i| maps.tracks[i].spec.as_str())
                    .collect();
                let mut core_params = json!({ "tracks": ids });
                let target_spec = match target {
                    DropTarget::Root => "root".to_string(),
                    DropTarget::Track(idx) => {
                        let t = &maps.tracks[*idx % maps.tracks.len()];
                        if t.appended {
                            cov.appended_targets += 1;
                        }
                        core_params["target"] = json!(t.id);
                        t.spec.clone()
                    }
                };
                history.push(format!(
                    "{} : CanDrop(specs={specs:?}, target={target_spec})",
                    step + 1
                ));
                let core_reply = core.call("merge.canDrop", core_params).map_err(|e| {
                    TestCaseError::fail(common::format_client_error(
                        &format!("{ctx}: core failed"),
                        core,
                        &e,
                    ))
                })?;
                let harness_reply = harness
                    .call(json!({ "op": "candrop", "tracks": specs, "target": target_spec }))
                    .map_err(|e| TestCaseError::fail(format!("{ctx}: harness failed: {e}")))?;

                let core_allowed = core_reply["allowed"].as_bool().expect("core allowed bool");
                let harness_allowed = harness_reply["allowed"]
                    .as_bool()
                    .expect("harness allowed bool");

                cov.can_drop += 1;
                if core_allowed {
                    cov.candrop_allowed += 1;
                } else {
                    cov.candrop_denied += 1;
                }
                if core_allowed != harness_allowed {
                    return Err(TestCaseError::fail(format!(
                        "CANDROP MISMATCH at {ctx}: core={core_allowed} vs harness={harness_allowed}\nAction trace:\n{}",
                        history.join("\n")
                    )));
                }
            }
        }
    }

    Ok(())
}

#[test]
#[ignore = "slow differential fuzzer; run via `just test-fuzz` or `cargo test -- --include-ignored`"]
fn fuzz_qt_model_differential() {
    let Some(fixtures) = build_fixtures() else {
        return;
    };
    let scratch = tempfile::tempdir().expect("session scratch tempdir");
    let Some(core) = connect_core(scratch.path()) else {
        return;
    };
    let Some(harness) = HarnessSession::spawn(scratch.path()) else {
        return;
    };

    let (config, seed) = common::fuzz_config(file!(), "fuzz_qt_model_differential", 48, 256);
    let cases = config.cases;
    let mut runner = TestRunner::new(config);
    let strategy = (
        init_kind_strategy(),
        prop::collection::vec(action_strategy(), 1..=20),
    );

    let core = RefCell::new(core);
    let harness = RefCell::new(harness);
    let cov = RefCell::new(Coverage::default());
    let start = Instant::now();
    let result = runner.run(&strategy, |(init, actions)| {
        let mut core_ref = core.borrow_mut();
        let mut harness_ref = harness.borrow_mut();
        if core_ref.is_disconnected() {
            *core_ref = connect_core(scratch.path()).expect("respawn core");
        }
        if harness_ref.is_dead() {
            *harness_ref = HarnessSession::spawn(scratch.path()).expect("respawn model-harness");
        }
        let mut cov_ref = cov.borrow_mut();
        cov_ref.cases += 1;
        run_case(
            &fixtures,
            &mut core_ref,
            &mut harness_ref,
            init,
            &actions,
            &mut cov_ref,
        )
    });

    core.into_inner().shutdown();
    drop(harness.into_inner());
    let cov = cov.into_inner();

    let elapsed = start.elapsed();
    eprintln!(
        "qt_differential_fuzzer: cases={} seed={} elapsed={:.2}s comparisons={} \
         ops(new={}, add={}, append={}, remove={}, move_files={}, move_tracks={}, can_drop={}) \
         branches(reversed={}, appended_targets={}, candrop_allowed={}, candrop_denied={}, skipped_qt_move={}, skipped_qt_remove={}, skipped_core_order={})",
        cov.cases,
        seed,
        elapsed.as_secs_f64(),
        cov.comparisons,
        cov.new_session,
        cov.add_batch,
        cov.append_paths,
        cov.remove_files,
        cov.move_files,
        cov.move_tracks,
        cov.can_drop,
        cov.reversed_selections,
        cov.appended_targets,
        cov.candrop_allowed,
        cov.candrop_denied,
        cov.skipped_qt_move_quirks,
        cov.skipped_qt_remove_quirks,
        cov.skipped_core_order_divergence,
    );

    if let Err(err) = result {
        panic!(
            "qt_differential_fuzzer failed (reproduce with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}):\n{err}"
        );
    }

    if cases >= 24 {
        assert!(cov.comparisons > 0, "expected comparisons > 0");
        assert!(cov.new_session > 0, "expected new_session > 0");
        assert!(cov.add_batch > 0, "expected add_batch > 0");
        assert!(cov.append_paths > 0, "expected append_paths > 0");
        assert!(cov.remove_files > 0, "expected remove_files > 0");
        assert!(cov.move_files > 0, "expected move_files > 0");
        assert!(cov.move_tracks > 0, "expected move_tracks > 0");
        assert!(cov.can_drop > 0, "expected can_drop > 0");
        assert!(
            cov.reversed_selections > 0,
            "expected reversed_selections > 0"
        );
        assert!(cov.appended_targets > 0, "expected appended_targets > 0");
        assert!(cov.candrop_allowed > 0, "expected candrop_allowed > 0");
        assert!(cov.candrop_denied > 0, "expected candrop_denied > 0");
    }
}
