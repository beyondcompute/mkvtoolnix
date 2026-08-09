//! Finding and starting the encoder sidecar.
//!
//! In the library rather than beside `main`, so that a test can run the whole
//! of it against the real binary. Everything here failed silently once: a path
//! nothing builds to, and a field name the sidecar has never sent. Neither is
//! visible from a unit test of anything, and both are trivially visible from
//! starting the thing and looking at what comes back.

use std::path::{Path, PathBuf};

use crate::core::client::Client;

/// Starts the encoder sidecar, or reports that there is none.
///
/// Never fatal. Two of the three ways this returns `None` -- no sidecar built,
/// no ffmpeg installed -- are ordinary states of a machine, and the front-end's
/// answer to all three is the same: the key stays dark.
pub fn start(scratch: &std::path::Path) -> (Option<Client>, crate::app::Encoders) {
    let candidates = candidates();

    let Some(binary) = candidates.iter().find(|path| path.is_file()) else {
        return (
            None,
            crate::app::Encoders::Missing(
                candidates
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect(),
            ),
        );
    };

    // Resolve it before the child changes into its scratch directory. Cargo
    // accepts a relative CARGO_TARGET_DIR, and MTX_ENCODE is allowed to be
    // relative too; passing either through unchanged finds the file here and
    // then tries to execute the same relative name from a different directory.
    let binary = match executable_path(binary) {
        Ok(binary) => binary,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let mut encoder = match Client::spawn(&binary, &[], scratch) {
        Ok(encoder) => encoder,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    // Asked rather than assumed. The sidecar can be running perfectly well on a
    // machine with no ffmpeg on it, which is exactly what `encode.probe` is for
    // -- and is a different answer from every other one here.
    //
    // Deserialised rather than indexed. `probe["found"]` is what this asked for
    // at first -- a field the sidecar has never had -- and indexing a JSON
    // object with a name it does not hold yields Null, which `as_bool()` turns
    // into `false`. A typo therefore read as "this machine has no ffmpeg", on a
    // machine with ffmpeg, and nothing anywhere could have said otherwise.
    //
    // The shapes live in `wire` now, with every other message: they were
    // declared here, next to their one caller, which is the right place for a
    // type and the wrong place for a protocol -- nothing could compare them with
    // the requests that fetch them.
    let probe = match encoder.ask(crate::wire::Probe {}) {
        Ok(probe) => probe,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    if !probe.available {
        return (Some(encoder), crate::app::Encoders::NoFfmpeg);
    }

    // Asked once. What ffmpeg can encode to is ffmpeg's answer and does not
    // change while the program runs, and a round trip per keypress to redraw a
    // list is not worth the freshness -- the same bargain `prefs.languages`
    // strikes.
    let listing = match encoder.ask(crate::wire::Encoders {}) {
        Ok(listing) => listing,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let listed = listing
        .encoders
        .into_iter()
        .map(|reported| crate::app::Encoder {
            name: Some(reported.name),
            description: reported.description,
            common: reported.common,
            lossless: reported.lossless,
        })
        .collect();

    (Some(encoder), crate::app::Encoders::Ready(listed))
}

/// Where the encoder sidecar might be, best first.
///
/// It is a Rust crate of its own, so cargo puts it under `encode-rust/target`
/// and nowhere near the core -- which is a C++ binary sitting beside its own
/// sources. The first version of this looked for it beside the core, a path
/// nothing writes to, so the probe never ran, the encoder list stayed empty and
/// the key was dark on every row for the one reason that is not "you have no
/// ffmpeg".
pub fn candidates() -> Vec<PathBuf> {
    if let Ok(named) = std::env::var("MTX_ENCODE") {
        return vec![PathBuf::from(named)];
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();

    // One directory, because the workspace has one `target`. It used to be
    // `encode-rust/target`, from when these were three separate builds -- which
    // is also why `cargo build` in the front-end could leave a months-old
    // sidecar in place with nothing able to notice: a stale binary and a
    // correct one are the same file to a lookup by path.
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));

    vec![
        // Release before debug: if both are built, the fast one is the one to
        // spend minutes of encoding in.
        target.join("release/mtx-encode"),
        target.join("debug/mtx-encode"),
        // Installed beside the core, which is where a packaged build would put
        // it. Last, because in this tree it is the one that does not exist.
        root.join("src/mkvtoolnix-core/mtx-encode"),
    ]
}

fn executable_path(binary: &Path) -> std::io::Result<PathBuf> {
    binary.canonicalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_sidecar_path_is_resolved_before_the_child_moves() {
        let here = std::env::current_dir().expect("a working directory");
        let directory = tempfile::tempdir_in(&here).expect("a temporary directory");
        let binary = directory.path().join("sidecar");
        std::fs::write(&binary, []).expect("a stand-in sidecar");
        let relative = binary
            .strip_prefix(&here)
            .expect("the file was made under the working directory");

        assert!(executable_path(relative)
            .expect("the relative path should resolve")
            .is_absolute());
    }
}
