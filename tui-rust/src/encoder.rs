//! Finding and starting the encoder sidecar (`mtx-encode`).

use std::path::{Path, PathBuf};

use crate::core::client::Client;

const ENCODER_BIN: &str = if cfg!(windows) {
    "mtx-encode.exe"
} else {
    "mtx-encode"
};

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Starts the encoder sidecar and probes `ffmpeg` availability and encoders.
///
/// Never fatal: missing sidecar or missing `ffmpeg` leaves the encode action disabled.
pub fn start(scratch: &std::path::Path) -> (Option<Client>, crate::app::Encoders) {
    let candidates = candidates();

    let Some(binary) = candidates.iter().find(|path| is_executable_file(path)) else {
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

    start_with_binary(binary, scratch)
}

pub fn start_with_binary(
    binary: &Path,
    scratch: &Path,
) -> (Option<Client>, crate::app::Encoders) {
    // Resolve before the child changes into its scratch working directory.
    let binary = match executable_path(binary) {
        Ok(binary) => binary,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let mut encoder = match Client::spawn(&binary, &[], scratch) {
        Ok(encoder) => encoder,
        Err(error) => return (None, crate::app::Encoders::Unstartable(error.to_string())),
    };

    let greeting = match encoder.ask(crate::wire::Hello {
        check_mkvmerge: false,
    }) {
        Ok(greeting) => greeting,
        Err(error) => {
            encoder.shutdown();
            return (None, crate::app::Encoders::Unstartable(error.to_string()));
        }
    };

    if greeting.protocol != encode_protocol::PROTOCOL_VERSION {
        encoder.shutdown();
        return (
            None,
            crate::app::Encoders::Incompatible(format!(
                "mtx-encode at {} speaks protocol {}, but this mkvtui requires protocol {}; rebuild with `just build-rust` (`just install` for an installed bundle)",
                binary.display(),
                greeting.protocol,
                encode_protocol::PROTOCOL_VERSION,
            )),
        );
    }

    let probe = match encoder.ask(crate::wire::Probe {}) {
        Ok(probe) => probe,
        Err(error) => {
            encoder.shutdown();
            return (None, crate::app::Encoders::Unstartable(error.to_string()));
        }
    };

    if !probe.available {
        encoder.shutdown();
        return (None, crate::app::Encoders::NoFfmpeg);
    }

    let mut listing = match encoder.ask(crate::wire::Encoders::default()) {
        Ok(listing) => listing,
        Err(error) => {
            encoder.shutdown();
            return (None, crate::app::Encoders::Unstartable(error.to_string()));
        }
    };

    if !listing.encoders.is_empty()
        && !listing.encoders.iter().any(|enc| enc.common)
        && let Ok(detailed) = encoder.ask(crate::wire::Encoders { detailed: true })
    {
        listing = detailed;
    }

    let listed = listing
        .encoders
        .into_iter()
        .filter_map(crate::app::Encoder::from_wire)
        .collect();

    (Some(encoder), crate::app::Encoders::Ready(listed))
}

/// Candidate paths for the encoder sidecar, ordered by preference (`MTX_ENCODE`,
/// sibling of the running `mkvtui` binary, release target, debug target,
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
        std::env::var_os("PATH"),
    )
}

fn candidates_for(
    env_override: Option<PathBuf>,
    exe: Option<&Path>,
    root: Option<&Path>,
    target_dir: Option<PathBuf>,
    path_var: Option<std::ffi::OsString>,
) -> Vec<PathBuf> {
    if let Some(named) = env_override
        && !named.as_os_str().to_string_lossy().trim().is_empty()
    {
        // If MTX_ENCODE is a bare command name (no path separator), also search PATH.
        if named.components().count() == 1
            && let Some(path_str) = path_var
        {
            let mut found = Vec::new();
            for dir in std::env::split_paths(&path_str) {
                let candidate = dir.join(&named);
                if is_executable_file(&candidate) && !found.contains(&candidate) {
                    found.push(candidate);
                }
                #[cfg(windows)]
                if named
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("exe"))
                {
                    let mut with_exe = named.as_os_str().to_os_string();
                    with_exe.push(".exe");
                    let candidate = dir.join(with_exe);
                    if is_executable_file(&candidate) && !found.contains(&candidate) {
                        found.push(candidate);
                    }
                }
            }
            if !found.is_empty() {
                return found;
            }
        }
        return vec![named];
    }

    let mut paths = Vec::new();

    if let Some(exe_path) = exe {
        if let Ok(canonical) = exe_path.canonicalize()
            && let Some(parent) = canonical.parent()
        {
            let resolved = parent.join(ENCODER_BIN);
            if !paths.contains(&resolved) {
                paths.push(resolved);
            }
        }
        if let Some(parent) = exe_path.parent() {
            let direct = parent.join(ENCODER_BIN);
            if !paths.contains(&direct) {
                paths.push(direct);
            }
        }
    }

    if let Some(path_str) = path_var {
        for dir in std::env::split_paths(&path_str) {
            let candidate = dir.join(ENCODER_BIN);
            if is_executable_file(&candidate) && !paths.contains(&candidate) {
                paths.push(candidate);
            }
        }
    }

    let root = root.map(Path::to_path_buf).unwrap_or_default();
    let target = target_dir.unwrap_or_else(|| root.join("target"));

    let profile_fallbacks = if cfg!(debug_assertions) {
        [
            target.join("debug").join(ENCODER_BIN),
            target.join("release").join(ENCODER_BIN),
        ]
    } else {
        [
            target.join("release").join(ENCODER_BIN),
            target.join("debug").join(ENCODER_BIN),
        ]
    };

    for fallback in [
        profile_fallbacks[0].clone(),
        profile_fallbacks[1].clone(),
        root.join("src/mkvtoolnix-core").join(ENCODER_BIN),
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
        let bundle = root.path().join("libexec/mkvtui");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bundle).expect("bundle dir");
        std::fs::create_dir_all(&bin).expect("bin dir");

        let real_tui = bundle.join("mkvtui");
        let bundled_encode = bundle.join("mtx-encode");
        let link = bin.join("mkvtui");
        std::fs::write(&real_tui, []).expect("stand-in mkvtui");
        std::fs::write(&bundled_encode, []).expect("stand-in mtx-encode");
        std::os::unix::fs::symlink(&real_tui, &link).expect("symlink in bin");

        let repo = root.path().join("repo");
        let candidates = candidates_for(None, Some(&link), Some(&repo), None, None);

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
            Some(Path::new("/usr/local/bin/mkvtui")),
            Some(Path::new("/repo")),
            None,
            None,
        );
        assert_eq!(candidates, vec![override_path]);
    }

    #[test]
    fn empty_and_whitespace_mtx_encode_env_is_treated_as_unset() {
        for empty in ["", "   ", "\t\n"] {
            let candidates = candidates_for(
                Some(PathBuf::from(empty)),
                Some(Path::new("/usr/local/bin/mkvtui")),
                Some(Path::new("/repo")),
                None,
                None,
            );
            assert_ne!(candidates, vec![PathBuf::from(empty)]);
            assert!(candidates.contains(&PathBuf::from("/usr/local/bin/mtx-encode")));
        }
    }

    #[test]
    fn path_discovery_finds_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join(ENCODER_BIN);
        std::fs::write(&sidecar, []).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let without_exec = candidates_for(
                None,
                None,
                Some(Path::new("/repo")),
                None,
                Some(dir.path().as_os_str().to_os_string()),
            );
            assert!(
                !without_exec.contains(&sidecar),
                "non-executable file on PATH must be skipped"
            );
            std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let candidates = candidates_for(
            None,
            None,
            Some(Path::new("/repo")),
            None,
            Some(dir.path().as_os_str().to_os_string()),
        );
        assert!(candidates.contains(&sidecar));
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_handshake_verifies_hello_and_shuts_down_on_no_ffmpeg() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("mock-sidecar");
        let script = r#"#!/usr/bin/env python3
import sys, json

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

while True:
    line = sys.stdin.readline()
    if not line:
        break
    if line.startswith("Content-Length:"):
        length = int(line.split(":")[1].strip())
        sys.stdin.readline()
        body = json.loads(sys.stdin.read(length))
        id = body.get("id")
        method = body.get("method")
        if method == "core.hello":
            send({"jsonrpc": "2.0", "id": id, "result": {"protocol": 2, "version": "0.1.0", "capabilities": ["encode"]}})
        elif method == "encode.probe":
            send({"jsonrpc": "2.0", "id": id, "result": {"available": False}})
        elif method == "core.shutdown":
            send({"jsonrpc": "2.0", "id": id, "result": {"stopping": True}})
            break
"#;
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (client, encoders) = start_with_binary(&binary, dir.path());
        assert!(
            client.is_none(),
            "client should be shut down and None on NoFfmpeg"
        );
        assert!(matches!(encoders, crate::app::Encoders::NoFfmpeg));
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_handshake_rejects_unsupported_protocol() {
        use std::os::unix::fs::PermissionsExt;

        for bad_protocol in [1, 999] {
            let dir = tempfile::tempdir().unwrap();
            let binary = dir.path().join("mock-sidecar");
            let script = format!(
                r#"#!/usr/bin/env python3
import sys, json

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {{len(body)}}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

while True:
    line = sys.stdin.readline()
    if not line:
        break
    if line.startswith("Content-Length:"):
        length = int(line.split(":")[1].strip())
        sys.stdin.readline()
        body = json.loads(sys.stdin.read(length))
        id = body.get("id")
        method = body.get("method")
        if method == "core.hello":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"protocol": {bad_protocol}, "version": "9.9.9", "capabilities": []}}}})
        elif method == "core.shutdown":
            send({{"jsonrpc": "2.0", "id": id, "result": {{"stopping": True}}}})
            break
"#
            );
            std::fs::write(&binary, script).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

            let (client, encoders) = start_with_binary(&binary, dir.path());
            assert!(client.is_none());
            let canonical = binary.canonicalize().unwrap();
            let expected_proto = format!("protocol {bad_protocol}");
            let expected_req = format!("protocol {}", encode_protocol::PROTOCOL_VERSION);
            assert!(
                matches!(
                    encoders,
                    crate::app::Encoders::Incompatible(ref msg)
                        if msg.contains(&canonical.display().to_string())
                            && msg.contains(&expected_proto)
                            && msg.contains(&expected_req)
                            && msg.contains("just build-rust")
                ),
                "unexpected Incompatible message for {bad_protocol}: {encoders:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn bare_mtx_encode_env_name_resolves_via_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let custom = dir.path().join("my-custom-encoder");
        std::fs::write(&custom, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&custom, std::fs::Permissions::from_mode(0o755)).unwrap();

        let candidates = candidates_for(
            Some(PathBuf::from("my-custom-encoder")),
            None,
            None,
            None,
            Some(dir.path().as_os_str().to_os_string()),
        );
        assert_eq!(candidates, vec![custom]);
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_handshake_accepts_protocol_2_without_stream_identity_capability() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("mock-sidecar");
        let script = r#"#!/usr/bin/env python3
import sys, json

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

while True:
    line = sys.stdin.readline()
    if not line:
        break
    if line.startswith("Content-Length:"):
        length = int(line.split(":")[1].strip())
        sys.stdin.readline()
        body = json.loads(sys.stdin.read(length))
        id = body.get("id")
        method = body.get("method")
        if method == "core.hello":
            send({"jsonrpc": "2.0", "id": id, "result": {"protocol": 2, "version": "0.1.0", "capabilities": ["encode", "passthrough", "notifications"]}})
        elif method == "encode.probe":
            send({"jsonrpc": "2.0", "id": id, "result": {"available": True}})
        elif method == "encode.encoders":
            send({"jsonrpc": "2.0", "id": id, "result": {"encoders": [{"name": "libopus", "description": "Opus", "common": True, "lossless": False}]}})
        elif method == "core.shutdown":
            send({"jsonrpc": "2.0", "id": id, "result": {"stopping": True}})
            break
"#;
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (mut client, encoders) = start_with_binary(&binary, dir.path());
        assert!(encoders.ready().is_some(), "expected Ready, got {encoders:?}");
        if let Some(mut c) = client.take() {
            c.shutdown();
        }
    }
}
