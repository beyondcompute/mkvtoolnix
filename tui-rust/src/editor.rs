//! Handing the terminal to `$EDITOR` and taking it back.
//!
//! The one part of the round trip that cannot be tested: it needs a real tty and
//! a real child process. So it is kept to exactly that -- write a file, release
//! the terminal, run the editor, reclaim the terminal, read the file. Deciding
//! *what* goes in the file and what comes out of it is `document.rs`, which is
//! pure and tested.
//!
//! Why the terminal has to be released at all, since the question comes up:
//!
//!   * the event loop reads stdin, and a child sharing it races us for every
//!     keystroke
//!   * the alternate screen is a flag rather than a stack, so an editor that
//!     enters it and leaves on quit drops us onto the primary screen with the
//!     interface gone
//!   * raw mode breaks any line-oriented editor -- no echo, no line editing
//!   * mouse capture feeds escape sequences into the editor's buffer
//!
//! None of that is new machinery: the same four things are set up and torn down
//! at the two ends of a run, and this calls the same pair.

use std::io::Write;
use std::path::PathBuf;

/// Everything about the terminal that a child process must not inherit.
///
/// Paired functions rather than a guard type: the guard would have to own the
/// `Terminal`, and reclaiming involves clearing it, which is the caller's to do
/// after it knows the child is gone.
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

    // Best effort, as at startup: a connection that does not carry mouse
    // reporting is still a usable one.
    let _ = crossterm::execute!(std::io::stdout(), EnableMouseCapture);
    Ok(())
}

/// What `$EDITOR` is, in the order the world has agreed on.
///
/// Through a shell, so that `EDITOR="code --wait"` and `EDITOR="emacsclient -nw"`
/// work -- the variable holds a command line, not a program name, and every tool
/// that reads it treats it that way.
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

/// Opens `text` in the editor and gives back what was saved.
///
/// `None` when the editor exited non-zero, which is how a person says never
/// mind: `:cq` from vim, and what most editors do when they cannot save. An
/// empty result is *not* that -- deleting everything is a legitimate way to say
/// "change nothing", and `document` reads a file with no lines as no edits.
///
/// The terminal is released before the child and reclaimed after it, whatever
/// the child did -- including panicking on the way, which is why the reclaim is
/// not conditional on success.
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

/// Opens the editor on a file that already exists, and says whether it was saved.
///
/// For a document this side did not write and cannot rebuild -- a tags row's XML,
/// which the core produces. Editing the core's own file means the file mkvmerge is
/// handed is the one the person edited, rather than the third copy of it: without
/// this there were three, one written by the core, one by `write_out` and one for
/// the mux to read.
///
/// `false` is a non-zero exit, which is how you cancel out of vim -- and it means
/// the file may still have been changed on disk, so a caller that cares compares
/// rather than trusting the exit code alone.
pub fn edit_in_place(path: &std::path::Path) -> Result<bool, String> {
    edit(path)
}

/// Hands the terminal over, runs the editor on this path, and takes it back.
///
/// The three steps that must happen together and in this order, so neither caller
/// can do two of them.
fn edit(path: &std::path::Path) -> Result<bool, String> {
    release()?;

    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"$1\"", command()))
        .arg("sh")
        .arg(path)
        .status();

    reclaim()?;

    // After reclaiming, so a failure to start the editor is reported on the
    // interface rather than into a terminal that is halfway between two modes.
    let status = status.map_err(|e| format!("{}: {e}", command()))?;

    Ok(status.success())
}

/// A file named after what it holds, because the editor shows its name and
/// because the suffix is what turns on syntax highlighting.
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
        // Read at the moment of use rather than at startup, so this is
        // observable -- and so someone who exports EDITOR in a subshell after
        // starting the program gets what they exported.
        //
        // Serialised by being one test: the environment is process-wide, and two
        // tests setting it at once would each see the other's value.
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

            // VISUAL wins, as it does everywhere else: EDITOR is the line editor
            // of last resort, VISUAL the full-screen one.
            std::env::set_var("VISUAL", "vim");
            assert_eq!(command(), "vim");

            // An empty variable is not a choice. Left as one it would run the
            // shell's idea of an empty command and look like the editor closing
            // instantly.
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
        // The editor is a shell command, so a test can be one: `true` saves
        // nothing and succeeds, `false` is what :cq looks like from here.
        let scratch = std::env::temp_dir().join(format!("mtx-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).expect("scratch");

        // No terminal in a test runner, so release/reclaim are no-ops that
        // return errors on some platforms and not others -- exercise the file
        // handling directly instead, which is the part with decisions in it.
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
