//! The sidecar, driven the way a front-end drives it: a real process, real
//! ffmpeg, a real file.
//!
//! Everything here is skipped when there is no ffmpeg, because the point of
//! `encode.probe` is that a machine without one is a supported machine.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

fn skip_or_fail(reason: &str) {
    if matches!(
        std::env::var("MTX_STRICT_TESTS").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes" | "YES")
    ) {
        panic!("MTX_STRICT_TESTS=1 refused silent skip: {reason}");
    }
    eprintln!("skipped: {reason}");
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
        Self::with_ffmpeg(None)
    }

    /// With a scripted stand-in for ffmpeg on the path.
    ///
    /// The sidecar takes the first `ffmpeg` on PATH, so putting one earlier is
    /// enough -- the same way the corpus stands in for mkvmerge. It is how the
    /// timing-dependent behaviour gets tested at all: a real encode of silence
    /// finishes faster than a round trip could ask it to stop.
    fn faked(directory: &std::path::Path, script: &str) -> Self {
        let scripted = directory.join("ffmpeg.script");
        std::fs::write(&scripted, script).expect("writing the script");

        let fake = directory.join("ffmpeg");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/fake-ffmpeg"),
            &fake,
        )
        .expect("copying the fake");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
                .expect("making it runnable");
        }

        Self::with_ffmpeg(Some((directory.to_path_buf(), scripted)))
    }

    fn with_ffmpeg(fake: Option<(std::path::PathBuf, std::path::PathBuf)>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mtx-encode"));

        if let Some((directory, script)) = fake {
            let path = std::env::var("PATH").unwrap_or_default();
            command.env("PATH", format!("{}:{path}", directory.display()));
            command.env("MTX_FAKE_FFMPEG", script);
        }

        let mut child = command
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
        let mut length = 0usize;

        loop {
            let mut line = String::new();
            let read = self.output.read_line(&mut line).expect("reading a header");
            assert!(read > 0, "the sidecar closed its stream");

            if line == "\r\n" {
                break;
            }

            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("a length");
            }
        }

        let mut body = vec![0u8; length];
        std::io::Read::read_exact(&mut self.output, &mut body).expect("a body");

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

fn have_ffmpeg(sidecar: &mut Sidecar) -> bool {
    sidecar.call("encode.probe", json!({}))["result"]["available"]
        .as_bool()
        .unwrap_or(false)
}

/// A few seconds of silence, muxed by ffmpeg itself -- so the fixture needs
/// nothing from mkvtoolnix and these tests stay independent of it.
fn a_source(directory: &std::path::Path) -> String {
    let path = directory.join("source.mka");

    let made = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "3",
            "-c:a",
            "flac",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg should run");

    assert!(made.success(), "the fixture should be made");
    path.to_string_lossy().into_owned()
}

/// A file whose stream 0 is video and stream 1 audio, for the numbering check.
///
/// The shape that makes a mismatched index dangerous: two streams, so an index
/// off by one lands on something real rather than on nothing.
fn a_source_with_video(directory: &std::path::Path) -> String {
    let path = directory.join("both.mkv");

    let made = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=32x32:rate=5",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
        ])
        .args(["-t", "1", "-c:v", "libx264", "-c:a", "flac", "-shortest"])
        .arg(&path)
        .status()
        .expect("ffmpeg should run");

    assert!(made.success(), "the fixture should be made");
    path.to_string_lossy().into_owned()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("mtx-encode-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    directory
}

#[test]
fn it_announces_what_it_can_do() {
    let mut sidecar = Sidecar::start();
    let hello = sidecar.call("core.hello", json!({}));

    assert_eq!(hello["result"]["protocol"], 1);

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

    // An unknown method is an error the session survives.
    assert_eq!(
        sidecar.call("encode.nonsense", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        sidecar.call("core.hello", json!({}))["result"]["protocol"],
        1,
        "and it still answers"
    );
}

#[test]
fn a_pass_through_copies_the_stream() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("passthrough");
    let source = a_source(&directory);
    let output = directory.join("copy.mka");

    // No codec: the stream is copied. This is the whole path -- start a
    // process, report on it, produce a file -- with no encoder involved, which
    // is what makes it worth building first.
    let started = sidecar.call(
        "encode.run",
        json!({ "source": source, "track": 0, "output": output.to_string_lossy(), "durationMs": 3_000 }),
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

    // Progress is a fraction of a duration the caller supplied. Without one
    // there is no fraction, which is a thing to say rather than to guess.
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

    let _ = std::fs::remove_dir_all(&directory);
}

/// The same silence, in a file that is also a film: chapters, a title, and a
/// track with a language and a name.
///
/// Everything an audio track can be surrounded by, because the question is what
/// comes out attached to the track when only the track was asked for.
fn a_source_that_is_a_film(directory: &std::path::Path) -> String {
    let chapters = directory.join("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\ntitle=A Film\n\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=Opening\n\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1500\nEND=3000\ntitle=Middle\n",
    )
    .expect("writing the chapters");

    let path = directory.join("film.mkv");
    let made = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"])
        .arg("-i")
        .arg(&chapters)
        // After both inputs, so it bounds the *output*. Between them it is an
        // input option belonging to the metadata file, and the silence stays
        // infinite -- which is a fixture that never finishes being built.
        .args(["-t", "3", "-map_metadata", "1", "-c:a", "flac"])
        .args([
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:0",
            "title=Surround",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg should run");

    assert!(made.success(), "the fixture should be made");
    path.to_string_lossy().into_owned()
}

/// What ffprobe says about a file, as JSON. Asked of ffmpeg's own tool rather
/// than of mkvtoolnix, so these tests stay independent of it.
fn probed(path: &std::path::Path, of: &str) -> Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-of", "json", "-show_entries", of])
        .arg(path)
        .output()
        .expect("ffprobe should run");

    serde_json::from_slice(&output.stdout).expect("ffprobe should answer in JSON")
}

#[test]
fn a_re_encoded_track_comes_out_as_a_track() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("just-the-track");
    let source = a_source_that_is_a_film(&directory);
    let output = directory.join("track.mka");

    // The film's chapters were riding along. Not merely a spare row: the
    // front-end adds this file beside the source it came from, both go into the
    // mux, and mkvmerge concatenates the two chapter sets -- four chapters out of
    // a two-chapter film, "Opening, Middle, Opening, Middle".
    let started = sidecar.call(
        "encode.run",
        json!({ "source": source, "track": 0, "codec": "libopus", "bitrate": "96k",
                "output": output.to_string_lossy(), "durationMs": 3_000 }),
    );
    assert_eq!(started["result"]["started"], true, "{started}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");

    let chapters = probed(&output, "chapter")
        .get("chapters")
        .cloned()
        .unwrap_or(json!([]));
    assert_eq!(
        chapters,
        json!([]),
        "the film's chapters came with the track"
    );

    // Nor the film's title. A file claiming to be "A Film" is one the front-end
    // will offer as the title of the mux.
    let format = probed(&output, "format_tags");
    let title = format["format"]["tags"]["title"].as_str();
    assert_eq!(
        title, None,
        "the film's title came with the track: {format}"
    );

    // And what should survive did. The new track stands in for the old one, so
    // it has to be the same track in every respect but its bytes -- which is why
    // the metadata is cleared by name and per stream rather than with
    // `-map_metadata -1`, which takes these two with it.
    let streams = probed(&output, "stream_tags");
    let tags = &streams["streams"][0]["tags"];
    assert_eq!(
        tags["language"].as_str(),
        Some("eng"),
        "the language was lost: {streams}"
    );
    assert_eq!(
        tags["title"].as_str(),
        Some("Surround"),
        "the track's name was lost: {streams}"
    );

    // The statistics the source stated describe the source. A re-encode that
    // kept them has a 2.7 kB file claiming a gigabyte, and a front-end believes
    // it, because a file stating its own size is normally the cheapest truth
    // there is.
    assert_eq!(
        tags["NUMBER_OF_BYTES"].as_str(),
        None,
        "a stale size came through: {streams}"
    );
    assert_eq!(
        tags["BPS"].as_str(),
        None,
        "a stale bitrate came through: {streams}"
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_failure_leaves_nothing_behind() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let directory = scratch("failure");
    let output = directory.join("never.mka");

    // A source that is not there. "If it failed, it failed" is only a complete
    // answer if nothing half-made is left claiming otherwise -- the front-end
    // goes on muxing the original, and a stray file at the output path is the
    // one thing that could confuse that.
    //
    // ffmpeg does not create the output until it knows it can, so this passes
    // whether or not the sidecar tidies up. The case it cannot reach -- written
    // first, then failed -- is below, with a scripted encoder.
    let started = sidecar.call(
        "encode.run",
        json!({ "source": directory.join("absent.mka").to_string_lossy(), "track": 0, "output": output.to_string_lossy() }),
    );
    assert_eq!(
        started["result"]["started"], true,
        "it starts, and fails: {started}"
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "failed", "{finished}");
    assert!(
        !output.exists(),
        "nothing should be left at the output path"
    );

    // And the reason is passed on rather than swallowed: it is the only thing
    // anyone can act on.
    let error = finished["params"]["error"].as_str().unwrap_or_default();
    assert!(!error.is_empty(), "the failure should say why: {finished}");

    // The session survives it, and will take another.
    assert_eq!(
        sidecar.call("encode.state", json!({}))["result"]["encoding"],
        false
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_stopped_encode_leaves_nothing_behind() {
    // Scripted, because a real one cannot be caught: two minutes of silence
    // encodes to opus in half a second, faster than the round trip that would
    // ask it to stop, so the abort always arrives after the end and the
    // assertion never runs. This one writes its output, says it is working, and
    // waits to be interrupted.
    let directory = scratch("stopped");
    let mut sidecar = Sidecar::faked(&directory, "write\nprogress 1000000\nsleep 30\nexit 0\n");

    let output = directory.join("stopped.mka");

    sidecar.call(
        "encode.run",
        json!({
            "source": directory.join("source.mka").to_string_lossy(),
            "track": 0,
            "output": output.to_string_lossy(),
            "codec": "libopus",
            "durationMs": 120_000,
        }),
    );

    // Waited until it is really working, so there is a partial file to be left
    // behind if nothing removes it.
    sidecar.wait_for("encode.progress");
    let has_staged = std::fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mtx-encode-stage-")
        });
    assert!(
        has_staged || output.exists(),
        "the fixture should have written something to stop"
    );

    let stopping = sidecar.call("encode.abort", json!({}));
    assert_eq!(stopping["result"]["stopping"], true, "{stopping}");

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "aborted", "{finished}");

    // The point. An encode is abandoned rather than paused -- nothing resumes
    // it -- and a partial file at the path a front-end is about to be told is a
    // result is litter that looks like one.
    assert!(
        !output.exists(),
        "a stopped encode must leave nothing at {}",
        output.display()
    );
    let remaining_staged = std::fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mtx-encode-stage-")
        });
    assert!(!remaining_staged, "a stopped encode left staging behind");

    assert_eq!(
        sidecar.call("encode.state", json!({}))["result"]["encoding"],
        false,
        "nothing left running"
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_failure_after_the_output_exists_still_leaves_nothing() {
    // Real ffmpeg does not open the output until it knows it can, so the
    // failure test above passes whether or not anything tidies up. This is the
    // case it cannot reach: written first, then failed.
    let directory = scratch("failed-late");
    let mut sidecar = Sidecar::faked(&directory, "write\nprogress 500000\nexit 3\n");

    let output = directory.join("half.mka");

    sidecar.call(
        "encode.run",
        json!({
            "source": directory.join("source.mka").to_string_lossy(),
            "track": 0,
            "output": output.to_string_lossy(),
            "codec": "libopus",
        }),
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "failed", "{finished}");
    assert_eq!(
        finished["params"]["exitCode"], 3,
        "the code it failed with: {finished}"
    );

    assert!(
        !output.exists(),
        "what a failed encode wrote must not survive it"
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_preexisting_output_is_refused_and_preserved() {
    let directory = scratch("existing-output");
    let mut sidecar = Sidecar::faked(&directory, "write\nexit 0\n");
    let output = directory.join("important.mka");
    std::fs::write(&output, "keep this").expect("an existing output");

    let refused = sidecar.call(
        "encode.run",
        json!({
            "source": directory.join("source.mka").to_string_lossy(),
            "track": 0,
            "output": output.to_string_lossy(),
            "codec": "libopus",
        }),
    );

    assert_eq!(refused["error"]["code"], -32013, "{refused}");
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "keep this");
    assert_eq!(
        sidecar.call("encode.state", json!({}))["result"]["encoding"],
        false
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn shutdown_stops_the_child_and_cleans_its_output() {
    let directory = scratch("shutdown");
    let mut sidecar = Sidecar::faked(&directory, "write\nprogress 1000000\nsleep 30\nexit 0\n");
    let output = directory.join("shutdown.mka");

    sidecar.call(
        "encode.run",
        json!({
            "source": directory.join("source.mka").to_string_lossy(),
            "track": 0,
            "output": output.to_string_lossy(),
            "codec": "libopus",
        }),
    );
    sidecar.wait_for("encode.progress");
    let has_staged = std::fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mtx-encode-stage-")
        });
    assert!(
        has_staged || output.exists(),
        "the fixture should have written a partial output"
    );

    let began = std::time::Instant::now();
    let stopped = sidecar.call("core.shutdown", json!({}));
    assert_eq!(stopped["result"]["stopping"], true, "{stopped}");

    let deadline = began + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if sidecar.child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert!(
        sidecar.child.try_wait().ok().flatten().is_some(),
        "the sidecar did not stop promptly"
    );
    assert!(!output.exists(), "shutdown left the partial output behind");
    let remaining_staged = std::fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mtx-encode-stage-")
        });
    assert!(!remaining_staged, "shutdown left staging directory behind");

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn the_encoder_list_comes_from_the_build() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        return;
    }

    let encoders = sidecar.call("encode.encoders", json!({}));
    let list = encoders["result"]["encoders"]
        .as_array()
        .expect("a list")
        .clone();

    assert!(!list.is_empty(), "a build with ffmpeg has audio encoders");
    assert!(list
        .iter()
        .all(|entry| entry["name"].as_str().is_some_and(|name| !name.is_empty())));

    // Whatever this build has, rather than a table written here -- but every
    // ffmpeg has this one, so a parse that returned nonsense would show.
    let names: Vec<&str> = list
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert!(
        names.contains(&"flac"),
        "expected flac among {} encoders",
        names.len()
    );
}

/// A surround track whose layout libopus refuses by name.
///
/// The reported failure, verbatim:
///
///     Invalid channel layout 5.1(side) for specified mapping family -1.
///
/// 5.1(side) is what plenty of Blu-ray rips carry, so this is not an exotic
/// case -- it is most of the files anyone would want to re-encode. The obvious
/// fix, `-mapping_family 1`, was tried and fails identically: libopus objects
/// to the layout's name, not to the family.
#[test]
fn a_side_surround_source_encodes_rather_than_being_refused() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let directory = scratch("side-surround");
    let source = directory.join("side.mka");
    let target = directory.join("side.opus.mka");

    let made = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=5.1(side)",
            "-t",
            "1",
            "-c:a",
            "flac",
        ])
        .arg(&source)
        .status();

    if !made.map(|status| status.success()).unwrap_or(false) {
        skip_or_fail("ffmpeg would not make a 5.1(side) source");
        return;
    }

    sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "track": 0,
            "output": target.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "384k",
        }),
    );

    let finished = sidecar.wait_for("encode.finished")["params"].clone();
    assert_eq!(
        finished["status"], "ok",
        "a 5.1(side) source was refused: {finished}"
    );
    assert!(target.is_file(), "it reported ok and produced nothing");

    // Six channels still. The conversion is a rename of the layout, not a
    // downmix: losing the surround channels would be a worse answer than the
    // error was.
    let probed = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=channels",
            "-of",
            "default=nw=1",
        ])
        .arg(&target)
        .output();

    if let Ok(probed) = probed {
        let text = String::from_utf8_lossy(&probed.stdout);
        assert!(
            text.contains("channels=6"),
            "the surround channels were lost: {text}"
        );
    }
}

/// A re-encoded track must not inherit the original's statistics.
///
/// mkvmerge writes `BPS` and `NUMBER_OF_BYTES` into every track it muxes, and
/// ffmpeg copies stream metadata across unasked. So a re-encoded track arrived
/// describing the track it replaced -- and a front-end believes those, because
/// a file stating its own size is normally the cheapest truth available. The
/// reported symptom was a size that was simply wrong; the measured file here is
/// under ten kilobytes and claimed a gigabyte.
#[test]
fn an_encoded_track_does_not_inherit_the_sources_size() {
    let mut sidecar = Sidecar::start();

    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let directory = scratch("stale-statistics");
    let source = directory.join("stated.mka");
    let target = directory.join("stated.opus.mka");

    let made = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "1",
            "-c:a",
            "flac",
            // What mkvmerge would have written, and a number nothing could
            // mistake for this file's own.
            "-metadata:s:a:0",
            "BPS=4000000",
            "-metadata:s:a:0",
            "NUMBER_OF_BYTES=999999999",
        ])
        .arg(&source)
        .status();

    if !made.map(|status| status.success()).unwrap_or(false) {
        skip_or_fail("ffmpeg would not make the source");
        return;
    }

    sidecar.call(
        "encode.run",
        json!({
            "source": source.to_string_lossy(),
            "track": 0,
            "output": target.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "128k",
        }),
    );

    let finished = sidecar.wait_for("encode.finished")["params"].clone();
    assert_eq!(finished["status"], "ok", "the encode failed: {finished}");

    let probed = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream_tags",
            "-of",
            "default=nw=1",
        ])
        .arg(&target)
        .output();

    let Ok(probed) = probed else { return };
    let tags = String::from_utf8_lossy(&probed.stdout);

    assert!(
        !tags.contains("999999999"),
        "the original's byte count came across: {tags}"
    );
    assert!(
        !tags.contains("4000000"),
        "the original's bitrate came across: {tags}"
    );
}

#[test]
fn an_index_that_names_a_video_stream_is_refused() {
    // The number crosses a seam: the front-end sends mkvmerge's track id and this
    // side spends it as an ffmpeg stream index. They agree for Matroska, which is
    // why nothing had noticed; where they do not, the index lands on another
    // stream. Encoding the video as audio is the half that can be seen from here,
    // so it is refused with the reason rather than left to fail somewhere in
    // ffmpeg -- or, worse, to succeed at the wrong thing.
    let mut sidecar = Sidecar::start();
    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let directory = scratch("numbering");
    let source = a_source_with_video(&directory);
    let output = directory.join("wrong.mka");

    let refused = sidecar.call(
        "encode.run",
        json!({ "source": source, "track": 0, "output": output.to_string_lossy() }),
    );

    assert_eq!(
        refused["error"]["code"], -32602,
        "stream 0 is the video: {refused}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|why| why.contains("not audio")),
        "the message should say what it found: {refused}"
    );
    assert!(!output.exists(), "a refused run reserved an output anyway");

    // And `encode.source` refuses the same non-audio stream rather than
    // reporting the video track's bitrate for the audio bitrate picker.
    let probed_video = sidecar.call("encode.source", json!({ "source": source, "track": 0 }));
    assert_eq!(
        probed_video["error"]["code"], -32602,
        "encode.source must refuse video stream 0: {probed_video}"
    );
    assert!(
        probed_video["error"]["message"]
            .as_str()
            .is_some_and(|why| why.contains("not audio")),
        "encode.source should explain why: {probed_video}"
    );

    // And the audio stream of the same file is accepted, so the check refuses the
    // wrong index rather than the fixture.
    let started = sidecar.call(
        "encode.run",
        json!({ "source": source, "track": 1, "output": output.to_string_lossy(), "codec": "libopus", "bitrate": "64k" }),
    );

    assert!(
        started["result"]["started"].as_bool().unwrap_or(false),
        "the audio track should start: {started}"
    );

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn audio_index_selects_the_intended_audio_stream_even_when_track_diverges() {
    let mut sidecar = Sidecar::start();
    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let directory = scratch("audio-index");
    let source = directory.join("multi.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=channel_layout=mono:sample_rate=48000:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=channel_layout=stereo:sample_rate=48000:d=1",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map",
            "2:a:0",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            source.to_str().unwrap(),
        ])
        .status()
        .expect("ffmpeg should make multi-audio mp4");
    assert!(status.success(), "ffmpeg failed to create fixture");

    // Deliberately pass a mismatched `track: 0` (which is the video stream).
    // `audioIndex: 1` must resolve to the second audio stream (#0:2, stereo).
    let probed = sidecar.call(
        "encode.source",
        json!({ "source": source, "track": 0, "audioIndex": 1 }),
    );
    assert_eq!(
        probed["result"]["channels"], 2,
        "audioIndex 1 must probe the stereo second audio stream: {probed}"
    );

    // Out-of-bounds `audioIndex` is refused clearly.
    let oob = sidecar.call(
        "encode.source",
        json!({ "source": source, "track": 0, "audioIndex": 2 }),
    );
    assert_eq!(oob["error"]["code"], -32602, "expected -32602: {oob}");

    let output = directory.join("second-audio.mka");
    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "track": 0,
            "audioIndex": 1,
            "output": output.to_string_lossy(),
            "codec": "libopus",
            "bitrate": "64k"
        }),
    );
    assert!(
        started["result"]["started"].as_bool().unwrap_or(false),
        "encode.run with audioIndex=1 should start: {started}"
    );
    let args: Vec<String> = serde_json::from_value(started["result"]["arguments"].clone())
        .expect("arguments array");
    let map_pos = args
        .iter()
        .position(|arg| arg == "-map")
        .expect("-map argument");
    assert_eq!(
        args.get(map_pos + 1).map(String::as_str),
        Some("0:2"),
        "audioIndex 1 must map global stream 0:2: {args:?}"
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");
    assert!(output.exists(), "output file should be created");

    let _ = std::fs::remove_dir_all(&directory);
}

fn ffprobe_audio_stream(path: &std::path::Path) -> (u64, String) {
    let probed = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=channels,codec_name",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .expect("ffprobe should run");
    assert!(probed.status.success(), "ffprobe failed on {path:?}");
    let json: Value = serde_json::from_slice(&probed.stdout).expect("ffprobe json");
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
fn quad_and_high_rate_audio_encode_cleanly() {
    let mut sidecar = Sidecar::start();
    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let encoders = listing["result"]["encoders"]
        .as_array()
        .expect("encoders array");
    let has_encoder = |name: &str| {
        encoders
            .iter()
            .any(|enc| enc["name"].as_str() == Some(name))
    };

    let directory = scratch("quad-96k");
    let source = directory.join("quad96k.mka");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=96000:cl=quad",
            "-t",
            "0.2",
            "-c:a",
            "flac",
        ])
        .arg(&source)
        .status()
        .expect("ffmpeg should make 96 kHz 4.0 fixture");
    assert!(status.success(), "ffmpeg failed to create 96 kHz 4.0 fixture");

    if has_encoder("libopus") {
        let out = directory.join("quad.opus.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": source,
                "track": 0,
                "output": out.to_string_lossy(),
                "codec": "libopus",
                "bitrate": "192k"
            }),
        );
        assert!(
            started["result"]["started"].as_bool().unwrap_or(false),
            "4.0 libopus should start: {started}"
        );
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        let (channels, codec) = ffprobe_audio_stream(&out);
        assert_eq!(channels, 4, "4.0 quad channels must be preserved");
        assert_eq!(codec, "opus");
    }

    if has_encoder("aac_at") {
        let out = directory.join("quad.aac_at.mka");
        let started = sidecar.call(
            "encode.run",
            json!({
                "source": source,
                "track": 0,
                "output": out.to_string_lossy(),
                "codec": "aac_at",
                "bitrate": "256k"
            }),
        );
        assert!(
            started["result"]["started"].as_bool().unwrap_or(false),
            "96 kHz aac_at should start: {started}"
        );
        let finished = sidecar.wait_for("encode.finished");
        assert_eq!(finished["params"]["status"], "ok", "{finished}");
        let (channels, codec) = ffprobe_audio_stream(&out);
        assert_eq!(channels, 4, "aac_at output should preserve 4 channels");
        assert_eq!(codec, "aac");
    }

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn six_point_one_lossless_flac_skips_remix() {
    let mut sidecar = Sidecar::start();
    if !have_ffmpeg(&mut sidecar) {
        skip_or_fail("no ffmpeg");
        return;
    }

    let listing = sidecar.call("encode.encoders", json!({}));
    let has_flac = listing["result"]["encoders"]
        .as_array()
        .is_some_and(|encoders| encoders.iter().any(|enc| enc["name"].as_str() == Some("flac")));
    if !has_flac {
        skip_or_fail("no flac encoder in ffmpeg build");
        return;
    }

    let directory = scratch("6-1-flac");
    let source = directory.join("src61.wav");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=6.1",
            "-t",
            "0.2",
        ])
        .arg(&source)
        .status()
        .expect("ffmpeg should make 6.1 fixture");
    assert!(status.success(), "ffmpeg failed to create 6.1 fixture");

    let out = directory.join("out61.mka");
    let started = sidecar.call(
        "encode.run",
        json!({
            "source": source,
            "track": 0,
            "output": out.to_string_lossy(),
            "codec": "flac"
        }),
    );
    assert!(
        started["result"]["started"].as_bool().unwrap_or(false),
        "6.1 flac should start: {started}"
    );
    let args: Vec<String> = serde_json::from_value(started["result"]["arguments"].clone())
        .expect("arguments array");
    assert!(
        !args.iter().any(|arg| arg == "-af"),
        "lossless 6.1 flac must skip -af channel remix: {args:?}"
    );

    let finished = sidecar.wait_for("encode.finished");
    assert_eq!(finished["params"]["status"], "ok", "{finished}");
    let (channels, codec) = ffprobe_audio_stream(&out);
    assert_eq!(channels, 7, "6.1 channels must be preserved losslessly");
    assert_eq!(codec, "flac");

    let _ = std::fs::remove_dir_all(&directory);
}
