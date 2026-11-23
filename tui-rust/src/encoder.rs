//! Finding and starting the encoder sidecar (`mtx-encode`).

use std::path::{Path, PathBuf};

use crate::core::client::Client;

/// Starts the encoder sidecar and probes `ffmpeg` availability and encoders.
///
/// Never fatal: missing sidecar or missing `ffmpeg` leaves the encode action disabled.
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

    // Resolve before the child changes into its scratch working directory.
    let binary = match executable_path(binary) {
        Ok(binary) => binary,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let mut encoder = match Client::spawn(&binary, &[], scratch) {
        Ok(encoder) => encoder,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let probe = match encoder.ask(crate::wire::Probe {}) {
        Ok(probe) => probe,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    if !probe.available {
        return (Some(encoder), crate::app::Encoders::NoFfmpeg);
    }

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

/// Candidate paths for the encoder sidecar, ordered by preference (`MTX_ENCODE`,
/// release target, debug target, packaged core directory).
pub fn candidates() -> Vec<PathBuf> {
    if let Ok(named) = std::env::var("MTX_ENCODE") {
        return vec![PathBuf::from(named)];
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();

    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));

    vec![
        target.join("release/mtx-encode"),
        target.join("debug/mtx-encode"),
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
