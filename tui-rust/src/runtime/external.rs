//! External editor and desktop-viewer handoffs for interactive sessions.

use std::path::{Path, PathBuf};

use crate::command::{Request, Target};
use crate::core::client::Client;
use crate::session::describe;
use crate::{app, document, editor, model, paths, session, viewer, wire};

/// Creates a guaranteed-unique subdirectory under `scratch` so repeated edits
/// never collide with or truncate an active replacement file (even under coarse clocks).
fn unique_edit_dir(scratch: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    let pid = std::process::id();
    for _ in 0..1000 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or_default();
        let candidate = scratch.join(format!("{prefix}-{pid}-{nanos}-{seq}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique scratch directory",
    ))
}

fn has_chapters_extension(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension();
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
        return Some("cue");
    }
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("xml")) {
        return Some("xml");
    }
    None
}

fn looks_like_xml(content: &str) -> bool {
    content
        .strip_prefix('\u{feff}')
        .unwrap_or(content)
        .trim_start()
        .starts_with('<')
}

/// Extracts an attachment via the core and hands it to the system desktop viewer.
pub fn hand_to_the_desktop(
    client: &mut Client,
    application: &mut app::App,
    request: Request,
) -> Option<Request> {
    let Request::View { track } = request else {
        return Some(request);
    };

    let into = match paths::viewing() {
        Ok(dir) => dir,
        Err(error) => {
            application.set_error(format!("could not create viewing directory: {error}"));
            return None;
        }
    };

    match session::view(client, track, &into) {
        Ok(viewable) => match viewer::show(Path::new(&viewable.path)) {
            Ok(()) => application.set_notice(format!(
                "opened {} \u{2014} {}",
                model::human_bytes(viewable.bytes),
                viewable.kind
            )),
            Err(error) => application.set_error(error),
        },
        Err(error) => application.set_error(error),
    };

    None
}

/// Runs `$EDITOR` for externalized row, column, chapters, or tags requests.
pub fn externalize<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    client: &mut Client,
    scratch: &Path,
    application: &mut app::App,
    request: Request,
) -> Option<Request> {
    let Request::Externalize(target) = request else {
        return Some(request);
    };

    let mut draft = None;
    let _ = &draft;

    let edits = match &target {
        Target::Row(id) => {
            let track = application
                .state
                .tracks
                .iter()
                .find(|track| track.id == *id)?
                .clone();
            let schema = application.schema().to_vec();
            let text = document::write_row(&application.state, &schema, &track);

            let session = through_editor(terminal, scratch, "track", &text, application)?;
            let parsed = document::read_row(&session.text, &schema, &track);
            draft = Some(session);
            parsed
        }

        Target::Tags(row) => {
            // Use a fresh unique subdirectory per edit so canceling a second edit never clobbers an active replacement file.
            let into = match unique_edit_dir(scratch, "tags") {
                Ok(into) => into,
                Err(error) => {
                    application.set_error(format!("{}: {error}", scratch.display()));
                    return None;
                }
            };

            let active = application
                .state
                .tracks
                .iter()
                .find(|track| track.id == *row)
                .filter(|track| track.is_overridden())
                .map(|track| track.replacement().to_owned());

            let path = match active {
                Some(active) => {
                    let path = into.join("edited.xml");
                    if path == Path::new(&active) {
                        let _ = std::fs::remove_dir(&into);
                        application.set_error("could not allocate a distinct tag edit path".to_owned());
                        return None;
                    }
                    if let Err(error) = std::fs::copy(&active, &path) {
                        let _ = std::fs::remove_dir(&into);
                        application.set_error(format!("{active}: {error}"));
                        return None;
                    }
                    path
                }
                None => match session::edit_tags(client, row.clone(), &into) {
                    Ok(written) => PathBuf::from(written.path),
                    Err(error) => {
                        let _ = std::fs::remove_dir(&into);
                        application.set_error(error);
                        return None;
                    }
                },
            };

            if !through_editor_in_place(terminal, &path, application)? {
                application.set_notice("no changes".to_owned());
                return None;
            }

            let Some(path_str) = path.to_str() else {
                application.set_error("non-UTF-8 tag path is not supported".to_owned());
                return None;
            };
            return Some(Request::ReplaceMetadata {
                track: row.clone(),
                path: path_str.to_owned(),
            });
        }

        Target::Chapters(track_id) => {
            let row = application
                .state
                .tracks
                .iter()
                .find(|track| track.id == *track_id && track.is_chapters())?;
            let row_id = row.id.clone();
            let external_source = row.chapters_path().map(str::to_owned);

            if let Some(source) = external_source {
                let file_name = std::path::Path::new(&source)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or("edited.xml");
                return edit_chapters_in_place(
                    terminal,
                    scratch,
                    application,
                    row_id,
                    &source,
                    file_name,
                );
            }

            if application
                .state
                .tracks
                .iter()
                .any(crate::model::Track::is_external_chapters)
            {
                application.set_notice(
                    "edit the external chapters row, or Ctrl+U to remove it first".to_owned(),
                );
                return None;
            }

            let file = row.file.clone()?;
            let text = if row.is_overridden() {
                let replacement = row.replacement().to_owned();
                if let Some(ext) = has_chapters_extension(&replacement) {
                    return edit_chapters_in_place(
                        terminal,
                        scratch,
                        application,
                        row_id,
                        &replacement,
                        &format!("edited.{ext}"),
                    );
                }
                let content = match std::fs::read_to_string(&replacement) {
                    Ok(text) => text,
                    Err(error) => {
                        application.set_error(format!("{replacement}: {error}"));
                        return None;
                    }
                };
                if looks_like_xml(&content) {
                    return edit_chapters_in_place(
                        terminal,
                        scratch,
                        application,
                        row_id,
                        &replacement,
                        "edited.xml",
                    );
                }
                content
            } else {
                let answer = match client.ask(wire::ChaptersOf { file }) {
                    Ok(answer) => answer,
                    Err(error) => {
                        application.set_error(describe(client, error));
                        return None;
                    }
                };
                document::write_chapters(&answer.chapters, answer.editions)
            };
            let session = through_editor(terminal, scratch, "chapters", &text, application)?;

            let clean = match document::chapters_changed(&text, &session.text) {
                Ok(Some(clean)) => {
                    session.cleanup();
                    clean
                }
                Ok(None) => {
                    session.cleanup();
                    application.set_notice("no changes".to_owned());
                    return None;
                }
                Err(problem) => {
                    application.set_error(format!(
                        "no changes — {problem} (edits kept at {})",
                        session.path.display()
                    ));
                    return None;
                }
            };

            let into = match unique_edit_dir(scratch, "chapters") {
                Ok(into) => into,
                Err(error) => {
                    application.set_error(format!("{}: {error}", scratch.display()));
                    return None;
                }
            };
            let path = into.join("edited.txt");
            if let Err(error) = std::fs::write(&path, clean) {
                let _ = std::fs::remove_dir(&into);
                application.set_error(format!("{}: {error}", path.display()));
                return None;
            }

            let Some(path_str) = path.to_str() else {
                application.set_error("non-UTF-8 chapters path is not supported".to_owned());
                return None;
            };
            return Some(Request::ReplaceMetadata {
                track: row_id,
                path: path_str.to_owned(),
            });
        }

        Target::Column(key) => {
            let synthetic = document::the_copy_column();
            let property = if *key == synthetic.key {
                synthetic
            } else {
                application
                    .schema()
                    .iter()
                    .find(|property| property.key == *key)?
                    .clone()
            };

            let tracks: Vec<model::Track> = application
                .rows_for_column(key)
                .into_iter()
                .cloned()
                .collect();
            let text = document::write_column(
                &application.state,
                &property,
                &tracks.iter().collect::<Vec<_>>(),
            );

            let session = through_editor(terminal, scratch, &property.key, &text, application)?;
            let parsed = document::read_column(
                &session.text,
                &property,
                &tracks.iter().collect::<Vec<_>>(),
            );
            draft = Some(session);
            parsed
        }
    };

    match edits {
        Err(problem) => {
            let kept = draft
                .as_ref()
                .map(|s| format!(" (edits kept at {})", s.path.display()))
                .unwrap_or_default();
            application.set_error(format!("no changes — {problem}{kept}"));
            None
        }
        Ok(edits) if edits.is_empty() => {
            if let Some(session) = draft {
                session.cleanup();
            }
            application.set_notice("no changes".to_owned());
            None
        }
        Ok(edits) => Some(Request::SetMany {
            edits,
            draft: draft.map(|session| session.path),
        }),
    }
}

// Copy the bytes, including any non-UTF-8 text, without inheriting the
// original's read-only permissions. The scratch directory is private.
fn copy_chapter_draft(source: &Path, draft: &Path) -> std::io::Result<()> {
    let mut input = std::fs::File::open(source)?;
    let mut output = std::fs::File::create_new(draft)?;
    std::io::copy(&mut input, &mut output)?;
    Ok(())
}

fn edit_chapters_in_place<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    scratch: &Path,
    application: &mut app::App,
    row_id: String,
    replacement: &str,
    file_name: &str,
) -> Option<Request> {
    let into = match unique_edit_dir(scratch, "chapters") {
        Ok(into) => into,
        Err(error) => {
            application.set_error(format!("{}: {error}", scratch.display()));
            return None;
        }
    };
    let path = into.join(file_name);
    if let Err(error) = copy_chapter_draft(Path::new(replacement), &path) {
        let _ = std::fs::remove_dir_all(&into);
        let short = format!("{error} — {file_name}");
        application.record(app::Severity::Failed, format!("{short}\n{replacement}"), app::Message::now());
        application.set_error(short);
        return None;
    }
    if !through_editor_in_place(terminal, &path, application)? {
        application.set_notice("no changes".to_owned());
        return None;
    }
    let Some(path_str) = path.to_str() else {
        application.set_error("non-UTF-8 chapters path is not supported".to_owned());
        return None;
    };
    Some(Request::ReplaceMetadata {
        track: row_id,
        path: path_str.to_owned(),
    })
}

/// Runs `$EDITOR` in place on `path` and reports whether the file bytes changed.
/// Cleans up `path` if the editor exited without modifying bytes.
fn through_editor_in_place<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    path: &Path,
    application: &mut app::App,
) -> Option<bool> {
    let before = std::fs::read(path).ok();
    let status = editor::edit_in_place_status(path);
    terminal.clear().ok();

    match status {
        Ok(exit) if exit.success() => match std::fs::read(path) {
            Ok(after) if before.as_deref() != Some(after.as_slice()) => Some(true),
            _ => {
                let _ = std::fs::remove_file(path);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
                Some(false)
            }
        },
        Ok(exit) => {
            let modified = std::fs::read(path)
                .ok()
                .is_some_and(|after| Some(after) != before);
            let description = editor::exit_description(exit);
            if modified {
                let message = format!("{description}\nedits kept at {}", path.display());
                application.record(app::Severity::Failed, &message, app::Message::now());
                application.set_error(message);
            } else {
                let _ = std::fs::remove_file(path);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
                application.set_error(description);
            }
            None
        }
        Err(error) => {
            let _ = std::fs::remove_file(path);
            if let Some(parent) = path.parent() {
                let _ = std::fs::remove_dir(parent);
            }
            application.set_error(error);
            None
        }
    }
}

fn through_editor<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    scratch: &Path,
    name: &str,
    text: &str,
    application: &mut app::App,
) -> Option<editor::EditSession> {
    let into = match unique_edit_dir(scratch, name) {
        Ok(into) => into,
        Err(error) => {
            application.set_error(format!("{}: {error}", scratch.display()));
            return None;
        }
    };
    let saved = editor::open_draft(&into, name, text);
    terminal.clear().ok();

    match saved {
        Ok(session) => Some(session),
        Err(error) => {
            application.set_error(error);
            None
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn read_only_chapter_source_produces_a_writable_independent_draft() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.xml");
    let draft = dir.path().join("draft.xml");
    let bytes = b"<ChapterString>Ouvert\xfcre</ChapterString>";
    std::fs::write(&source, bytes).unwrap();
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o444)).unwrap();

    copy_chapter_draft(&source, &draft).unwrap();
    assert_eq!(std::fs::read(&draft).unwrap(), bytes);
    assert!(!draft.metadata().unwrap().permissions().readonly());
    std::fs::write(&draft, b"edited").unwrap();
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    assert!(source.metadata().unwrap().permissions().readonly());
}
