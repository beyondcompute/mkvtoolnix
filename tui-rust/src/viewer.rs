//! Handing a file to the desktop launcher without leaving raw mode or the alternate screen.
//!
//! Disabled over SSH or when no display environment is present, since the launcher
//! runs on the host machine. Safety of the extracted path and extension is enforced
//! by the core (`mkvtoolnix-core/attachments.h`).

use std::path::Path;

/// Whether a local desktop display is available (`SSH_CONNECTION` is unset and
/// either the platform always has a desktop or `DISPLAY`/`WAYLAND_DISPLAY` is set).
pub fn desktop_from(ssh: Option<&str>, display: Option<&str>, wayland: Option<&str>) -> bool {
    if ssh.is_some_and(|value| !value.is_empty()) {
        return false;
    }

    if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
        return true;
    }

    [display, wayland]
        .iter()
        .any(|value| value.is_some_and(|value| !value.is_empty()))
}

/// Checks whether this process has a local desktop display.
pub fn desktop() -> bool {
    let read = |name: &str| std::env::var(name).ok();

    desktop_from(
        read("SSH_CONNECTION").as_deref(),
        read("DISPLAY").as_deref(),
        read("WAYLAND_DISPLAY").as_deref(),
    )
}

fn launcher() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "start"
    } else {
        "xdg-open"
    }
}

/// Spawns the platform desktop launcher detached from stdio without waiting for exit.
pub fn show(path: &Path) -> Result<(), String> {
    std::process::Command::new(launcher())
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not run {}: {error}", launcher()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_means_there_is_no_desktop_to_open_anything_on() {
        assert!(
            !desktop_from(Some("10.0.0.1 51000 10.0.0.2 22"), Some(":0"), None),
            "ssh with a display is still ssh"
        );
        assert!(!desktop_from(Some("x"), None, None));

        assert!(
            desktop_from(Some(""), Some(":0"), None),
            "an empty SSH_CONNECTION is not a connection"
        );
    }

    #[test]
    fn a_desktop_is_not_the_same_question_as_a_platform() {
        if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
            assert!(
                desktop_from(None, None, None),
                "no desktop found on a platform that always has one"
            );
        } else {
            assert!(
                !desktop_from(None, None, None),
                "a headless box was credited with a desktop"
            );
            assert!(desktop_from(None, Some(":0"), None), "X was not counted");
            assert!(
                desktop_from(None, None, Some("wayland-0")),
                "Wayland was not counted"
            );
        }
    }
}
