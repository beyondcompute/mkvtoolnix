//! Driving the core and the encoder sidecar: request dispatch and notification handling.

use std::path::{Path, PathBuf};

use crate::app;
use crate::command::{AfterExtract, Request};
use crate::core::client::{CallError, Client};
use crate::model::{self, State};
use crate::wire::{self, Note};

fn skip_reason(reason: wire::SkipReason) -> &'static str {
    match reason {
        wire::SkipReason::Appended => "an appended track takes its identity from the one it follows",
        wire::SkipReason::TypeMismatch => "that property does not apply to this kind of track",
        wire::SkipReason::NothingApplicable => "nothing-applicable",
        wire::SkipReason::Other => "skipped by core",
    }
}

/// Formats skipped track edits for the status line.
pub fn refused(skipped: &[wire::Skipped], property: &str) -> Option<String> {
    let first = skipped.first()?;
    let reason = skip_reason(first.reason);

    Some(match skipped.len() {
        1 => format!("{property} not set: {reason}"),
        many => format!("{property} not set on {many} tracks: {reason}"),
    })
}

/// Requests per-track size measurement and refetches `merge.state` so `measuring` spinners appear.
///
/// `merge.measure` skips files already measured or currently being scanned.
pub fn measure(client: &mut Client, application: &mut app::App) {
    if !application.measures() {
        return;
    }

    if let Err(error) = client.ask(wire::Measure {}) {
        if !error.is_unknown_object() {
            application.set_error(error.user_message());
        }
        return;
    }
    if let Ok(state) = client.ask(wire::WholeState {}) {
        application.adopt(state);
    }
}

fn cleanup_draft(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

/// Checks physical container identity via `merge.verifyTrack` before sending a
/// track to `mtx-encode`. Fails closed on any RPC or protocol error.
fn verify_track_binding(client: &mut Client, track: &str) -> Result<Option<String>, CallError> {
    match client.ask(wire::VerifyTrack { track }) {
        Ok(wire::TrackVerified { ok: true }) => Ok(None),
        Ok(wire::TrackVerified { ok: false }) => Err(CallError::Protocol(
            "merge.verifyTrack returned ok: false".to_owned(),
        )),
        Err(CallError::Rpc(err)) => Ok(Some(err.message)),
        Err(error) => Err(error),
    }
}

/// Sends one `Request` to the core or encoder sidecar and adopts the resulting state.
pub fn apply(
    client: &mut Client,
    encoder: &mut Option<Client>,
    application: &mut app::App,
    request: Request,
    reordering: &mut Option<wire::MoveCheckpoint>,
) {
    let mut note: Option<app::Notice> = None;
    let brings_files = request.brings_files();
    let opens_dialog = matches!(
        request,
        Request::AddFiles { .. }
            | Request::AddAttachments { .. }
            | Request::AppendFiles { .. }
            | Request::OpenConfig { .. }
    );
    let mut kept_draft: Option<PathBuf> = None;
    let mut kept_metadata_path: Option<String> = None;

    let reply = match request {
        Request::SetCopy { tracks, copy } => {
            let requested = tracks.len();
            client.ask(wire::SetCopy { tracks, copy }).and_then(|reply| {
                if reply.details.applied.len() != requested {
                    return Err(CallError::Protocol(format!(
                        "merge.setCopy returned {} applied flags for {requested} requested tracks",
                        reply.details.applied.len(),
                    )));
                }
                if reply.details.applied.iter().any(|&effective| effective != copy) {
                    note = Some(app::Notice::Info(if requested == 1 {
                        "copy state did not change — an appended or linked track controls it"
                            .to_owned()
                    } else {
                        "some tracks did not change — appended or linked tracks control them"
                            .to_owned()
                    }));
                }
                Ok(Some(reply.state))
            })
        }

        Request::SetTrack {
            tracks,
            property,
            value,
        } => {
            let mut props = serde_json::Map::new();
            props.insert(property.clone(), value);
            client.ask(wire::SetTrack { tracks, props }).map(|reply| {
                note = refused(&reply.details.skipped, &property).map(app::Notice::Info);
                Some(reply.state)
            })
        }

        Request::SetGlobal { key, value } => client
            .ask(wire::SetGlobal { key, value })
            .map(|reply| Some(reply.state)),
        Request::Mux {
            overwrite,
            allow_incomplete,
        } => match client.ask(wire::Run {
            overwrite,
            allow_incomplete,
        }) {
            Ok(reply) => Ok(Some(reply.state)),
            Err(error) if !allow_incomplete && error.is_incomplete_input() => {
                let detail = Some(error.user_message());
                if let Ok(state) = client.ask(wire::WholeState {}) {
                    application.adopt(state);
                }
                application.confirm_incomplete_mux(overwrite, detail);
                Ok(None)
            }
            Err(error) => Err(error),
        },
        Request::Abort => client.ask(wire::Abort {}).map(|reply| Some(reply.state)),
        Request::Extract {
            track,
            path,
            overwrite,
            after,
        } => {
            let source_file = application
                .state
                .tracks
                .iter()
                .find(|candidate| candidate.id == track)
                .and_then(|candidate| application.state.source_of(candidate))
                .map(|file| file.file_name.clone());
            let reply = client.ask(wire::Extract {
                track,
                path: path.clone(),
                overwrite,
            });
            reply.map(|reply| {
                if let Some(source_file) = source_file {
                    application.remember_extracted_in(source_file, &path);
                }
                application.start_extract(path, after);
                Some(reply.state)
            })
        }
        Request::AbortExtract => client
            .ask(wire::AbortExtract {})
            .map(|reply| Some(reply.state)),

        Request::Encode { track, spec } => {
            if application.pending_encode().is_some() {
                note = Some(app::Notice::Info("an encode is already running".to_owned()));
                Ok(None)
            } else if let Some(enc) = encoder.as_mut() {
                if let Ok(state) = client.ask(wire::WholeState {}) {
                    application.adopt(state);
                }
                match encode_job(&application.state, &track) {
                    Err(problem) => {
                        note = Some(app::Notice::Alert(problem));
                        Ok(None)
                    }
                    Ok(job) => match verify_track_binding(client, &track) {
                        Err(error) => Err(error),
                        Ok(Some(problem)) => {
                            note = Some(app::Notice::Alert(problem));
                            Ok(None)
                        }
                        Ok(None) => {
                            let output = job.output.clone();
                            let in_fallback_dir = job.in_fallback_dir;
                            let result = enc
                                .ask(wire::Encode {
                                    source: job.source,
                                    selector: job.selector,
                                    output: job.output,
                                    spec,
                                    duration_ms: None,
                                });
                            match result {
                                Ok(_) => {
                                    application.start_encode(
                                        track.clone(),
                                        output,
                                        in_fallback_dir,
                                    );
                                    Ok(None)
                                }
                                Err(error) => {
                                    let reason = error.user_message();
                                    application.finish_encode();
                                    if encoder.as_mut().is_some_and(Client::is_disconnected) {
                                        retire_dead_encoder(encoder, application, reason.clone());
                                    }
                                    note = Some(app::Notice::Alert(format!(
                                        "the encoder refused: {reason}"
                                    )));
                                    Err(error)
                                }
                            }
                        }
                    },
                }
            } else {
                note = Some(app::Notice::Alert(
                    application
                        .no_encoder()
                        .unwrap_or_else(|| "the encoder sidecar is not running".to_owned()),
                ));
                Ok(None)
            }
        }

        Request::AbortEncode => {
            let aborted = encoder.as_mut().map(|enc| enc.ask(wire::AbortEncode {}));
            match aborted {
                None => {
                    application.finish_encode();
                    Ok(None)
                }
                Some(Ok(_)) => Ok(None),
                // Late Stop after publication/finishing: keep the pending job so the
                // in-flight `encode.finished` notification settles and installs it.
                Some(Err(CallError::Rpc(ref err))) if err.code == -32011 => Ok(None),
                Some(Err(CallError::Rpc(err))) => Err(CallError::Rpc(err)),
                Some(Err(error)) => {
                    drain_encoder(client, encoder, application);
                    if application.pending_encode().is_some() {
                        application.finish_encode();
                    }
                    if encoder.as_mut().is_some_and(Client::is_disconnected) {
                        retire_dead_encoder(encoder, application, error.user_message());
                    }
                    Err(error)
                }
            }
        }

        Request::LoadAllEncoders => match encoder.as_mut() {
            None => {
                application.rollback_encode_widen();
                note = Some(app::Notice::Alert(
                    application
                        .no_encoder()
                        .unwrap_or_else(|| "the encoder sidecar is not running".to_owned()),
                ));
                Ok(None)
            }
            Some(enc) => match enc.ask(wire::Encoders { detailed: true }) {
                Ok(listing) => {
                    let listed = listing
                        .encoders
                        .into_iter()
                        .filter_map(app::Encoder::from_wire)
                        .collect();
                    application.refresh_encoder_capabilities(listed);
                    Ok(None)
                }
                Err(error) => {
                    let reason = error.user_message();
                    application.rollback_encode_widen();
                    if encoder.as_mut().is_some_and(Client::is_disconnected) {
                        retire_dead_encoder(encoder, application, reason.clone());
                    }
                    note = Some(app::Notice::Alert(format!(
                        "could not inspect encoder capabilities: {reason}"
                    )));
                    Err(error)
                }
            },
        },

        Request::ProbeSource { track } => {
            if let Some(why) = application.no_encoder() {
                note = Some(app::Notice::Alert(why));
                Ok(None)
            } else if let Some(enc) = encoder.as_mut() {
                if let Ok(state) = client.ask(wire::WholeState {}) {
                    application.adopt(state);
                }
                match encode_source(&application.state, &track) {
                Err(problem) => {
                    note = Some(if problem == "nothing here can be encoded" {
                        app::Notice::Info(problem)
                    } else {
                        app::Notice::Alert(problem)
                    });
                    Ok(None)
                }
                Ok(source_info) => match verify_track_binding(client, &track) {
                    Err(error) => Err(error),
                    Ok(Some(problem)) => {
                        note = Some(app::Notice::Alert(problem));
                        Ok(None)
                    }
                    Ok(None) => match enc.ask(wire::Source {
                        source: source_info.source,
                        selector: source_info.selector,
                    }) {
                        Ok(about) => {
                            application.open_encode_for(
                                Some(&track),
                                app::Source {
                                    channels: about.channels,
                                    bitrate_bps: about.bitrate,
                                    layout: about.layout,
                                    sample_format: about.sample_format,
                                    bits_per_sample: about.bits_per_sample,
                                    sample_rate_hz: about.sample_rate,
                                    lossless: about.lossless,
                                },
                            );
                            Ok(None)
                        }
                        Err(error) => {
                            let reason = error.user_message();
                            if encoder.as_mut().is_some_and(Client::is_disconnected) {
                                retire_dead_encoder(encoder, application, reason.clone());
                            }
                            note = Some(app::Notice::Alert(format!(
                                "the encoder could not inspect that track: {reason}"
                            )));
                            Err(error)
                        }
                    },
                },
            }
            } else {
                note = Some(app::Notice::Alert(
                    "the encoder sidecar is not running".to_owned(),
                ));
                Ok(None)
            }
        },

        Request::AddFiles { paths, attachments } => client
            .ask(wire::AddFiles {
                paths,
                select: None,
                attachments,
            })
            .map(|added| {
                if !added.notices.is_empty() {
                    note = Some(app::Notice::Info(added.notices.join(" · ")));
                }
                Some(added.state)
            }),
        Request::AddAttachments { paths } => client.ask(wire::AddAttachments { paths }).map(Some),
        Request::AppendFiles { paths, target } => {
            client.ask(wire::AppendFiles { paths, target }).map(Some)
        }
        Request::OpenConfig { path } => {
            let opened = path.clone();
            client.ask(wire::OpenConfig { path }).map(|state| {
                application.remember_project_path(opened);
                Some(state)
            })
        }

        Request::SaveConfig { path } => {
            let shown = path.clone();
            client
                .ask(wire::SaveConfig {
                    path,
                    persist_metadata: true,
                })
                .map(|_| {
                    application.remember_project_path(shown.clone());
                    note = Some(app::Notice::Ok(format!("saved {shown}")));
                    None
                })
        }

        Request::RemoveFiles { files } => client.ask(wire::RemoveFiles { files }).map(Some),
        Request::RemoveAttachments { attachments } => client
            .ask(wire::RemoveAttachments { attachments })
            .map(Some),

        Request::Detach { file } => {
            client
                .ask(wire::UnappendFiles { files: vec![file] })
                .map(|state| {
                    note = Some(app::Notice::Info("un-appended".to_owned()));
                    Some(state)
                })
        }

        Request::Reappend { file, target } => client
            .ask(wire::AppendOpenFiles {
                files: vec![file],
                target,
            })
            .map(|state| {
                note = Some(app::Notice::Info(
                    "appended — its tracks take the selections of the ones they join".to_owned(),
                ));
                Some(state)
            }),

        // Handled directly by the terminal event loop in interactive runs.
        Request::Externalize(_) => {
            note = Some(app::Notice::Info("the editor needs a terminal".to_owned()));
            Ok(None)
        }

        // Handled directly by the terminal event loop so session tests never launch desktop apps.
        Request::View { .. } => {
            note = Some(app::Notice::Info("viewing needs a desktop".to_owned()));
            Ok(None)
        }

        Request::OpenCoverArt { track } => client.ask(wire::CoverArtContext {}).map(|catalog| {
            if application.start_cover_art(catalog, &track) {
                preview_cover_art(client, application);
            } else {
                note = Some(app::Notice::Info(
                    "That image is no longer available for cover art".to_owned(),
                ));
            }
            None
        }),

        Request::PreviewCoverArt => {
            preview_cover_art(client, application);
            Ok(None)
        }

        Request::ApplyCoverArt => {
            if let Some(editor) = application.cover_editor()
                && let Some(preview) = editor.plan.clone()
            {
                let request = wire::ApplyCoverArt { choices: editor.choices(), preview };
                match client.ask_with_timeout(request, std::time::Duration::from_secs(45)) {
                    Ok(state) => {
                        application.finish_cover_art();
                        Ok(Some(state))
                    }
                    Err(CallError::Rpc(error)) => {
                        preview_cover_art(client, application);
                        if let Some(editor) = application.cover_editor() {
                            editor.error = Some(error.message);
                        }
                        Ok(None)
                    }
                    Err(error) => {
                        if let Some(editor) = application.cover_editor() {
                            editor.error = Some(error.user_message());
                        }
                        Err(error)
                    }
                }
            } else {
                Ok(None)
            }
        }

        Request::SetMany { edits, draft } => {
            kept_draft = draft;
            let edits = edits
                .into_iter()
                .map(|edit| {
                    let crate::document::Edit {
                        track,
                        property,
                        value,
                    } = edit;
                    if property == "copy" {
                        let copy = value.as_bool().ok_or_else(|| {
                            CallError::Protocol("a document copy edit must carry a boolean".into())
                        })?;
                        Ok(wire::TrackEdit::Copy { track, copy })
                    } else {
                        Ok(wire::TrackEdit::Property {
                            track,
                            key: property,
                            value,
                        })
                    }
                })
                .collect::<Result<Vec<_>, _>>();

            edits
                .and_then(|edits| client.ask(wire::EditTracks { edits }))
                .map(|reply| {
                    let applied = reply.details.applied.len();
                    note = Some(app::Notice::Info(match reply.details.skipped.first() {
                        Some(first) => format!(
                            "{applied} applied, {} declined: {}",
                            reply.details.skipped.len(),
                            skip_reason(first.reason),
                        ),
                        None if applied == 1 => "1 track edit applied".to_owned(),
                        None => format!("{applied} track edits applied"),
                    }));
                    Some(reply.state)
                })
        }

        Request::ReplaceMetadata { track, path } => {
            if !path.is_empty() {
                kept_metadata_path = Some(path.clone());
            }
            client.ask(wire::ReplaceMetadata { track, path }).map(Some)
        }

        Request::Undo => client.ask(wire::Undo {}).map(Some),
        Request::Redo => client.ask(wire::Redo {}).map(Some),

        Request::MoveFiles { files, up } => client
            .ask(wire::MoveFiles {
                files,
                direction: if up {
                    wire::Direction::Up
                } else {
                    wire::Direction::Down
                },
                after_move: reordering.clone(),
            })
            .map(|reply| {
                if let Some(checkpoint) = reply.checkpoint {
                    *reordering = Some(checkpoint);
                }
                Some(reply.state)
            }),

        Request::MoveTracks { tracks, up } => client
            .ask(wire::MoveTracks {
                tracks,
                direction: if up {
                    wire::Direction::Up
                } else {
                    wire::Direction::Down
                },
                after_move: reordering.clone(),
            })
            .map(|reply| {
                if let Some(checkpoint) = reply.checkpoint {
                    *reordering = Some(checkpoint);
                }
                Some(reply.state)
            }),
    };

    let succeeded = reply.is_ok();

    match reply {
        Ok(Some(state)) => {
            if opens_dialog {
                application.finish_opening();
            }
            if let Some(draft) = kept_draft {
                cleanup_draft(&draft);
            }
            application.adopt(state);
        }

        Ok(None) => {
            if let Some(draft) = kept_draft {
                cleanup_draft(&draft);
            }
        }

        Err(error) => {
            if (error.is_unknown_object() || matches!(error, CallError::Protocol(_)))
                && let Ok(state) = client.ask(wire::WholeState {})
            {
                application.adopt(state);
            }
            let mut message = error.user_message();
            if let Some(path) = kept_draft
                .as_deref()
                .or_else(|| kept_metadata_path.as_deref().map(Path::new))
                .filter(|path| path.is_file())
            {
                let path = path.display();
                let reason = message.strip_suffix(&format!("\n{path}")).unwrap_or(&message);
                message = format!("{reason}\nedits kept at {path}");
            }
            if opens_dialog || message.contains('\n') {
                application.record(app::Severity::Refused, &message, app::Message::now());
            }
            if opens_dialog && application.opening().is_some() {
                application.fail_opening(message.lines().next().unwrap_or_default());
            } else {
                application.set_error(message);
            }
        }
    }

    if brings_files && succeeded {
        measure(client, application);
    }

    if let Some(notice) = note {
        match notice {
            app::Notice::Ok(text) => application.set_ok(text),
            app::Notice::Alert(text) => application.set_error(text),
            app::Notice::Info(text) => application.set_notice(text),
        }
    }
}

fn preview_cover_art(client: &mut Client, application: &mut app::App) {
    if let Some(editor) = application.cover_editor() {
        let reply = client.ask(wire::PreviewCoverArt { choices: editor.choices() });
        editor.error = reply.as_ref().err().map(CallError::user_message);
        editor.plan = reply.ok();
    }
}

/// Extracts an attachment into `into` for viewing via `merge.viewAttachment`.
pub fn view(
    client: &mut Client,
    track: String,
    into: &std::path::Path,
) -> Result<wire::Viewable, String> {
    let into = into
        .to_str()
        .ok_or_else(|| "the viewing directory is not valid UTF-8".to_owned())?;

    client
        .ask(wire::ViewAttachment { track, into })
        .map_err(|error| error.user_message())
}

/// Writes a tags row's XML into `into` for editing via `merge.editTags`.
pub fn edit_tags(
    client: &mut Client,
    track: String,
    into: &std::path::Path,
) -> Result<wire::Tagged, String> {
    let into = into
        .to_str()
        .ok_or_else(|| "the editing directory is not valid UTF-8".to_owned())?;

    client
        .ask(wire::EditTags { track, into })
        .map_err(|error| error.user_message())
}

/// Queries matching languages from the core.
pub fn languages(client: &mut Client, query: &str) -> Result<Vec<model::Language>, String> {
    client
        .ask(wire::Languages { query, limit: 40 })
        .map(|vocab| vocab.languages)
        .map_err(|error| error.user_message())
}

/// Queries the set of lowercase media file extensions supported by the core.
pub fn media_extensions(client: &mut Client) -> std::collections::HashSet<String> {
    let Ok(supported) = client.ask(wire::FileTypes {}) else {
        return std::collections::HashSet::new();
    };

    supported
        .types
        .into_iter()
        .flat_map(|kind| kind.extensions)
        .map(|extension| extension.to_lowercase())
        .collect()
}

/// Installs a completed encode and adopts the core's resulting configuration.
pub fn substitute(
    client: &mut Client,
    application: &mut app::App,
    job: &app::Pending,
) -> Result<String, String> {
    let now = app::Message::now();
    match client.ask(wire::InstallEncodedTrack {
        track: &job.track,
        path: &job.output,
    }) {
        Ok(installed) => {
            application.adopt(installed.state);
            application.encoded(installed.details.track, job.track.clone());
            measure(client, application);
            if job.in_fallback_dir {
                let message = format!(
                    "re-encoded to temporary {} — move it before saving the project",
                    job.output
                );
                application.post(app::Severity::Warning, message.clone(), now);
                Ok(message)
            } else {
                Ok("re-encoded — the new track is in place, the original is unselected".to_owned())
            }
        }
        Err(error) => {
            if (error.is_unknown_object() || matches!(error, CallError::Protocol(_)))
                && let Ok(state) = client.ask(wire::WholeState {})
            {
                application.adopt(state);
            }
            let message = format!(
                "re-encoded to {}, but installation could not be confirmed: {}",
                job.output,
                error.user_message()
            );
            application.post(app::Severity::Failed, message.clone(), now);
            Err(message)
        }
    }
}

fn verify_encode_output(
    job: &app::Pending,
    finished: &wire::EncodeFinished,
) -> Result<(), String> {
    let Some(reported) = finished.output.as_deref() else {
        return Err("re-encoding finished without reporting an output path".to_owned());
    };
    let Some(bytes) = finished.bytes else {
        return Err("re-encoding finished without reporting output size".to_owned());
    };
    if reported != job.output {
        return Err(format!(
            "re-encoding finished with unexpected output path: {reported}"
        ));
    }
    if bytes == 0 {
        let _ = std::fs::remove_file(&job.output);
        return Err(format!(
            "re-encoding finished with an empty output file: {}",
            job.output
        ));
    }
    Ok(())
}

/// Shuts down and drops a disconnected encoder sidecar, marking it `Lost` and closing any modal.
fn retire_dead_encoder(encoder: &mut Option<Client>, application: &mut app::App, reason: String) {
    if let Some(mut dead) = encoder.take() {
        dead.shutdown();
    }
    application.learn_encoders(app::Encoders::Lost(reason));
    if application.encoding().is_some() {
        application.stop_encoding();
    }
}

/// Drains notifications from the encoder sidecar and installs finished output tracks.
pub fn drain_encoder(
    client: &mut Client,
    encoder: &mut Option<Client>,
    application: &mut app::App,
) {
    let (notes, disconnected) = {
        let Some(enc) = encoder.as_mut() else {
            return;
        };
        (enc.take_notifications(), enc.is_disconnected())
    };
    let now = app::Message::now();

    for note in &notes {
        match note.method.as_str() {
            wire::EncodeProgress::NAME => {
                if let Some(progress) = wire::payload::<wire::EncodeProgress>(note) {
                    application.note_encode_progress(progress.percent.map(|percent| percent.min(100)));
                }
            }

            wire::EncodeFinished::NAME => {
                let job = application.finish_encode();

                let Some(finished) = wire::payload::<wire::EncodeFinished>(note) else {
                    let message = "the encoder sent an unreadable completion".to_owned();
                    application.post(app::Severity::Failed, message.clone(), now);
                    application.set_error(message);
                    continue;
                };

                match finished.status {
                    wire::EncodeOutcome::Ok => match job {
                        Some(job) => {
                            if let Err(message) = verify_encode_output(&job, &finished) {
                                application.post(app::Severity::Failed, message.clone(), now);
                                application.set_error(message);
                                continue;
                            }
                            match substitute(client, application, &job) {
                                Ok(message) => application.set_ok(message),
                                Err(message) => application.set_error(message),
                            }
                        }
                        None => application.set_ok("re-encoding finished".to_owned()),
                    },
                    wire::EncodeOutcome::Aborted => {
                        application.set_notice("re-encoding stopped".to_owned());
                    }
                    wire::EncodeOutcome::Failed => {
                        let message = format!(
                            "re-encoding failed: {}",
                            finished
                                .error
                                .as_deref()
                                .unwrap_or("ffmpeg reported an error")
                        );
                        application.post(app::Severity::Failed, message.clone(), now);
                        application.set_error(message);
                    }
                }
            }

            _ => {}
        }
    }

    if disconnected {
        if application.pending_encode().is_some() {
            application.finish_encode();
            let message = "re-encoding failed: the encoder sidecar exited unexpectedly".to_owned();
            application.post(app::Severity::Failed, message.clone(), now);
            application.set_error(message);
        }
        retire_dead_encoder(encoder, application, "sidecar exited unexpectedly".to_owned());
    }
}

fn extract_added_notice(
    name: &str,
    select: bool,
    warnings: Option<u64>,
    notices: &[String],
) -> String {
    let warn_suffix = match warnings {
        None => String::new(),
        Some(0) => " (with warnings)".to_owned(),
        Some(1) => " (1 warning)".to_owned(),
        Some(n) => format!(" ({n} warnings)"),
    };
    if select {
        if notices.is_empty() {
            format!("extracted & imported {name}{warn_suffix}")
        } else {
            format!("extracted{warn_suffix} · {}", notices.join(" · "))
        }
    } else {
        format!("extracted & added {name} (unselected){warn_suffix}")
    }
}

pub fn drain_notifications(client: &mut Client, application: &mut app::App) -> bool {
    let notes = client.take_notifications();

    let (refresh, add_extracted) = apply_notifications_with_extract(&notes, application);

    if let Some((path, after, warnings)) = add_extracted {
        let select = matches!(after, AfterExtract::ImportChapters);
        match client.ask(wire::AddFiles {
            paths: vec![path.clone()],
            select: Some(select),
            attachments: Vec::new(),
        }) {
            Ok(added) => {
                application.adopt(added.state);
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
                if !select {
                    measure(client, application);
                }
                let text = extract_added_notice(name, select, warnings, &added.notices);
                let clean = warnings.is_none()
                    && (!select || application.state.global.webm_chapter_warning.is_none());
                if clean {
                    application.set_ok(text);
                } else {
                    application.set_notice(text);
                }
                return true;
            }
            Err(error) => application.set_error(format!(
                "extracted file, but could not add to project: {}",
                error.user_message()
            )),
        }
    }

    if !refresh {
        return false;
    }

    match client.ask(wire::WholeState {}) {
        Ok(state) => application.adopt(state),
        Err(error) => application.set_error(error.user_message()),
    }
    true
}

/// Applies queued core notifications to `application` and returns whether `merge.state` should be refetched.
#[cfg_attr(not(test), allow(dead_code))]
fn apply_notifications(
    notes: &[crate::core::client::Notification],
    application: &mut app::App,
) -> bool {
    apply_notifications_with_extract(notes, application).0
}

fn apply_notifications_with_extract(
    notes: &[crate::core::client::Notification],
    application: &mut app::App,
) -> (bool, Option<(String, AfterExtract, Option<u64>)>) {
    let mut refresh = false;
    let mut add_extracted = None;
    let now = app::Message::now();

    for note in notes {
        match note.method.as_str() {
            wire::Measured::NAME => refresh = true,

            wire::Finished::NAME => {
                refresh = true;
                application.clear_mux_progress();
                let Some(finished) = wire::payload::<wire::Finished>(note) else {
                    application.set_error("the core sent an unreadable mux completion".into());
                    continue;
                };
                let summary = match finished.status {
                    wire::Outcome::Ok => "muxing finished".to_owned(),
                    wire::Outcome::Warnings => {
                        let unit = if finished.warnings == 1 {
                            "warning"
                        } else {
                            "warnings"
                        };
                        let operation = if finished.recovered_incomplete_input {
                            "partial recovery"
                        } else {
                            "muxing"
                        };
                        format!("{operation} finished with {} {unit}", finished.warnings)
                    }
                    wire::Outcome::Aborted => "muxing stopped".to_owned(),
                    wire::Outcome::Failed => format!(
                        "muxing failed: {}",
                        finished.error.as_deref().unwrap_or("see the mux log"),
                    ),
                };
                if finished.status == wire::Outcome::Failed && finished.error.is_some() {
                    application.post(app::Severity::Failed, summary.clone(), now);
                }
                match finished.status {
                    wire::Outcome::Ok => application.set_ok(summary),
                    wire::Outcome::Warnings | wire::Outcome::Aborted => {
                        application.set_notice(summary);
                    }
                    wire::Outcome::Failed => application.set_error(summary),
                }
            }

            wire::Progress::NAME => {
                let Some(progress) = wire::payload::<wire::Progress>(note) else {
                    continue;
                };

                application.note_mux_progress(
                    progress.percent.map(|percent| percent.clamp(0, 100) as u8),
                );
                if !application.state.muxing {
                    refresh = true;
                }
            }

            wire::Line::NAME => {
                let Some(line) = wire::payload::<wire::Line>(note) else {
                    continue;
                };

                let severity = match line.kind.as_str() {
                    "warning" => app::Severity::Warning,
                    "error" => app::Severity::Failed,
                    _ => continue,
                };
                application.post(severity, line.text, now);
            }

            wire::ExtractProgress::NAME => {
                let Some(progress) = wire::payload::<wire::ExtractProgress>(note) else {
                    continue;
                };
                application.note_extract_progress(
                    progress.percent.map(|percent| percent.clamp(0, 100) as u8),
                );
                if !application.state.extracting {
                    refresh = true;
                }
            }

            wire::ExtractLine::NAME => {
                let Some(line) = wire::payload::<wire::ExtractLine>(note) else {
                    continue;
                };
                let severity = match line.kind.as_str() {
                    "warning" => app::Severity::Warning,
                    "error" => app::Severity::Failed,
                    _ => continue,
                };
                application.post(severity, line.text, now);
            }

            wire::ExtractFinished::NAME => {
                refresh = true;
                let job = application.finish_extract();
                let Some(finished) = wire::payload::<wire::ExtractFinished>(note) else {
                    application.set_error("the core sent an unreadable extraction completion".into());
                    continue;
                };
                let (path, after) = job.unwrap_or((finished.path.clone(), AfterExtract::Nothing));
                let target_path = if finished.path.is_empty() {
                    path
                } else {
                    finished.path
                };
                let name = target_path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&target_path);

                let summary = match finished.status {
                    wire::Outcome::Ok => {
                        if after != AfterExtract::Nothing && !target_path.is_empty() {
                            add_extracted = Some((target_path.clone(), after, None));
                        }
                        format!("extracted {name}")
                    }
                    wire::Outcome::Warnings => {
                        if after != AfterExtract::Nothing && !target_path.is_empty() {
                            add_extracted = Some((target_path.clone(), after, Some(finished.warnings)));
                        }
                        let unit = if finished.warnings == 1 {
                            "warning"
                        } else {
                            "warnings"
                        };
                        format!("extraction finished with {} {unit}", finished.warnings)
                    }
                    wire::Outcome::Aborted => "extraction stopped".to_owned(),
                    wire::Outcome::Failed => format!(
                        "extraction failed: {}",
                        finished.error.as_deref().unwrap_or("see the log"),
                    ),
                };
                if finished.status == wire::Outcome::Failed && finished.error.is_some() {
                    application.post(app::Severity::Failed, summary.clone(), now);
                }
                match finished.status {
                    wire::Outcome::Ok => application.set_ok(summary),
                    wire::Outcome::Warnings | wire::Outcome::Aborted => {
                        application.set_notice(summary);
                    }
                    wire::Outcome::Failed => application.set_error(summary),
                }
            }

            _ => {}
        }
    }

    (refresh, add_extracted)
}

/// Appends the newest non-noise lines from the core's stderr to an RPC `CallError`.
pub fn describe(client: &Client, error: CallError) -> String {
    describe_with_tail(error, client.stderr_tail())
}

fn describe_with_tail(error: CallError, stderr: Vec<String>) -> String {
    let tail: Vec<String> = stderr
        .into_iter()
        .filter(|line| !is_noise(line))
        .rev()
        .take(3)
        .collect();

    if tail.is_empty() {
        error.to_string()
    } else {
        format!("{error}\n  core said: {}", tail.join("\n  core said: "))
    }
}

fn is_noise(line: &str) -> bool {
    const PREFIXES: [&str; 6] = [
        "Cache::",
        "FileIdentifier::",
        "language derivation",
        "potential matches",
        "derived language",
        "testing for",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

/// Resolved parameters for encoding one audio track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeJob {
    pub source: String,
    pub selector: wire::TrackSelector,
    pub output: String,
    pub in_fallback_dir: bool,
}

/// Source file, immutable `mkvmerge` track ID, and tagged stream selector for one audio track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeSource {
    pub source: String,
    pub track_id: u64,
    pub selector: wire::TrackSelector,
}

fn mpeg_ts_disambiguator_codec(track: &model::Track) -> Option<String> {
    let codec = track.stream()?.codec();
    if codec.starts_with("TrueHD") {
        Some("truehd".to_owned())
    } else if codec.starts_with("E-AC-3") {
        Some("eac3".to_owned())
    } else if codec.starts_with("AC-3") {
        Some("ac3".to_owned())
    } else if codec.starts_with("DTS") {
        Some("dts".to_owned())
    } else {
        None
    }
}

/// Constructs the single tagged `TrackSelector` for an audio track within `file`.
fn build_track_selector(
    state: &State,
    file: &model::File,
    track: &model::Track,
    number: u64,
) -> Result<wire::TrackSelector, String> {
    if track.kind != "audio" {
        return Err("nothing here can be encoded".to_owned());
    }

    if file.is_mpeg_ps() {
        let stream_id = track
            .properties
            .get("stream_id")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                "cannot identify MPEG-PS audio track: missing stream_id property".to_owned()
            })?;
        let sub_stream_id = track
            .properties
            .get("sub_stream_id")
            .and_then(serde_json::Value::as_u64);
        if stream_id == 0xbd && sub_stream_id.is_none() {
            return Err(
                "cannot identify MPEG-PS private stream 0xbd audio track: missing sub_stream_id property"
                    .to_owned(),
            );
        }

        let duplicates = state
            .tracks
            .iter()
            .filter(|candidate| {
                candidate.kind == "audio"
                    && candidate.file.as_deref() == Some(file.id.as_str())
                    && candidate
                        .properties
                        .get("stream_id")
                        .and_then(serde_json::Value::as_u64)
                        == Some(stream_id)
                    && candidate
                        .properties
                        .get("sub_stream_id")
                        .and_then(serde_json::Value::as_u64)
                        == sub_stream_id
            })
            .count();
        if duplicates > 1 {
            return Err(format!(
                "cannot unambiguously identify MPEG-PS audio track: multiple tracks share stream_id 0x{stream_id:x}"
            ));
        }

        Ok(wire::TrackSelector::MpegPs {
            stream_id,
            sub_stream_id,
        })
    } else if file.is_mpeg_ts() {
        let stream_id = track
            .properties
            .get("stream_id")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                "cannot identify MPEG-TS audio track: missing stream_id property".to_owned()
            })?;

        let same_pid: Vec<&model::Track> = state
            .tracks
            .iter()
            .filter(|candidate| {
                candidate.kind == "audio"
                    && candidate.file.as_deref() == Some(file.id.as_str())
                    && candidate
                        .properties
                        .get("stream_id")
                        .and_then(serde_json::Value::as_u64)
                        == Some(stream_id)
            })
            .collect();

        if same_pid.len() <= 1 {
            Ok(wire::TrackSelector::MpegTs {
                stream_id,
                codec: None,
            })
        } else {
            let codec = mpeg_ts_disambiguator_codec(track).ok_or_else(|| {
                format!(
                    "cannot unambiguously identify MPEG-TS audio track: multiple tracks share stream_id 0x{stream_id:x}"
                )
            })?;
            let same_pid_same_codec = same_pid
                .iter()
                .filter(|candidate| mpeg_ts_disambiguator_codec(candidate).as_deref() == Some(&codec))
                .count();
            if same_pid_same_codec > 1 {
                return Err(format!(
                    "cannot unambiguously identify MPEG-TS audio track: multiple tracks share stream_id 0x{stream_id:x}"
                ));
            }
            Ok(wire::TrackSelector::MpegTs {
                stream_id,
                codec: Some(codec),
            })
        }
    } else {
        // Derive the 0-based per-file audio stream index from immutable `track_id`
        // order rather than `state.tracks` position, which changes when the user
        // reorders tracks in the mux.
        let index = state
            .tracks
            .iter()
            .filter(|candidate| {
                candidate.kind == "audio"
                    && candidate.file.as_deref() == Some(file.id.as_str())
                    && candidate.track_id().is_some_and(|tid| tid < number)
            })
            .count() as u64;
        Ok(wire::TrackSelector::AudioOrdinal { index })
    }
}

/// Resolves the source file path, `mkvmerge` track ID, and tagged stream selector
/// within that file without touching disk.
pub fn encode_source(state: &State, id: &str) -> Result<EncodeSource, String> {
    let track = state
        .tracks
        .iter()
        .find(|track| track.id == id)
        .ok_or_else(|| "nothing here can be encoded".to_owned())?;
    if track.kind != "audio" {
        return Err("nothing here can be encoded".to_owned());
    }
    let number = track
        .track_id()
        .ok_or_else(|| "nothing here can be encoded".to_owned())?;
    let file = state
        .files
        .iter()
        .find(|file| Some(file.id.as_str()) == track.file.as_deref())
        .ok_or_else(|| "nothing here can be encoded".to_owned())?;
    if file.is_incomplete() {
        return Err(
            "cannot re-encode while the source file is incomplete — wait for the download to finish"
                .to_owned(),
        );
    }

    let selector = build_track_selector(state, file, track, number)?;

    Ok(EncodeSource {
        source: crate::paths::absolutize(&file.file_name),
        track_id: number,
        selector,
    })
}

/// Resolves the source file path, tagged stream selector, and next available `.mka`
/// output path for encoding `id`.
pub fn encode_job(state: &State, id: &str) -> Result<EncodeJob, String> {
    let track = state
        .tracks
        .iter()
        .find(|track| track.id == id)
        .ok_or_else(|| "nothing here can be encoded".to_owned())?;
    let info = encode_source(state, id)?;

    let source = PathBuf::from(&info.source);
    let language = track
        .stream()
        .map(|stream| stream.language().to_owned())
        .unwrap_or_default();
    let language = if language.is_empty() {
        "und".to_owned()
    } else {
        language
    };

    let (output, in_fallback_dir) =
        available_encoded_path_with_origin(&source, &language, info.track_id)?;

    Ok(EncodeJob {
        source: info.source,
        selector: info.selector,
        output: output.to_string_lossy().into_owned(),
        in_fallback_dir,
    })
}

fn is_directory_writable(dir: &Path) -> bool {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };

    if !dir.is_dir() {
        return false;
    }

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = dir.join(format!(".mtx_probe_{}_{timestamp}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn encoded_fallback_dir() -> Result<PathBuf, String> {
    crate::paths::encoded_output_fallback().map_err(|error| error.to_string())
}

fn max_nfd_utf8_bytes(ch: char) -> usize {
    if ch.is_ascii() {
        1
    } else {
        // Conservative NFD upper bound covering precomposed Latin (2B -> 3B),
        // Greek/Cyrillic, and Hangul Jamo decomposition (3B -> 9B).
        ch.len_utf8() * 3
    }
}

fn truncate_nfd_safe(text: &str, max_nfd_bytes: usize) -> &str {
    let mut end = 0;
    let mut used = 0usize;
    for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(text, true) {
        let cost: usize = grapheme.chars().map(max_nfd_utf8_bytes).sum();
        if used.saturating_add(cost) > max_nfd_bytes {
            break;
        }
        used += cost;
        end += grapheme.len();
    }
    &text[..end]
}

fn available_encoded_path_with_origin(
    source: &Path,
    language: &str,
    number: u64,
) -> Result<(PathBuf, bool), String> {
    const MAX_FILENAME_BYTES: usize = 240;

    let stem = source
        .file_stem()
        .ok_or_else(|| "the source path has no file name".to_owned())?
        .to_string_lossy();
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let (target_dir, in_fallback_dir) = if is_directory_writable(parent) {
        (
            std::path::absolute(parent).unwrap_or_else(|_| parent.to_path_buf()),
            false,
        )
    } else {
        (encoded_fallback_dir()?, true)
    };

    for sequence in 1u64.. {
        let suffix = if sequence == 1 {
            format!(".{language}.{number}.mka")
        } else {
            format!(".{language}.{number}.{sequence}.mka")
        };
        let suffix_budget: usize = suffix.chars().map(max_nfd_utf8_bytes).sum();
        let stem_budget = MAX_FILENAME_BYTES.saturating_sub(suffix_budget);
        let stem_part = truncate_nfd_safe(&stem, stem_budget);
        let name = if stem_part.is_empty() {
            format!("track{suffix}")
        } else {
            format!("{stem_part}{suffix}")
        };
        let candidate = target_dir.join(name);
        match candidate.symlink_metadata() {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((candidate, in_fallback_dir));
            }
            Err(error) => return Err(format!("{}: {error}", candidate.display())),
        }
    }
    Err("could not choose a unique output filename".to_owned())
}

#[cfg(test)]
fn available_encoded_path(source: &Path, language: &str, number: u64) -> Option<PathBuf> {
    available_encoded_path_with_origin(source, language, number)
        .ok()
        .map(|(path, _)| path)
}

#[cfg(test)]
mod tests {
    use super::{apply_notifications, available_encoded_path, describe_with_tail, refused};
    use crate::app::{self, App};
    use crate::core::client::{CallError, Notification};
    use crate::model::State;
    use crate::wire;
    use crate::wire::Note;

    fn note(method: &str, params: serde_json::Value) -> Notification {
        Notification {
            method: method.to_owned(),
            params,
        }
    }

    #[test]
    fn refused_properties_keep_the_cores_reason_and_explain_known_ones() {
        let skipped = |reason: wire::SkipReason| wire::Skipped {
            id: "t0".to_owned(),
            key: None,
            reason,
        };

        assert_eq!(refused(&[], "language"), None);
        assert_eq!(
            refused(&[skipped(wire::SkipReason::Appended)], "language").as_deref(),
            Some("language not set: an appended track takes its identity from the one it follows")
        );
        assert_eq!(
            refused(
                &[
                    skipped(wire::SkipReason::TypeMismatch),
                    skipped(wire::SkipReason::TypeMismatch),
                ],
                "character set"
            )
            .as_deref(),
            Some(
                "character set not set on 2 tracks: that property does not apply to this kind of track"
            )
        );
        assert_eq!(
            refused(&[skipped(wire::SkipReason::NothingApplicable)], "name").as_deref(),
            Some("name not set: nothing-applicable")
        );
        assert_eq!(
            refused(&[skipped(wire::SkipReason::Other)], "name").as_deref(),
            Some("name not set: skipped by core")
        );
    }

    #[test]
    fn error_descriptions_drop_chatter_and_keep_the_three_newest_useful_lines() {
        let described = describe_with_tail(
            CallError::Disconnected("pipe closed".to_owned()),
            vec![
                "oldest useful".to_owned(),
                "Cache:: hit".to_owned(),
                "first kept".to_owned(),
                "FileIdentifier:: probing".to_owned(),
                "second kept".to_owned(),
                "newest useful".to_owned(),
            ],
        );

        assert_eq!(
            described,
            "disconnected: pipe closed\n  core said: newest useful\n  core said: second kept\n  core said: first kept"
        );
    }

    #[test]
    fn mux_diagnostics_survive_a_large_warning_burst_and_completion() {
        let mut application = App::new(State::default());
        let mut notes = vec![note(
            wire::Line::NAME,
            serde_json::json!({"kind":"info", "text":"opening a.mkv"}),
        )];
        notes.extend((1..=3069).map(|number| {
            note(
                wire::Line::NAME,
                serde_json::json!({"kind":"warning", "text":format!("warning {number}")}),
            )
        }));

        assert!(!apply_notifications(&notes, &mut application));
        assert_eq!(application.log(), app::Log::Line);
        assert_eq!(application.messages().len(), 3069);
        assert_eq!(application.messages()[0].text, "warning 1");

        assert!(application.act(app::Action::CycleLog).is_none());
        assert_eq!(application.log(), app::Log::Viewer { position: None });
        assert!(apply_notifications(
            &[note(
                wire::Finished::NAME,
                serde_json::json!({"status":"warnings", "warnings":3069}),
            )],
            &mut application,
        ));
        assert_eq!(application.log(), app::Log::Viewer { position: None });
        assert_eq!(
            application.notice(),
            Some(&app::Notice::Info("muxing finished with 3069 warnings".to_owned())),
        );
        let last = application.messages().last().unwrap();
        assert_eq!(last.text, "warning 3069");
        assert_eq!(last.severity, app::Severity::Warning);
    }

    #[test]
    fn an_aborted_mux_does_not_report_an_incomplete_destination() {
        let mut state = State::default();
        state.global.destination = "output.mkv".to_owned();
        let mut application = App::new(state);
        assert!(apply_notifications(
            &[note(
                wire::Finished::NAME,
                serde_json::json!({"status":"aborted"})
            )],
            &mut application,
        ));
        assert_eq!(
            application.notice(),
            Some(&app::Notice::Info("muxing stopped".to_owned())),
        );
    }

    #[test]
    fn merge_progress_during_active_mux_does_not_trigger_full_refresh() {
        let mut application = App::new(State {
            muxing: true,
            ..State::default()
        });

        let progress_note = note(
            wire::Progress::NAME,
            serde_json::json!({ "percent": 42 }),
        );

        // Active muxing: progress updates without triggering merge.state refresh
        assert!(!apply_notifications(
            std::slice::from_ref(&progress_note),
            &mut application,
        ));
        assert_eq!(application.muxing().percent(), Some(42));
        assert!(application.muxing().running());

        // Inactive muxing: progress updates and triggers refresh
        application.state.muxing = false;
        assert!(apply_notifications(&[progress_note], &mut application));

        // Measured notification triggers refresh
        let measured_note = note(wire::Measured::NAME, serde_json::json!({}));
        assert!(apply_notifications(&[measured_note], &mut application));

        // Finished notification triggers refresh
        let finished_note = note(
            wire::Finished::NAME,
            serde_json::json!({ "status": "ok", "warnings": 0 }),
        );
        assert!(apply_notifications(&[finished_note], &mut application));
        assert_eq!(
            application.notice(),
            Some(&app::Notice::Ok("muxing finished".to_owned())),
        );
    }

    #[test]
    fn repeated_encodes_choose_a_new_file() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("Show.mkv");
        let first = available_encoded_path(&source, "eng", 1).unwrap();
        assert_eq!(first.file_name().unwrap(), "Show.eng.1.mka");

        std::fs::write(&first, "an earlier successful encode").unwrap();
        let second = available_encoded_path(&source, "eng", 1).unwrap();

        assert_eq!(second.file_name().unwrap(), "Show.eng.1.2.mka");
        assert_eq!(
            std::fs::read_to_string(first).unwrap(),
            "an earlier successful encode"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_is_treated_as_occupied_in_available_encoded_path() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("Show.mkv");
        let first_candidate = directory.path().join("Show.eng.1.mka");
        std::os::unix::fs::symlink(
            directory.path().join("nonexistent_target"),
            &first_candidate,
        )
        .unwrap();
        assert!(
            !first_candidate.exists(),
            "dangling symlink reports exists() == false"
        );
        assert!(
            first_candidate.symlink_metadata().is_ok(),
            "dangling symlink metadata is ok"
        );

        let chosen = available_encoded_path(&source, "eng", 1).unwrap();
        assert_eq!(chosen.file_name().unwrap(), "Show.eng.1.2.mka");
    }

    #[cfg(unix)]
    #[test]
    fn unwritable_source_directory_falls_back_to_temp_dir() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let ro_dir = directory.path().join("readonly");
        std::fs::create_dir(&ro_dir).unwrap();
        let source = ro_dir.join("Show.mkv");
        std::fs::write(&source, b"video").unwrap();
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

        let chosen = available_encoded_path(&source, "eng", 1).unwrap();
        let parent = chosen.parent().unwrap();
        assert_ne!(parent, ro_dir.as_path());
        let expected_tmp = std::path::absolute(std::env::temp_dir()).unwrap();
        assert!(
            parent.starts_with(&expected_tmp) && parent != expected_tmp.as_path(),
            "fallback output should live in a private subdir of temp_dir, got {}",
            parent.display()
        );
        assert_eq!(
            std::fs::metadata(parent).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(chosen.file_name().unwrap(), "Show.eng.1.mka");

        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn encode_job_computes_zero_based_audio_index_per_file() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [
                { "id": "f0", "fileName": "/tmp/first.mp4" },
                { "id": "f1", "fileName": "/tmp/second.ts" }
            ],
            "tracks": [
                { "id": "t0", "type": "video", "file": "f0", "trackId": 0 },
                { "id": "t1", "type": "audio", "file": "f0", "trackId": 1, "language": "eng" },
                { "id": "t2", "type": "subtitles", "file": "f0", "trackId": 2 },
                { "id": "t3", "type": "audio", "file": "f0", "trackId": 3, "language": "jpn" },
                { "id": "t4", "type": "video", "file": "f1", "trackId": 0 },
                { "id": "t5", "type": "audio", "file": "f1", "trackId": 1, "language": "deu" },
                { "id": "t6", "type": "audio", "file": "f1", "trackId": 2, "language": "fra" }
            ]
        }))
        .expect("valid state");

        let src_t1 = super::encode_source(&state, "t1").expect("t1 source");
        let job_t1 = super::encode_job(&state, "t1").expect("t1 job");
        assert_eq!(src_t1.track_id, 1);
        assert_eq!(src_t1.selector, wire::TrackSelector::AudioOrdinal { index: 0 });
        assert_eq!(job_t1.selector, src_t1.selector);

        let src_t3 = super::encode_source(&state, "t3").expect("t3 source");
        let job_t3 = super::encode_job(&state, "t3").expect("t3 job");
        assert_eq!(src_t3.track_id, 3);
        assert_eq!(src_t3.selector, wire::TrackSelector::AudioOrdinal { index: 1 });
        assert_eq!(job_t3.selector, src_t3.selector);

        let job_t5 = super::encode_job(&state, "t5").expect("t5 job");
        assert_eq!(job_t5.selector, wire::TrackSelector::AudioOrdinal { index: 0 });

        let job_t6 = super::encode_job(&state, "t6").expect("t6 job");
        assert_eq!(job_t6.selector, wire::TrackSelector::AudioOrdinal { index: 1 });

        assert!(
            super::encode_source(&state, "t0")
                .is_err_and(|why| why == "nothing here can be encoded"),
            "non-audio track must be refused"
        );
    }

    #[test]
    fn encode_job_keeps_track_id_audio_index_after_reordering_and_absolutizes_output() {
        // Tracks moved in mux order (t3/trackId=3 placed before t1/trackId=1) must
        // still map to their immutable container audio stream index, not mux position.
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [
                { "id": "f0", "fileName": "relative_movie.mp4" }
            ],
            "tracks": [
                { "id": "t3", "type": "audio", "file": "f0", "trackId": 3, "language": "jpn" },
                { "id": "t0", "type": "video", "file": "f0", "trackId": 0 },
                { "id": "t1", "type": "audio", "file": "f0", "trackId": 1, "language": "eng" }
            ]
        }))
        .expect("valid state");

        let job_t1 = super::encode_job(&state, "t1").expect("t1 job");
        assert_eq!(job_t1.selector, wire::TrackSelector::AudioOrdinal { index: 0 });
        assert!(
            std::path::Path::new(&job_t1.output).is_absolute(),
            "encoded output path must be absolute even for relative source: {}",
            job_t1.output
        );

        let job_t3 = super::encode_job(&state, "t3").expect("t3 job");
        assert_eq!(job_t3.selector, wire::TrackSelector::AudioOrdinal { index: 1 });
    }

    #[test]
    fn available_encoded_path_truncates_overlong_utf8_stems_within_name_max() {
        let temp = tempfile::tempdir().expect("tempdir");
        let long_stem = "é".repeat(130); // 260 NFC bytes, 390 NFD bytes
        let source = temp.path().join(format!("{long_stem}.mkv"));
        let output = available_encoded_path(&source, "eng", 1).expect("truncated candidate");
        let file_name = output
            .file_name()
            .and_then(|n| n.to_str())
            .expect("valid UTF-8 file name");
        let nfd_bound: usize = file_name.chars().map(super::max_nfd_utf8_bytes).sum();
        assert!(
            nfd_bound <= 240 && file_name.len() <= 240,
            "encoded file name exceeded 240 NFD/UTF-8 bytes: len={} nfd_bound={}",
            file_name.len(),
            nfd_bound
        );
        assert!(file_name.ends_with(".eng.1.mka"), "got {file_name}");

        let nfd_stem = "e\u{0301}".repeat(90);
        let nfd_source = temp.path().join(format!("{nfd_stem}.mkv"));
        let nfd_out = available_encoded_path(&nfd_source, "eng", 1).expect("nfd truncated");
        let nfd_name = nfd_out.file_name().and_then(|n| n.to_str()).unwrap();
        let prefix = nfd_name.strip_suffix(".eng.1.mka").unwrap();
        assert!(
            !prefix.ends_with('e'),
            "truncation orphaned base char before combining accent: {prefix}"
        );
    }

    #[test]
    fn encode_source_extracts_and_validates_mpeg_ps_stream_identity() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/two.vob", "container": "MPEG program stream" }],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 0,
                    "properties": { "stream_id": 189, "sub_stream_id": 128 }
                },
                {
                    "id": "t1",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 1,
                    "properties": { "stream_id": 192 }
                }
            ]
        }))
        .expect("valid vob state");

        let ac3 = super::encode_source(&state, "t0").expect("t0 source");
        assert_eq!(
            ac3.selector,
            wire::TrackSelector::MpegPs {
                stream_id: 0xbd,
                sub_stream_id: Some(0x80),
            }
        );
        assert_eq!(
            super::encode_job(&state, "t0").expect("t0 job").selector,
            ac3.selector
        );
        let mp2 = super::encode_source(&state, "t1").expect("t1 source");
        assert_eq!(
            mp2.selector,
            wire::TrackSelector::MpegPs {
                stream_id: 0xc0,
                sub_stream_id: None,
            }
        );

        let missing_stream_id: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/broken.vob", "container": "MPEG program stream" }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "properties": {} }]
        }))
        .unwrap();
        assert!(super::encode_source(&missing_stream_id, "t0")
            .unwrap_err()
            .contains("stream_id"));

        let missing_sub_id: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/broken2.vob", "container": "MPEG program stream" }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "properties": { "stream_id": 189 } }]
        }))
        .unwrap();
        assert!(super::encode_source(&missing_sub_id, "t0")
            .unwrap_err()
            .contains("sub_stream_id"));

        let duplicate_ids: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/dup.vob", "container": "MPEG program stream" }],
            "tracks": [
                { "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "properties": { "stream_id": 189, "sub_stream_id": 128 } },
                { "id": "t1", "type": "audio", "file": "f0", "trackId": 1, "properties": { "stream_id": 189, "sub_stream_id": 128 } }
            ]
        }))
        .unwrap();
        assert!(super::encode_source(&duplicate_ids, "t0")
            .unwrap_err()
            .contains("multiple tracks"));
    }

    #[test]
    fn encode_source_extracts_and_validates_mpeg_ts_stream_identity() {
        let ts_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/show.ts", "containerId": "MPEG transport stream" }],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 0,
                    "codec": "AC-3",
                    "properties": { "stream_id": 257 }
                }
            ]
        }))
        .unwrap();
        let unique = super::encode_source(&ts_state, "t0").expect("unique PID");
        assert_eq!(
            unique.selector,
            wire::TrackSelector::MpegTs {
                stream_id: 257,
                codec: None,
            }
        );
        assert_eq!(
            super::encode_job(&ts_state, "t0").expect("t0 job").selector,
            unique.selector
        );

        let coupled: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/bd.m2ts", "containerId": "MPEG transport stream" }],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 0,
                    "codec": "TrueHD Atmos",
                    "properties": { "stream_id": 0x1100 }
                },
                {
                    "id": "t1",
                    "type": "audio",
                    "file": "f0",
                    "trackId": 1,
                    "codec": "AC-3",
                    "properties": { "stream_id": 0x1100 }
                }
            ]
        }))
        .unwrap();
        assert_eq!(
            super::encode_source(&coupled, "t0").unwrap().selector,
            wire::TrackSelector::MpegTs {
                stream_id: 0x1100,
                codec: Some("truehd".to_owned()),
            }
        );
        assert_eq!(
            super::encode_source(&coupled, "t1").unwrap().selector,
            wire::TrackSelector::MpegTs {
                stream_id: 0x1100,
                codec: Some("ac3".to_owned()),
            }
        );

        let missing_pid: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/no_pid.ts", "containerId": "MPEG transport stream" }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "AC-3", "properties": {} }]
        }))
        .unwrap();
        assert!(super::encode_source(&missing_pid, "t0")
            .unwrap_err()
            .contains("stream_id"));

        let same_codec_dup: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/dup.ts", "containerId": "MPEG transport stream" }],
            "tracks": [
                { "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "AC-3", "properties": { "stream_id": 257 } },
                { "id": "t1", "type": "audio", "file": "f0", "trackId": 1, "codec": "AC-3", "properties": { "stream_id": 257 } }
            ]
        }))
        .unwrap();
        assert!(super::encode_source(&same_codec_dup, "t0")
            .unwrap_err()
            .contains("multiple tracks"));
    }

    #[test]
    fn encode_source_and_job_refuse_incomplete_files_and_allow_stale_complete() {
        for completeness in ["short", "sparse"] {
            let incomplete_state: crate::model::State = serde_json::from_value(serde_json::json!({
                "files": [{ "id": "f0", "fileName": "/tmp/part.mkv", "completeness": completeness }],
                "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "PCM" }]
            }))
            .unwrap();
            assert!(
                super::encode_source(&incomplete_state, "t0")
                    .unwrap_err()
                    .contains("incomplete"),
                "encode_source must refuse {completeness}"
            );
            assert!(
                super::encode_job(&incomplete_state, "t0")
                    .unwrap_err()
                    .contains("incomplete"),
                "encode_job must refuse {completeness}"
            );
        }

        let stale_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/done.mkv", "completeness": "complete", "stale": true }],
            "tracks": [{ "id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "PCM" }]
        }))
        .unwrap();
        assert!(super::encode_source(&stale_state, "t0").is_ok());
    }

    #[test]
    fn extract_finished_preserves_warning_count_for_after_extract_notice() {
        let mut application = app::App::new(crate::model::State::default());
        application.start_extract("/tmp/out.srt".into(), super::AfterExtract::AddUnselected);
        let notes = [crate::core::client::Notification {
            method: wire::ExtractFinished::NAME.to_owned(),
            params: serde_json::json!({
                "status": "warnings",
                "path": "/tmp/out.srt",
                "warnings": 2
            }),
        }];
        let (refresh, pending) = super::apply_notifications_with_extract(&notes, &mut application);
        assert!(refresh);
        assert_eq!(
            pending,
            Some((
                "/tmp/out.srt".to_owned(),
                super::AfterExtract::AddUnselected,
                Some(2)
            ))
        );
        assert_eq!(
            super::extract_added_notice("out.srt", false, Some(2), &[]),
            "extracted & added out.srt (unselected) (2 warnings)"
        );
        assert_eq!(
            super::extract_added_notice("chapters.xml", true, Some(1), &[]),
            "extracted & imported chapters.xml (1 warning)"
        );
        assert_eq!(
            super::extract_added_notice("out.srt", false, Some(0), &[]),
            "extracted & added out.srt (unselected) (with warnings)"
        );
        assert_eq!(
            super::extract_added_notice("out.srt", false, None, &[]),
            "extracted & added out.srt (unselected)"
        );
    }

    #[test]
    fn verify_encode_output_fails_closed_on_missing_mismatch_and_empty() {
        let temp = tempfile::tempdir().expect("tempdir");
        let expected = temp.path().join("expected.mka");
        let other = temp.path().join("other.mka");
        std::fs::write(&expected, b"").expect("empty expected file");
        std::fs::write(&other, b"keep").expect("unrelated file");

        let job = app::Pending {
            track: "t0".to_owned(),
            output: expected.to_string_lossy().into_owned(),
            in_fallback_dir: false,
        };

        let missing_output = wire::EncodeFinished {
            status: wire::EncodeOutcome::Ok,
            output: None,
            bytes: Some(128),
            exit_code: None,
            error: None,
        };
        assert!(
            super::verify_encode_output(&job, &missing_output)
                .unwrap_err()
                .contains("output path")
        );

        let missing_bytes = wire::EncodeFinished {
            status: wire::EncodeOutcome::Ok,
            output: Some(job.output.clone()),
            bytes: None,
            exit_code: None,
            error: None,
        };
        assert!(
            super::verify_encode_output(&job, &missing_bytes)
                .unwrap_err()
                .contains("output size")
        );

        let mismatched = wire::EncodeFinished {
            status: wire::EncodeOutcome::Ok,
            output: Some(other.to_string_lossy().into_owned()),
            bytes: Some(4),
            exit_code: None,
            error: None,
        };
        let mismatch_err = super::verify_encode_output(&job, &mismatched).unwrap_err();
        assert!(mismatch_err.contains(&other.to_string_lossy().into_owned()));
        assert!(other.exists(), "unrelated reported file must not be deleted");

        let empty = wire::EncodeFinished {
            status: wire::EncodeOutcome::Ok,
            output: Some(job.output.clone()),
            bytes: Some(0),
            exit_code: None,
            error: None,
        };
        let empty_err = super::verify_encode_output(&job, &empty).unwrap_err();
        assert!(empty_err.contains(&job.output), "empty error must name path: {empty_err}");
        assert!(!expected.exists(), "empty output file must be removed");

        let ok = wire::EncodeFinished {
            status: wire::EncodeOutcome::Ok,
            output: Some(job.output.clone()),
            bytes: Some(1024),
            exit_code: None,
            error: None,
        };
        assert!(super::verify_encode_output(&job, &ok).is_ok());
    }
}
