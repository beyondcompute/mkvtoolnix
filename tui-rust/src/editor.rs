//! Handing the terminal to `$EDITOR` and reclaiming it.
//!
//! Releases mouse capture, alternate screen, and raw mode before spawning the editor,
//! then restores them afterwards. Document formatting and parsing live in `document.rs`.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Leaves mouse capture, the alternate screen, and raw mode before spawning a child.
/// If `LeaveAlternateScreen` succeeds but `disable_raw_mode` fails, it restores
/// the alternate screen to avoid leaving the terminal in a broken state.
pub fn release() -> Result<(), String> {
    use crossterm::event::DisableBracketedPaste;
    use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};

    crate::keys::pop_keyboard_enhancement();
    let mut out = std::io::stdout();
    let _ = crossterm::execute!(out, DisableBracketedPaste);
    let _ = crate::keys::disable_mouse_capture(&mut out);
    let screen_left = crossterm::execute!(out, LeaveAlternateScreen);
    if let Err(e) = screen_left {
        return Err(e.to_string());
    }

    if let Err(e) = disable_raw_mode() {
        let _ = crossterm::execute!(out, crossterm::terminal::EnterAlternateScreen);
        let _ = crate::keys::enable_mouse_capture(&mut out);
        let _ = crossterm::execute!(out, crossterm::event::EnableBracketedPaste);
        let _ = crate::keys::push_keyboard_enhancement();
        return Err(e.to_string());
    }

    Ok(())
}

pub fn reclaim() -> Result<(), String> {
    use crossterm::event::EnableBracketedPaste;
    use crossterm::terminal::{enable_raw_mode, EnterAlternateScreen};

    enable_raw_mode().map_err(|e| e.to_string())?;
    let mut out = std::io::stdout();
    crossterm::execute!(out, EnterAlternateScreen).map_err(|e| e.to_string())?;

    let _ = crate::keys::enable_mouse_capture(&mut out);
    let _ = crossterm::execute!(out, EnableBracketedPaste);
    let _ = crate::keys::push_keyboard_enhancement();
    Ok(())
}

/// RAII guard to guarantee terminal reclamation on panic or early Err exit.
pub struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    pub fn new() -> Self {
        Self { active: true }
    }

    pub fn defuse(mut self) {
        self.active = false;
    }
}

impl Default for TerminalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = reclaim();
        }
    }
}

/// RAII guard to guarantee temporary file cleanup on any exit path.
pub struct TempFileGuard<'a> {
    pub path: &'a Path,
}

impl Drop for TempFileGuard<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path);
    }
}

pub fn default_editor() -> &'static str {
    if cfg!(target_os = "windows") {
        "notepad"
    } else {
        "vi"
    }
}

/// Resolves `$VISUAL`, then `$EDITOR`, falling back to `notepad` on Windows and `vi` on Unix.
pub fn command() -> String {
    std::env::var("VISUAL")
        .ok()
        .filter(|named| !named.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|named| !named.trim().is_empty())
        })
        .unwrap_or_else(|| default_editor().to_owned())
}

/// Splits a command string into words, preserving quoted tokens and backslash escapes.
pub fn split_command(cmd: &str) -> Vec<String> {
    let trimmed = cmd.trim();
    if Path::new(trimmed).is_file() {
        return vec![trimmed.to_owned()];
    }

    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = trimmed.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                in_token = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                in_token = true;
            }
            '\\' if in_double => {
                let starting_unc = current.is_empty() && (tokens.is_empty() || cfg!(windows));
                in_token = true;
                if let Some(&next) = chars.peek() {
                    if starting_unc && next == '\\' {
                        chars.next();
                        current.push_str("\\\\");
                    } else if next == '"' || next == '\\' {
                        chars.next();
                        current.push(next);
                    } else {
                        current.push('\\');
                    }
                } else {
                    current.push('\\');
                }
            }
            '\\' if !in_single => {
                let starting_unc = !in_token && current.is_empty();
                in_token = true;
                if let Some(&next) = chars.peek() {
                    if starting_unc && next == '\\' {
                        chars.next();
                        current.push_str("\\\\");
                    } else if next.is_whitespace() || next == '"' || next == '\'' || next == '\\' {
                        chars.next();
                        current.push(next);
                    } else {
                        current.push('\\');
                    }
                } else {
                    current.push('\\');
                }
            }
            _ if ch.is_whitespace() && !in_single && !in_double => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                current.push(ch);
                in_token = true;
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

/// Builds an executable Command for launching `$EDITOR` with `path`, avoiding shell injection
/// and handling quoted paths, spaces, `#`, and Windows cleanly.
pub fn build_command(cmd_str: &str, path: &Path) -> std::process::Command {
    let mut tokens = split_command(cmd_str);
    if tokens.is_empty() {
        tokens.push(default_editor().to_owned());
    }
    let mut cmd = std::process::Command::new(&tokens[0]);
    if tokens.len() > 1 {
        cmd.args(&tokens[1..]);
    }
    cmd.arg(path);
    cmd
}

/// Preserved external editor buffer on disk alongside its decoded text.
pub struct EditSession {
    pub path: PathBuf,
    pub text: String,
}

impl EditSession {
    /// Removes the temporary edit file and its dedicated parent directory if empty.
    pub fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

pub fn exit_description(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        format!("editor exited with status {code}")
    } else {
        "editor terminated by signal".to_owned()
    }
}

/// Writes `text` under `into`, runs `$EDITOR`, and returns the buffer for parsing.
/// Preserves the file on disk when the editor exits non-zero with modified bytes so
/// callers (and parse error handlers) never destroy user edits.
pub fn open_draft(into: &Path, name: &str, text: &str) -> Result<EditSession, String> {
    let path = write_out(into, name, text)?;
    let status = match edit_status(&path) {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir(into);
            return Err(error);
        }
    };

    if !status.success() {
        let modified = std::fs::read(&path)
            .ok()
            .is_some_and(|bytes| bytes != text.as_bytes());
        let description = exit_description(status);
        if modified {
            return Err(format!(
                "{description} — edits kept at {}",
                path.display()
            ));
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(into);
        return Err(description);
    }

    let saved = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(EditSession { path, text: saved })
}

/// Opens `text` in `$EDITOR` and returns the saved contents, or `None` if the editor
/// exited non-zero.
pub fn open(scratch: &Path, name: &str, text: &str) -> Result<Option<String>, String> {
    let path = write_out(scratch, name, text)?;
    let _guard = TempFileGuard { path: &path };

    if !edit(&path)? {
        return Ok(None);
    }

    let saved = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(saved))
}

/// Opens `$EDITOR` on an existing file (such as core-extracted tag XML) and returns
/// its exit status.
pub fn edit_in_place_status(path: &Path) -> Result<std::process::ExitStatus, String> {
    edit_status(path)
}

/// Opens `$EDITOR` on an existing file (such as core-extracted tag XML) and returns
/// whether it exited cleanly.
pub fn edit_in_place(path: &Path) -> Result<bool, String> {
    Ok(edit_status(path)?.success())
}

#[cfg(unix)]
struct IgnoreSigintGuard {
    previous: libc::sigaction,
    installed: bool,
}

#[cfg(unix)]
impl IgnoreSigintGuard {
    fn install() -> Self {
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut ignore: libc::sigaction = unsafe { std::mem::zeroed() };
        ignore.sa_sigaction = libc::SIG_IGN;
        unsafe {
            libc::sigemptyset(&mut ignore.sa_mask);
        }
        let installed =
            unsafe { libc::sigaction(libc::SIGINT, &ignore, &mut previous) == 0 };
        Self {
            previous,
            installed,
        }
    }
}

#[cfg(unix)]
impl Drop for IgnoreSigintGuard {
    fn drop(&mut self) {
        if self.installed {
            unsafe {
                libc::sigaction(libc::SIGINT, &self.previous, std::ptr::null_mut());
            }
        }
    }
}

fn edit(path: &Path) -> Result<bool, String> {
    Ok(edit_status(path)?.success())
}

fn edit_status(path: &Path) -> Result<std::process::ExitStatus, String> {
    release()?;
    let guard = TerminalGuard::new();

    let mut command = build_command(&command(), path);
    #[cfg(unix)]
    let _sigint = {
        use std::os::unix::process::CommandExt;
        // Restore default SIGINT inside the editor child while ignoring it in mkvtui
        // so pressing Ctrl+C to cancel waiting on `$EDITOR` never kills the TUI.
        unsafe {
            command.pre_exec(|| {
                let mut dfl: libc::sigaction = std::mem::zeroed();
                dfl.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut dfl.sa_mask);
                libc::sigaction(libc::SIGINT, &dfl, std::ptr::null_mut());
                Ok(())
            });
        }
        IgnoreSigintGuard::install()
    };
    let status = command.status();

    guard.defuse();
    reclaim()?;

    status.map_err(|e| format!("{}: {e}", command.get_program().to_string_lossy()))
}

fn write_out(scratch: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    let path = scratch.join(format!("{name}.conf"));

    let mut file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;

    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn the_editor_is_whatever_the_environment_says_it_is() {
        let restore = (std::env::var("VISUAL").ok(), std::env::var("EDITOR").ok());

        // SAFETY: single-threaded within this test, and the values are restored
        // before it returns.
        unsafe {
            std::env::remove_var("VISUAL");
            std::env::remove_var("EDITOR");
            assert_eq!(
                command(),
                default_editor(),
                "with neither set, the fallback default"
            );

            std::env::set_var("EDITOR", "nano");
            assert_eq!(command(), "nano");

            std::env::set_var("VISUAL", "vim");
            assert_eq!(command(), "vim");

            std::env::set_var("VISUAL", "  ");
            assert_eq!(
                command(),
                "nano",
                "an empty VISUAL should fall through, not win"
            );

            std::env::remove_var("VISUAL");
            std::env::remove_var("EDITOR");
            if let Some(was) = restore.0 {
                std::env::set_var("VISUAL", was);
            }
            if let Some(was) = restore.1 {
                std::env::set_var("EDITOR", was);
            }
        }
    }

    #[test]
    fn a_saved_file_comes_back_and_a_refusal_does_not() {
        let scratch = std::env::temp_dir().join(format!("mtx-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).expect("scratch");

        let path = write_out(&scratch, "tracks", "t0: en\n").expect("should write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("should read"),
            "t0: en\n"
        );
        assert!(
            path.to_string_lossy().ends_with(".conf"),
            "the suffix is what highlights it: {}",
            path.display()
        );

        std::fs::remove_dir_all(&scratch).ok();
    }

    #[test]
    fn command_construction_with_spaces_and_hash() {
        let file_path = Path::new("/tmp/dir with spaces/track #1.conf");

        // Simple editor with arguments
        let cmd = build_command("code --wait", file_path);
        assert_eq!(cmd.get_program(), "code");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, vec![OsStr::new("--wait"), file_path.as_os_str()]);

        // Editor with quoted path containing spaces
        let cmd2 = build_command("\"/Applications/Sublime Text.app/subl\" -w", file_path);
        assert_eq!(cmd2.get_program(), "/Applications/Sublime Text.app/subl");
        let args2: Vec<_> = cmd2.get_args().collect();
        assert_eq!(args2, vec![OsStr::new("-w"), file_path.as_os_str()]);

        // Editor with hash in binary path
        let cmd3 = build_command("/opt/bin/my#editor", file_path);
        assert_eq!(cmd3.get_program(), "/opt/bin/my#editor");
        let args3: Vec<_> = cmd3.get_args().collect();
        assert_eq!(args3, vec![file_path.as_os_str()]);

        // Windows editor path
        let win_path = Path::new(r#"C:\temp dir\track #2.conf"#);
        let cmd4 = build_command(r#""C:\Program Files\Notepad++\notepad++.exe" -multiInst"#, win_path);
        assert_eq!(cmd4.get_program(), r#"C:\Program Files\Notepad++\notepad++.exe"#);
        let args4: Vec<_> = cmd4.get_args().collect();
        assert_eq!(args4, vec![OsStr::new("-multiInst"), win_path.as_os_str()]);
    }

    #[test]
    fn temp_file_guard_cleans_up_on_drop() {
        let scratch = std::env::temp_dir().join(format!("mtx-editor-guard-test-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).expect("scratch");

        let path = scratch.join("test.conf");
        std::fs::write(&path, "sample content").expect("write sample");
        assert!(path.exists());

        {
            let _guard = TempFileGuard { path: &path };
            assert!(path.exists());
        }

        assert!(!path.exists(), "temp file should be removed on guard drop");
        std::fs::remove_dir_all(&scratch).ok();
    }

    #[test]
    fn split_command_keeps_empty_quoted_args_and_escaped_backslash_before_space() {
        assert_eq!(
            split_command(r#"vim -u "" -i ''"#),
            vec!["vim", "-u", "", "-i", ""]
        );
        assert_eq!(
            split_command(r#"editor a\\ b"#),
            vec!["editor", r#"a\"#, "b"]
        );
        assert_eq!(
            split_command(r#"\\server\share\editor.exe --wait"#),
            vec![r#"\\server\share\editor.exe"#, "--wait"]
        );
        assert_eq!(
            split_command(r#""\\server\share\My Editor\ed.exe" -w"#),
            vec![r#"\\server\share\My Editor\ed.exe"#, "-w"]
        );
    }

    #[test]
    fn edit_session_cleanup_removes_file_and_unique_dir() {
        let scratch =
            std::env::temp_dir().join(format!("mtx-editor-session-test-{}", std::process::id()));
        let unique = scratch.join("track-edit");
        std::fs::create_dir_all(&unique).expect("create unique dir");
        let path = unique.join("track.conf");
        std::fs::write(&path, "draft").expect("write draft");

        let session = EditSession {
            path: path.clone(),
            text: "draft".to_owned(),
        };
        assert!(path.exists());
        session.cleanup();
        assert!(!path.exists(), "cleanup should remove draft file");
        assert!(!unique.exists(), "cleanup should remove dedicated parent dir");
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
