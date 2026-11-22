//! Driving the core and the encoder: every request, every notification.
//!
//! In the library rather than beside `main`, and that is the point. This code
//! lived in the binary, where no test could reach it -- so a stale message that
//! hid the progress bar, an enter key that started a job instead of asking the
//! second question, and a finished encode that was never placed were all
//! unreachable by construction. They were found by running the program, which
//! is the most expensive way to find anything.
//!
//! `tests/against_encoder.rs` drives these functions against the real core, the
//! real sidecar and real ffmpeg.

use std::path::{Path, PathBuf};

use crate::app;
use crate::command::Request;
use crate::core::client::{CallError, Client};
use crate::model::{self, State};
use crate::wire::{self, Note};

/// Applies whatever the core has said since the last look.
///
/// Only one notification changes what is on screen today: a finished
/// measurement. It is answered by refetching rather than by patching, the same
/// as every other change -- the numbers reach the table through `merge.state`,
/// so there is one path from the core to the screen and not two.
/// What an edit did not do, worded for the status line.
///
/// The core answers per track with a reason -- `appended`, `type-mismatch`,
/// `nothing-applicable` -- and saying nothing when it declines is how a
/// front-end teaches people that a key sometimes silently does not work.
pub fn refused(skipped: &[wire::Skipped], property: &str) -> Option<String> {
    let first = skipped.first()?;

    let reason = match first.reason.as_str() {
        "appended" => "an appended track takes its identity from the one it follows",
        "type-mismatch" => "that property does not apply to this kind of track",
        other => other,
    };

    Some(match skipped.len() {
        1 => format!("{property} not set: {reason}"),
        many => format!("{property} not set on {many} tracks: {reason}"),
    })
}

/// Asks for per-track sizes, and refetches so the spinners appear.
///
/// One function because there are three callers and they were each doing it
/// slightly differently: startup asked and refetched, the encode path asked and
/// did not, and files arriving never asked at all -- so a file opened after
/// startup showed no size for the rest of the session, which is the bug this
/// exists to make unrepeatable.
///
/// The refetch is not optional. The reply says which files the core *began* on,
/// but the screen is drawn from the state's `measuring`, so without it the
/// spinner does not appear until something else happens to refetch -- and for a
/// scan that finishes quietly, that is never.
///
/// Cheap to ask more often than necessary, and the reason is one specific guard
/// in the core: `merge.measure` skips a file it has already measured. Named
/// exactly, because this comment used to reason from the two guards beside it --
/// "states its sizes" and "already being scanned" -- and neither of them covers a
/// scan that finished, so the conclusion did not follow from its own premises. It
/// re-read every file on every call, which made undo of anything a full rescan.
///
/// Held by *"a measured file was read again"* in `tests/corpus/rpc.rb`, which is
/// the difference between this claim and the last one.
pub fn measure(client: &mut Client, application: &mut app::App) {
    if !application.measures() {
        return;
    }

    if client.ask(wire::Measure {}).is_ok()
        && let Ok(state) = client.ask(wire::WholeState {})
    {
        application.adopt(state);
    }
}

/// Sends one request and adopts what comes back.
///
/// Hoisted out of the key loop because the language field sends its own: a
/// commit happens on the way out of the cell, which is a keystroke the keymap
/// never sees.
pub fn apply(
    client: &mut Client,
    // The encoder sidecar, when there is one. A separate process because
    // mkvmerge cannot transcode by design and `mkvtoolnix-core` is worth
    // something only for being nothing but mkvtoolnix -- see
    // doc/frontend-decoupling/transcoding.md.
    encoder: &mut Option<Client>,
    application: &mut app::App,
    request: Request,
    reordering: &mut bool,
) {
    // Set by an arm that has something to say about what the core
    // declined to do, and applied after the state is adopted so that
    // adopting cannot clear it.
    let mut note: Option<String> = None;
    // Most calls whose reply is not a state changed the state and need one
    // fetched. Saving is deliberately the exception: it writes a snapshot and
    // changes nothing on screen.
    let mut refetch = true;

    // Asked of the request before it is sent, because the reply is a whole state
    // and a whole state does not say what arrived in it. See
    // `Request::brings_files`.
    let brings_files = request.brings_files();

    let reply = match request {
        Request::SetCopy { track, copy } => client.ask(wire::SetCopy { track, copy }).map(|_| None),

        // One call per track, because the core has no bulk setCopy --
        // and one refetch afterwards rather than twenty-six, since only
        // the last state matters. The first failure stops the run: a
        // half-applied "drop all tags" is worse than a refused one.
        // One call, not one per track. Keeping or dropping every tags
        // row is one decision, and sending it as one call is what makes
        // it one thing to take back rather than twenty-five.
        Request::SetCopyMany { tracks, copy } => {
            client.ask(wire::SetCopyMany { tracks, copy }).map(|_| None)
        }

        // The reply carries the new state and what it declined to do.
        // `skipped` is read rather than predicted: which properties
        // apply to which track type is the core's to know, and a
        // front-end that decided for itself would be keeping a second
        // copy of the schema.
        Request::SetTrack {
            tracks,
            property,
            value,
        } => {
            let mut props = serde_json::Map::new();
            props.insert(property.clone(), value);

            client.ask(wire::SetTrack { tracks, props }).map(|edited| {
                note = refused(&edited.skipped, &property);
                // Nested there, where every other method answers with the state
                // itself: setTrack has three things to report.
                Some(edited.state)
            })
        }

        // Answers with the stored value rather than a state -- a destination is
        // normalised on the way in -- so the state is refetched afterwards, the
        // way setCopy's is.
        Request::SetGlobal { key, value } => {
            client.ask(wire::SetGlobal { key, value }).map(|_| None)
        }

        // Both answer at once -- the mux runs on its own thread -- so the state
        // is refetched to pick up `muxing`, and the progress arrives as
        // notifications from then on.
        Request::Mux { overwrite } => client.ask(wire::Run { overwrite }).map(|_| None),
        Request::Abort => client.ask(wire::Abort {}).map(|_| None),

        // Not to the core: this is the one request in the program that goes to
        // the other sidecar. The result becomes a file, and a file is something
        // the core already understands -- so the substitution afterwards is
        // ordinary `merge.addFiles`, and nothing here is a new merge concept.
        Request::Encode {
            track,
            codec,
            bitrate,
        } => {
            match encoder.as_mut().zip(encode_job(&application.state, &track)) {
                None => {
                    note = Some("nothing here can be encoded".to_owned());
                    Ok(None)
                }
                Some((encoder, (source, id, output))) => {
                    // Remembered before the call, so a reply that arrives with
                    // the notification already behind it still finds it.
                    application.expect_encode(track.clone(), output.clone());
                    encoder
                        .ask(wire::Encode {
                            source,
                            track: id,
                            output: output.clone(),
                            codec,
                            bitrate,
                            // Asked of ffmpeg by the sidecar, which is the only
                            // side that can see the file.
                            duration_ms: None,
                        })
                        .map(|_| None)
                        .map_err(|error| {
                            application.took_encode();
                            note = Some(format!("the encoder refused: {error}"));
                            error
                        })
                }
            }
        }

        Request::AbortEncode => match encoder.as_mut() {
            Some(encoder) => encoder.ask(wire::AbortEncode {}).map(|_| None),
            None => Ok(None),
        },

        // Asked before the box opens, because what the box offers depends on
        // the answer: a sensible bitrate is a multiple of the channel count,
        // and nothing on this side knows how many there are.
        Request::ProbeSource { track } => {
            let about = encoder
                .as_mut()
                .zip(encode_job(&application.state, &track))
                .and_then(|(encoder, (source, id, _))| {
                    encoder.ask(wire::Source { source, track: id }).ok()
                });

            // A probe that fails still opens the box. Defaults for a stereo
            // track are wrong for six channels, but a box that will not open is
            // wrong for everyone, and the ladder is only ever a starting point.
            let source = about
                .map(|about| app::Source {
                    channels: about.channels,
                    bitrate_bps: about.bitrate,
                })
                .unwrap_or_default();

            application.open_encode(source);
            Ok(None)
        }

        // Beside what is already open: more tracks to choose from, muxed in
        // parallel. The reply is the whole state, so nothing here works out
        // where the new tracks went.
        Request::AddFiles { paths } => client.ask(wire::AddFiles { paths }).map(Some),

        // The configuration the session starts from, rather than an edit to one.
        // `merge.new` clears the undo stack, which is the whole point: the files
        // named on the command line are where history begins, so `u` on a fresh
        // session has nothing to take back.
        Request::StartFrom { paths } => client.ask(wire::NewConfig { paths }).map(Some),

        // Concatenated onto another file, which is a different thing entirely:
        // one track continuing into another rather than a second beside it.
        // mkvmerge distinguishes them, so this does too, and the two have
        // separate keys rather than one key that guesses.
        //
        // `target`, and the same word in the enum above and in the core. It was
        // `to` on this side and `target` on that one, and nothing compared them:
        // a JSON object is an untyped bag, an absent key reads as an empty
        // string, and an empty file id looks exactly like a file id that names
        // nothing -- so every append answered "no such file: " and named none.
        Request::AppendFiles { paths, target } => {
            client.ask(wire::AppendFiles { paths, target }).map(Some)
        }

        // Replaces everything, and takes the undo stack with it: those records
        // name objects that stop existing when the configuration is rebuilt.
        // Which is why the front-end asks first.
        Request::OpenConfig { path } => client.ask(wire::OpenConfig { path }).map(Some),

        Request::SaveConfig { path } => {
            refetch = false;
            let shown = path.clone();
            client
                .ask(wire::SaveConfig {
                    path,
                    persist_metadata: true,
                })
                .map(|_| {
                    note = Some(format!("saved {shown}"));
                    None
                })
        }

        Request::RemoveFiles { files } => client.ask(wire::RemoveFiles { files }).map(Some),

        // One call, and the file moves rather than being closed and read again.
        // Nothing is lost, so the message says what happened and stops -- the
        // shape every message here takes is what happened and then what it cost,
        // and this one costs nothing.
        Request::Detach { file } => {
            client
                .ask(wire::UnappendFiles { files: vec![file] })
                .map(|state| {
                    note = Some("un-appended".to_owned());
                    Some(state)
                })
        }

        // The other direction, and the same method the other way round. See
        // `Request::Reappend` for why the target is the file above and not one you
        // pick.
        //
        // This one does cost something, and it is not the file being re-read: an
        // appended track takes the selection of the track it joins, because
        // mkvmerge concatenates the two.
        Request::Reappend { file, target } => client
            .ask(wire::AppendOpenFiles {
                files: vec![file],
                target,
            })
            .map(|state| {
                note = Some(
                    "appended — its tracks take the selections of the ones they join".to_owned(),
                );
                Some(state)
            }),

        // Carried out by the event loop, which owns the terminal. It never
        // reaches here in the running program; a surface without a terminal --
        // `--once`, `--inspect` -- has no editor to hand it to and says so.
        Request::Externalise(_) => {
            note = Some("the editor needs a terminal".to_owned());
            Ok(None)
        }

        // Also carried out by the event loop, though for a different reason: this
        // one wants no terminal at all, it wants to start a process, and a test of
        // the session must not open an application on whoever is running it. See
        // `session::view`, which is the half that can be called from anywhere.
        Request::View { .. } => {
            note = Some("viewing needs a desktop".to_owned());
            Ok(None)
        }

        // What came back from the editor. One call per track, because setTrack
        // writes one set of values across many and these are many values -- and
        // `continues` on all but the first is what makes the whole session one
        // press of `u` rather than one per line.
        Request::SetMany { edits } => {
            let mut first = true;
            let mut declined = Vec::new();
            let mut done = 0;

            let outcome = edits.iter().try_for_each(|edit| {
                let continues = !std::mem::replace(&mut first, false);

                // `copy` is not a setTrack property -- keeping a row is
                // merge.setCopy, a different call with rules of its own. It is
                // still a column, and the one every kind of row has. See
                // `document::the_copy_column`.
                if edit.property == "copy" {
                    return client
                        .ask(wire::SetCopyContinuing {
                            track: edit.track.clone(),
                            copy: edit.value.as_bool().unwrap_or(false),
                            continues,
                        })
                        .map(|_| done += 1);
                }

                let mut props = serde_json::Map::new();
                props.insert(edit.property.clone(), edit.value.clone());

                client
                    .ask(wire::SetTrackMany {
                        tracks: vec![edit.track.clone()],
                        props,
                        continues,
                    })
                    .map(|edited| {
                        declined.extend(edited.skipped);
                        done += 1;
                    })
            });

            // The count, and anything the core would not do. Said even when
            // every line took: the screen shows the table, and "16 tracks
            // changed" is the difference between believing it worked and
            // checking sixteen rows.
            match outcome {
                Ok(()) => {
                    note = Some(match (done, declined.first()) {
                        (_, Some(first)) => format!(
                            "{done} changed, {} declined: {}",
                            declined.len(),
                            first.reason
                        ),
                        (1, None) => "1 track changed".to_owned(),
                        (many, None) => format!("{many} tracks changed"),
                    });
                    Ok(None)
                }

                // Part of the way through, and saying so. The core applied what
                // it applied; pretending otherwise would leave the reader
                // looking for changes that are there.
                Err(error) => {
                    note = Some(format!("{done} changed, then: {error}"));
                    Ok(None)
                }
            }
        }

        // One core operation owns the invariant: the edited file is active if
        // and only if the embedded row is not copied. The row itself tells the
        // core whether the path belongs to chapters, global tags or track tags;
        // keeping that mapping here was merge logic in the front-end.
        Request::ReplaceMetadata { track, path } => {
            client.ask(wire::ReplaceMetadata { track, path }).map(Some)
        }

        Request::Undo => client.ask(wire::Undo {}).map(|_| None),
        Request::Redo => client.ask(wire::Redo {}).map(|_| None),

        // A drag crosses one row at a time -- that is what makes the row
        // move under the pointer -- so it is several calls by necessity.
        // `continues` is what makes it one thing to undo: the core sees
        // three identical calls and cannot tell a gesture from three
        // keypresses, and the pointer is the only thing that can.
        // `continues` as the track mover has always sent it, and needed for the
        // same reason now that moving a file is recorded: a drag crosses one row
        // at a time and undo should take back the gesture, not the last row of it.
        Request::MoveFiles { files, up } => client
            .ask(wire::MoveFiles {
                files,
                direction: if up {
                    wire::Direction::Up
                } else {
                    wire::Direction::Down
                },
                continues: std::mem::replace(reordering, true),
            })
            .map(Some),

        Request::MoveTracks { tracks, up } => client
            .ask(wire::MoveTracks {
                tracks,
                direction: if up {
                    wire::Direction::Up
                } else {
                    wire::Direction::Down
                },
                continues: std::mem::replace(reordering, true),
            })
            .map(Some),
    };

    match reply {
        // Every mutating call returns the new state; adopt it rather
        // than patching, because patching means knowing rules the core
        // owns.
        //
        // Already a `State` by the time it arrives: the parse happens where the
        // message does, so a state that will not read is one error from one
        // place rather than a second failure mode at each site.
        Ok(Some(state)) => application.adopt(state),

        // setCopy answers with what it applied rather than a state, so
        // re-read it.
        Ok(None) if refetch => match client.ask(wire::WholeState {}) {
            Ok(state) => application.adopt(state),
            Err(error) => application.message = Some(error.to_string()),
        },

        Ok(None) => {}

        Err(error) => application.message = Some(error.to_string()),
    }

    // A file that has just arrived has no per-track sizes, and nothing else is
    // going to ask: startup asked once, so every file opened afterwards showed an
    // empty size column for the rest of the session.
    //
    // After adopting rather than before sending: what to scan is decided from the
    // configuration, and the file is not in it until the reply says so. It also
    // means a failed request scans nothing, which is right -- nothing arrived.
    if brings_files {
        measure(client, application);
    }

    // After the state, so adopting cannot lose it.
    if note.is_some() {
        application.message = note;
    }
}

/// Writes an attachment out to be looked at, and says where it went.
///
/// The reply carries what the bytes turned out to be, which is not what the file
/// declared and is the only thing worth telling anybody: `path`'s extension comes
/// from `kind`, and the core chose both.
///
/// Here rather than in `apply` because the spawn that follows must not happen in
/// a test -- the request is intercepted in the event loop, which is the one place
/// no test reaches. This half is the round trip, and it is ordinary.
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
        .map_err(|error| error.to_string())
}

/// The same XML, writable, to be edited and handed back.
///
/// `view_tags`'s twin, and the difference is only what the file is for: that one is
/// read-only because nothing reads it back, and this one is about to be changed and
/// given to mkvmerge as `--global-tags` or a track's `tags`.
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
        .map_err(|error| error.to_string())
}

/// What the core says still matches. `None` when it could not be asked, which
/// is treated as "do not accept the keystroke" rather than as "no matches".
pub fn languages(client: &mut Client, query: &str) -> Option<Vec<model::Language>> {
    Some(
        client
            .ask(wire::Languages { query, limit: 40 })
            .ok()?
            .languages,
    )
}

/// Which extensions this core calls media, flattened and lower case.
///
/// Asked once and cached by the caller, like the language vocabulary and the
/// encoder list: it is a fact about the build, and a round trip per keystroke to
/// dim a file name is not worth the freshness.
///
/// Empty when the core cannot be asked -- an older one without the method. The
/// dialog reads an empty set as "say nothing about any of them", because dimming
/// on ignorance would mislabel every file in the directory.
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

/// Puts a finished encode where it belongs, and reports what happened.
///
/// Four calls, each one that already exists, in the order `transcoding.md`
/// worked out: the file joins the configuration, the track it replaces stops
/// being copied, and the new one walks up the list until it is beside the old
/// one. No new merge concept, and the `.mtxcfg` still opens in the Qt GUI as an
/// ordinary job pointing at ordinary files.
///
/// It returns a message rather than a Result because every outcome here is
/// something to say: this is the end of a job that took minutes, and "it worked
/// but I could not place it" is a different sentence from "it worked".
pub fn substitute(client: &mut Client, application: &mut app::App, job: &app::Pending) -> String {
    let state = match client.ask(wire::AddFiles {
        paths: vec![job.output.clone()],
    }) {
        Ok(state) => state,
        Err(error) => return format!("re-encoded, but the file would not open: {error}"),
    };

    // The produced file's own track. Found by the file it came in rather than
    // by position: `addFiles` appends, but "the last track" is a guess and this
    // is a fact.
    let made = state
        .files
        .iter()
        .find(|file| file.file_name == job.output)
        .and_then(|file| {
            state.tracks.iter().find(|track| {
                (track.file.as_deref() == Some(file.id.as_str())) && (track.kind == "audio")
            })
        })
        .map(|track| track.id.clone());

    application.adopt(state);

    let Some(made) = made else {
        return "re-encoded, but the new file holds no audio track".to_owned();
    };

    // Then up the list until it sits under the track it replaces. One position
    // per call is all `merge.moveTracks` does, and `continues` folds the run
    // into one undo step -- the same bargain a drag strikes.
    let mut moved = 0;
    while let Ok(state) = client.ask(wire::WholeState {}) {
        let at = state.tracks.iter().position(|track| track.id == made);
        let from = state.tracks.iter().position(|track| track.id == job.track);
        application.adopt(state);

        let (Some(at), Some(from)) = (at, from) else {
            break;
        };

        // Directly after the original, and no further.
        if at <= from + 1 {
            break;
        }

        // A guard, not a condition: the loop ends by arriving. This is here so
        // that a core that stops moving things cannot spin the front-end.
        moved += 1;
        if moved > 512 {
            break;
        }

        let up = wire::MoveTracks {
            tracks: vec![made.clone()],
            direction: wire::Direction::Up,
            continues: moved > 1,
        };

        if client.ask(up).is_err() {
            break;
        }
    }

    if let Ok(state) = client.ask(wire::WholeState {}) {
        application.adopt(state);
    }

    // Last, and that ordering is the point.
    //
    // Three calls where one would do, so that undo lands somewhere useful.
    //
    // `merge.addFiles` clears the undo stack -- its records name objects that
    // stop existing -- and it adds the new track already ticked. So the only
    // recorded step used to be the original's unticking, and one `u` restored
    // the original while leaving the substitute ticked as well: both in the
    // output, which is the one arrangement nobody asked for.
    //
    // Unticking the substitute first makes its tick an edit rather than a
    // default, so it becomes a step of its own. The order is what makes the
    // second `u` land right:
    //
    //     untick substitute .. untick original .. tick substitute
    //     u  -> substitute off, original off
    //     u  -> substitute off, original on   <- where you started
    //
    // And after the reordering, not before: `merge.moveTracks` records a step
    // too, so ticking first buried the interesting ones under a move and made
    // it three presses. Undoing past the file's arrival is not available at any
    // price, so two is as far back as this can go.
    for (track, copy) in [(&made, false), (&job.track, false), (&made, true)] {
        if let Err(error) = client.ask(wire::SetCopy {
            track: track.clone(),
            copy,
        }) {
            return format!("re-encoded and added, but the track selection did not stick: {error}");
        }
    }

    // After the ticks, not before them. The refetch used to sit at the end of
    // the reordering, which was the last thing that happened; now it is not.
    if let Ok(state) = client.ask(wire::WholeState {}) {
        application.adopt(state);
    }

    application.encoded(made, job.track.clone());

    // Its size is usually the reason for doing this at all, and the produced
    // file cannot state it: ffmpeg writes no statistics tags, and the ones it
    // would have copied from the source are stripped precisely because they
    // describe the source. So the only way to know is to read the file, which
    // is what `merge.measure` does -- and it was never asked, so the new track
    // showed no size at all.
    //
    // Through the same function as everywhere else, which is also what puts the
    // spinner on the new file's row while the scan runs: asking without
    // refetching left the state saying nothing was being measured.
    measure(client, application);

    "re-encoded — the new track is in place, the original is unselected".to_owned()
}

/// The encoder's own notifications.
///
/// Its own function because it is its own process: there is no ordering between
/// the two streams and no shared vocabulary, and a single drain reading both
/// would have to know which client a method name belongs to. Returns whether
/// the configuration needs refetching -- a finished encode does not change it
/// yet, but the file it produced is about to.
pub fn drain_encoder(
    client: &mut Client,
    encoder: &mut Option<Client>,
    application: &mut app::App,
) {
    let Some(encoder) = encoder.as_mut() else {
        return;
    };

    for note in &encoder.take_notifications() {
        match note.method.as_str() {
            // Running, whether or not there is a percentage in the message.
            // The two are different facts and used to share a field, so an
            // encode ffmpeg could not measure showed as one that was not
            // happening.
            wire::EncodeProgress::NAME => {
                if let Some(progress) = wire::payload::<wire::EncodeProgress>(note) {
                    application.encoding = application
                        .encoding
                        .at(progress.percent.map(|percent| percent.min(100)));
                }
            }

            wire::EncodeFinished::NAME => {
                let Some(finished) = wire::payload::<wire::EncodeFinished>(note) else {
                    continue;
                };

                application.encoding = app::Encoding::Idle;
                let job = application.took_encode();

                // Three cases, not four: the sidecar has no partial success
                // to report, so there is no unreachable arm here. The core's mux
                // does have one, which is why its own status is a different type.
                application.message = Some(match finished.status {
                    wire::EncodeOutcome::Ok => match job {
                        Some(job) => substitute(client, application, &job),
                        None => "re-encoding finished".to_owned(),
                    },
                    // Nothing is left behind, which is the sidecar's contract
                    // and why this can say so plainly -- see
                    // doc/frontend-decoupling/encode-protocol.md.
                    wire::EncodeOutcome::Aborted => "re-encoding stopped".to_owned(),
                    wire::EncodeOutcome::Failed => format!(
                        "re-encoding failed: {}",
                        finished
                            .error
                            .as_deref()
                            .unwrap_or("ffmpeg reported an error")
                    ),
                });
            }

            _ => {}
        }
    }
}

pub fn drain_notifications(client: &mut Client, application: &mut app::App) -> bool {
    let notes = client.take_notifications();

    let refresh = apply_notifications(&notes, application);

    if !refresh {
        return false;
    }

    // Nothing is cleared here. The notification says a state worth refetching
    // exists; the state it fetches is what says which scans are still running,
    // and a notification lost on the way no longer strands a spinner.
    if let Ok(state) = client.ask(wire::WholeState {}) {
        application.adopt(state);
        return true;
    }

    false
}

/// Applies the deterministic half of notification handling and says whether
/// the core has state worth refetching. Kept apart from the transport so output
/// selection and progress cleanup can be exercised without a child process.
fn apply_notifications(
    notes: &[crate::core::client::Notification],
    application: &mut app::App,
) -> bool {
    let mut refresh = false;
    let now = app::Message::now();

    for note in notes {
        match note.method.as_str() {
            // A scan or a mux ended: something worth refetching exists. The
            // payload names the file and its tracks and nothing here reads
            // either -- the numbers arrive through `merge.state`, so there is one
            // path from the core to the screen rather than two.
            wire::Measured::NAME => refresh = true,

            wire::Finished::NAME => {
                let Some(finished) = wire::payload::<wire::Finished>(note) else {
                    continue;
                };

                application.mux_pace = None;
                refresh = true;
                application.progress = None;
                let summary = match finished.status {
                    wire::Outcome::Ok => "muxing finished".to_owned(),
                    wire::Outcome::Warnings => {
                        let unit = if finished.warnings == 1 {
                            "warning"
                        } else {
                            "warnings"
                        };
                        format!("muxing finished with {} {unit}", finished.warnings)
                    }
                    wire::Outcome::Aborted => "muxing stopped".to_owned(),
                    wire::Outcome::Failed => format!(
                        "muxing failed: {}",
                        finished
                            .error
                            .as_deref()
                            .unwrap_or("mkvmerge reported an error"),
                    ),
                };
                if finished.status == wire::Outcome::Failed && finished.error.is_some() {
                    application.post(app::Severity::Failed, summary.clone(), now);
                }
                application.message = Some(summary);
            }

            // Drawn from, not remembered: the state says whether a mux is
            // running, and this only says how far it has got.
            wire::Progress::NAME => {
                let Some(progress) = wire::payload::<wire::Progress>(note) else {
                    continue;
                };

                application.progress = progress.percent.map(|percent| percent as u8);
                // Started when the first report arrives rather than when the
                // run was asked for: the gap between the two is mkvmerge
                // opening files, which is not part of what is being estimated.
                application
                    .mux_pace
                    .get_or_insert_with(crate::pace::Pace::started)
                    .observe(application.progress);
                refresh = true;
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

            _ => {}
        }
    }

    refresh
}

/// Adds the core's own explanation to an error. It writes the useful detail --
/// which file failed to identify, and why -- to stderr, and a front-end that
/// dropped that would be hiding the answer.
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

/// The core narrates identification and caching on stderr. Useful when
/// debugging, noise in an error message.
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

/// What the sidecar needs to encode one track: the file to read, the track
/// number as mkvmerge counts them, and where the result goes.
///
/// Beside the source, named after it. `.mka` because the result is one audio
/// track in a Matroska container, which is what the substitution then adds as
/// an ordinary file. Repeated encodes get a numbered name instead of replacing
/// an earlier result that may already be part of the configuration.
pub fn encode_job(state: &State, id: &str) -> Option<(String, u64, String)> {
    let track = state.tracks.iter().find(|track| track.id == id)?;
    // mkvmerge's own number for the track within its file, which the sidecar
    // spends as an ffmpeg stream index. The two agree for Matroska; where they
    // would not, the sidecar refuses an index that names a video stream, and a
    // mismatch landing on another audio track is a risk neither side can see --
    // it is written down on `encode_protocol::Run::track`.
    let number = track.track_id()?;
    let file = state
        .files
        .iter()
        .find(|file| Some(file.id.as_str()) == track.file.as_deref())?;

    let source = PathBuf::from(&file.file_name);
    let language = track
        .stream()
        .map(|stream| stream.language().to_owned())
        .unwrap_or_default();
    let language = if language.is_empty() {
        "und".to_owned()
    } else {
        language
    };

    let output = available_encoded_path(&source, &language, number)?;

    Some((
        file.file_name.clone(),
        number,
        output.to_string_lossy().into_owned(),
    ))
}

fn available_encoded_path(source: &Path, language: &str, number: u64) -> Option<PathBuf> {
    let stem = source.file_stem()?.to_string_lossy();
    let base = format!("{stem}.{language}.{number}");
    let output = (1u64..)
        .map(|sequence| {
            let name = if sequence == 1 {
                format!("{base}.mka")
            } else {
                format!("{base}.{sequence}.mka")
            };
            source.with_file_name(name)
        })
        .find(|candidate| !candidate.exists())?;

    Some(output)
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
        let skipped = |reason: &str| wire::Skipped {
            id: "t0".to_owned(),
            reason: reason.to_owned(),
        };

        assert_eq!(refused(&[], "language"), None);
        assert_eq!(
            refused(&[skipped("appended")], "language").as_deref(),
            Some("language not set: an appended track takes its identity from the one it follows")
        );
        assert_eq!(
            refused(
                &[skipped("type-mismatch"), skipped("type-mismatch")],
                "character set"
            )
            .as_deref(),
            Some(
                "character set not set on 2 tracks: that property does not apply to this kind of track"
            )
        );
        assert_eq!(
            refused(&[skipped("nothing-applicable")], "name").as_deref(),
            Some("name not set: nothing-applicable")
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
            application.message.as_deref(),
            Some("muxing finished with 3069 warnings"),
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
        assert_eq!(application.message.as_deref(), Some("muxing stopped"));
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
}
