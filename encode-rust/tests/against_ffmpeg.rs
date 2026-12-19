//! The sidecar, driven the way a front-end drives it: a real process, real
//! ffmpeg, a real file.
//!
//! Everything here is skipped when there is no ffmpeg, because the point of
//! `encode.probe` is that a machine without one is a supported machine.
//! Fake-ffmpeg lifecycle stress tests live in `server_lifecycle.rs`.

use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

fn skip_or_fail(reason: &str) {
    if matches!(
        std::env::var("MTX_STRICT_TESTS").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes" | "YES")
    ) {
        panic!("MTX_STRICT_TESTS=1 refused silent skip: {reason}");
    }
    eprintln!("skipped: {reason}");
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mtx-encode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Sidecar {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: i64,
    notifications: Vec<Value>,
}

impl Sidecar {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mtx-encode"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the sidecar should start");

        let input = child.stdin.take().expect("stdin");
        let output = BufReader::new(child.stdout.take().expect("stdout"));

        Self {
            child,
            input,
            output,
            id: 0,
            notifications: Vec::new(),
        }
    }

    /// Sends, then reads until the *reply* arrives, keeping whatever
    /// notifications overtake it. That is the case a naive client gets wrong.
    fn call(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let body = serde_json::to_vec(
            &json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params }),
        )
        .unwrap();

        rpc_framing::write_frame(&mut self.input, &body).expect("writing");
        self.input.flush().expect("flushing");

        loop {
            let message = self.read();

            if message.get("id").is_some_and(|id| !id.is_null()) {
                return message;
            }

            self.notifications.push(message);
        }
    }

    fn read(&mut self) -> Value {
        let body = rpc_framing::read_frame(&mut self.output).expect("reading frame");
        serde_json::from_slice(&body).expect("JSON")
    }

    /// Reads until the named notification arrives, consuming it once returned.
    fn wait_for(&mut self, method: &str) -> Value {
        if let Some(index) = self
            .notifications
            .iter()
            .position(|note| note["method"] == method)
        {
            return self.notifications.remove(index);
        }

        for _ in 0..600 {
            let message = self.read();
            if message["method"] == method {
                return message;
            }

            self.notifications.push(message);
        }

        panic!("no {method} arrived");
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn require_ffmpeg(sidecar: &mut Sidecar) -> bool {
    let available = sidecar.call("encode.probe", json!({}))["result"]["available"]
        .as_bool()
        .unwrap_or(false);
    if !available {
        skip_or_fail("no ffmpeg");
    }
    available
}

fn run_ffmpeg(args: &[&str], out: &Path) -> bool {
    Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(args)
        .arg(out)
        .status()
        .is_ok_and(|s| s.success())
}

/// What ffprobe says about a file, as JSON. Asked of ffmpeg's own tool rather
/// than of mkvtoolnix, so these tests stay independent of it.
fn probed(path: &Path, of: &str) -> Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-of", "json", "-show_entries", of])
        .arg(path)
        .output()
        .expect("ffprobe should run");

    serde_json::from_slice(&output.stdout).expect("ffprobe should answer in JSON")
}

fn ffprobe_audio_stream(path: &Path) -> (u64, String) {
    let json = probed(path, "stream=channels,codec_name");
    let stream = &json["streams"][0];
    (
        stream["channels"].as_u64().expect("channel count"),
        stream["codec_name"]
            .as_str()
            .expect("codec name")
            .to_owned(),
    )
}

#[test]
fn it_announces_what_it_can_do() {
    let mut sidecar = Sidecar::start();
    let hello = sidecar.call("core.hello", json!({}));

    assert_eq!(hello["result"]["protocol"], encode_protocol::PROTOCOL_VERSION);

    let capabilities = hello["result"]["capabilities"]
        .as_array()
        .expect("capabilities")
        .clone();
    assert!(capabilities.contains(&json!("encode")), "{capabilities:?}");

    // A build that can copy a stream but has no encoders is still useful, so
    // the two are announced separately.
    assert!(
        capabilities.contains(&json!("passthrough")),
        "{capabilities:?}"
    );
    assert!(
        capabilities.contains(&json!("notifications")),
        "{capabilities:?}"
    );

    // An unknown method is an error the session survives.
    assert_eq!(
        sidecar.call("encode.nonsense", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        sidecar.call("core.hello", json!({}))["result"]["protocol"],
        encode_protocol::PROTOCOL_VERSION,
        "and it still answers"
    );
}

#[test]
fn a_pass_through_copies_the_stream() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = ScratchDir::new("passthrough");
    let source = directory.path().join("source.mka");
    assert!(
        run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "3", "-c:a", "flac"],
            &source,
        ),
        "the fixture should be made"
    );
    let output = directory.path().join("copy.mka");

    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": output.to_string_lossy(),
            "durationMs": 3_000
        }),
    );

    assert_eq!(started["result"]["started"], true, "{started}");
    assert!(
        started["result"]["arguments"]
            .as_array()
            .is_some_and(|args| args.contains(&json!("copy"))),
        "a pass-through should copy: {started}"
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");
    assert!(output.exists(), "it should have produced a file");
    assert!(
        finished["params"]["bytes"].as_u64().unwrap_or(0) > 0,
        "and said how big it is: {finished}"
    );

    let progress: Vec<i64> = sidecar
        .notifications
        .iter()
        .filter(|note| note["method"] == "encode.progress")
        .filter_map(|note| note["params"]["percent"].as_i64())
        .collect();

    assert!(
        progress.windows(2).all(|pair| pair[0] <= pair[1]),
        "progress went backwards: {progress:?}"
    );

    let packet_hashes = |path: &Path| -> Vec<String> {
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_packets",
                "-show_entries",
                "packet=data_hash",
                "-show_data_hash",
                "sha256",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .expect("ffprobe packet hashes should run");
        assert!(
            probe.status.success(),
            "ffprobe failed on {} ({}): {}",
            path.display(),
            probe.status,
            String::from_utf8_lossy(&probe.stderr)
        );
        let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe packet json");
        let packets = parsed["packets"].as_array().expect("packets array");
        assert!(
            packets.len() > 1,
            "expected more than one packet in {}: got {}",
            path.display(),
            packets.len()
        );
        packets
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let hash = p["data_hash"]
                    .as_str()
                    .unwrap_or_else(|| panic!("packet {i} in {} missing data_hash: {p}", path.display()));
                assert!(!hash.is_empty(), "empty data_hash at packet {i}");
                hash.to_owned()
            })
            .collect()
    };

    let expected_hashes = packet_hashes(&source);
    let actual_hashes = packet_hashes(&output);
    assert_eq!(
        actual_hashes, expected_hashes,
        "stream-copied packets did not match source packet hashes ({} vs {} packets)",
        actual_hashes.len(),
        expected_hashes.len()
    );
}

#[test]
fn a_re_encoded_track_comes_out_as_a_track() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = ScratchDir::new("just-the-track");
    let chapters = directory.path().join("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\ntitle=A Film\n\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=Opening\n\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1500\nEND=3000\ntitle=Middle\n",
    )
    .expect("writing the chapters");

    let source = directory.path().join("film.mkv");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo",
                "-i", chapters.to_str().unwrap(),
                "-t", "3", "-map_metadata", "1", "-c:a", "flac",
                "-metadata:s:a:0", "language=eng",
                "-metadata:s:a:0", "title=Surround",
                "-metadata:s:a:0", "BPS=4000000",
                "-metadata:s:a:0", "NUMBER_OF_BYTES=999999999",
            ],
            &source,
        ),
        "the fixture should be made"
    );
    let output = directory.path().join("track.mka");

    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "codec": "libopus",
            "bitrate": "96k",
            "output": output.to_string_lossy(),
            "durationMs": 3_000
        }),
    );
    assert_eq!(started["result"]["started"], true, "{started}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");

    let chapters = probed(&output, "chapter")
        .get("chapters")
        .cloned()
        .unwrap_or(json!([]));
    assert_eq!(chapters, json!([]), "the film's chapters came with the track");

    let format = probed(&output, "format_tags");
    assert_eq!(
        format["format"]["tags"]["title"].as_str(),
        None,
        "the film's title came with the track: {format}"
    );

    let streams = probed(&output, "stream_tags");
    let tags = &streams["streams"][0]["tags"];
    assert_eq!(tags["language"].as_str(), Some("eng"), "the language was lost: {streams}");
    assert_eq!(tags["title"].as_str(), Some("Surround"), "the track's name was lost: {streams}");

    // Stale mkvmerge statistics must not be copied to the re-encoded output.
    assert_eq!(tags["NUMBER_OF_BYTES"].as_str(), None, "a stale size came through: {streams}");
    assert_eq!(tags["BPS"].as_str(), None, "a stale bitrate came through: {streams}");
}

#[test]
fn a_failure_leaves_nothing_behind() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = ScratchDir::new("failure");
    let output = directory.path().join("never.mka");

    // 1. Missing input fails preflight cleanly without starting a worker or creating output.
    let refused = sidecar.call(
        "encode.run",
        json!({
            "source": directory.path().join("absent.mka").to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": output.to_string_lossy()
        }),
    );
    assert_eq!(refused["error"]["code"], -32602, "missing source must refuse preflight: {refused}");
    assert!(!output.exists(), "refusal must not leave anything at the output path");
    assert_eq!(sidecar.call("encode.state", json!({}))["result"]["encoding"], false);

    // 2. Real ffmpeg failure after worker start also cleans up and leaves nothing behind.
    let valid_source = directory.path().join("source.mka");
    assert!(
        run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "1", "-c:a", "flac"],
            &valid_source,
        ),
        "the fixture should be made"
    );
    let bad_output = directory.path().join("out.nosuchfmt");
    let started = sidecar.call(
        "encode.run",
        json!({
            "source": valid_source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "codec": "flac",
            "output": bad_output.to_string_lossy()
        }),
    );
    assert_eq!(started["result"]["started"], true, "it starts, and fails: {started}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "failed", "{finished}");
    assert!(!bad_output.exists(), "nothing should be left at the output path");

    let error = finished["params"]["error"].as_str().unwrap_or_default();
    assert!(!error.is_empty(), "the failure should say why: {finished}");
    assert_eq!(sidecar.call("encode.state", json!({}))["result"]["encoding"], false);
}

#[test]
fn a_side_surround_source_encodes_rather_than_being_refused() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = ScratchDir::new("side-surround");
    let source = directory.path().join("side.mka");
    let target = directory.path().join("side.opus.mka");

    if !run_ffmpeg(
        &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=5.1(side)", "-t", "1", "-c:a", "flac"],
        &source,
    ) {
        skip_or_fail("ffmpeg would not make a 5.1(side) source");
        return;
    }

    sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": target.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "384k",
        }),
    );

    let finished = sidecar.wait_for("encode.finished")["params"].clone();
    assert_eq!(finished["status"], "ok", "a 5.1(side) source was refused: {finished}");
    assert!(target.is_file(), "it reported ok and produced nothing");

    let (channels, _) = ffprobe_audio_stream(&target);
    assert_eq!(channels, 6, "the surround channels were lost");
}

#[test]
fn audio_index_selects_the_intended_audio_stream_even_when_track_diverges() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = ScratchDir::new("audio-index");
    let source = directory.path().join("multi.mp4");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "color=c=black:s=64x64:d=1",
                "-f", "lavfi", "-i", "anullsrc=channel_layout=mono:sample_rate=48000:d=1",
                "-f", "lavfi", "-i", "anullsrc=channel_layout=stereo:sample_rate=48000:d=1",
                "-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0",
                "-c:v", "mpeg4", "-c:a", "aac",
            ],
            &source,
        ),
        "ffmpeg failed to create fixture"
    );

    // Video-only MP4 has 0 audio streams: audio-ordinal 0 is refused cleanly by both encode.source and encode.run.
    let video_only = directory.path().join("video_only.mp4");
    assert!(
        run_ffmpeg(
            &["-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.5", "-c:v", "mpeg4"],
            &video_only,
        ),
        "ffmpeg failed to create video-only fixture"
    );
    let wrong_out = directory.path().join("wrong.mka");
    let refused = sidecar.call(
        "encode.run",
        json!({
            "source": video_only,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": wrong_out.to_string_lossy()
        }),
    );
    assert_eq!(refused["error"]["code"], -32602, "video-only file has no audio: {refused}");
    assert!(!wrong_out.exists(), "a refused run reserved an output anyway");

    let probed_video = sidecar.call(
        "encode.source",
        json!({
            "source": video_only,
            "selector": { "kind": "audio-ordinal", "index": 0 }
        }),
    );
    assert_eq!(probed_video["error"]["code"], -32602, "{probed_video}");

    // `audio-ordinal` 1 selects stream 0:2 (stereo), skipping video stream 0:0 and mono stream 0:1.
    let probed = sidecar.call(
        "encode.source",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 1 }
        }),
    );
    assert_eq!(probed["result"]["channels"], 2, "audio-ordinal 1 must probe stereo stream: {probed}");

    let oob_src = sidecar.call(
        "encode.source",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 2 }
        }),
    );
    assert_eq!(oob_src["error"]["code"], -32602, "expected -32602: {oob_src}");

    let oob_out = directory.path().join("oob.mka");
    let oob_run = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 2 },
            "output": oob_out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        }),
    );
    assert_eq!(oob_run["error"]["code"], -32602, "expected -32602: {oob_run}");
    assert!(!oob_out.exists(), "refused oob run created output");

    let output = directory.path().join("second-audio.mka");
    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 1 },
            "output": output.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        }),
    );
    assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
    let args: Vec<String> = serde_json::from_value(started["result"]["arguments"].clone()).expect("arguments");
    let map_pos = args.iter().position(|arg| arg == "-map").expect("-map argument");
    assert_eq!(args.get(map_pos + 1).map(String::as_str), Some("0:2"), "{args:?}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");
    assert!(output.exists(), "output file should be created");

    // `audio-ordinal` 0 selects stream 0:1 (mono).
    let first_out = directory.path().join("first-audio.mka");
    let first = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": first_out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        }),
    );
    assert!(first["result"]["started"].as_bool().unwrap_or(false), "{first}");
    let first_args: Vec<String> = serde_json::from_value(first["result"]["arguments"].clone()).expect("arguments");
    let first_map_pos = first_args.iter().position(|arg| arg == "-map").expect("-map argument");
    assert_eq!(first_args.get(first_map_pos + 1).map(String::as_str), Some("0:1"), "{first_args:?}");
    let finished_first = sidecar.wait_for("encode.finished");
    assert_eq!(finished_first["params"]["status"], "ok", "{finished_first}");
}

#[test]
fn quad_and_high_rate_audio_encode_cleanly() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let encoders = listing["result"]["encoders"].as_array().expect("encoders array");
    let has_encoder = |name: &str| encoders.iter().any(|enc| enc["name"].as_str() == Some(name));

    let directory = ScratchDir::new("quad-96k");
    let source = directory.path().join("quad96k.mka");
    assert!(
        run_ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=f=220:r=96000:d=0.3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:r=96000:d=0.3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=660:r=96000:d=0.3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=880:r=96000:d=0.3",
                "-filter_complex",
                "[0:a][1:a][2:a][3:a]join=inputs=4:channel_layout=quad[aout]",
                "-map",
                "[aout]",
                "-c:a",
                "flac",
            ],
            &source,
        ),
        "ffmpeg failed to create non-silent 96 kHz quad fixture"
    );

    let probed_96k = sidecar.call(
        "encode.source",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 0 }
        }),
    );
    assert_eq!(
        probed_96k["result"]["sampleRate"], 96_000,
        "expected encode.source to report 96000 Hz sampleRate: {probed_96k}"
    );

    if has_encoder("libopus") {
        let out = directory.path().join("quad.opus.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": source,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out.to_string_lossy(),
                "codec": "libopus",
                "bitrate": "192k"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        let (channels, codec) = ffprobe_audio_stream(&out);
        assert_eq!(channels, 4);
        assert_eq!(codec, "opus");
        let samples = decode_f32_pcm(&out);
        let expected_freqs = [220.0, 440.0, 660.0, 880.0];
        for (ch, &target_hz) in expected_freqs.iter().enumerate() {
            let own = channel_tone_energy(&samples, 4, ch, 48_000.0, target_hz);
            assert!(
                own > 20.0,
                "libopus dropped or attenuated quad channel {ch} at {target_hz} Hz (energy={own})"
            );
            for (other_ch, &other_hz) in expected_freqs.iter().enumerate() {
                if other_ch != ch {
                    let bleed = channel_tone_energy(&samples, 4, ch, 48_000.0, other_hz);
                    assert!(
                        own > bleed * 5.0,
                        "libopus permuted/bled quad channel {ch}: {target_hz} Hz energy={own} vs {other_hz} Hz energy={bleed}"
                    );
                }
            }
        }
    }

    if has_encoder("aac_at") {
        // CoreAudio silently zeroes quad BL/BR channels; sidecar must refuse it.
        let refused_quad = directory.path().join("quad.aac_at.mka");
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": source,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_quad.to_string_lossy(),
                "codec": "aac_at",
                "bitrate": "256k"
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "expected aac_at quad refusal: {err}");
        assert!(!refused_quad.exists());

        // 96 kHz stereo encodes cleanly on aac_at with non-silent output.
        let stereo96 = directory.path().join("stereo96k.mka");
        assert!(run_ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:r=96000:d=0.3",
                "-ac",
                "2",
                "-c:a",
                "flac",
            ],
            &stereo96,
        ));
        let out_stereo = directory.path().join("stereo96.aac_at.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": stereo96,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out_stereo.to_string_lossy(),
                "codec": "aac_at",
                "bitrate": "128k"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        let (channels, codec) = ffprobe_audio_stream(&out_stereo);
        assert_eq!(channels, 2);
        assert_eq!(codec, "aac");
        let probed_out = sidecar.call(
            "encode.source",
            json!({
                "source": out_stereo,
                "selector": { "kind": "audio-ordinal", "index": 0 }
            }),
        );
        assert_eq!(
            probed_out["result"]["sampleRate"], 48_000,
            "expected aac_at 96k source to resample to 48000 Hz: {probed_out}"
        );
    }

    if has_encoder("alac_at") {
        // 24-bit FLAC must be refused by 16-bit-only alac_at.
        let flac24 = directory.path().join("src24.mka");
        assert!(run_ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:r=48000:d=0.2",
                "-sample_fmt",
                "s32",
                "-c:a",
                "flac",
                "-bits_per_raw_sample",
                "24",
            ],
            &flac24,
        ));
        let refused_24 = directory.path().join("out24.alac_at.mka");
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": flac24,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_24.to_string_lossy(),
                "codec": "alac_at"
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "expected alac_at 24-bit refusal: {err}");
        let msg = err["error"]["message"].as_str().unwrap_or_default();
        assert!(
            msg.contains("16-bit") && msg.contains("24-bit") && msg.contains("truncate"),
            "unexpected alac_at 24-bit refusal message: {msg}"
        );
        assert!(!refused_24.exists());
    }

    if has_encoder("libopus") {
        // 2.1 source carries LFE; libopus would drop LFE if mapped to 3.0, so refuse.
        let src_21 = directory.path().join("src21.mka");
        assert!(run_ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=2.1",
                "-t",
                "0.2",
                "-c:a",
                "flac",
            ],
            &src_21,
        ));
        let refused_21 = directory.path().join("out21.opus.mka");
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": src_21,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_21.to_string_lossy(),
                "codec": "libopus",
                "bitrate": "128k"
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "expected libopus 2.1 refusal: {err}");
        assert!(!refused_21.exists());
    }

    // Bitrate is refused on stream copy and lossless flac.
    let refused_br = directory.path().join("refused_br.mka");
    for params in [
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused_br.to_string_lossy(),
            "bitrate": "128k"
        }),
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused_br.to_string_lossy(),
            "codec": "flac",
            "bitrate": "320k"
        }),
    ] {
        let err = sidecar.call("encode.run", params);
        assert_eq!(err["error"]["code"], -32602, "expected bitrate refusal: {err}");
        assert!(!refused_br.exists());
    }
}

#[test]
fn six_point_one_lossless_flac_skips_remix() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let list = listing["result"]["encoders"].as_array().expect("encoders array");
    assert!(!list.is_empty(), "a build with ffmpeg has audio encoders");
    assert!(
        list.iter().all(|entry| entry["name"].as_str().is_some_and(|name| !name.is_empty())),
        "encoder entries must carry non-empty names"
    );
    let has_flac = list.iter().any(|enc| enc["name"].as_str() == Some("flac"));
    if !has_flac {
        skip_or_fail("no flac encoder in ffmpeg build");
        return;
    }

    let directory = ScratchDir::new("6-1-flac");
    let source = directory.path().join("src61.wav");
    assert!(
        run_ffmpeg(&["-f", "lavfi", "-i", "anullsrc=r=48000:cl=6.1", "-t", "0.2"], &source),
        "ffmpeg failed to create 6.1 fixture"
    );

    let out = directory.path().join("out61.mka");
    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out.to_string_lossy(),
            "codec": "flac"
        }),
    );
    assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
    let args: Vec<String> = serde_json::from_value(started["result"]["arguments"].clone()).expect("arguments");
    assert!(!args.iter().any(|arg| arg == "-af"), "lossless 6.1 flac must skip -af: {args:?}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");
    let (channels, codec) = ffprobe_audio_stream(&out);
    assert_eq!(channels, 7);
    assert_eq!(codec, "flac");
}

fn write_pulse_flac(path: &Path, layout: &str, channels: usize) {
    let raw = path.with_extension("s32");
    let frames = 48_000usize;
    let mut pcm = vec![0u8; frames * channels * 4];
    let pulse = (0.25_f64 * f64::from(i32::MAX)) as i32;
    for ch in 0..channels {
        let frame = 1000 + 500 * ch;
        let offset = (frame * channels + ch) * 4;
        pcm[offset..offset + 4].copy_from_slice(&pulse.to_le_bytes());
    }
    std::fs::write(&raw, &pcm).expect("write raw s32 pulse fixture");
    let raw_str = raw.to_string_lossy().into_owned();
    assert!(
        run_ffmpeg(
            &[
                "-f", "s32le",
                "-ar", "48000",
                "-ch_layout", layout,
                "-i", &raw_str,
                "-c:a", "flac",
            ],
            path,
        ),
        "ffmpeg failed to create {layout} pulse FLAC"
    );
    let _ = std::fs::remove_file(&raw);
}

fn decode_f32_pcm(path: &Path) -> Vec<f32> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-"])
        .output()
        .expect("decode output PCM with ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg decode failed on {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn assert_pulse_preservation(encoded: &Path, expected_channels: usize) {
    let (channels_u64, _) = ffprobe_audio_stream(encoded);
    assert_eq!(channels_u64, expected_channels as u64, "channel count changed");
    let channels = channels_u64 as usize;
    let samples = decode_f32_pcm(encoded);
    let frames = samples.len() / channels;
    for ch in 0..channels {
        let center = 1000 + 500 * ch;
        let lo = center.saturating_sub(50);
        let hi = (center + 200).min(frames);
        let mut peaks = vec![0.0_f32; channels];
        for frame in lo..hi {
            for (c, peak) in peaks.iter_mut().enumerate() {
                let v = samples[frame * channels + c].abs();
                if v > *peak {
                    *peak = v;
                }
            }
        }
        assert!(
            peaks[ch] > 0.20,
            "pulse {ch} missing/attenuated in {}: {peaks:?}",
            encoded.display()
        );
        for (c, peak) in peaks.iter().enumerate() {
            if c != ch {
                assert!(
                    *peak < 0.01,
                    "pulse {ch} leaked into channel {c} of {}: {peaks:?}",
                    encoded.display()
                );
            }
        }
    }
}

#[test]
fn lossless_preserves_speaker_pulses_and_refuses_incompatible_remixes() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let list = listing["result"]["encoders"].as_array().expect("encoders");
    let has = |name: &str| list.iter().any(|enc| enc["name"].as_str() == Some(name));

    let dir = ScratchDir::new("pulse-channels");
    let src71 = dir.path().join("pulse71.flac");
    write_pulse_flac(&src71, "7.1", 8);

    // 1. Supported lossless pairing (7.1 -> flac) preserves all 8 independent speaker pulses.
    if has("flac") {
        let out = dir.path().join("out71.flac.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": src71,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out.to_string_lossy(),
                "codec": "flac"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        assert_pulse_preservation(&out, 8);
    }

    // 2. Incompatible lossless pairings (7.1 -> alac / alac_at) refuse cleanly with no output published.
    for lossless in ["alac", "alac_at"] {
        if has(lossless) {
            let out = dir.path().join(format!("out71.{lossless}.mka"));
            let refused = sidecar.call(
                "encode.run",
                json!({
                    "source": src71,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": out.to_string_lossy(),
                    "codec": lossless
                }),
            );
            assert_eq!(refused["error"]["code"], -32602, "{lossless} on 7.1 must be refused: {refused}");
            assert!(
                refused["error"]["message"].as_str().is_some_and(|m| {
                    if lossless == "alac_at" {
                        m.contains("16-bit") && m.contains("truncate")
                    } else {
                        m.contains("7.1")
                    }
                }),
                "{lossless} refusal should explain layout/truncation mismatch: {refused}"
            );
            assert!(!out.exists(), "{lossless} created output on refusal");
            assert_eq!(sidecar.call("encode.state", json!({}))["result"]["encoding"], false);
        }
    }

    // 3. Incompatible lossy 7.1 on aac_at refuses cleanly rather than remixing/dropping surrounds.
    if has("aac_at") {
        let out = dir.path().join("out71.aac_at.mka");
        let refused = sidecar.call(
            "encode.run",
            json!({
                "source": src71,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out.to_string_lossy(),
                "codec": "aac_at",
                "bitrate": "512k"
            }),
        );
        assert_eq!(refused["error"]["code"], -32602, "aac_at on 7.1 must be refused: {refused}");
        assert!(!out.exists(), "aac_at created output on refusal");
    }

    // 4. Supported lossless pairing on alac (5.1) preserves all 6 independent speaker pulses.
    if has("alac") {
        let src51 = dir.path().join("pulse51.flac");
        write_pulse_flac(&src51, "5.1", 6);
        let out = dir.path().join("out51.alac.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": src51,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out.to_string_lossy(),
                "codec": "alac"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        assert_pulse_preservation(&out, 6);
    }
}

fn channel_tone_energy(
    samples: &[f32],
    channels: usize,
    target_channel: usize,
    sample_rate: f64,
    freq_hz: f64,
) -> f64 {
    let frames = samples.len() / channels;
    let omega = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
    let (mut cos_sum, mut sin_sum) = (0.0_f64, 0.0_f64);
    for frame in 0..frames {
        let sample = f64::from(samples[frame * channels + target_channel]);
        let phase = omega * (frame as f64);
        cos_sum += sample * phase.cos();
        sin_sum += sample * phase.sin();
    }
    (cos_sum * cos_sum + sin_sum * sin_sum).sqrt()
}

fn tone_energy(samples: &[f32], channels: usize, sample_rate: f64, freq_hz: f64) -> f64 {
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

#[test]
fn mpeg_ps_vob_resolves_and_encodes_requested_audio_stream_by_identity() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let list = listing["result"]["encoders"].as_array().expect("encoders");
    let has = |name: &str| list.iter().any(|enc| enc["name"].as_str() == Some(name));
    if !has("libopus") {
        skip_or_fail("no libopus encoder in ffmpeg build");
        return;
    }

    let dir = ScratchDir::new("vob-stream-id");
    let vob = dir.path().join("two.vob");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=330:r=48000:d=1",
                "-f", "lavfi", "-i", "sine=f=880:r=48000:d=1",
                "-map", "0:a:0", "-map", "1:a:0",
                "-c:a:0", "mp2", "-ac:a:0", "1", "-b:a:0", "192k",
                "-c:a:1", "ac3", "-ac:a:1", "2", "-b:a:1", "384k",
                "-f", "vob",
            ],
            &vob,
        ),
        "ffmpeg failed to create two.vob"
    );

    // mkvmerge sorts AC-3 before MP2 (opposite of ffmpeg's packet-discovery order):
    // tagged MPEG-PS selectors resolve each stream unambiguously.
    let src_ac3 = sidecar.call(
        "encode.source",
        json!({
            "source": vob,
            "selector": { "kind": "mpeg-ps", "streamId": 0xbd, "subStreamId": 0x80 }
        }),
    );
    assert_eq!(src_ac3["result"]["channels"], 2, "{src_ac3}");

    let src_mp2 = sidecar.call(
        "encode.source",
        json!({
            "source": vob,
            "selector": { "kind": "mpeg-ps", "streamId": 0xc0 }
        }),
    );
    assert_eq!(src_mp2["result"]["channels"], 1, "{src_mp2}");

    // Encode AC-3 (0xbd/0x80, 880 Hz stereo).
    let out_ac3 = dir.path().join("out_ac3.mka");
    let run_ac3 = sidecar.call(
        "encode.run",
        json!({
            "source": vob,
            "selector": { "kind": "mpeg-ps", "streamId": 0xbd, "subStreamId": 0x80 },
            "output": out_ac3.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "128k"
        }),
    );
    assert!(run_ac3["result"]["started"].as_bool().unwrap_or(false), "{run_ac3}");
    assert_eq!(sidecar.wait_for("encode.finished")["params"]["status"], "ok");
    let (ch_ac3, _) = ffprobe_audio_stream(&out_ac3);
    assert_eq!(ch_ac3, 2);
    let pcm_ac3 = decode_f32_pcm(&out_ac3);
    let e880 = tone_energy(&pcm_ac3, 2, 48_000.0, 880.0);
    let e330 = tone_energy(&pcm_ac3, 2, 48_000.0, 330.0);
    assert!(e880 > e330 * 10.0, "expected 880 Hz AC-3 tone, got e880={e880} e330={e330}");

    // Encode MP2 (0xc0, 330 Hz mono).
    let out_mp2 = dir.path().join("out_mp2.mka");
    let run_mp2 = sidecar.call(
        "encode.run",
        json!({
            "source": vob,
            "selector": { "kind": "mpeg-ps", "streamId": 0xc0 },
            "output": out_mp2.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        }),
    );
    assert!(run_mp2["result"]["started"].as_bool().unwrap_or(false), "{run_mp2}");
    assert_eq!(sidecar.wait_for("encode.finished")["params"]["status"], "ok");
    let (ch_mp2, _) = ffprobe_audio_stream(&out_mp2);
    assert_eq!(ch_mp2, 1);
    let pcm_mp2 = decode_f32_pcm(&out_mp2);
    let e330_mp2 = tone_energy(&pcm_mp2, 1, 48_000.0, 330.0);
    let e880_mp2 = tone_energy(&pcm_mp2, 1, 48_000.0, 880.0);
    assert!(e330_mp2 > e880_mp2 * 10.0, "expected 330 Hz MP2 tone, got e330={e330_mp2} e880={e880_mp2}");

    // Nonexistent substream refuses cleanly with -32602 rather than falling back.
    let missing_out = dir.path().join("missing.mka");
    let refused = sidecar.call(
        "encode.run",
        json!({
            "source": vob,
            "selector": { "kind": "mpeg-ps", "streamId": 0xbd, "subStreamId": 0x85 },
            "output": missing_out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "128k"
        }),
    );
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    assert!(!missing_out.exists(), "missing identity must not produce output");
}

#[test]
fn ogg_opus_preserves_positive_start_offset() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("ogg-opus-offset");
    let source = dir.path().join("opus_2s.ogg");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
                "-c:a", "libopus", "-output_ts_offset", "2.000",
            ],
            &source,
        ),
        "could not build Ogg/Opus 2s offset fixture"
    );

    let out = dir.path().join("reencoded.mka");
    let run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "96k"
        }),
    );
    assert!(run["result"]["started"].as_bool().unwrap_or(false), "{run}");
    assert_eq!(sidecar.wait_for("encode.finished")["params"]["status"], "ok");

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=start_time", "-of", "json"])
        .arg(&out)
        .output()
        .expect("ffprobe should run");
    assert!(probe.status.success());
    let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let start_time = parsed["streams"][0]["start_time"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .expect("start_time");
    assert!(
        (start_time - 2.0).abs() < 0.05,
        "Ogg/Opus start offset lost on re-encode: expected ~2.0s, got {start_time}"
    );
}

#[test]
fn mpeg_ts_preserves_positive_audio_relative_start_offset() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("mpegts-sync-offset");
    let source = dir.path().join("delayed_audio.ts");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "color=c=black:s=64x64:r=25:d=3",
                "-itsoffset", "1.5", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1.5",
                "-map", "0:v:0", "-map", "1:a:0",
                "-c:v", "mpeg2video", "-c:a", "ac3", "-b:a", "192k",
                "-f", "mpegts",
            ],
            &source,
        ),
        "could not build delayed-audio MPEG-TS fixture"
    );

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=start_time:stream=codec_type,id,start_time", "-of", "json"])
        .arg(&source)
        .output()
        .expect("ffprobe should run");
    assert!(probe.status.success());
    let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let fmt_start = parsed["format"]["start_time"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .expect("format start_time");
    let audio_stream = parsed["streams"]
        .as_array()
        .and_then(|s| s.iter().find(|st| st["codec_type"].as_str() == Some("audio")))
        .expect("audio stream in MPEG-TS");
    let audio_start = audio_stream["start_time"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .expect("audio start_time");
    let expected_offset = audio_start - fmt_start;
    assert!(
        expected_offset > 1.0,
        "expected delayed MPEG-TS audio relative offset > 1.0s, got {expected_offset}s (audio={audio_start}, fmt={fmt_start})"
    );
    let pid = u64::from_str_radix(
        audio_stream["id"].as_str().expect("hex PID").trim_start_matches("0x"),
        16,
    )
    .expect("valid hex PID");

    let out = dir.path().join("reencoded_ts_audio.mka");
    let run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": pid },
            "output": out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "96k"
        }),
    );
    assert!(run["result"]["started"].as_bool().unwrap_or(false), "{run}");
    assert_eq!(sidecar.wait_for("encode.finished")["params"]["status"], "ok");

    let out_probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=start_time", "-of", "json"])
        .arg(&out)
        .output()
        .expect("ffprobe output should run");
    assert!(out_probe.status.success());
    let out_parsed: Value = serde_json::from_slice(&out_probe.stdout).expect("ffprobe out json");
    let out_start = out_parsed["streams"][0]["start_time"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .expect("output start_time");
    assert!(
        (out_start - expected_offset).abs() < 0.05,
        "MPEG-TS audio sync offset lost on re-encode: expected ~{expected_offset:.3}s, got {out_start:.3}s"
    );
}

#[test]
fn mpeg_ts_stream_identity_resolves_second_pid_past_unselected_first() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("mpegts-pid-identity");
    let source = dir.path().join("opus_ac3.ts");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
                "-f", "lavfi", "-i", "sine=f=880:r=44100:d=1",
                "-map", "0:a", "-map", "1:a",
                "-c:a:0", "libopus",
                "-c:a:1", "ac3", "-ac:a:1", "2", "-b:a:1", "192k",
                "-f", "mpegts",
            ],
            &source,
        ),
        "could not build Opus+AC-3 MPEG-TS fixture"
    );

    // Probe ffmpeg for the actual hex PID of the second audio stream (#0:1 / AC-3).
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=index,codec_name,id", "-of", "json"])
        .arg(&source)
        .output()
        .expect("ffprobe should run");
    assert!(probe.status.success());
    let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let ac3_stream = parsed["streams"]
        .as_array()
        .and_then(|s| s.iter().find(|st| st["codec_name"].as_str() == Some("ac3")))
        .expect("AC-3 stream in ffprobe");
    let ac3_pid_str = ac3_stream["id"].as_str().expect("hex PID id");
    let ac3_pid = u64::from_str_radix(ac3_pid_str.trim_start_matches("0x"), 16)
        .expect("valid hex PID");

    let probed = sidecar.call(
        "encode.source",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": ac3_pid }
        }),
    );
    assert_eq!(
        probed["result"]["channels"].as_u64(),
        Some(2),
        "expected AC-3 PID 0x{ac3_pid:x} stereo channels (not mono Opus), got {probed}"
    );
    assert_eq!(probed["result"]["bitrate"].as_u64(), Some(192_000));

    let out = dir.path().join("ac3_reencoded.mka");
    let run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": ac3_pid },
            "output": out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "128k"
        }),
    );
    assert!(run["result"]["started"].as_bool().unwrap_or(false), "{run}");
    assert_eq!(sidecar.wait_for("encode.finished")["params"]["status"], "ok");

    let (channels, _) = ffprobe_audio_stream(&out);
    assert_eq!(channels, 2, "must re-encode stereo AC-3 PID rather than mono Opus PID");
}

#[test]
fn mpeg_ts_stream_identity_rejects_mismatched_codec_on_single_stream_pid() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("mpegts-codec-mismatch");
    let source = dir.path().join("single_ac3.ts");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
                "-c:a", "ac3", "-ac", "2", "-b:a", "192k",
                "-f", "mpegts",
            ],
            &source,
        ),
        "could not build single-AC-3 MPEG-TS fixture"
    );

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=id", "-of", "json"])
        .arg(&source)
        .output()
        .expect("ffprobe should run");
    assert!(probe.status.success());
    let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let pid_str = parsed["streams"][0]["id"].as_str().expect("hex PID id");
    let pid = u64::from_str_radix(pid_str.trim_start_matches("0x"), 16).expect("valid hex PID");

    let refused_source = sidecar.call(
        "encode.source",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": pid, "codec": "truehd" }
        }),
    );
    assert!(
        refused_source["error"].is_object(),
        "expected encode.source to reject mismatched codec truehd on AC-3 PID: {refused_source}"
    );
    let err_msg = refused_source["error"]["message"].as_str().unwrap_or_default();
    assert!(
        err_msg.contains("truehd"),
        "expected error mentioning requested codec, got {err_msg:?}"
    );

    let failed_out = dir.path().join("should_not_exist.mka");
    let refused_run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": pid, "codec": "truehd" },
            "output": failed_out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "96k"
        }),
    );
    assert!(
        refused_run["error"].is_object(),
        "expected encode.run preflight to reject mismatched codec truehd: {refused_run}"
    );
    assert!(!failed_out.exists(), "refused encode must not leave an output file");

    let ok_source = sidecar.call(
        "encode.source",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "mpeg-ts", "streamId": pid, "codec": "ac3" }
        }),
    );
    assert_eq!(ok_source["result"]["bitrate"].as_u64(), Some(192_000));
}

#[test]
fn reencode_fails_and_discards_stage_on_corrupt_aac_packets() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("corrupt-aac-xerror");
    let source = dir.path().join("damaged.mkv");
    assert!(
        run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=4",
                "-c:a", "aac", "-b:a", "128k",
            ],
            &source,
        ),
        "could not build AAC MKV fixture"
    );

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "packet=pos,size,pts_time", "-of", "json"])
        .arg(&source)
        .output()
        .expect("ffprobe should run");
    assert!(probe.status.success());
    let parsed: Value = serde_json::from_slice(&probe.stdout).expect("ffprobe json");
    let packets = parsed["packets"].as_array().expect("packets array");

    let mut data = std::fs::read(&source).expect("read MKV bytes");
    let mut zeroed = 0usize;
    for pkt in packets {
        let pts = pkt["pts_time"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .expect("pts_time");
        if (1.0..=2.0).contains(&pts) {
            let pos = pkt["pos"]
                .as_str()
                .and_then(|s| s.parse::<usize>().ok())
                .expect("packet pos");
            let size = pkt["size"]
                .as_str()
                .and_then(|s| s.parse::<usize>().ok())
                .expect("packet size");
            // SimpleBlock layout: 1-byte track vint (0x81) + 2-byte timecode + 1-byte flags.
            assert_eq!(data[pos], 0x81, "expected SimpleBlock track 1 vint at {pos}");
            for byte in &mut data[pos + 4..pos + 4 + size] {
                *byte = 0;
            }
            zeroed += 1;
        }
    }
    assert!(zeroed > 10, "expected packets to corrupt in [1s, 2s], got {zeroed}");
    std::fs::write(&source, &data).expect("write damaged MKV");

    let out = dir.path().join("damaged_aac.mka");
    let run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out.to_string_lossy(),
            "codec": "aac",
            "bitrate": "128k"
        }),
    );
    assert!(run["result"]["started"].as_bool().unwrap_or(false), "{run}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(
        finished["params"]["status"], "failed",
        "damaged AAC packets must fail under -xerror instead of publishing a gapped file: {finished}"
    );
    assert!(
        !finished["params"]["error"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "expected decoder error message: {finished}"
    );
    assert!(!out.exists(), "failed encode must not leave an output file");
}

#[test]
fn malformed_legacy_and_ambiguous_selectors_are_refused() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("bad-selectors");
    let source = dir.path().join("sample.mka");
    assert!(
        run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.5", "-c:a", "flac"],
            &source,
        ),
        "could not build FLAC fixture"
    );

    let out = dir.path().join("should_never_exist.mka");
    let bad_selectors = [
        json!({}),
        json!({ "track": 0 }),
        json!({ "audioIndex": 0 }),
        json!({ "track": 0, "audioIndex": 0 }),
        json!({ "selector": { "kind": "track-index", "index": 0 } }),
        json!({ "selector": { "kind": "audio-ordinal", "index": 0, "streamId": 189 } }),
        json!({ "selector": { "kind": "mpeg-ps", "streamId": 0xbd } }),
        json!({ "selector": { "kind": "mpeg-ts", "streamId": 0x101, "subStreamId": 0x80 } }),
        json!({ "selector": { "kind": "mpeg-ts", "streamId": 0x999 } }),
    ];

    for extra in &bad_selectors {
        let mut src_req = json!({ "source": source.to_string_lossy() });
        for (k, v) in extra.as_object().unwrap() {
            src_req[k] = v.clone();
        }
        let src_err = sidecar.call("encode.source", src_req.clone());
        assert_eq!(
            src_err["error"]["code"], -32602,
            "encode.source must refuse {extra}: {src_err}"
        );

        let mut run_req = json!({
            "source": source.to_string_lossy(),
            "output": out.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        });
        for (k, v) in extra.as_object().unwrap() {
            run_req[k] = v.clone();
        }
        let run_err = sidecar.call("encode.run", run_req);
        assert_eq!(
            run_err["error"]["code"], -32602,
            "encode.run must refuse {extra}: {run_err}"
        );
        assert!(!out.exists(), "refused selector {extra} created output");
    }

    // Also reject mixed legacy + selector payloads.
    let mixed_src = sidecar.call(
        "encode.source",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "track": 0
        }),
    );
    assert_eq!(mixed_src["error"]["code"], -32602, "{mixed_src}");

    let mixed_run = sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "audioIndex": 0,
            "output": out.to_string_lossy()
        }),
    );
    assert_eq!(mixed_run["error"]["code"], -32602, "{mixed_run}");
    assert!(!out.exists());
}

#[test]
fn downmixing_surround_to_stereo_and_51_works_and_refuses_invalid_targets() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("downmix");
    let src_71 = dir.path().join("surround71.mka");
    assert!(
        run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=r=48000:cl=7.1", "-t", "0.3", "-c:a", "flac"],
            &src_71,
        ),
        "could not build 7.1 FLAC fixture"
    );

    // 7.1 -> 5.1 lossless FLAC downmix.
    let out_51 = dir.path().join("out51.mka");
    let run_51 = sidecar.call(
        "encode.run",
        json!({
            "source": src_71.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out_51.to_string_lossy(),
            "codec": "flac",
            "channels": 6
        }),
    );
    assert!(run_51["result"]["started"].as_bool().unwrap_or(false), "{run_51}");
    let finished_51 = sidecar.wait_for("encode.finished");
    assert_eq!(finished_51["params"]["status"], "ok", "{finished_51}");
    let probed_51 = sidecar.call(
        "encode.source",
        json!({
            "source": out_51.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 }
        }),
    );
    assert_eq!(probed_51["result"]["channels"], 6, "{probed_51}");

    // 5.1 -> stereo libopus downmix.
    let out_stereo = dir.path().join("out20.mka");
    let run_stereo = sidecar.call(
        "encode.run",
        json!({
            "source": out_51.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out_stereo.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "128k",
            "channels": 2
        }),
    );
    assert!(
        run_stereo["result"]["started"].as_bool().unwrap_or(false),
        "{run_stereo}"
    );
    let finished_stereo = sidecar.wait_for("encode.finished");
    assert_eq!(finished_stereo["params"]["status"], "ok", "{finished_stereo}");
    let probed_stereo = sidecar.call(
        "encode.source",
        json!({
            "source": out_stereo.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 }
        }),
    );
    assert_eq!(probed_stereo["result"]["channels"], 2, "{probed_stereo}");

    // Stereo -> mono libopus downmix.
    let out_mono = dir.path().join("out10.mka");
    let run_mono = sidecar.call(
        "encode.run",
        json!({
            "source": out_stereo.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": out_mono.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k",
            "channels": 1
        }),
    );
    assert!(run_mono["result"]["started"].as_bool().unwrap_or(false), "{run_mono}");
    let finished_mono = sidecar.wait_for("encode.finished");
    assert_eq!(finished_mono["params"]["status"], "ok", "{finished_mono}");
    let probed_mono = sidecar.call(
        "encode.source",
        json!({
            "source": out_mono.to_string_lossy(),
            "selector": { "kind": "audio-ordinal", "index": 0 }
        }),
    );
    assert_eq!(probed_mono["result"]["channels"], 1, "{probed_mono}");

    // Same-channel, upmix, and unsupported channel targets are refused before spawning ffmpeg.
    let refused_out = dir.path().join("refused.mka");
    for (src, channels) in [
        (&out_mono, 1),
        (&out_stereo, 2),
        (&out_stereo, 6),
        (&src_71, 4),
    ] {
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": src.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_out.to_string_lossy(),
                "codec": "libopus",
                "bitrate": "128k",
                "channels": channels
            }),
        );
        assert!(
            err.get("error").is_some(),
            "expected error for channels={channels}: {err}"
        );
        assert!(!refused_out.exists());
    }

    let encoders_reply = sidecar.call("encode.encoders", json!({}));
    let has_encoder = |name: &str| {
        encoders_reply["result"]["encoders"]
            .as_array()
            .is_some_and(|list| list.iter().any(|e| e["name"].as_str() == Some(name)))
    };

    if has_encoder("libmp3lame") {
        // 7.1 keep and 7.1 -> 5.1 on libmp3lame (max stereo) must be refused instead of silently remixing.
        for params in [
            json!({
                "source": src_71.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_out.to_string_lossy(),
                "codec": "libmp3lame",
                "bitrate": "192k"
            }),
            json!({
                "source": src_71.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_out.to_string_lossy(),
                "codec": "libmp3lame",
                "bitrate": "192k",
                "channels": 6
            }),
        ] {
            let err = sidecar.call("encode.run", params);
            assert!(err.get("error").is_some(), "expected libmp3lame refusal: {err}");
            assert!(!refused_out.exists());
        }

        // Explicit 7.1 -> stereo succeeds and writes stereo.
        let out_mp3 = dir.path().join("out_mp3_20.mka");
        let run_mp3 = sidecar.call(
            "encode.run",
            json!({
                "source": src_71.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out_mp3.to_string_lossy(),
                "codec": "libmp3lame",
                "bitrate": "192k",
                "channels": 2
            }),
        );
        assert!(run_mp3["result"]["started"].as_bool().unwrap_or(false), "{run_mp3}");
        let finished_mp3 = sidecar.wait_for("encode.finished");
        assert_eq!(finished_mp3["params"]["status"], "ok", "{finished_mp3}");
        let probed_mp3 = sidecar.call(
            "encode.source",
            json!({
                "source": out_mp3.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 }
            }),
        );
        assert_eq!(probed_mp3["result"]["channels"], 2, "{probed_mp3}");
    }

    if has_encoder("ac3") {
        // 7.1 keep on ac3 (max 5.1) must be refused instead of silently remixing.
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": src_71.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused_out.to_string_lossy(),
                "codec": "ac3",
                "bitrate": "448k"
            }),
        );
        assert!(err.get("error").is_some(), "expected ac3 keep refusal: {err}");
        assert!(!refused_out.exists());

        // Explicit 7.1 -> 5.1 succeeds and writes 6 channels.
        let out_ac3 = dir.path().join("out_ac3_51.mka");
        let run_ac3 = sidecar.call(
            "encode.run",
            json!({
                "source": src_71.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out_ac3.to_string_lossy(),
                "codec": "ac3",
                "bitrate": "448k",
                "channels": 6
            }),
        );
        assert!(run_ac3["result"]["started"].as_bool().unwrap_or(false), "{run_ac3}");
        let finished_ac3 = sidecar.wait_for("encode.finished");
        assert_eq!(finished_ac3["params"]["status"], "ok", "{finished_ac3}");
        let probed_ac3 = sidecar.call(
            "encode.source",
            json!({
                "source": out_ac3.to_string_lossy(),
                "selector": { "kind": "audio-ordinal", "index": 0 }
            }),
        );
        assert_eq!(probed_ac3["result"]["channels"], 6, "{probed_ac3}");
    }
}

#[test]
fn sidecar_enforces_encoder_validation_and_capabilities() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let encoders = listing["result"]["encoders"].as_array().expect("encoders array");
    let find_encoder = |name: &str| encoders.iter().find(|enc| enc["name"].as_str() == Some(name));
    let has_encoder = |name: &str| find_encoder(name).is_some();

    // E3: Matroska-incompatible PCM encoders are excluded from listing.
    for excluded in ["pcm_bluray", "pcm_dvd", "pcm_s8", "pcm_s8_planar"] {
        assert!(
            !has_encoder(excluded),
            "{excluded} cannot mux into Matroska and must be excluded"
        );
    }

    // Default listing attaches capabilities on common encoders.
    if let Some(opus) = find_encoder("libopus") {
        let rates = opus["capabilities"]["sampleRates"]
            .as_array()
            .expect("libopus sampleRates");
        assert!(rates.iter().any(|v| v == 48_000), "{opus}");
    }
    if let Some(ac3) = find_encoder("ac3") {
        let layouts = ac3["capabilities"]["layouts"]
            .as_array()
            .expect("ac3 layouts");
        assert!(layouts.iter().any(|v| v == "5.1"), "{ac3}");
    }

    // `detailed: true` probes capabilities for uncommon encoders too and uses the Matroska allowlist.
    let detailed = sidecar.call("encode.encoders", json!({ "detailed": true }));
    let detailed_encoders = detailed["result"]["encoders"]
        .as_array()
        .expect("detailed encoders array");
    for excluded in [
        "dfpwm",
        "wmav2",
        "g722",
        "adpcm_ms",
        "pcm_alaw",
        "pcm_s64le",
        "aptx",
        "pcm_u24le",
        "sbc",
        "nellymoser",
    ] {
        assert!(
            detailed_encoders.iter().all(|e| e["name"] != excluded),
            "non-allowlisted encoder {excluded} must be excluded"
        );
    }
    if let Some(mp2) = detailed_encoders.iter().find(|e| e["name"] == "mp2") {
        assert!(
            mp2["capabilities"]["layouts"]
                .as_array()
                .is_some_and(|l| l.iter().any(|v| v == "stereo")),
            "{mp2}"
        );
    }

    let dir = ScratchDir::new("validation-hardening");
    let stereo = dir.path().join("stereo.mka");
    assert!(run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.2",
            "-ac", "2", "-c:a", "flac",
        ],
        &stereo,
    ));
    let refused = dir.path().join("refused.mka");

    // E2: unknown, untrimmed, and `{codec: "copy", bitrate: "128k"}` refused -32602.
    for params in [
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "bogus",
            "bitrate": "128k"
        }),
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": " flac"
        }),
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "copy",
            "bitrate": "128k"
        }),
        // E3: excluded encoders also refused on encode.run.
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "pcm_bluray"
        }),
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "pcm_dvd"
        }),
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "pcm_s8"
        }),
        // E8: zero durationMs refused -32602.
        json!({
            "source": stereo,
            "selector": { "kind": "audio-ordinal", "index": 0 },
            "output": refused,
            "codec": "flac",
            "durationMs": 0
        }),
    ] {
        let err = sidecar.call("encode.run", params.clone());
        assert_eq!(err["error"]["code"], -32602, "expected -32602 for {params}: {err}");
        assert!(!refused.exists());
    }

    // E6: AC-3 non-table bitrate and malformed AAC bitrates refused -32602.
    if has_encoder("ac3") {
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": stereo,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused,
                "codec": "ac3",
                "bitrate": "300k"
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "expected ac3 300k refusal: {err}");
        assert!(!refused.exists());
    }
    if has_encoder("aac") {
        for bad_br in ["0", "-5k", "abc", " 128k "] {
            let err = sidecar.call(
                "encode.run",
                json!({
                    "source": stereo,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": refused,
                    "codec": "aac",
                    "bitrate": bad_br
                }),
            );
            assert_eq!(
                err["error"]["code"], -32602,
                "expected aac bitrate {bad_br:?} refusal: {err}"
            );
            assert!(!refused.exists());
        }
    }

    // Unlisted telephony/ACM codecs are rejected with -32602.
    for unlisted in ["dfpwm", "adpcm_ms", "g722"] {
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": stereo,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused,
                "codec": unlisted
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "expected {unlisted} allowlist refusal: {err}");
        assert!(!refused.exists());
    }

    // E1: 7.1(wide) and 6.1(back) refused on libopus (different speaker roles from 7.1 / 6.1).
    if has_encoder("libopus") {
        for (tag, layout, ch) in [("71w", "7.1(wide)", 8usize), ("61b", "6.1(back)", 7usize)] {
            let src = dir.path().join(format!("src_{tag}.mka"));
            let mut args = Vec::new();
            for i in 0..ch {
                args.push("-f".to_owned());
                args.push("lavfi".to_owned());
                args.push("-i".to_owned());
                args.push(format!("sine=f={}:r=48000:d=0.2", 200 + i * 100));
            }
            let inputs: String = (0..ch).map(|i| format!("[{i}:a]")).collect();
            args.extend([
                "-filter_complex".to_owned(),
                format!("{inputs}join=inputs={ch}:channel_layout={layout}[aout]"),
                "-map".to_owned(),
                "[aout]".to_owned(),
                "-c:a".to_owned(),
                "flac".to_owned(),
            ]);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            assert!(run_ffmpeg(&refs, &src), "failed to build {layout} fixture");

            let err = sidecar.call(
                "encode.run",
                json!({
                    "source": src,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": refused,
                    "codec": "libopus",
                    "bitrate": "256k"
                }),
            );
            assert_eq!(err["error"]["code"], -32602, "libopus must refuse {layout}: {err}");
            let msg = err["error"]["message"].as_str().unwrap_or_default();
            assert!(
                msg.contains(layout) || msg.contains("channel"),
                "unexpected {layout} refusal: {msg}"
            );
            assert!(!refused.exists());
        }
    }

    // E5: true 32-bit PCM refused by 24-bit flac/alac; 24-bit PCM succeeds on flac.
    let s32 = dir.path().join("src_s32.mka");
    assert!(run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.2",
            "-c:a", "pcm_s32le",
        ],
        &s32,
    ));
    for codec in ["flac", "alac"] {
        if has_encoder(codec) {
            let err = sidecar.call(
                "encode.run",
                json!({
                    "source": s32,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": refused,
                    "codec": codec
                }),
            );
            assert_eq!(err["error"]["code"], -32602, "{codec} must refuse s32: {err}");
            let msg = err["error"]["message"].as_str().unwrap_or_default();
            assert!(
                msg.contains("24-bit") && msg.contains("truncate"),
                "unexpected {codec} s32 refusal: {msg}"
            );
            assert!(!refused.exists());
        }
    }

    let s24 = dir.path().join("src_s24.mka");
    assert!(run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.2",
            "-c:a", "pcm_s24le",
        ],
        &s24,
    ));
    if has_encoder("flac") {
        let ok_out = dir.path().join("s24_to_flac.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": s24,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": ok_out,
                "codec": "flac"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        assert!(ok_out.exists());
    }
}

#[test]
fn lossy_fltp_to_lossless_alac_side_layouts_and_all_listed_encoders_mux_to_matroska() {
    let mut sidecar = Sidecar::start();
    if !require_ffmpeg(&mut sidecar) {
        return;
    }

    let dir = ScratchDir::new("review-fixes");
    let refused = dir.path().join("refused.mka");

    let listed = sidecar.call("encode.encoders", json!({ "detailed": true }));
    let encoders = listed["result"]["encoders"]
        .as_array()
        .expect("detailed encoders array");
    let find_enc = |name: &str| encoders.iter().find(|e| e["name"] == name);

    // 1. Real lossy `aac` and 5.1 `ac3` (`fltp`) transcode cleanly to `flac`/`alac` and downmix.
    if find_enc("aac").is_some() && find_enc("flac").is_some() {
        let aac_src = dir.path().join("src_aac.mka");
        assert!(run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.2",
                "-ac", "2", "-c:a", "aac", "-b:a", "128k",
            ],
            &aac_src,
        ));
        let about = sidecar.call(
            "encode.source",
            json!({ "source": aac_src, "selector": { "kind": "audio-ordinal", "index": 0 } }),
        );
        assert_eq!(about["result"]["lossless"], false, "{about}");
        for codec in ["flac", "alac"] {
            if find_enc(codec).is_some() {
                let out = dir.path().join(format!("aac_to_{codec}.mka"));
                let started = sidecar.call(
                    "encode.run",
                    json!({
                        "source": aac_src,
                        "selector": { "kind": "audio-ordinal", "index": 0 },
                        "output": out,
                        "codec": codec
                    }),
                );
                assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
                let fin = sidecar.wait_for("encode.finished");
                assert_eq!(fin["params"]["status"], "ok", "{codec}: {fin}");
                assert!(out.exists());
            }
        }
    }

    if find_enc("ac3").is_some() && find_enc("flac").is_some() {
        let ac3_51 = dir.path().join("src_ac3_51.mka");
        assert!(run_ffmpeg(
            &[
                "-f", "lavfi", "-i", "anullsrc=cl=5.1(side):r=48000",
                "-t", "0.2", "-c:a", "ac3", "-b:a", "384k",
            ],
            &ac3_51,
        ));
        let out = dir.path().join("ac3_51_to_flac_stereo.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": ac3_51,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out,
                "codec": "flac",
                "channels": 2
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let fin = sidecar.wait_for("encode.finished");
        assert_eq!(fin["params"]["status"], "ok", "{fin}");
    }

    // Real lossless float `pcm_f32le` (`flt`) is still refused for `flac`/`alac` and accepted for `wavpack`.
    let f32_src = dir.path().join("src_f32.mka");
    assert!(run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.2",
            "-ac", "2", "-c:a", "pcm_f32le",
        ],
        &f32_src,
    ));
    let f32_about = sidecar.call(
        "encode.source",
        json!({ "source": f32_src, "selector": { "kind": "audio-ordinal", "index": 0 } }),
    );
    assert_eq!(f32_about["result"]["lossless"], true, "{f32_about}");
    for codec in ["flac", "alac"] {
        if find_enc(codec).is_some() {
            let err = sidecar.call(
                "encode.run",
                json!({
                    "source": f32_src,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": refused,
                    "codec": codec
                }),
            );
            assert_eq!(err["error"]["code"], -32602, "{codec} must refuse lossless flt: {err}");
        }
    }
    if find_enc("wavpack").is_some() {
        let out = dir.path().join("f32_to_wavpack.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": f32_src,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out,
                "codec": "wavpack"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let fin = sidecar.wait_for("encode.finished");
        assert_eq!(fin["params"]["status"], "ok", "{fin}");
    }

    // 2. Real `5.1(side)` 16-bit and 24-bit FLAC transcode cleanly to ALAC (and 16-bit to alac_at).
    if find_enc("alac").is_some() {
        for (bits, sample_fmt) in [(16, "s16"), (24, "s32")] {
            let src = dir.path().join(format!("src_51side_{bits}.mka"));
            assert!(run_ffmpeg(
                &[
                    "-f", "lavfi", "-i",
                    "aevalsrc=sin(2*PI*220*t)|sin(2*PI*330*t)|sin(2*PI*440*t)|sin(2*PI*110*t)|sin(2*PI*550*t)|sin(2*PI*660*t):d=0.2:s=48000:c=5.1(side)",
                    "-sample_fmt", sample_fmt, "-c:a", "flac",
                ],
                &src,
            ));
            let out = dir.path().join(format!("src_51side_{bits}_alac.mka"));
            let started = sidecar.call(
                "encode.run",
                json!({
                    "source": src,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": out,
                    "codec": "alac"
                }),
            );
            assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
            let fin = sidecar.wait_for("encode.finished");
            assert_eq!(fin["params"]["status"], "ok", "alac {bits}b: {fin}");
            if bits == 16 && find_enc("alac_at").is_some() {
                let out_at = dir.path().join("src_51side_16_alac_at.mka");
                let started = sidecar.call(
                    "encode.run",
                    json!({
                        "source": src,
                        "selector": { "kind": "audio-ordinal", "index": 0 },
                        "output": out_at,
                        "codec": "alac_at"
                    }),
                );
                assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
                let fin = sidecar.wait_for("encode.finished");
                assert_eq!(fin["params"]["status"], "ok", "alac_at 16b: {fin}");
            }
        }
    }

    // 3. `quad(side)` -> libopus succeeds; `5.1.4` -> flac refused; new layouts downmix; `binaural` refused.
    if find_enc("libopus").is_some() {
        let qside = dir.path().join("quad_side.mka");
        assert!(run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=cl=quad(side):r=48000", "-t", "0.2", "-c:a", "flac"],
            &qside,
        ));
        let out = dir.path().join("quad_side_opus.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": qside,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out,
                "codec": "libopus"
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{started}");
        let fin = sidecar.wait_for("encode.finished");
        assert_eq!(fin["params"]["status"], "ok", "{fin}");

        for (layout, target) in [
            ("downmix", 1),
            ("3.1.2", 2),
            ("9.1.6", 2),
            ("22.2", 2),
        ] {
            let src = dir.path().join(format!("lay_{layout}.mka"));
            assert!(run_ffmpeg(
                &[
                    "-f", "lavfi", "-i", &format!("anullsrc=cl={layout}:r=48000"),
                    "-t", "0.1", "-c:a", "pcm_s16le",
                ],
                &src,
            ));
            let out = dir.path().join(format!("lay_{layout}_out.mka"));
            let started = sidecar.call(
                "encode.run",
                json!({
                    "source": src,
                    "selector": { "kind": "audio-ordinal", "index": 0 },
                    "output": out,
                    "codec": "libopus",
                    "channels": target
                }),
            );
            assert!(started["result"]["started"].as_bool().unwrap_or(false), "{layout}: {started}");
            let fin = sidecar.wait_for("encode.finished");
            assert_eq!(fin["params"]["status"], "ok", "{layout}: {fin}");
        }

        // `binaural` is coerced to `stereo` when muxed to Matroska/WAV/FLAC by ffmpeg,
        // so direct `binaural` downmix refusal is asserted in `encode-protocol` unit tests.
        // Here `9.1.6` and `22.2` preserve their exact layout names in Matroska.
    }

    if find_enc("flac").is_some() {
        let src_514 = dir.path().join("src_514.mka");
        assert!(run_ffmpeg(
            &["-f", "lavfi", "-i", "anullsrc=cl=5.1.4:r=48000", "-t", "0.1", "-c:a", "pcm_s16le"],
            &src_514,
        ));
        let err = sidecar.call(
            "encode.run",
            json!({
                "source": src_514,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": refused,
                "codec": "flac"
            }),
        );
        assert_eq!(err["error"]["code"], -32602, "flac must refuse >8ch: {err}");
    }

    // 4. Every encoder returned by `encode.encoders { detailed: true }` can mux into `.mka`.
    let mono_48 = dir.path().join("mono48.mka");
    let stereo_48 = dir.path().join("stereo48.mka");
    let mono_8 = dir.path().join("mono8.mka");
    let stereo_u8 = dir.path().join("stereo_u8.mka");
    assert!(run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.1", "-ac", "1", "-c:a", "pcm_s16le"],
        &mono_48,
    ));
    assert!(run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.1", "-ac", "2", "-c:a", "pcm_s16le"],
        &stereo_48,
    ));
    assert!(run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=8000:d=0.1", "-ac", "1", "-c:a", "pcm_s16le"],
        &mono_8,
    ));
    assert!(run_ffmpeg(
        &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.1", "-ac", "2", "-c:a", "pcm_u8"],
        &stereo_u8,
    ));
    for enc in encoders {
        let name = enc["name"].as_str().expect("encoder name");
        let layouts = enc["capabilities"]["layouts"].as_array();
        let rates = enc["capabilities"]["sampleRates"].as_array();
        let formats = enc["capabilities"]["sampleFormats"].as_array();
        let wants_mono = layouts.is_some_and(|l| l.iter().any(|v| v == "mono"))
            && !layouts.is_some_and(|l| l.iter().any(|v| v == "stereo"));
        let wants_8k = rates.is_some_and(|r| r.iter().any(|v| v == 8_000))
            && !rates.is_some_and(|r| r.iter().any(|v| v == 48_000));
        let wants_u8 = formats.is_some_and(|f| f.iter().any(|v| v == "u8"))
            && !formats.is_some_and(|f| f.iter().any(|v| v != "u8" && v != "u8p"))
            && enc["lossless"].as_bool().unwrap_or(false);
        let src = if wants_u8 {
            &stereo_u8
        } else if wants_8k {
            &mono_8
        } else if wants_mono {
            &mono_48
        } else {
            &stereo_48
        };
        let out = dir.path().join(format!("mux_all_{name}.mka"));
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": src,
                "selector": { "kind": "audio-ordinal", "index": 0 },
                "output": out,
                "codec": name
            }),
        );
        assert!(started["result"]["started"].as_bool().unwrap_or(false), "{name}: {started}");
        let fin = sidecar.wait_for("encode.finished");
        assert_eq!(fin["params"]["status"], "ok", "listed encoder {name} failed to mux .mka: {fin}");
    }

    // 5. Shifted-start Matroska reports actual duration, not `start + duration`.
    let shifted = dir.path().join("shifted_start.mkv");
    assert!(run_ffmpeg(
        &[
            "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1.0",
            "-ac", "2", "-c:a", "flac", "-output_ts_offset", "3600.0",
        ],
        &shifted,
    ));
    let about = sidecar.call(
        "encode.source",
        json!({ "source": shifted, "selector": { "kind": "audio-ordinal", "index": 0 } }),
    );
    let dur = about["result"]["durationMs"].as_u64().expect("durationMs");
    assert!(
        (500..=2_000).contains(&dur),
        "shifted-start Matroska must report ~1000ms duration, got {dur}: {about}"
    );
}
