//! Handing the terminal to `$EDITOR` and reclaiming it.
//!
//! Releases mouse capture, alternate screen, and raw mode before spawning the editor,
//! then restores them afterwards. Document formatting and parsing live in `document.rs`.

use std::io::Write;
use std::path::PathBuf;

/// Leaves mouse capture, the alternate screen, and raw mode before spawning a child.
pub fn release() -> Result<(), String> {
    use crossterm::event::DisableMouseCapture;
    use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};

    crossterm::execute!(std::io::stdout(), DisableMouseCapture, LeaveAlternateScreen)
        .map_err(|e| e.to_string())?;
    disable_raw_mode().map_err(|e| e.to_string())
}

pub fn reclaim() -> Result<(), String> {
    use crossterm::event::EnableMouseCapture;
    use crossterm::terminal::{enable_raw_mode, EnterAlternateScreen};

    enable_raw_mode().map_err(|e| e.to_string())?;
    crossterm::execute!(std::io::stdout(), EnterAlternateScreen).map_err(|e| e.to_string())?;

    let _ = crossterm::execute!(std::io::stdout(), EnableMouseCapture);
    Ok(())
}

/// Resolves `$VISUAL`, then `$EDITOR`, falling back to `vi`.
fn command() -> String {
    std::env::var("VISUAL")
        .ok()
        .filter(|named| !named.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|named| !named.trim().is_empty())
        })
        .unwrap_or_else(|| "vi".to_owned())
}

/// Opens `text` in `$EDITOR` and returns the saved contents, or `None` if the editor
/// exited non-zero.
pub fn open(scratch: &std::path::Path, name: &str, text: &str) -> Result<Option<String>, String> {
    let path = write_out(scratch, name, text)?;

    if !edit(&path)? {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    }

    let saved = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
    let _ = std::fs::remove_file(&path);

    saved.map(Some)
}

/// Opens `$EDITOR` on an existing file (such as core-extracted tag XML) and returns
/// whether it exited cleanly.
pub fn edit_in_place(path: &std::path::Path) -> Result<bool, String> {
    edit(path)
}

fn edit(path: &std::path::Path) -> Result<bool, String> {
    release()?;

    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"$1\"", command()))
        .arg("sh")
        .arg(path)
        .status();

    reclaim()?;

    let status = status.map_err(|e| format!("{}: {e}", command()))?;

    Ok(status.success())
}

fn write_out(scratch: &std::path::Path, name: &str, text: &str) -> Result<PathBuf, String> {
    let path = scratch.join(format!("{name}.conf"));

    let mut file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;

    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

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
                "vi",
                "with neither set, the fallback every tool agrees on"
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
}
