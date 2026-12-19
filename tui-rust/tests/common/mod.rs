#![allow(dead_code)]

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
        send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "ok", "output": output_path, "bytes": (os.path.getsize(output_path) if os.path.exists(output_path) else 1)}}}})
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
    send({{"jsonrpc": "2.0", "method": "encode.finished", "params": {{"status": "ok", "output": output_path, "bytes": (os.path.getsize(output_path) if os.path.exists(output_path) else 1)}}}})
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
        mode = open(cfg["mode_file"]).read().strip() if cfg["mode_file"] and os.path.exists(cfg["mode_file"]) else ""
        if params.get("detailed") and mode == "fail_detailed_encoders":
            send({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32010, "message": "probe failed"}}}})
        elif params.get("detailed") and mode == "crash_detailed_encoders":
            os._exit(137)
        else:
            send({{"jsonrpc": "2.0", "id": rid, "result": {{"encoders": [{{"name": "libopus", "description": "Opus", "common": True, "lossless": False}}]}}}})
    elif method == "encode.source":
        send({{"jsonrpc": "2.0", "id": rid, "result": {{"channels": 2, "layout": "stereo", "bitrate": 1536000, "durationMs": 2000}}}})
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

pub fn write_mono_square_wav(path: &Path, amplitude: i16, cycles: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(cycles * 4);
    let hi = amplitude.to_le_bytes();
    let lo = amplitude.saturating_neg().to_le_bytes();
    for _ in 0..cycles {
        data.extend_from_slice(&hi);
        data.extend_from_slice(&lo);
    }
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(path, wav).expect("write mono square wav");
    data
}

pub fn wav_data_chunk(wav: &[u8]) -> &[u8] {
    assert!(
        wav.len() >= 12 && &wav[0..4] == b"RIFF" && &wav[8..12] == b"WAVE",
        "not a RIFF/WAVE header (len={})",
        wav.len()
    );
    let mut pos = 12usize;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let len = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        let body_end = body_start
            .checked_add(len)
            .filter(|&end| end <= wav.len())
            .unwrap_or_else(|| {
                panic!(
                    "truncated RIFF chunk {:?} at offset {pos}",
                    String::from_utf8_lossy(id)
                )
            });
        if id == b"data" {
            return &wav[body_start..body_end];
        }
        pos = body_start + ((len + 1) & !1);
    }
    panic!("RIFF/WAVE missing data chunk (len={})", wav.len());
}

fn try_run_command_bounded(cmd: &mut Command, timeout: Duration) -> Result<Output, String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("failed to spawn: {e}"))?;
    let mut out_pipe = child.stdout.take().expect("piped stdout");
    let mut err_pipe = child.stderr.take().expect("piped stderr");

    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let stdout = out_reader.join().unwrap_or_default();
                    let stderr = err_reader.join().unwrap_or_default();
                    return Err(format!(
                        "timed out after {timeout:?}\nstdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr),
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("wait failed: {e}"));
            }
        }
    };

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub fn run_command_bounded(cmd: &mut Command, timeout: Duration, label: &str) -> Output {
    try_run_command_bounded(cmd, timeout).unwrap_or_else(|err| panic!("{label}: {err}"))
}

pub fn tool_available(program: &str, args: &[&str]) -> bool {
    let mut cmd = Command::new(program);
    cmd.args(args);
    try_run_command_bounded(&mut cmd, Duration::from_secs(10))
        .is_ok_and(|out| out.status.success())
}

pub fn ffmpeg_has_encoder(encoder: &str) -> bool {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-encoders"]);
    let Ok(output) = try_run_command_bounded(&mut cmd, Duration::from_secs(10)) else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let mut tokens = line.split_whitespace();
        matches!(
            (tokens.next(), tokens.next()),
            (Some(flags), Some(name)) if flags.starts_with('A') && name == encoder
        )
    })
}

pub fn decode_audio_stream_pcm(path: &Path, map_spec: &str) -> (usize, Vec<f32>) {
    let mut probe_cmd = Command::new("ffprobe");
    probe_cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            map_spec.strip_prefix("0:").unwrap_or(map_spec),
            "-show_entries",
            "stream=channels",
            "-of",
            "json",
        ])
        .arg(path);
    let probe = run_command_bounded(
        &mut probe_cmd,
        Duration::from_secs(30),
        &format!("ffprobe {}", path.display()),
    );
    assert!(
        probe.status.success(),
        "ffprobe failed on {} ({}):\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        probe.status,
        String::from_utf8_lossy(&probe.stdout),
        String::from_utf8_lossy(&probe.stderr),
    );
    let probed: serde_json::Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let channels = probed["streams"][0]["channels"]
        .as_u64()
        .expect("channels in ffprobe") as usize;

    let mut decode_cmd = Command::new("ffmpeg");
    decode_cmd
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", map_spec, "-f", "f32le", "-"]);
    let decoded = run_command_bounded(
        &mut decode_cmd,
        Duration::from_secs(30),
        &format!("ffmpeg decode {} ({map_spec})", path.display()),
    );
    assert!(
        decoded.status.success(),
        "ffmpeg decode failed on {} ({}):\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        decoded.status,
        String::from_utf8_lossy(&decoded.stdout),
        String::from_utf8_lossy(&decoded.stderr),
    );
    let samples = decoded
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    (channels, samples)
}

pub fn tone_energy(samples: &[f32], channels: usize, sample_rate: f64, freq_hz: f64) -> f64 {
    let frames = samples.len() / channels;
    let omega = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
    let (mut cos_sum, mut sin_sum) = (0.0_f64, 0.0_f64);
    for frame in 0..frames {
        let mut mono = 0.0_f64;
        for ch in 0..channels {
            mono += f64::from(samples[frame * channels + ch]);
        }
        mono /= channels as f64;
        let phase = omega * (frame as f64);
        cos_sum += mono * phase.cos();
        sin_sum += mono * phase.sin();
    }
    (cos_sum * cos_sum + sin_sum * sin_sum).sqrt()
}

pub fn check_dominant_tone(
    samples: &[f32],
    channels: usize,
    sample_rate: f64,
    wanted_hz: f64,
    other_hz: f64,
    min_frames: usize,
    label: &str,
) -> Result<(), String> {
    if channels == 0 {
        return Err(format!("{label}: zero channels"));
    }
    let frames = samples.len() / channels;
    if frames < min_frames {
        return Err(format!("{label}: expected >= {min_frames} frames, got {frames}"));
    }
    let mid = frames / 2;
    let windows = [
        ("early", &samples[..mid * channels]),
        ("late", &samples[mid * channels..frames * channels]),
    ];
    for (name, slice) in windows {
        let win_frames = slice.len() / channels;
        let rms = (slice
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / slice.len() as f64)
            .sqrt();
        if rms <= 1e-3 {
            return Err(format!(
                "{label} ({name}, {win_frames} frames): unexpectedly silent (rms={rms})"
            ));
        }
        let wanted = tone_energy(slice, channels, sample_rate, wanted_hz);
        let other = tone_energy(slice, channels, sample_rate, other_hz);
        if wanted <= other * 10.0 {
            return Err(format!(
                "{label} ({name}): wanted {wanted_hz} Hz ({wanted}) did not exceed {other_hz} Hz ({other}) by 10x"
            ));
        }
    }
    Ok(())
}

pub fn assert_dominant_tone(
    samples: &[f32],
    channels: usize,
    sample_rate: f64,
    wanted_hz: f64,
    other_hz: f64,
    min_frames: usize,
    label: &str,
) {
    if let Err(reason) =
        check_dominant_tone(samples, channels, sample_rate, wanted_hz, other_hz, min_frames, label)
    {
        panic!("{reason}");
    }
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
