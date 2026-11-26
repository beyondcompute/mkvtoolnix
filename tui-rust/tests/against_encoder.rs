//! Starting the real encoder sidecar and looking at what it says.
//!
//! Every bug in this path so far was invisible to a unit test and obvious the
//! moment anything actually ran it:
//!
//! * the sidecar was looked for beside the core, a path nothing builds to;
//! * the probe's reply was read as `found`, a field it has never sent, so a
//!   machine with ffmpeg reported having none;
//! * `ffmpeg -encoders` prints a legend whose lines have an encoder line's
//!   shape, so the list began with an encoder called `=`;
//! * and the list was alphabetical, which put FLAC twenty entries down in a box
//!   that shows six -- indistinguishable from not being there.
//!
//! None of those is a logic error. They are all "what does the other process
//! actually say", and the only way to be right about that is to ask it.
//!
//! Skipped, loudly, when the sidecar is not built: a checkout that has not run
//! `cargo build` in `encode-rust` is not a failure, and a test that fails for
//! that reason would be turned off.

mod common;

use mtx_tui::app::Encoders;

/// Where the test's own scratch goes. The sidecar is given a working directory
/// like any other child.
fn scratch() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("mtx-tui-encoder-test-{}", std::process::id()));
    std::fs::create_dir_all(&path).expect("a scratch directory");
    path
}

/// Where cargo puts the sidecar, worked out here rather than asked of the code
/// under test.
///
/// This is the whole point. The first version of this guard called
/// `encoder::candidates()`, so deleting the real paths from that list made the
/// test *skip* rather than fail -- it agreed with the bug, because it asked the
/// bug. A guard that shares its answer with the thing it guards is not a guard.
fn where_cargo_puts_it() -> Vec<std::path::PathBuf> {
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("a repository root")
        .join("target");

    vec![
        target.join("release/mtx-encode"),
        target.join("debug/mtx-encode"),
    ]
}

fn built() -> bool {
    where_cargo_puts_it().iter().any(|path| path.is_file())
}

#[test]
fn the_sidecar_is_found_where_it_is_built() {
    if !built() {
        common::skip_or_fail("mtx-encode is not built — run `cargo build` at the repository root");
        return;
    }

    // Independently of what the code looks for: a build that exists must be
    // found, whatever list the code is carrying.
    let (client, encoders) = mtx_tui::encoder::start(&scratch());

    // The failure this catches is a wrong path, which reports as `Missing` --
    // and used to report as an empty list, which reads as "you have no ffmpeg".
    assert!(
        !matches!(encoders, Encoders::Missing(_)),
        "the binary is built and was not found: {encoders:?}"
    );
    assert!(
        !matches!(encoders, Encoders::Unstartable(_)),
        "the sidecar would not start or would not answer: {encoders:?}"
    );
    assert!(client.is_some(), "a started sidecar has a client");
}

#[test]
fn what_it_offers_is_worth_offering() {
    if !built() {
        common::skip_or_fail("mtx-encode is not built — run `cargo build` at the repository root");
        return;
    }

    let (_client, encoders) = mtx_tui::encoder::start(&scratch());

    let Some(offered) = encoders.ready() else {
        // A machine without ffmpeg is a supported machine, and the rest of this
        // test is about ffmpeg's answer. Said out loud rather than passed
        // quietly, because "no ffmpeg" was also what a typo looked like.
        common::skip_or_fail(&format!("{:?}", encoders.why()));
        return;
    };

    let named: Vec<&str> = offered
        .iter()
        .filter_map(|encoder| encoder.name.as_deref())
        .collect();
    let shortlist: Vec<&str> = offered
        .iter()
        .filter(|encoder| encoder.common)
        .filter_map(|encoder| encoder.name.as_deref())
        .collect();

    // FLAC by name. It is the one that was reported missing, it is the reason
    // there is a shortlist at all, and every ffmpeg build has it.
    assert!(
        shortlist.contains(&"flac"),
        "flac is not on the shortlist: {shortlist:?}"
    );

    // The legend, which parses as an encoder because its lines have an
    // encoder's shape.
    assert!(
        !named.contains(&"="),
        "ffmpeg's legend came through as an encoder"
    );

    // Experimental encoders. ffmpeg refuses these without `-strict
    // experimental`, so offering one is offering a choice that fails after the
    // job has started -- `opus` (as opposed to `libopus`) is the case.
    assert!(
        !named.contains(&"opus"),
        "the experimental opus encoder is offered; libopus is the one to use"
    );

    // In order, which is the half that makes the shortlist worth having.
    // Marking flac `common` and then reporting it twentieth is the same as not
    // marking it: the box shows six at a time, and that is exactly how it came
    // to be reported missing.
    let first_uncommon = offered
        .iter()
        .position(|encoder| !encoder.common)
        .unwrap_or(offered.len());
    let last_common = offered
        .iter()
        .rposition(|encoder| encoder.common)
        .unwrap_or(0);
    assert!(
        last_common < first_uncommon,
        "the shortlist is not first: {:?} comes before the end of it",
        offered
            .get(first_uncommon)
            .and_then(|encoder| encoder.name.as_deref())
    );

    // Short enough to read. The whole complaint was a list nobody could find
    // anything in; six is what the box shows without scrolling.
    assert!(
        shortlist.len() <= 12,
        "the shortlist is not short: {shortlist:?}"
    );
    assert!(
        shortlist.len() >= 3,
        "the shortlist is suspiciously empty: {shortlist:?}"
    );

    // And it is a shortlist *of* something: everything ffmpeg has is still
    // there, or "show me the rest" has nothing to show.
    assert!(
        named.len() > shortlist.len(),
        "nothing was held back, so nothing was filtered"
    );
}

/// A short real file, made with ffmpeg, so there is something to encode.
fn a_source(at: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = at.join("source.mka");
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
            "3",
        ])
        .arg(&path)
        .status()
        .ok()?;

    made.success().then_some(path)
}

#[test]
fn a_running_encode_reports_that_it_is_running() {
    // The bug this exists for, and the reason it is written on this side of the
    // process boundary: the sidecar only sent `encode.progress` when it could
    // compute a percentage, and the percentage needed a duration the front-end
    // never sent. Both halves were correct and tested. Together they were
    // silence, and silence renders as "nothing is happening".
    //
    // Every unit test in this repository sits on one side of that boundary.
    // This one drives the front-end's own startup path into the real sidecar
    // into real ffmpeg, and asserts the one thing a user looks for.
    if !built() {
        common::skip_or_fail("mtx-encode is not built — run `cargo build` at the repository root");
        return;
    }

    let scratch = scratch();
    let (client, encoders) = mtx_tui::encoder::start(&scratch);

    let (Some(mut client), true) = (client, encoders.ready().is_some()) else {
        common::skip_or_fail(&format!("{:?}", encoders.why()));
        return;
    };

    let Some(source) = a_source(&scratch) else {
        common::skip_or_fail("ffmpeg would not make a source file");
        return;
    };

    let target = scratch.join("encoded.mka");
    let _ = std::fs::remove_file(&target);

    client
        .ask(mtx_tui::wire::Encode {
            source: source.to_string_lossy().into_owned(),
            track: 0,
            audio_index: Some(0),
            output: target.to_string_lossy().into_owned(),
            codec: Some("libopus".to_owned()),
            bitrate: Some("64k".to_owned()),
            // Deliberately absent, which is what the front-end sends: it usually
            // does not know one, and the sidecar is the side that can ask ffmpeg.
            duration_ms: None,
        })
        .expect("the encode started");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut progressed = false;
    let mut measured = false;
    let mut finished: Option<serde_json::Value> = None;

    while std::time::Instant::now() < deadline {
        for note in client.take_notifications() {
            match note.method.as_str() {
                "encode.progress" => {
                    progressed = true;
                    // And a *fraction*, which is the half nothing was checking.
                    // No `durationMs` was sent above, so the only way a percentage
                    // exists is the sidecar having read one out of ffmpeg's own
                    // description of the file -- the parse this covers end to end,
                    // from real output to the number a bar is drawn from. Every
                    // other percentage test passes the duration in as a hint and
                    // so proves nothing about it.
                    measured |= mtx_tui::wire::payload::<mtx_tui::wire::EncodeProgress>(&note)
                        .is_some_and(|progress| progress.percent.is_some());
                }
                "encode.finished" => finished = Some(note.params.clone()),
                _ => {}
            }
        }

        if finished.is_some() {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let finished = finished.expect("the encode finished within a minute");
    assert_eq!(finished["status"], "ok", "the encode failed: {finished}");

    // The assertion that was missing. Not "the percentage was right" -- there
    // may not be one -- but that the front-end was told it was running at all.
    assert!(
        progressed,
        "no encode.progress arrived, so the front-end would have shown no bar"
    );
    assert!(
        measured,
        "progress arrived with no percentage in it, so the sidecar found no duration of its own"
    );
    assert!(
        target.is_file(),
        "the encode reported ok and produced nothing"
    );

    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(&source);
}
