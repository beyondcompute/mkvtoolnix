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

#[path = "../src/layout.rs"]
mod layout;
#[path = "../src/model.rs"]
mod model;
#[path = "../src/preview.rs"]
mod preview;
#[path = "../src/ui/mod.rs"]
mod ui;

use layout::{BorderStyle, EditorPosition, Layout};

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/frames").join(format!("{name}.txt"))
}

fn check(name: &str, layout: &Layout, width: u16, height: u16) {
    let actual = preview::render_to_text(&preview::sample_state(), layout, width, height);
    let path = golden_path(name);

    if std::env::var("UPDATE_FRAMES").is_ok() {
        std::fs::write(&path, format!("{actual}\n")).expect("writing the golden");
        return;
    }

    let expected = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => panic!("no golden for {name}; record it with UPDATE_FRAMES=1 cargo test --test frames"),
    };

    assert_eq!(
        actual.trim_end(),
        expected.trim_end(),
        "\n{name} changed. Re-record with UPDATE_FRAMES=1 if that was intended.\n"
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
    let layout = Layout { editor_position: EditorPosition::Hidden, ..Layout::default() };
    check("no-editor-100x18", &layout, 100, 18);
}

#[test]
fn a_borderless_preset_trades_frames_for_rows() {
    // Two rows per pane back, which at 24 lines is most of a screen.
    let layout = Layout { borders: BorderStyle::None, files_height: 4, ..Layout::default() };
    check("borderless-100x18", &layout, 100, 18);
}
