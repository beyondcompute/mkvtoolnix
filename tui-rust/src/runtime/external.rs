//! External editor and desktop-viewer handoffs for interactive sessions.

use std::path::{Path, PathBuf};

use crate::command::{Request, Target};
use crate::core::client::Client;
use crate::session::describe;
use crate::{app, document, editor, model, paths, session, viewer, wire};

/// Extracts an attachment via the core and hands it to the system desktop viewer.
pub fn hand_to_the_desktop(
    client: &mut Client,
    application: &mut app::App,
    request: Request,
) -> Option<Request> {
    let Request::View { track } = request else {
        return Some(request);
    };

    let into = paths::viewing();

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
            // Use a fresh subdirectory per edit so canceling a second edit never clobbers an active replacement file.
            let into = scratch.join(format!(
                "tags-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since| since.as_nanos())
                    .unwrap_or_default()
            ));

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
                    if let Err(error) = std::fs::create_dir_all(&into)
                        .and_then(|()| std::fs::copy(&active, &path).map(|_| ()))
                    {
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

            return Some(Request::ReplaceMetadata {
                track: row.clone(),
                path: path.to_string_lossy().into_owned(),
            });
        }

        Target::Chapters(file) => {
            let row = application.state.tracks.iter().find(|track| {
                track.is_chapters() && track.file.as_deref() == Some(file.as_str())
            })?;
            let row_id = row.id.clone();

            let text = if row.is_overridden() {
                match std::fs::read_to_string(row.replacement()) {
                    Ok(text) => text,
                    Err(error) => {
                        application.message = Some(format!("{}: {error}", row.replacement()));
                        return None;
                    }
                }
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

            let into = scratch.join(format!(
                "chapters-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since| since.as_nanos())
                    .unwrap_or_default()
            ));
            let path = into.join("edited.txt");
            if let Err(error) = std::fs::create_dir_all(&into) {
                application.message = Some(format!("{}: {error}", into.display()));
                return None;
            }
            if let Err(error) = std::fs::write(&path, clean) {
                application.message = Some(format!("{}: {error}", path.display()));
                return None;
            }

            return Some(Request::ReplaceMetadata {
                track: row_id,
                path: path.to_string_lossy().into_owned(),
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
        Ok(true) => Some(std::fs::read(path).ok() != before),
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
