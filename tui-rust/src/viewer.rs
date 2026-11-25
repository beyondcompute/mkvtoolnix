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

fn launcher_command_for_os(target_os: &str, path: &Path) -> std::process::Command {
    let mut command = if target_os == "windows" {
        // Avoid `cmd /C start`, which interprets shell metacharacters (&, |, ^, %VAR%).
        let mut cmd = std::process::Command::new("rundll32");
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    } else if target_os == "macos" {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    command.arg(path);
    command.stdin(std::process::Stdio::null());
    command.stdout(std::process::Stdio::null());
    command.stderr(std::process::Stdio::null());
    command
}

fn launcher_command(path: &Path) -> std::process::Command {
    if cfg!(target_os = "windows") {
        launcher_command_for_os("windows", path)
    } else if cfg!(target_os = "macos") {
        launcher_command_for_os("macos", path)
    } else {
        launcher_command_for_os("linux", path)
    }
}

/// Spawns the platform desktop launcher detached from stdio without waiting for exit.
pub fn show(path: &Path) -> Result<(), String> {
    let mut command = launcher_command(path);
    let launcher_name = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run {launcher_name}: {error}"))?;

    std::thread::spawn(move || {
        let _ = child.wait();
    });

    Ok(())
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

    #[test]
    fn launcher_command_construction() {
        let path = Path::new("attachment.png");

        let windows = launcher_command_for_os("windows", path);
        assert_eq!(windows.get_program(), "rundll32");
        let args: Vec<_> = windows.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, vec!["url.dll,FileProtocolHandler", "attachment.png"]);

        let macos = launcher_command_for_os("macos", path);
        assert_eq!(macos.get_program(), "open");
        let args: Vec<_> = macos.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, vec!["attachment.png"]);

        let linux = launcher_command_for_os("linux", path);
        assert_eq!(linux.get_program(), "xdg-open");
        let args: Vec<_> = linux.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, vec!["attachment.png"]);

        let active = launcher_command(path);
        let active_args: Vec<_> = active.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(active_args.last().copied(), Some("attachment.png"));
    }
}
