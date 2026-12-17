#![allow(dead_code)]

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proptest::test_runner::{Config, FileFailurePersistence, RngSeed};

use mkvtui::core::client::{CallError, Client};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace parent")
        .to_path_buf()
}

pub fn strict_tests() -> bool {
    matches!(
        std::env::var("MTX_STRICT_TESTS").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

pub fn skip_or_fail(reason: &str) {
    if strict_tests() {
        panic!("MTX_STRICT_TESTS=1 refused silent skip: {reason}");
    }
    eprintln!("skipped: {reason}");
}

fn resolve_binary(env_var: &str, default_rel: &str, label: &str) -> Option<PathBuf> {
    if let Some(overridden) = std::env::var_os(env_var)
        && !overridden.is_empty()
    {
        let p = PathBuf::from(overridden);
        if !p.is_file() {
            panic!("{env_var} points to missing {label} binary: {}", p.display());
        }
        return Some(p);
    }

    let p = repo_root().join(default_rel);
    if p.is_file() {
        Some(p)
    } else {
        skip_or_fail(&format!(
            "{label} binary not found at {} (build first or set {env_var})",
            p.display()
        ));
        None
    }
}

pub fn core_binary() -> Option<PathBuf> {
    resolve_binary(
        "MTXCORE_BIN",
        "src/mkvtoolnix-core/mkvtoolnix-core",
        "mkvtoolnix-core",
    )
}

pub fn harness_binary() -> Option<PathBuf> {
    resolve_binary(
        "MTXHARNESS_BIN",
        "src/model-harness/model-harness",
        "model-harness",
    )
}

pub fn mkvmerge_binary() -> Option<PathBuf> {
    resolve_binary("MKVMERGE_BIN", "src/mkvmerge", "mkvmerge")
}

pub fn mkvextract_binary() -> Option<PathBuf> {
    resolve_binary("MKVEXTRACT_BIN", "src/mkvextract", "mkvextract")
}

pub fn encode_binary() -> Option<PathBuf> {
    if let Some(overridden) = std::env::var_os("MTX_ENCODE")
        && !overridden.is_empty()
    {
        let p = PathBuf::from(overridden);
        if p.is_file() {
            return Some(p);
        }
        panic!("MTX_ENCODE points to missing mtx-encode binary: {}", p.display());
    }
    let target = repo_root().join("target");
    for rel in ["debug/mtx-encode", "release/mtx-encode"] {
        let candidate = target.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    skip_or_fail("mtx-encode binary not found — run `cargo build -p mtx-encode`");
    None
}

pub fn connect_core_with_profile(scratch: &Path, profile_ini: Option<&Path>) -> Option<Client> {
    let binary = core_binary()?;
    let qt_home = scratch.join(".qttest");
    std::fs::create_dir_all(&qt_home).expect("create isolated qt cache dir");
    let config = scratch.join("prefs.ini");
    if let Some(src) = profile_ini {
        std::fs::copy(src, &config).expect("copy profile ini");
    }
    let scratch_str = scratch.to_str().unwrap();
    let qt_home_str = qt_home.to_str().unwrap();
    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("CFFIXED_USER_HOME", qt_home_str),
        ("XDG_CACHE_HOME", qt_home_str),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch_str),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap()),
    ];
    Some(Client::spawn(&binary, &env, scratch).expect("mkvtoolnix-core should start"))
}

pub fn connect_core(scratch: &Path) -> Option<Client> {
    connect_core_with_profile(scratch, None)
}

#[cfg(unix)]
pub fn make_executable(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, content).expect("write executable script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod +x");
}

pub fn write_srt(path: &Path) {
    std::fs::write(path, "1\n00:00:00,100 --> 00:00:00,500\nLine\n\n").expect("write srt");
}

pub fn run_mkvmerge(mkvmerge: &Path, out: &Path, args: &[&str]) {
    let ok = Command::new(mkvmerge)
        .args(["-q", "-o"])
        .arg(out)
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build {}", out.display());
}

#[cfg(unix)]
pub struct ScriptedEncoderOpts<'a> {
    pub pid_file: Option<&'a Path>,
    pub started_flag: Option<&'a Path>,
    pub mode_file: Option<&'a Path>,
    pub template_wav: Option<&'a Path>,
    pub release_flag: Option<&'a Path>,
}

#[cfg(unix)]
pub fn write_scripted_encoder(dir: &Path, opts: &ScriptedEncoderOpts<'_>) -> PathBuf {
    let cfg_path = dir.join("scripted-encoder.json");
    let cfg = serde_json::json!({
        "pid_file": opts.pid_file.map(|p| p.to_string_lossy().into_owned()),
        "started_flag": opts.started_flag.map(|p| p.to_string_lossy().into_owned()),
        "mode_file": opts.mode_file.map(|p| p.to_string_lossy().into_owned()),
        "template_wav": opts.template_wav.map(|p| p.to_string_lossy().into_owned()),
        "release_flag": opts.release_flag.map(|p| p.to_string_lossy().into_owned()),
    });
    std::fs::write(&cfg_path, serde_json::to_vec(&cfg).unwrap()).expect("write encoder cfg");

    let script_path = dir.join("scripted-mtx-encode");
    let body = format!(
        r#"#!/usr/bin/env python3
import json, os, shutil, sys, threading

cfg = json.load(open({:?}))
if cfg["pid_file"]:
    open(cfg["pid_file"], "w").write(str(os.getpid()))

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    with send_lock:
        sys.stdout.buffer.write(f"Content-Length: {{len(body)}}\r\n\r\n".encode("ascii") + body)
        sys.stdout.buffer.flush()

send_lock = threading.Lock()
abort_evt = threading.Event()
finished_evt = threading.Event()
refused_evt = threading.Event()

def worker(output_path):
    mode = open(cfg["mode_file"]).read().strip() if cfg["mode_file"] else "wait_eof"
    if (mode.startswith("gate_") or mode == "immediate_ok") and mode not in ("gate_failed", "gate_abort_disconnect") and cfg["template_wav"]:
        os.makedirs(os.path.dirname(output_path), exist_ok=True)
        shutil.copyfile(cfg["template_wav"], output_path)
    if cfg["started_flag"]:
        open(cfg["started_flag"], "w").write("1")
    send({{"jsonrpc": "2.0", "method": "encode.progress", "params": {{"percent": 15 if mode == "wait_eof" else 50}}}})
    if mode == "wait_eof":
        abort_evt.wait(30.0)
        return
    if mode == "gate_late_abort_refusal_first":
        refused_evt.wait(5.0)
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "ok"}}}})
        return
    if mode.startswith("gate_") and cfg["release_flag"]:
        while not os.path.exists(cfg["release_flag"]) and not abort_evt.is_set():
            abort_evt.wait(0.02)
    if abort_evt.is_set() and mode == "gate_abort":
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "aborted"}}}})
        return
    if mode == "gate_crash":
        os._exit(137)
    if mode == "gate_malformed":
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "bogus"}}}})
        return
    if mode == "gate_failed":
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "failed", "error": "injected encode failure"}}}})
        return
    send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "ok"}}}})
    finished_evt.set()

while True:
    headers = {{}}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            abort_evt.set()
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b":", 1)
        headers[k.strip().lower()] = int(v.strip())
    body = json.loads(sys.stdin.buffer.read(headers[b"content-length"]))
    rid = body.get("id")
    method = body.get("method")
    params = body.get("params") or {{}}
    if method == "core.hello":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"protocol": 2, "version": "0.1.0", "capabilities": ["encode", "passthrough", "notifications"]}}}})
    elif method == "encode.probe":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"available": True, "version": "fake", "path": "/usr/bin/ffmpeg"}}}})
    elif method == "encode.encoders":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"encoders": [{{"name": "libopus", "description": "Opus", "common": True, "lossless": False}}]}}}})
    elif method == "encode.source":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"channels": 2, "bitrate": 1536000, "durationMs": 2000}}}})
    elif method == "encode.run":
        abort_evt.clear()
        finished_evt.clear()
        refused_evt.clear()
        if cfg["started_flag"] and os.path.exists(cfg["started_flag"]):
            os.remove(cfg["started_flag"])
        output_path = params["output"]
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"started": True}}}})
        threading.Thread(target=worker, args=(output_path,), daemon=True).start()
    elif method == "encode.abort":
        mode = open(cfg["mode_file"]).read().strip() if cfg["mode_file"] else ""
        if mode == "gate_abort_disconnect":
            os._exit(137)
        if mode == "gate_late_abort_finished_first":
            finished_evt.wait(5.0)
            send({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32011, "message": "nothing is running"}}}})
            continue
        if mode == "gate_late_abort_refusal_first":
            send({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32011, "message": "nothing is running"}}}})
            refused_evt.set()
            continue
        abort_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
        if not cfg["mode_file"]:
            send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "aborted"}}}})
    elif method == "core.shutdown":
        abort_evt.set()
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"stopping": True}}}})
        break
"#,
        cfg_path.to_string_lossy()
    );
    make_executable(&script_path, &body);
    script_path
}

pub fn write_wav(path: &Path, samples: usize) {
    let data = vec![0u8; samples * 4];
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&192_000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(path, wav).expect("write wav");
}

pub fn format_client_error(label: &str, client: &mut Client, err: &CallError) -> String {
    if !matches!(err, CallError::Rpc(_)) {
        std::thread::sleep(Duration::from_millis(50));
        let tail = client.stderr_tail();
        if !tail.is_empty() {
            let start = tail.len().saturating_sub(60);
            return format!(
                "{label}: {err}\n--- {label} stderr tail ---\n{}",
                tail[start..].join("\n")
            );
        }
    }
    format!("{label}: {err}")
}

pub fn fuzz_config(
    source_file: &'static str,
    test_name: &'static str,
    default_cases: u32,
    default_max_shrink_iters: u32,
) -> (Config, u64) {
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = default_cases;
    }
    if std::env::var_os("PROPTEST_MAX_SHRINK_ITERS").is_none() {
        config.max_shrink_iters = default_max_shrink_iters;
    }
    config.source_file = Some(source_file);
    config.test_name = Some(test_name);
    if config.failure_persistence.is_some() {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        )));
    }

    let seed = match config.rng_seed {
        RngSeed::Fixed(s) => s,
        RngSeed::Random => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u128(nanos);
            hasher.write_u32(std::process::id());
            let s = hasher.finish();
            config.rng_seed = RngSeed::Fixed(s);
            s
        }
    };

    (config, seed)
}
