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
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("a repository root").join("encode-rust/target");

    vec![root.join("release/mtx-encode"), root.join("debug/mtx-encode")]
}

fn built() -> bool {
    where_cargo_puts_it().iter().any(|path| path.is_file())
}

#[test]
fn the_sidecar_is_found_where_it_is_built() {
    if !built() {
        eprintln!("skipping: mtx-encode is not built ({:?})", mtx_tui::encoder::candidates());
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
        eprintln!("skipping: mtx-encode is not built");
        return;
    }

    let (_client, encoders) = mtx_tui::encoder::start(&scratch());

    let Some(offered) = encoders.ready() else {
        // A machine without ffmpeg is a supported machine, and the rest of this
        // test is about ffmpeg's answer. Said out loud rather than passed
        // quietly, because "no ffmpeg" was also what a typo looked like.
        eprintln!("skipping the rest: {:?}", encoders.why());
        return;
    };

    let named: Vec<&str> = offered.iter().filter_map(|encoder| encoder.name.as_deref()).collect();
    let shortlist: Vec<&str> =
        offered.iter().filter(|encoder| encoder.common).filter_map(|encoder| encoder.name.as_deref()).collect();

    // FLAC by name. It is the one that was reported missing, it is the reason
    // there is a shortlist at all, and every ffmpeg build has it.
    assert!(shortlist.contains(&"flac"), "flac is not on the shortlist: {shortlist:?}");

    // The legend, which parses as an encoder because its lines have an
    // encoder's shape.
    assert!(!named.contains(&"="), "ffmpeg's legend came through as an encoder");

    // Experimental encoders. ffmpeg refuses these without `-strict
    // experimental`, so offering one is offering a choice that fails after the
    // job has started -- `opus` (as opposed to `libopus`) is the case.
    assert!(!named.contains(&"opus"), "the experimental opus encoder is offered; libopus is the one to use");

    // In order, which is the half that makes the shortlist worth having.
    // Marking flac `common` and then reporting it twentieth is the same as not
    // marking it: the box shows six at a time, and that is exactly how it came
    // to be reported missing.
    let first_uncommon = offered.iter().position(|encoder| !encoder.common).unwrap_or(offered.len());
    let last_common = offered.iter().rposition(|encoder| encoder.common).unwrap_or(0);
    assert!(
        last_common < first_uncommon,
        "the shortlist is not first: {:?} comes before the end of it",
        offered.get(first_uncommon).and_then(|encoder| encoder.name.as_deref())
    );

    // Short enough to read. The whole complaint was a list nobody could find
    // anything in; six is what the box shows without scrolling.
    assert!(shortlist.len() <= 12, "the shortlist is not short: {shortlist:?}");
    assert!(shortlist.len() >= 3, "the shortlist is suspiciously empty: {shortlist:?}");

    // And it is a shortlist *of* something: everything ffmpeg has is still
    // there, or "show me the rest" has nothing to show.
    assert!(named.len() > shortlist.len(), "nothing was held back, so nothing was filtered");
}
