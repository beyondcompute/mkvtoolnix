//! mtx-tui — a terminal front-end for MKVToolNix.
//!
//! Not interactive yet. What works today: connect to `mkvtoolnix-core`, add
//! files, and render the result. That is deliberately a whole vertical slice
//! rather than a pretty shell over nothing -- the state on screen comes from the
//! core, through the protocol, with no merge logic on this side.

use mtx_tui::{app, core, keys, layout, model, mouse, preview, theme, ui};

use std::path::{Path, PathBuf};

use clap::Parser;
use ratatui::layout::Rect;
use serde_json::json;

use core::client::Client;
use layout::Layout;
use model::State;

#[derive(Parser)]
#[command(about = "A terminal front-end for MKVToolNix", version)]
struct Options {
    /// Media files to add.
    files: Vec<PathBuf>,

    /// Render several layout variants side by side, for comparing designs.
    #[arg(long)]
    variants: bool,

    /// Render a sample layout and exit, without touching the core. For working
    /// on the design: a layout should be reviewable without running anything.
    #[arg(long)]
    preview: bool,

    /// Size to render for, as WIDTHxHEIGHT.
    #[arg(long, default_value = "100x24")]
    size: String,

    /// Path to the core binary. Defaults to the one built in this tree.
    #[arg(long)]
    core: Option<PathBuf>,

    /// Print every key press with its modifiers and exit on q.
    ///
    /// Whether a terminal distinguishes alt+up from shift+alt+up depends on the
    /// terminal, so this settles it by measurement rather than by guessing which
    /// binding will work.
    #[arg(long)]
    keys: bool,

    /// Render one frame and exit instead of taking over the terminal. Used by
    /// the tests.
    #[arg(long)]
    once: bool,

    /// light or dark. Detection is a guess: it reads COLORFGBG, which
    /// Terminal.app and iTerm2 do not set, so those default to dark whatever the
    /// screen actually looks like.
    #[arg(long)]
    theme: Option<String>,

    /// Print which theme was chosen and what decided it, then exit.
    #[arg(long)]
    theme_probe: bool,

    /// Which track the cursor is on, for --once. The right-hand pane shows
    /// whatever it is, so this is how a particular track's details get looked
    /// at without running the app.
    #[arg(long, default_value_t = 0)]
    cursor: usize,

    /// Do not measure per-track sizes. Measuring reads each file once, in the
    /// background, and is the only way to know for files that carry no
    /// statistics tags -- but it is a pass over every byte, which is not always
    /// what you want on a network share.
    #[arg(long)]
    no_measure: bool,

    /// Print the table and then every track's details in full, and exit.
    /// For judging what the panes should contain, which needs all of them
    /// rather than one frame's worth.
    #[arg(long)]
    inspect: bool,

    /// How tags are shown: "rows" as mkvmerge reports them, or "sub" as an
    /// indented sub-row under the track they belong to. The design is being chosen; this is
    /// how it gets used rather than looked at.
    #[arg(long, default_value = "stacked")]
    tags: String,

    /// Render a real file under every tags treatment, one after another, for
    /// choosing between them. The designs only misbehave at scale, and the
    /// built-in sample has three tracks.
    #[arg(long)]
    gallery: bool,
}

fn main() -> std::process::ExitCode {
    let options = Options::parse();
    let (width, height) = parse_size(&options.size);

    if options.variants {
        use mtx_tui::layout::{BorderStyle, EditorPosition};

        use mtx_tui::layout::HeaderStyle;

        for (name, layout) in [
            ("underlined header — one row", Layout::default()),
            ("rule under header — one row more per pane", Layout {
                header: HeaderStyle::Rule,
                ..Layout::default()
            }),
            ("bare header — least furniture", Layout {
                header: HeaderStyle::Bare,
                ..Layout::default()
            }),
            ("no borders", Layout {
                borders: BorderStyle::None,
                gutter: 1,
                files_height: 4,
                ..Layout::default()
            }),
            ("no side pane", Layout {
                editor_position: EditorPosition::Hidden,
                ..Layout::default()
            }),
        ] {
            println!("\n════ {name} ════\n");
            println!("{}", preview::render_with(&layout, width, height));
        }
        return std::process::ExitCode::SUCCESS;
    }

    if options.preview {
        println!("{}", preview::render_to_text(&preview::sample_state(), &Layout::default(), width, height));
        return std::process::ExitCode::SUCCESS;
    }

    if options.theme_probe {
        let (reason, mode) = theme::detected();
        println!("theme: {mode:?}\nfrom:  {reason}");
        return std::process::ExitCode::SUCCESS;
    }

    if options.keys {
        return match report_keys() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("mtx-tui: {message}");
                std::process::ExitCode::FAILURE
            }
        };
    }

    match run(&options, width, height) {
        Ok(Some(frame)) => {
            println!("{frame}");
            std::process::ExitCode::SUCCESS
        }
        Ok(None) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("mtx-tui: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(options: &Options, width: u16, height: u16) -> Result<Option<String>, String> {
    // An explicit choice beats the guess, and the guess is wrong on any terminal
    // that does not set COLORFGBG -- which is most of them.
    let mode = options
        .theme
        .as_deref()
        .and_then(theme::Mode::parse)
        .unwrap_or_else(theme::detect);

    let binary = options.core.clone().unwrap_or_else(default_core_path);

    if !binary.is_file() {
        return Err(format!("{} does not exist (rake apps:core)", binary.display()));
    }

    // Its own scratch directory for settings, so a run cannot disturb the real
    // GUI's configuration or its job queue. HOME is deliberately left alone:
    // overriding it defeats Qt's test mode and puts the identification cache
    // back in the user's real one.
    let scratch = std::env::temp_dir().join(format!("mtx-tui-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;

    let config = scratch.join("prefs.ini");
    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch.to_str().unwrap_or("")),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap_or("")),
    ];

    let mut client = Client::spawn(&binary, &env, &scratch).map_err(|e| e.to_string())?;

    // Checked before anything else: a version mismatch should be reported as
    // one, not as a confusing failure three calls later.
    let hello = client.call("core.hello", json!({})).map_err(|e| describe(&client, e))?;
    let protocol = hello["protocol"].as_i64().unwrap_or(0);
    if protocol != 1 {
        return Err(format!("the core speaks protocol {protocol}, this front-end speaks 1"));
    }

    // Best effort, and deliberately not fatal: a machine with no encoder is a
    // supported machine. The key that opens the box stays dark, which is the
    // honest answer and the one `encode.probe` exists to give.
    let (encoder, encoders) = spawn_encoder(&scratch);

    let state: State = if options.files.is_empty() {
        State::default()
    } else {
        let paths: Vec<String> = options
            .files
            .iter()
            .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()).to_string_lossy().into_owned())
            .collect();

        let reply = client
            .call("merge.addFiles", json!({ "paths": paths }))
            .map_err(|e| describe(&client, e))?;

        serde_json::from_value(reply).map_err(|e| format!("could not read the state: {e}"))?
    };

    if options.inspect {
        let text = preview::inspect(&state, &Layout::default(), width, mode);
        client.shutdown();
        let _ = std::fs::remove_dir_all(&scratch);
        return Ok(Some(text));
    }

    if options.gallery {
        let text = preview::gallery(&state, width, height, options.cursor.min(state.tracks.len().saturating_sub(1)));
        client.shutdown();
        let _ = std::fs::remove_dir_all(&scratch);
        return Ok(Some(text));
    }

    if options.once {
        let frame = preview::render_state(&state, &Layout::default(), width, height, options.cursor.min(state.tracks.len().saturating_sub(1)));
        client.shutdown();
        let _ = std::fs::remove_dir_all(&scratch);
        return Ok(Some(frame));
    }

    let treatment = match options.tags.as_str() {
        "sub" => layout::TagsTreatment::Sub,
        "rows" => layout::TagsTreatment::Rows,
        _ => layout::TagsTreatment::Stacked,
    };

    let outcome = interactive(client, encoder, encoders, state, mode, !options.no_measure, treatment);
    let _ = std::fs::remove_dir_all(&scratch);
    outcome.map(|()| None)
}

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
fn refused(reply: &serde_json::Value, property: &str) -> Option<String> {
    let skipped = reply.get("skipped")?.as_array()?;
    if skipped.is_empty() {
        return None;
    }

    let reason = skipped.first()?.get("reason")?.as_str().unwrap_or("skipped");
    let reason = match reason {
        "appended" => "an appended track takes its identity from the one it follows",
        "type-mismatch" => "that property does not apply to this kind of track",
        other => other,
    };

    Some(match skipped.len() {
        1 => format!("{property} not set: {reason}"),
        many => format!("{property} not set on {many} tracks: {reason}"),
    })
}


/// Sends one request and adopts what comes back.
///
/// Hoisted out of the key loop because the language field sends its own: a
/// commit happens on the way out of the cell, which is a keystroke the keymap
/// never sees.
fn apply(
    client: &mut Client,
    // The encoder sidecar, when there is one. A separate process because
    // mkvmerge cannot transcode by design and `mkvtoolnix-core` is worth
    // something only for being nothing but mkvtoolnix -- see
    // doc/frontend-decoupling/transcoding.md.
    encoder: &mut Option<Client>,
    application: &mut app::App,
    request: app::Request,
    reordering: &mut bool,
) {
    // Set by an arm that has something to say about what the core
    // declined to do, and applied after the state is adopted so that
    // adopting cannot clear it.
    let mut note: Option<String> = None;

    let reply = match request {
        app::Request::SetCopy { track, copy } => client
            .call("merge.setCopy", json!({ "track": track, "copy": copy }))
            .map(|_| None),

        // One call per track, because the core has no bulk setCopy --
        // and one refetch afterwards rather than twenty-six, since only
        // the last state matters. The first failure stops the run: a
        // half-applied "drop all tags" is worse than a refused one.
        // One call, not one per track. Keeping or dropping every tags
        // row is one decision, and sending it as one call is what makes
        // it one thing to take back rather than twenty-five.
        app::Request::SetCopyMany { tracks, copy } => client.call("merge.setCopy", json!({ "tracks": tracks, "copy": copy })).map(|_| None),

        // The reply carries the new state and what it declined to do.
        // `skipped` is read rather than predicted: which properties
        // apply to which track type is the core's to know, and a
        // front-end that decided for itself would be keeping a second
        // copy of the schema.
        app::Request::SetTrack { tracks, property, value } => client
            .call("merge.setTrack", json!({ "tracks": tracks, "props": { &property: value } }))
            .map(|reply| {
                note = refused(&reply, &property);
                // Nested here, where every other method answers with the
                // state itself: setTrack has three things to report.
                reply.get("state").cloned()
            }),

        // Answers with the stored value rather than a state -- a destination is
        // normalised on the way in -- so the state is refetched afterwards, the
        // way setCopy's is.
        app::Request::SetGlobal { key, value } => client.call("merge.set", json!({ "key": key, "value": value })).map(|_| None),

        // Both answer at once -- the mux runs on its own thread -- so the state
        // is refetched to pick up `muxing`, and the progress arrives as
        // notifications from then on.
        app::Request::Mux => client.call("merge.run", json!({})).map(|_| None),
        app::Request::Abort => client.call("merge.abort", json!({})).map(|_| None),

        // Not to the core: this is the one request in the program that goes to
        // the other sidecar. The result becomes a file, and a file is something
        // the core already understands -- so the substitution afterwards is
        // ordinary `merge.addFiles`, and nothing here is a new merge concept.
        app::Request::Encode { track, codec, bitrate } => {
            match encoder.as_mut().zip(encode_job(&application.state, &track)) {
                None => {
                    note = Some("nothing here can be encoded".to_owned());
                    Ok(None)
                }
                Some((encoder, (source, id, output))) => encoder
                    .call(
                        "encode.run",
                        json!({ "source": source, "track": id, "output": output, "codec": codec, "bitrate": bitrate }),
                    )
                    .map(|_| None)
                    .map_err(|error| {
                        note = Some(format!("the encoder refused: {error}"));
                        error
                    }),
            }
        }

        app::Request::AbortEncode => match encoder.as_mut() {
            Some(encoder) => encoder.call("encode.abort", json!({})).map(|_| None),
            None => Ok(None),
        },

        app::Request::Undo => client.call("merge.undo", json!({})).map(|_| None),
        app::Request::Redo => client.call("merge.redo", json!({})).map(|_| None),

        // A drag crosses one row at a time -- that is what makes the row
        // move under the pointer -- so it is several calls by necessity.
        // `continues` is what makes it one thing to undo: the core sees
        // three identical calls and cannot tell a gesture from three
        // keypresses, and the pointer is the only thing that can.
        app::Request::MoveTracks { tracks, up } => client
            .call(
                "merge.moveTracks",
                json!({
                    "tracks": tracks,
                    "direction": if up { "up" } else { "down" },
                    "continues": std::mem::replace(reordering, true),
                }),
            )
            .map(Some),
    };

    match reply {
        // Every mutating call returns the new state; adopt it rather
        // than patching, because patching means knowing rules the core
        // owns.
        Ok(Some(state)) => match serde_json::from_value(state) {
            Ok(state) => application.adopt(state),
            Err(error) => application.message = Some(format!("unreadable state: {error}")),
        },

        // setCopy answers with what it applied rather than a state, so
        // re-read it.
        Ok(None) => match client.call("merge.state", json!({})) {
            Ok(state) => match serde_json::from_value(state) {
                Ok(state) => application.adopt(state),
                Err(error) => application.message = Some(format!("unreadable state: {error}")),
            },
            Err(error) => application.message = Some(error.to_string()),
        },

        Err(error) => application.message = Some(error.to_string()),
    }

    // After the state, so adopting cannot lose it.
    if note.is_some() {
        application.message = note;
    }
}

/// A keystroke while the name prompt is open. It takes all of them.
fn prompt_key(client: &mut Client, encoder: &mut Option<Client>, application: &mut app::App, key: crossterm::event::KeyEvent, reordering: &mut bool) {
    use crossterm::event::{KeyCode, KeyModifiers};

    match key.code {
        KeyCode::Esc => application.cancel_prompt(),

        KeyCode::Enter => {
            if let Some(request) = application.commit_prompt() {
                apply(client, encoder, application, request, reordering);
            }
        }

        // Kill to start, the same key that empties a cell when no prompt is
        // open -- one meaning, "there is nothing here", in whichever place is
        // taking keystrokes.
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(prompt) = application.prompt_mut() {
                prompt.clear();
            }
        }

        KeyCode::Backspace => {
            if let Some(prompt) = application.prompt_mut() {
                prompt.backspace();
            }
        }

        KeyCode::Left | KeyCode::Right => {
            if let Some(prompt) = application.prompt_mut() {
                prompt.step(key.code == KeyCode::Right);
            }
        }

        KeyCode::Home | KeyCode::End => {
            if let Some(prompt) = application.prompt_mut() {
                prompt.jump(key.code == KeyCode::End);
            }
        }

        KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(prompt) = application.prompt_mut() {
                prompt.insert(character);
            }
        }

        _ => {}
    }
}

/// A keystroke on the language cell. Returns whether the field took it.
///
/// The field is a search box: what is typed does not have to be a tag, and what
/// is stored is the tag of whichever match is highlighted. A keystroke that
/// would leave the box matching nothing is refused rather than shown and
/// rejected on the way out -- which is the whole of "you cannot type foo", and
/// needs no rule here about which letter may follow which.
fn language_key(client: &mut Client, encoder: &mut Option<Client>, application: &mut app::App, key: crossterm::event::KeyEvent, reordering: &mut bool) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    let typing = application.typing().is_some();

    match key.code {
        // Leaving the cell stores what was chosen. That is what makes
        // "down, fi, down, ja" a sentence rather than four keystrokes and two
        // confirmations.
        KeyCode::Up | KeyCode::Down if typing && key.modifiers.contains(KeyModifiers::SHIFT) => false,
        KeyCode::Up | KeyCode::Down if typing => {
            application.step_match(key.code == KeyCode::Down);
            true
        }

        KeyCode::Esc if typing => {
            application.stop_typing();
            true
        }

        // Kill-to-start, so it empties what was typed rather than the cell. On
        // a cell with no field open the same key clears the value itself; here
        // there is something more immediate to clear.
        KeyCode::Char('u') if typing && key.modifiers.contains(KeyModifiers::CONTROL) => {
            application.stop_typing();
            true
        }

        // Opening the field. It needs the core for its list, so it cannot be
        // decided by App::effect_of, which is a pure function of the state --
        // which is why enter used to fall through to the keymap and land on a
        // placeholder saying editing had not arrived.
        KeyCode::Enter if !typing => {
            match languages(client, "") {
                Some(matches) => application.type_into_cell(String::new(), matches),
                None => false,
            };
            true
        }

        KeyCode::Enter if typing => {
            if let Some(request) = application.commit_typing() {
                apply(client, encoder, application, request, reordering);
            }
            true
        }

        KeyCode::Backspace if typing => {
            let shorter: String = {
                let mut query = application.typing().map(|field| field.query().to_owned()).unwrap_or_default();
                query.pop();
                query
            };

            // Emptied: the field closes rather than sitting there matching
            // everything, so the next keystroke is a command again.
            if shorter.is_empty() {
                application.stop_typing();
            } else if let Some(matches) = languages(client, &shorter) {
                application.type_into_cell(shorter, matches);
            }

            true
        }

        // Lower case only. Matching is case-insensitive, so nothing is lost by
        // letting the capitals through -- and shift+K/J reorders a track, which
        // a field that ate every letter would have quietly taken away.
        KeyCode::Char(character)
            if !key.modifiers.contains(KeyModifiers::CONTROL) && !character.is_uppercase() =>
        {
            let mut query = application.typing().map(|field| field.query().to_owned()).unwrap_or_default();
            query.push(character);

            match languages(client, &query) {
                Some(matches) if !matches.is_empty() => {
                    application.type_into_cell(query, matches);
                }
                // Nothing is named that. Refused, and the field keeps what it
                // had -- silently, because a banner per keystroke is worse than
                // a key that plainly does not go in.
                _ => {}
            }

            true
        }

        // Anything else -- the arrows that walk rows and cells, tab, the
        // function keys -- belongs to the keymap, and takes the value with it.
        _ => {
            if let Some(request) = application.commit_typing() {
                apply(client, encoder, application, request, reordering);
            }
            false
        }
    }
}

/// What the core says still matches. `None` when it could not be asked, which
/// is treated as "do not accept the keystroke" rather than as "no matches".
fn languages(client: &mut Client, query: &str) -> Option<Vec<model::Language>> {
    let reply = client.call("prefs.languages", json!({ "query": query, "limit": 40 })).ok()?;

    serde_json::from_value(reply.get("languages")?.clone()).ok()
}

/// The encoder's own notifications.
///
/// Its own function because it is its own process: there is no ordering between
/// the two streams and no shared vocabulary, and a single drain reading both
/// would have to know which client a method name belongs to. Returns whether
/// the configuration needs refetching -- a finished encode does not change it
/// yet, but the file it produced is about to.
fn drain_encoder(encoder: &mut Option<Client>, application: &mut app::App) {
    let Some(encoder) = encoder.as_mut() else { return };

    for note in &encoder.take_notifications() {
        match note.method.as_str() {
            "encode.progress" => {
                application.encoding = note.params["percent"].as_i64().map(|percent| percent.clamp(0, 100) as u8);
            }

            "encode.finished" => {
                application.encoding = None;
                application.message = Some(match note.params["status"].as_str().unwrap_or("failed") {
                    // The file exists; putting it into the configuration is the
                    // next piece of work and is deliberately not done here.
                    "ok" => "re-encoding finished".to_owned(),
                    // Nothing is left behind, which is the sidecar's contract
                    // and why this can say so plainly -- see
                    // doc/frontend-decoupling/encode-protocol.md.
                    "aborted" => "re-encoding stopped".to_owned(),
                    _ => format!(
                        "re-encoding failed: {}",
                        note.params["error"].as_str().unwrap_or("ffmpeg reported an error")
                    ),
                });
            }

            _ => {}
        }
    }
}

fn drain_notifications(client: &mut Client, application: &mut app::App) -> bool {
    let notes = client.take_notifications();

    let mut refresh = false;

    for note in &notes {
        match note.method.as_str() {
            // A scan or a mux ended: something worth refetching exists.
            "merge.measured" => refresh = true,

            "merge.finished" => {
                refresh = true;
                application.progress = None;
                application.message = Some(match note.params["status"].as_str().unwrap_or("failed") {
                    "ok" => "muxing finished".to_owned(),
                    "warnings" => format!("muxing finished with {} warnings", note.params["warnings"].as_i64().unwrap_or(0)),
                    // Named, because a stopped mux can leave a short file at
                    // the destination with an ordinary name -- mkvmerge
                    // sanitises what it wrote, so it plays, which makes it look
                    // finished. Running again overwrites it.
                    "aborted" => match application.state.global.destination.rsplit('/').next() {
                        Some(name) if !name.is_empty() => format!("muxing stopped — {name} is incomplete"),
                        _ => "muxing stopped".to_owned(),
                    },
                    _ => format!(
                        "muxing failed: {}",
                        note.params["error"].as_str().unwrap_or("mkvmerge reported an error")
                    ),
                });
            }

            // Drawn from, not remembered: the state says whether a mux is
            // running, and this only says how far it has got.
            "merge.progress" => {
                application.progress = note.params["percent"].as_i64().map(|percent| percent as u8);
                refresh = true;
            }

            // The output, kept only when it is worth reading. An info line per
            // file on a fifty-file job would push everything else off a bar two
            // rows tall.
            "merge.line" if note.params["kind"] != "info" => {
                if let Some(text) = note.params["text"].as_str() {
                    application.message = Some(text.to_owned());
                }
            }

            _ => {}
        }
    }

    if !refresh {
        return false;
    }

    // Nothing is cleared here. The notification says a state worth refetching
    // exists; the state it fetches is what says which scans are still running,
    // and a notification lost on the way no longer strands a spinner.
    if let Ok(value) = client.call("merge.state", json!({})) {
        if let Ok(state) = serde_json::from_value(value) {
            application.adopt(state);
            return true;
        }
    }

    false
}

/// Adds the core's own explanation to an error. It writes the useful detail --
/// which file failed to identify, and why -- to stderr, and a front-end that
/// dropped that would be hiding the answer.
fn describe(client: &Client, error: core::client::CallError) -> String {
    let tail: Vec<String> = client
        .stderr_tail()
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
    const PREFIXES: [&str; 6] = ["Cache::", "FileIdentifier::", "language derivation", "potential matches", "derived language", "testing for"];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

/// Starts the encoder sidecar, or reports that there is none.
///
/// Never fatal. Two of the three ways this returns `None` -- no sidecar built,
/// no ffmpeg installed -- are ordinary states of a machine, and the front-end's
/// answer to all three is the same: the key stays dark.
fn spawn_encoder(scratch: &std::path::Path) -> (Option<Client>, app::Encoders) {
    let candidates = encoder_candidates();

    let Some(binary) = candidates.iter().find(|path| path.is_file()) else {
        return (
            None,
            app::Encoders::Missing(candidates.iter().map(|path| path.display().to_string()).collect()),
        );
    };

    let mut encoder = match Client::spawn(binary, &[], scratch) {
        Ok(encoder) => encoder,
        Err(error) => return (None, app::Encoders::Unstartable(error.to_string())),
    };

    // Asked rather than assumed. The sidecar can be running perfectly well on a
    // machine with no ffmpeg on it, which is exactly what `encode.probe` is for
    // -- and is a different answer from every other one here.
    // Deserialised rather than indexed. `probe["found"]` is what this asked for
    // at first -- a field the sidecar has never had -- and indexing a JSON
    // object with a name it does not hold yields Null, which `as_bool()` turns
    // into `false`. A typo therefore read as "this machine has no ffmpeg", on a
    // machine with ffmpeg, and nothing anywhere could have said otherwise.
    //
    // A struct cannot do that: a missing field is an error, and the field is
    // named once instead of at every use.
    #[derive(serde::Deserialize)]
    struct Probe {
        available: bool,
    }

    let probe: Probe = match encoder.call("encode.probe", json!({})).and_then(|reply| {
        serde_json::from_value(reply).map_err(|error| core::client::CallError::Io(error.to_string()))
    }) {
        Ok(probe) => probe,
        Err(error) => return (None, app::Encoders::Unstartable(error.to_string())),
    };

    if !probe.available {
        return (Some(encoder), app::Encoders::NoFfmpeg);
    }

    // Asked once. What ffmpeg can encode to is ffmpeg's answer and does not
    // change while the program runs, and a round trip per keypress to redraw a
    // list is not worth the freshness -- the same bargain `prefs.languages`
    // strikes.
    #[derive(serde::Deserialize)]
    struct Listing {
        encoders: Vec<Reported>,
    }

    #[derive(serde::Deserialize)]
    struct Reported {
        name: String,
        #[serde(default)]
        description: String,
    }

    let listing: Listing = match encoder.call("encode.encoders", json!({})).and_then(|reply| {
        serde_json::from_value(reply).map_err(|error| core::client::CallError::Io(error.to_string()))
    }) {
        Ok(listing) => listing,
        Err(error) => return (None, app::Encoders::Unstartable(error.to_string())),
    };

    let listed = listing
        .encoders
        .into_iter()
        .map(|reported| app::Encoder { name: Some(reported.name), description: reported.description })
        .collect();

    (Some(encoder), app::Encoders::Ready(listed))
}

/// Where the encoder sidecar might be, best first.
///
/// It is a Rust crate of its own, so cargo puts it under `encode-rust/target`
/// and nowhere near the core -- which is a C++ binary sitting beside its own
/// sources. The first version of this looked for it beside the core, a path
/// nothing writes to, so the probe never ran, the encoder list stayed empty and
/// the key was dark on every row for the one reason that is not "you have no
/// ffmpeg".
fn encoder_candidates() -> Vec<PathBuf> {
    if let Ok(named) = std::env::var("MTX_ENCODE") {
        return vec![PathBuf::from(named)];
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf).unwrap_or_default();

    vec![
        // Release before debug: if both are built, the fast one is the one to
        // spend minutes of encoding in.
        root.join("encode-rust/target/release/mtx-encode"),
        root.join("encode-rust/target/debug/mtx-encode"),
        // Installed beside the core, which is where a packaged build would put
        // it. Last, because in this tree it is the one that does not exist.
        root.join("src/mkvtoolnix-core/mtx-encode"),
    ]
}

/// What the sidecar needs to encode one track: the file to read, the track
/// number as mkvmerge counts them, and where the result goes.
///
/// Beside the source, named after it. `.mka` because the result is one audio
/// track in a Matroska container, which is what the substitution then adds as
/// an ordinary file.
fn encode_job(state: &State, id: &str) -> Option<(String, u64, String)> {
    let track = state.tracks.iter().find(|track| track.id == id)?;
    let number = track.track_id()?;
    let file = state.files.iter().find(|file| Some(file.id.as_str()) == track.file.as_deref())?;

    let source = PathBuf::from(&file.file_name);
    let stem = source.file_stem()?.to_string_lossy().into_owned();
    let language = track.stream().map(|stream| stream.language().to_owned()).unwrap_or_default();
    let language = if language.is_empty() { "und".to_owned() } else { language };

    let output = source.with_file_name(format!("{stem}.{language}.{number}.mka"));

    Some((file.file_name.clone(), number, output.to_string_lossy().into_owned()))
}

fn default_core_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|root| root.join("src/mkvtoolnix-core/mkvtoolnix-core"))
        .unwrap_or_default()
}

fn parse_size(text: &str) -> (u16, u16) {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
        .unwrap_or((100, 24))
}

/// Asks the terminal to report keys without translating them.
///
/// Terminals that speak the newer keyboard protocol (kitty, foot, ghostty,
/// WezTerm, recent iTerm2) will then forward combinations they would otherwise
/// have acted on themselves, and will distinguish shift+alt+up from alt+up.
/// Terminals that do not simply ignore the request.
///
/// This is the only lever available: a key the terminal handles itself never
/// reaches us as bytes, so it cannot be captured after the fact -- it can only
/// be asked for in advance.
fn request_unambiguous_keys() -> bool {
    use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};

    // Ask for release events as well as disambiguation. Release events are what
    // would make "is this key currently held" answerable at all -- ordinary
    // terminal input is a stream of characters with no key-up, so a held
    // modifier simply does not exist to be read.
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;

    crossterm::execute!(std::io::stdout(), PushKeyboardEnhancementFlags(flags)).is_ok()
        && crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false)
}

fn release_unambiguous_keys() {
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::PopKeyboardEnhancementFlags);
}

/// Prints what the terminal actually delivers.
fn report_keys() -> Result<(), String> {
    use crossterm::event::{self, Event};

    // Reading keys needs a terminal. Piped or redirected, raw mode fails with
    // "Device not configured", which explains nothing to anyone who has not seen
    // it before.
    crossterm::terminal::enable_raw_mode()
        .map_err(|e| format!("--keys needs to run in a terminal, not a pipe ({e})"))?;

    let enhanced = request_unambiguous_keys();

    println!("terminal: TERM={} TERM_PROGRAM={}\r",
        std::env::var("TERM").unwrap_or_else(|_| "(unset)".into()),
        std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "(unset)".into()));
    println!(
        "enhanced keyboard protocol: {}\r",
        if enhanced {
            "YES — modifiers arrive intact, and key releases are reported"
        } else {
            "NO — modifiers may be stripped or mangled, and there are no key releases"
        }
    );
    println!("\r");
    println!("Press keys; each line shows what arrived. q to stop.\r");
    println!("Worth trying: up, alt+up, then hold d and press up.\r");
    println!("If 'Release' ever appears in the kind column, holding a key is detectable.\r");
    println!("\r");

    loop {
        if let Ok(Event::Key(key)) = event::read() {
            let modifiers = if key.modifiers.is_empty() {
                "none".to_owned()
            } else {
                format!("{:?}", key.modifiers).replace("KeyModifiers(", "").replace(')', "")
            };

            // The kind is the whole point of the probe: without Release events
            // there is no such thing as a held key.
            println!("  code {:<12?} modifiers {:<20} kind {:?}\r", key.code, modifiers, key.kind);

            if key.code == crossterm::event::KeyCode::Char('q') {
                break;
            }
        }
    }

    release_unambiguous_keys();
    crossterm::terminal::disable_raw_mode().map_err(|e| e.to_string())?;
    Ok(())
}

/// Takes over the terminal and runs until quit.
fn interactive(
    mut client: Client,
    // The encoder sidecar, when one could be started. `None` is a supported
    // answer: the key that would use it stays dark.
    mut encoder: Option<Client>,
    // What came of looking for it. Separate from the client because "there is
    // no client" has four different reasons and the user is owed the right one.
    encoders: app::Encoders,
    state: State,
    mode: theme::Mode,
    measure: bool,
    tags: layout::TagsTreatment,
) -> Result<(), String> {
    use crossterm::event::{self, Event};
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
    use ratatui::backend::CrosstermBackend;
    use ratatui::Terminal;

    use app::{Action, App};

    // Restore the terminal before printing anything, however we leave -- a panic
    // inside draw() while in raw mode otherwise leaves the shell unusable, and
    // that is the first thing anyone remembers about a TUI.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        previous_hook(info);
    }));

    enable_raw_mode()
        .map_err(|e| format!("this needs a terminal; try --once to render a single frame instead ({e})"))?;
    request_unambiguous_keys();
    let mut out = std::io::stdout();
    crossterm::execute!(out, EnterAlternateScreen).map_err(|e| e.to_string())?;
    // Reported as escape sequences on the same stream as the keys; there is no
    // pointer for an application to own, so this is the whole of "mouse
    // support". It costs the terminal's own click-drag selection, which is why
    // every terminal lets you hold shift to bypass an application that has asked
    // for the mouse -- and why asking for it is a choice rather than a default
    // in the first place.
    //
    // Failure is not fatal: over a connection that does not carry mouse
    // reporting the keyboard still works, and refusing to start would be a
    // strange way to say so.
    let _ = crossterm::execute!(out, EnableMouseCapture);

    let mut terminal = Terminal::new(CrosstermBackend::new(out)).map_err(|e| e.to_string())?;
    let keymap = keys::default_keymap();
    let mut application = App::new(state);
    // The one place the arrangement is chosen. The layout below is built from
    // the same value, so the list the cursor counts and the list on screen are
    // the same list -- which is the whole point of App::rows.
    application.tags = tags;

    application.learn_encoders(encoders);

    let mut pointer = mouse::Pointer::default();
    // One clock for everything that animates, so two spinners turn together.
    let started_at = std::time::Instant::now();

    // Started here rather than before the application exists, because the reply
    // says which files it began on and that list is what the spinners are drawn
    // from. Not waited for: the numbers arrive later, as notifications.
    if measure && !application.state.files.is_empty() {
        // The reply says which files it began on; the state says which are still
        // going, and that is what the screen is drawn from. Refetched rather
        // than remembered, so there is one answer to "is this being scanned".
        if client.call("merge.measure", json!({})).is_ok() {
            if let Ok(value) = client.call("merge.state", json!({})) {
                if let Ok(state) = serde_json::from_value(value) {
                    application.adopt(state);
                }
            }
        }
    }
    let base = Layout { tags, ..Layout::default() };
    // Detected once at startup. A terminal's background does not change while it
    // is running, and re-checking every frame would mean a query per redraw.
    let theme = mtx_tui::theme::Theme::of(mode);

    // How often an idle session re-asks whether its files are still the files it
    // identified. See the poll below.
    const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
    let mut watched_at = std::time::Instant::now();

    // Whether the drag in progress has already moved something. The first move
    // of a gesture starts an undo step and the rest join it; without this, the
    // first would join whatever edit happened to be on the stack before.
    let mut reordering = false;

    let outcome = loop {
        // Refitted every pass rather than once at startup: the narrow columns
        // are sized to the tracks on screen, and the tracks on screen change
        // when a file is added. One binding, so the renderer and the hit-testing
        // below cannot disagree about how wide anything is.
        let settings = base.fitted(&application.state);

        // The gesture is over the moment the button is: a keyboard reorder after
        // a drag is a new edit, not a continuation of it.
        reordering &= pointer.is_dragging();

        // A hint is live when *any* action it labels is: "reorder" should not
        // grey out at the top of the list, where up is impossible but down is
        // not.
        let hints: Vec<(&'static str, &'static str, bool)> = keys::hints(&keymap)
            .into_iter()
            .map(|(hint, actions)| {
                // Shadowed while a cell is taking text: on the language cell a
                // lower-case letter is a letter, so the bar must stop offering
                // "i" for the input pane at the moment "i" types an i. Wrong is
                // worse than missing.
                if application.cell_takes_text() && keys::shadowed_by_typing(&keymap, hint) {
                    return (hint, actions[0].label(), false);
                }

                let available = actions.iter().any(|action| application.is_available(*action));
                (hint, actions[0].label(), available)
            })
            .collect();

        // Scrolling depends on the terminal's current size, so it is settled
        // here, against the same split the renderer will use, rather than in the
        // action layer -- which is deliberately size-unaware.
        let panes = settings.split(terminal.size().map(|size| Rect::new(0, 0, size.width, size.height)).unwrap_or_default());
        let track_rows = ui::inner(&settings, panes.tracks).height.saturating_sub(settings.tracks_header.height()) as usize;
        let file_rows = panes
            .files
            // No header row: the files pane's captions live in its border.
            .map(|area| ui::inner(&settings, area).height as usize)
            .unwrap_or(0);
        let properties = panes.editor.map(|area| ui::inner(&settings, area));
        let properties_rows = properties.map(|area| area.height as usize).unwrap_or(0);

        // Measured before the view is built, because the extent decides the
        // offset and the offset is what the view carries. Same function the
        // renderer uses, so "how far can this scroll" and "what is on screen"
        // cannot disagree.
        let properties_lines = properties
            .map(|area| {
                ui::editor::lines_for(
                    &application.state,
                    &settings,
                    &theme,
                    application.current_track(),
                    application.selected().len(),
                    area.width,
                    false,
                )
                .lines
                .len()
            })
            .unwrap_or(0);

        application.set_viewport(track_rows, file_rows, properties_rows, properties_lines);

        // Which cells the arrows can stop on, which depends on which columns fit
        // -- so it is a layout fact and arrives the same way the row counts do.
        let table = ui::inner(&settings, panes.tracks);
        application.set_editable_columns(
            settings
                .columns_for(table.width)
                .into_iter()
                .filter(|(column, _)| column.is_editable())
                .map(|(column, _)| column)
                .collect(),
        );

        let view = ui::View {
            state: &application.state,
            layout: &settings,
            theme: &theme,
            focus: application.focus(),
            row_cursor: application.tracks.cursor(),
            file_cursor: application.files.cursor(),
            track_offset: application.tracks.offset(),
            file_offset: application.files.offset(),
            properties_offset: application.properties.scroll(),
            measuring: application.spinning(),
            mode: application.mode(),
            progress: application.progress,
        encoding: application.encoding,
            cell_takes_text: application.cell_takes_text(),
            dragging: pointer.is_dragging(),
            elapsed_ms: started_at.elapsed().as_millis(),
            cell: application.cell().map(|cell| cell.column()),
            selected: application.selected(),
            message: application.message.clone(),
            hints,
        };

        if let Err(error) = terminal.draw(|frame| ui::render(frame, &view)) {
            break Err(error.to_string());
        }

        // Polled rather than blocked on, because keystrokes are not the only
        // thing that changes the screen. A measurement finishing arrives as a
        // notification on the client's own thread, and a blocking read would
        // hold the old frame until the next key -- the numbers would appear
        // whenever you happened to press something, which reads as a bug.
        match event::poll(std::time::Duration::from_millis(120)) {
            Ok(false) => {
                // Nothing typed. Anything the core said in the meantime?
                drain_encoder(&mut encoder, &mut application);
                if drain_notifications(&mut client, &mut application) {
                    continue;
                }

                // And is the file still the file? The core answers that with
                // every state it builds -- it already stats each file for the
                // completeness check -- so noticing costs one request rather
                // than a watcher, a thread and a platform-specific API.
                //
                // A minute, because the only case this covers is a session
                // sitting idle: anything you actually do rebuilds the state on
                // the way past.
                if watched_at.elapsed() >= WATCH_EVERY {
                    watched_at = std::time::Instant::now();

                    if let Ok(value) = client.call("merge.state", json!({})) {
                        if let Ok(state) = serde_json::from_value(value) {
                            application.adopt(state);
                        }
                    }
                }

                continue;
            }
            Err(error) => break Err(error.to_string()),
            Ok(true) => {}
        }

        let event = match event::read() {
            Ok(event) => event,
            Err(error) => break Err(error.to_string()),
        };

        drain_encoder(&mut encoder, &mut application);
        drain_notifications(&mut client, &mut application);

        let actions: Vec<Action> = match event {
            Event::Key(key) => {
                // Some terminals report releases and repeats too; acting on a
                // release would double every keystroke.
                if key.kind != crossterm::event::KeyEventKind::Press {
                    continue;
                }

                // On the language cell a letter is a letter. That is the bargain
                // a cell you can type into makes -- i, t and p stop being pane
                // keys while the cursor is there -- and it is why the cell is
                // underlined and the hint bar says so.
                //
                // The arrows are not taken. A tag is two to five characters and
                // needs no caret, so they go on walking rows and cells, and
                // leaving the cell commits what was typed. That is what makes
                // "down, fi, down, ja" work.
                // A question owns the keyboard until it is answered. Two keys
                // rather than a cursor: there is nothing to navigate, and a
                // dialog you can get lost in is worse than one you cannot.
                if application.mode().confirming().is_some() {
                    use crossterm::event::KeyCode;

                    let answer = match key.code {
                        KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => Some(true),
                        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some(false),
                        _ => None,
                    };

                    if let Some(yes) = answer {
                        if let Some(request) = application.answer(yes) {
                            apply(&mut client, &mut encoder, &mut application, request, &mut reordering);
                        }
                    }

                    continue;
                }

                // The re-encode box owns the keyboard the same way a question
                // does, and for the same reason: it is a form over the panes,
                // and a key that reached the table underneath would act on a
                // row you cannot see.
                if application.encoding().is_some() {
                    use crossterm::event::KeyCode;

                    match key.code {
                        KeyCode::Up => { application.step_encode(false); }
                        KeyCode::Down => { application.step_encode(true); }
                        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => { application.cross_encode(); }
                        KeyCode::Backspace => { application.rub_bitrate(); }
                        KeyCode::Esc => application.stop_encoding(),
                        KeyCode::Enter => {
                            if let Some(request) = application.commit_encode() {
                                apply(&mut client, &mut encoder, &mut application, request, &mut reordering);
                            }
                        }
                        KeyCode::Char(character) => {
                            application.type_bitrate(character);
                        }
                        _ => {}
                    }

                    continue;
                }

                // A prompt owns the keyboard outright, arrows included: it is
                // free text, so the arrows are a caret. That is the mode the
                // language cell exists to avoid, and the reason a name does not
                // get the same treatment.
                if application.prompt().is_some() {
                    prompt_key(&mut client, &mut encoder, &mut application, key, &mut reordering);
                    continue;
                }

                if application.cell_takes_text() && language_key(&mut client, &mut encoder, &mut application, key, &mut reordering) {
                    continue;
                }

                keys::action_for(&keymap, key).into_iter().collect()
            }

            // The pointer's geometry is worked out against the same split and
            // the same column widths the renderer used, so a click cannot land
            // on a row the screen does not show there.
            Event::Mouse(mouse) => {
                let offsets = mouse::Offsets { tracks: application.tracks.offset(), files: application.files.offset() };
                let landed = mouse::hit(&settings, terminal.get_frame().area(), offsets, mouse.column, mouse.row);

                // Whether the row under the pointer can be picked up at all.
                // Read here rather than inside the pointer, which knows about
                // rows and columns and deliberately nothing about tracks.
                let movable = landed
                    .and_then(|landed| landed.row)
                    .and_then(|row| application.state.tracks.get(row))
                    .is_some_and(model::Track::has_a_place_in_the_order);

                pointer.actions(mouse.kind, landed, application.tracks.cursor(), movable)
            }

            _ => Vec::new(),
        };

        // A list, because one event can mean more than one action: clicking a
        // tick both moves the cursor there and toggles it, and a drag that
        // crosses three rows is three moves. Each is carried out in order and
        // each is checked for availability on its own, so a sequence cannot do
        // by accident what a single action would have been refused.
        for action in actions {
            if !application.is_available(action) {
                // Silently, because the hint bar already dims what is
                // unavailable. A banner for every arrow press at the end of a
                // list is noise about something the screen was already saying.
                continue;
            }

            let Some(request) = application.act(action) else { continue };

            apply(&mut client, &mut encoder, &mut application, request, &mut reordering);
        }

        if !application.running {
            break Ok(());
        }
    };

    release_unambiguous_keys();
    disable_raw_mode().map_err(|e| e.to_string())?;
    crossterm::execute!(terminal.backend_mut(), DisableMouseCapture, LeaveAlternateScreen).map_err(|e| e.to_string())?;
    client.shutdown();

    outcome
}
