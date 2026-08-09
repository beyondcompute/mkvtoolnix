//! Recorded frames.
//!
//! Each golden is a rendering of the same sample state at a fixed size. They
//! exist so that a change to a pane, a column width or a preset shows up as a
//! reviewable diff rather than as something you have to run the program to
//! notice -- the same discipline `tests/corpus` uses for the C++ side, and the
//! reason `ui::render` is a pure function.
//!
//! To re-record after a deliberate change:
//!
//!     UPDATE_FRAMES=1 cargo test --test frames
//!
//! then read the diff before committing it. A golden nobody reviewed only
//! records whatever happened.

use std::path::PathBuf;

use mtx_tui::app::{self, Action, App, Encoder, Encoders, Source};
use mtx_tui::layout::{BorderStyle, EditorPosition, Layout};
use mtx_tui::preview;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/frames")
        .join(format!("{name}.txt"))
}

fn check(name: &str, layout: &Layout, width: u16, height: u16) {
    compare(
        name,
        &preview::render_to_text(&preview::sample_state(), layout, width, height),
    );
}

/// Records or checks, and the difference between the two is a set variable with
/// something in it.
///
/// `is_ok()` was the test, and `UPDATE_FRAMES=` -- set, empty -- reads as ok. A
/// sabotage run exported it that way and quietly rewrote the goldens with the
/// broken output, which is the one thing a recorded picture must not do.
fn recording() -> bool {
    std::env::var("UPDATE_FRAMES").is_ok_and(|value| !value.is_empty())
}

fn compare(name: &str, actual: &str) {
    let path = golden_path(name);

    if recording() {
        std::fs::write(&path, format!("{actual}\n")).expect("writing the golden");
        return;
    }

    let expected = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            panic!("no golden for {name}; record it with UPDATE_FRAMES=1 cargo test --test frames")
        }
    };

    assert_eq!(
        actual.trim_end(),
        expected.trim_end(),
        "\n{name} changed. Re-record with UPDATE_FRAMES=1 if that was intended.\n"
    );
}

/// The same sample, with the re-encode box open over it.
///
/// Its own `check` because a box is a mode rather than a layout. Worth recording
/// for the reason the others are: the box clipped its own footer on a short
/// terminal for as long as it existed, and nothing showed a diff, because it was
/// the one surface with no picture anywhere.
fn check_mode(name: &str, layout: &Layout, width: u16, height: u16, mode: &app::Mode) {
    compare(
        name,
        &preview::render_mode_to_text(&preview::sample_state(), layout, width, height, mode),
    );
}

/// The re-encode box, open on the sample's first audio track.
///
/// A fixed list of encoders rather than whatever ffmpeg on this machine reports:
/// a golden that depends on the local build is a golden that fails somewhere else.
fn encoding() -> App {
    let encoders = Encoders::Ready(vec![
        Encoder {
            name: None,
            description: "copy the stream".to_owned(),
            common: true,
            lossless: true,
        },
        Encoder {
            name: Some("libopus".to_owned()),
            description: "Opus".to_owned(),
            common: true,
            lossless: false,
        },
        Encoder {
            name: Some("libvorbis".to_owned()),
            description: "Vorbis".to_owned(),
            common: true,
            lossless: false,
        },
        Encoder {
            name: Some("flac".to_owned()),
            description: "FLAC".to_owned(),
            common: true,
            lossless: true,
        },
    ]);

    let mut app = App::new(preview::sample_state());
    app.learn_encoders(encoders);

    // Onto an audio row: the box opens on what the cursor is on, and there is
    // nothing to encode on a video one.
    let rows = app.rows().len();
    let at = app
        .rows()
        .iter()
        .position(|row| {
            row.track()
                .and_then(|at| app.state.track(at))
                .is_some_and(|track| track.kind == "audio")
        })
        .expect("an audio track in the sample");

    app.tracks.move_to(at, rows, rows);
    app.act(Action::Encode);
    app.open_encode(Source {
        channels: Some(6),
        bitrate_bps: Some(448_000),
    });

    app
}

#[test]
fn the_re_encode_box() {
    check_mode(
        "encode-box-100x20",
        &Layout::default(),
        100,
        20,
        encoding().mode(),
    );
}

/// Ten rows: below where the box used to clip its own footer, so this is a
/// picture of the thing that was wrong. What it gives up as the screen shrinks is
/// choices; what it must never give up is the row naming its keys.
#[test]
fn the_re_encode_box_on_a_short_terminal() {
    check_mode(
        "encode-box-90x10",
        &Layout::default(),
        90,
        10,
        encoding().mode(),
    );
}

#[test]
fn the_default_layout() {
    check("default-100x20", &Layout::default(), 100, 20);
}

#[test]
fn eighty_columns_is_the_smallest_size_worth_supporting() {
    check("default-80x14", &Layout::default(), 80, 14);
}

#[test]
fn a_narrow_terminal_puts_the_editor_underneath() {
    check("narrow-60x20", &Layout::default(), 60, 20);
}

#[test]
fn hiding_the_editor_widens_the_table() {
    let layout = Layout {
        editor_position: EditorPosition::Hidden,
        ..Layout::default()
    };
    check("no-editor-100x18", &layout, 100, 18);
}

#[test]
fn a_borderless_preset_trades_frames_for_rows() {
    // Two rows per pane back, which at 24 lines is most of a screen.
    let layout = Layout {
        borders: BorderStyle::None,
        files_height: 4,
        ..Layout::default()
    };
    check("borderless-100x18", &layout, 100, 18);
}
