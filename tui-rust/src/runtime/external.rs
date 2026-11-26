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

fn in_place_chapters_extension(path: &str, content: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension();
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
        return Some("cue");
    }
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("xml"))
        || content
            .strip_prefix('\u{feff}')
            .unwrap_or(content)
            .trim_start()
            .starts_with('<')
    {
        return Some("xml");
    }
    None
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
            application.message = Some(format!("could not create viewing directory: {error}"));
            return None;
        }
    };

    application.message = Some(match session::view(client, track, &into) {
        Ok(viewable) => match viewer::show(Path::new(&viewable.path)) {
            Ok(()) => format!(
                "opened {} \u{2014} {}",
                model::human_bytes(viewable.bytes),
                viewable.kind
            ),
            Err(error) => error,
        },
        Err(error) => error,
    });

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

            let saved = through_editor(terminal, scratch, "track", &text, application)?;
            document::read_row(&saved, &schema, &track)
        }

        Target::Tags(row) => {
            // Use a fresh unique subdirectory per edit so canceling a second edit never clobbers an active replacement file.
            let into = match unique_edit_dir(scratch, "tags") {
                Ok(into) => into,
                Err(error) => {
                    application.message = Some(format!("{}: {error}", scratch.display()));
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
                        application.message = Some("could not allocate a distinct tag edit path".to_owned());
                        return None;
                    }
                    if let Err(error) = std::fs::copy(&active, &path) {
                        application.message = Some(format!("{active}: {error}"));
                        return None;
                    }
                    path
                }
                None => match session::edit_tags(client, row.clone(), &into) {
                    Ok(written) => PathBuf::from(written.path),
                    Err(error) => {
                        application.message = Some(error);
                        return None;
                    }
                },
            };

            if !through_editor_in_place(terminal, &path, application)? {
                application.message = Some("no changes".to_owned());
                return None;
            }

            let Some(path_str) = path.to_str() else {
                application.message = Some("non-UTF-8 tag path is not supported".to_owned());
                return None;
            };
            return Some(Request::ReplaceMetadata {
                track: row.clone(),
                path: path_str.to_owned(),
            });
        }

        Target::Chapters(file) => {
            let row = application.state.tracks.iter().find(|track| {
                track.is_chapters() && track.file.as_deref() == Some(file.as_str())
            })?;
            let row_id = row.id.clone();

            let text = if row.is_overridden() {
                let replacement = row.replacement().to_owned();
                let content = match std::fs::read_to_string(&replacement) {
                    Ok(text) => text,
                    Err(error) => {
                        application.message = Some(format!("{replacement}: {error}"));
                        return None;
                    }
                };
                // XML and CUE chapters cannot be parsed as simple OGM text; edit a fresh copy in place.
                if let Some(ext) = in_place_chapters_extension(&replacement, &content) {
                    let into = match unique_edit_dir(scratch, "chapters") {
                        Ok(into) => into,
                        Err(error) => {
                            application.message = Some(format!("{}: {error}", scratch.display()));
                            return None;
                        }
                    };
                    let path = into.join(format!("edited.{ext}"));
                    if let Err(error) = std::fs::copy(&replacement, &path) {
                        application.message = Some(format!("{replacement}: {error}"));
                        return None;
                    }
                    if !through_editor_in_place(terminal, &path, application)? {
                        application.message = Some("no changes".to_owned());
                        return None;
                    }
                    let Some(path_str) = path.to_str() else {
                        application.message = Some("non-UTF-8 chapters path is not supported".to_owned());
                        return None;
                    };
                    return Some(Request::ReplaceMetadata {
                        track: row_id,
                        path: path_str.to_owned(),
                    });
                }
                content
            } else {
                let answer = match client.ask(wire::ChaptersOf { file: file.clone() }) {
                    Ok(answer) => answer,
                    Err(error) => {
                        application.message = Some(describe(client, error));
                        return None;
                    }
                };
                document::write_chapters(&answer.chapters, answer.editions)
            };
            let saved = through_editor(terminal, scratch, "chapters", &text, application)?;

            let clean = match document::chapters_changed(&text, &saved) {
                Ok(Some(clean)) => clean,
                Ok(None) => {
                    application.message = Some("no changes".to_owned());
                    return None;
                }
                Err(problem) => {
                    application.message = Some(format!("no changes — {problem}"));
                    return None;
                }
            };

            let into = match unique_edit_dir(scratch, "chapters") {
                Ok(into) => into,
                Err(error) => {
                    application.message = Some(format!("{}: {error}", scratch.display()));
                    return None;
                }
            };
            let path = into.join("edited.txt");
            if let Err(error) = std::fs::write(&path, clean) {
                application.message = Some(format!("{}: {error}", path.display()));
                return None;
            }

            let Some(path_str) = path.to_str() else {
                application.message = Some("non-UTF-8 chapters path is not supported".to_owned());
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

            let saved = through_editor(terminal, scratch, &property.key, &text, application)?;
            document::read_column(&saved, &property, &tracks.iter().collect::<Vec<_>>())
        }
    };

    match edits {
        Err(problem) => {
            application.message = Some(format!("no changes — {problem}"));
            None
        }
        Ok(edits) if edits.is_empty() => {
            application.message = Some("no changes".to_owned());
            None
        }
        Ok(edits) => Some(Request::SetMany { edits }),
    }
}

/// Runs `$EDITOR` in place on `path` and reports whether the file bytes changed.
fn through_editor_in_place<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    path: &Path,
    application: &mut app::App,
) -> Option<bool> {
    let before = std::fs::read(path).ok();
    let saved = editor::edit_in_place(path);
    terminal.clear().ok();

    match saved {
        Ok(true) => match std::fs::read(path) {
            Ok(after) => Some(Some(after) != before),
            Err(_) => Some(false),
        },
        Ok(false) => Some(false),
        Err(error) => {
            application.message = Some(error);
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
) -> Option<String> {
    let saved = editor::open(scratch, name, text);
    terminal.clear().ok();

    match saved {
        Ok(saved) => saved,
        Err(error) => {
            application.message = Some(error);
            None
        }
    }
}
