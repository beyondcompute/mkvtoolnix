//! Handing a file to whatever the desktop opens it with.
//!
//! Not the editor handover, and much cheaper than it: the desktop launcher
//! returns as soon as it has accepted the request, so nothing here touches the
//! terminal. No raw mode to give up, no alternate screen to leave, no redraw.
//! That is the whole difference between `v` and `x`.
//!
//! ## Only where there is a desktop to hand it to
//!
//! The launcher opens the file on the machine running this program. Over SSH that
//! is a screen nobody is sitting at: `open` succeeds, reports success, and the
//! user sees nothing at all -- and a terminal program is used over SSH constantly,
//! so this is the ordinary case rather than the exotic one.
//!
//! It is not a platform question, which was the first guess. A Mac reached over
//! SSH is as broken as a Linux box with no display, and a Linux box with a display
//! is fine. So the gate is "is there a desktop here", asked of the environment.
//!
//! ## What it does not check
//!
//! Whether the file is safe to hand over. That is settled before this is reached,
//! by the core choosing the name and the extension it writes -- see
//! `mkvtoolnix-core/attachments.h`. A check here would be a second opinion about a
//! decision already made, which is how two answers to one question start.

use std::path::Path;

/// Whether there is a desktop on this machine to open a file on.
///
/// Split from the environment so it can be tested: the answer depends on three
/// variables and nothing else, and the reasoning is worth pinning down rather
/// than discovering on somebody's SSH session.
///
/// `ssh` is `SSH_CONNECTION`, and it settles the question on every platform: the
/// file would open where the program is running, not where the person is.
/// `display` and `wayland` are the X and Wayland variables, and they only matter
/// where a machine can be up without a desktop -- macOS always has one.
pub fn desktop_from(ssh: Option<&str>, display: Option<&str>, wayland: Option<&str>) -> bool {
    if ssh.is_some_and(|value| !value.is_empty()) {
        return false;
    }

    // Windows and macOS have a desktop whenever anybody is logged in to them, and
    // neither sets these. Asking for them there would answer "no" everywhere,
    // which is the mirror of the bug this is here to avoid.
    if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
        return true;
    }

    [display, wayland]
        .iter()
        .any(|value| value.is_some_and(|value| !value.is_empty()))
}

/// The same question, asked of this process.
pub fn desktop() -> bool {
    let read = |name: &str| std::env::var(name).ok();

    desktop_from(
        read("SSH_CONNECTION").as_deref(),
        read("DISPLAY").as_deref(),
        read("WAYLAND_DISPLAY").as_deref(),
    )
}

/// The launcher for this platform.
///
/// Not configurable, and not `$BROWSER` or anything like it: these three are how
/// each desktop is *asked* which application opens a file, so overriding them
/// would be naming an application ourselves -- which is the association the
/// desktop already holds, better than we could.
fn launcher() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "start"
    } else {
        "xdg-open"
    }
}

/// Asks the desktop to open it, and does not wait to see what happens.
///
/// Spawned rather than run to completion: the launcher exits immediately, but the
/// application it starts does not, and waiting on a handler that stays open until
/// the user closes it would hang the event loop for as long as they look at the
/// file.
///
/// Which is also why success here means very little -- the launcher can accept a
/// request whose application then fails. Reported anyway, because a caller has to
/// distinguish "there was no launcher at all" from "it has been handed over": the
/// first is worth a message, and silence would leave a key that looks broken.
pub fn show(path: &Path) -> Result<(), String> {
    std::process::Command::new(launcher())
        .arg(path)
        // Detached from our streams. The launcher says little, but on some
        // desktops `xdg-open` is a shell script that writes to stderr -- and
        // stderr is our screen.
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
        // The one that is easy to get wrong by thinking about platforms. A Mac
        // reached over SSH would open the file on the Mac's own screen: `open`
        // succeeds, and the person watching a terminal somewhere else sees
        // nothing. Checked before the platform, so it holds everywhere.
        assert!(
            !desktop_from(Some("10.0.0.1 51000 10.0.0.2 22"), Some(":0"), None),
            "ssh with a display is still ssh"
        );
        assert!(!desktop_from(Some("x"), None, None));

        // Empty is unset. Some shells export the name with nothing in it, and
        // treating that as a live connection would take the key away for no
        // reason.
        assert!(
            desktop_from(Some(""), Some(":0"), None),
            "an empty SSH_CONNECTION is not a connection"
        );
    }

    #[test]
    fn a_desktop_is_not_the_same_question_as_a_platform() {
        // On macOS and Windows there is always one, and neither sets DISPLAY --
        // so asking for it would answer "no" on the two platforms where the
        // answer is always yes.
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
