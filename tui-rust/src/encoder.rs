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
/// sibling of the running `mtx-tui` binary, release target, debug target,
/// packaged core directory).
pub fn candidates() -> Vec<PathBuf> {
    let exe = std::env::current_exe().ok();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf);

    candidates_for(
        std::env::var_os("MTX_ENCODE").map(PathBuf::from),
        exe.as_deref(),
        root.as_deref(),
        std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from),
    )
}

fn candidates_for(
    env_override: Option<PathBuf>,
    exe: Option<&Path>,
    root: Option<&Path>,
    target_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    if let Some(named) = env_override {
        return vec![named];
    }

    let mut paths = Vec::new();
    if let Some(sibling) = exe
        .and_then(|path| path.canonicalize().ok().or_else(|| Some(path.to_path_buf())))
        .and_then(|path| path.parent().map(|dir| dir.join("mtx-encode")))
    {
        paths.push(sibling);
    }

    let root = root.map(Path::to_path_buf).unwrap_or_default();
    let target = target_dir.unwrap_or_else(|| root.join("target"));

    for fallback in [
        target.join("release/mtx-encode"),
        target.join("debug/mtx-encode"),
        root.join("src/mkvtoolnix-core/mtx-encode"),
    ] {
        if !paths.contains(&fallback) {
            paths.push(fallback);
        }
    }

    paths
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

    #[cfg(unix)]
    #[test]
    fn an_installed_symlink_prefers_its_bundled_sidecar_before_the_build_tree() {
        let root = tempfile::tempdir().expect("a temporary root");
        let bundle = root.path().join("libexec/mtx-tui");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bundle).expect("bundle dir");
        std::fs::create_dir_all(&bin).expect("bin dir");

        let real_tui = bundle.join("mtx-tui");
        let bundled_encode = bundle.join("mtx-encode");
        let link = bin.join("mtx-tui");
        std::fs::write(&real_tui, []).expect("stand-in mtx-tui");
        std::fs::write(&bundled_encode, []).expect("stand-in mtx-encode");
        std::os::unix::fs::symlink(&real_tui, &link).expect("symlink in bin");

        let repo = root.path().join("repo");
        let candidates = candidates_for(None, Some(&link), Some(&repo), None);

        assert_eq!(
            candidates.first().map(PathBuf::as_path),
            Some(bundled_encode.canonicalize().expect("canonical sidecar").as_path()),
            "should resolve symlink and check bundled sibling first"
        );
        assert!(
            candidates.contains(&repo.join("target/release/mtx-encode")),
            "should still fall back to build tree"
        );
    }

    #[test]
    fn env_override_wins_over_bundled_sibling() {
        let override_path = PathBuf::from("/custom/mtx-encode");
        let candidates = candidates_for(
            Some(override_path.clone()),
            Some(Path::new("/usr/local/bin/mtx-tui")),
            Some(Path::new("/repo")),
            None,
        );
        assert_eq!(candidates, vec![override_path]);
    }
}
