//! mtx-tui — a terminal front-end for MKVToolNix.

mod cover_preview;

use mtx_tui::{app, core, keys, layout, model, mouse, preview, session, theme, ui, wire};
use session::{apply, describe, drain_encoder, drain_notifications, languages};

use std::path::{Path, PathBuf};

use clap::Parser;
use ratatui::layout::Rect;

use core::client::Client;
use layout::Layout;
use model::State;

#[derive(Parser)]
#[command(about = "A terminal front-end for MKVToolNix", version)]
struct Options {
    /// Media files to add.
    files: Vec<PathBuf>,

    /// Render a sample layout and exit, without touching the core.
    #[arg(long)]
    preview: bool,

    /// Try the cover art dialog interactively with sample attachments.
    #[arg(long, conflicts_with_all = ["preview", "keys", "once", "inspect", "theme_probe", "files"])]
    preview_cover: bool,

    /// Size to render for, as WIDTHxHEIGHT.
    #[arg(long, default_value = "100x24")]
    size: String,

    /// Path to the core binary. Defaults to the one built in this tree.
    #[arg(long)]
    core: Option<PathBuf>,

    /// Print every key press with its modifiers and exit on q.
    #[arg(long)]
    keys: bool,

    /// Render one frame and exit instead of taking over the terminal.
    #[arg(long)]
    once: bool,

    /// Pin the theme (dark, light, or plain) instead of detecting it automatically.
    #[arg(long, value_enum)]
    theme: Option<theme::Mode>,

    /// Print which theme was chosen and what decided it, then exit.
    #[arg(long)]
    theme_probe: bool,

    /// Which track the cursor is on, for --once.
    #[arg(long, default_value_t = 0)]
    cursor: usize,

    /// Do not measure per-track sizes in the background.
    #[arg(long)]
    no_measure: bool,

    /// Print the table and then every track's details in full, and exit.
    #[arg(long)]
    inspect: bool,

    /// Isolate settings and identification cache in a disposable per-run directory.
    #[arg(long)]
    isolated: bool,
}

fn main() -> std::process::ExitCode {
    let options = Options::parse();
    let (width, height) = parse_size(&options.size);

    if options.preview {
        println!(
            "{}",
            preview::render_to_text(&preview::sample_state(), &Layout::default(), width, height)
        );
        return std::process::ExitCode::SUCCESS;
    }

    if options.theme_probe {
        let (reason, mode) = selected_theme(options.theme);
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

    let result = if options.preview_cover {
        cover_preview::run(theme::Theme::of(selected_theme(options.theme).1)).map(|()| None)
    } else {
        run(&options, width, height)
    };
    match result {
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

/// Per-run scratch directory removed on drop (distinct from `paths::viewing`, which outlives the process).
struct Scratch(PathBuf);

impl Scratch {
    fn made() -> Result<Self, String> {
        let path = mtx_tui::paths::create_private_temp_dir("mtx-tui")
            .map_err(|error| format!("{error}"))?;

        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Environment overrides for `mkvtoolnix-core`.
///
/// Normal interactive sessions inherit the user's real MKVToolNix preferences,
/// identification cache, and any explicit `MKVTOOLNIX_GUI_*` / `MTXCORE_TEST_MODE`
/// environment variables. `--isolated`, `--once`, and `--inspect` isolate settings
/// and cache inside the disposable per-run scratch directory.
fn core_env(isolated: bool, scratch: &Path) -> Vec<(&'static str, String)> {
    if !isolated {
        return Vec::new();
    }

    let config = scratch.join("prefs.ini");
    vec![
        ("MTXCORE_TEST_MODE", "1".to_owned()),
        (
            "MKVTOOLNIX_GUI_STATE_DIR",
            scratch.to_string_lossy().into_owned(),
        ),
        (
            "MKVTOOLNIX_GUI_CONFIG_FILE",
            config.to_string_lossy().into_owned(),
        ),
    ]
}

fn run(options: &Options, width: u16, height: u16) -> Result<Option<String>, String> {
    let is_interactive = !options.inspect && !options.once;
    let mode = if is_interactive {
        selected_theme(options.theme).1
    } else {
        selected_theme_offline(options.theme).1
    };

    let binary = options.core.clone().unwrap_or_else(default_core_path);

    if !binary.is_file() {
        return Err(format!(
            "{} does not exist (rake apps:core)",
            binary.display()
        ));
    }
    let binary = binary
        .canonicalize()
        .map_err(|error| format!("could not resolve {}: {error}", binary.display()))?;

    let workspace = Scratch::made()?;
    let scratch = workspace.path();

    let owned_env = core_env(options.isolated || !is_interactive, scratch);
    let env: Vec<(&str, &str)> = owned_env
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();

    let mut client = Client::spawn(&binary, &env, scratch).map_err(|e| e.to_string())?;

    // Verify protocol version and mkvmerge availability upfront.
    let greeting = client
        .ask_with_timeout(
            wire::Hello {
                check_mkvmerge: true,
            },
            std::time::Duration::from_secs(5),
        )
        .map_err(|e| describe(&client, e))?;
    greeting.check_core()?;
    let supports_cover_art = greeting.capabilities.iter().any(|name| name == "coverArt");

    let (state, opening_directory): (State, Option<String>) = if options.files.is_empty() {
        let state = client
            .ask(wire::WholeState {})
            .map_err(|e| describe(&client, e))?;
        (state, None)
    } else {
        let paths: Vec<String> = options
            .files
            .iter()
            .map(|p| {
                p.canonicalize()
                    .unwrap_or_else(|_| p.clone())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();

        // Use `merge.new` so initial CLI files establish the baseline without entering the undo stack.
        let opening_directory = initial_opening_directory(&paths);
        let state = client
            .ask(wire::NewConfig { paths })
            .map_err(|e| describe(&client, e))?;
        (state, opening_directory)
    };

    let diagnostic_layout = Layout::default();
    let track = options.cursor.min(state.tracks.len().saturating_sub(1));

    if options.inspect {
        let text = preview::inspect(&state, &diagnostic_layout, width, mode);
        client.shutdown();
        return Ok(Some(text));
    }

    if options.once {
        let row = preview::row_for_track(&state, track).unwrap_or(0);
        let frame = preview::render_state(&state, &diagnostic_layout, width, height, row);
        client.shutdown();
        return Ok(Some(frame));
    }

    // Best-effort sidecar start; machines without an encoder keep `e` dimmed/informative.
    let (encoder, encoders) = mtx_tui::encoder::start(scratch);

    let outcome = interactive(
        client,
        encoder,
        encoders,
        state,
        opening_directory,
        mode,
        !options.no_measure,
        scratch,
        supports_cover_art,
    );
    outcome.map(|()| None)
}

/// Initial directory for the Open dialog when starting from command-line files.
fn initial_opening_directory(paths: &[String]) -> Option<String> {
    paths.last().and_then(|path| {
        let parent = Path::new(path).parent()?;
        let parent = parent.display().to_string();
        Some(match parent.as_str() {
            "" | "." => "./".to_owned(),
            "/" => "/".to_owned(),
            _ => format!("{parent}/"),
        })
    })
}

/// Resolves `--theme` or probes the terminal background.
fn selected_theme(chosen: Option<theme::Mode>) -> (&'static str, theme::Mode) {
    chosen.map_or_else(theme::detected, |mode| ("--theme", mode))
}

/// Resolves `--theme` or uses the offline environment fallback without probing `/dev/tty`.
fn selected_theme_offline(chosen: Option<theme::Mode>) -> (&'static str, theme::Mode) {
    chosen.map_or_else(theme::detected_offline, |mode| ("--theme", mode))
}

/// Handles a keystroke on the language cell, querying the core when the search narrows or widens.
fn language_key(
    client: &mut Client,
    encoder: &mut Option<Client>,
    application: &mut app::App,
    key: crossterm::event::KeyEvent,
    reordering: &mut Option<wire::MoveCheckpoint>,
) -> bool {
    use app::{Intent, Next};

    let intent = Intent::of(key, application.typing().is_some());

    let (store, spent) = match application.follow(intent) {
        Next::Ask(query) => {
            match languages(client, &query) {
                Some(matches) if !matches.is_empty() => {
                    application.type_into_cell(query, matches);
                }
                _ => {}
            }

            (None, true)
        }

        Next::Spent(store) => (store, true),
        Next::PassedOn(store) => (store, false),
    };

    if let Some(request) = store {
        apply(client, encoder, application, request, reordering);
    }

    spent
}

fn default_core_path() -> PathBuf {
    let exe = std::env::current_exe().ok();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    core_path_for(exe.as_deref(), root)
}

fn core_path_for(exe: Option<&Path>, manifest_root: Option<&Path>) -> PathBuf {
    if let Some(sibling) = exe
        .and_then(|path| path.canonicalize().ok().or_else(|| Some(path.to_path_buf())))
        .and_then(|path| path.parent().map(|dir| dir.join("mkvtoolnix-core")))
        .filter(|path| path.is_file())
    {
        return sibling;
    }

    manifest_root
        .map(|root| root.join("src/mkvtoolnix-core/mkvtoolnix-core"))
        .unwrap_or_default()
}

fn parse_size(text: &str) -> (u16, u16) {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
        .unwrap_or((100, 24))
}

/// Requests the Kitty keyboard enhancement protocol for unambiguous modifiers and release events.
fn request_unambiguous_keys() -> bool {
    use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};

    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;

    crossterm::execute!(std::io::stdout(), PushKeyboardEnhancementFlags(flags)).is_ok()
        && crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false)
}

fn release_unambiguous_keys() {
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::PopKeyboardEnhancementFlags
    );
}

/// Extracts an attachment via the core and hands it to the system desktop viewer.
fn hand_to_the_desktop(
    client: &mut Client,
    application: &mut app::App,
    request: mtx_tui::command::Request,
) -> Option<mtx_tui::command::Request> {
    let mtx_tui::command::Request::View { track } = request else {
        return Some(request);
    };

    let into = mtx_tui::paths::viewing();

    application.message = Some(match mtx_tui::session::view(client, track, &into) {
        Ok(viewable) => match mtx_tui::viewer::show(std::path::Path::new(&viewable.path)) {
            Ok(()) => format!(
                "opened {} \u{2014} {}",
                crate::model::human_bytes(viewable.bytes),
                viewable.kind
            ),
            Err(error) => error,
        },
        Err(error) => error,
    });

    None
}

/// Runs `$EDITOR` for externalised row, column, chapters, or tags requests.
fn externalise<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    client: &mut Client,
    scratch: &Path,
    application: &mut app::App,
    request: mtx_tui::command::Request,
) -> Option<mtx_tui::command::Request> {
    use mtx_tui::command::{Request, Target};
    use mtx_tui::document;

    let Request::Externalise(target) = request else {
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
            // Use a fresh subdirectory per edit so cancelling a second edit never clobbers an active replacement file.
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
                None => match mtx_tui::session::edit_tags(client, row.clone(), &into) {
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

            let tracks: Vec<mtx_tui::model::Track> = application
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
    let saved = mtx_tui::editor::edit_in_place(path);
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
    let saved = mtx_tui::editor::open(scratch, name, text);
    terminal.clear().ok();

    match saved {
        Ok(saved) => saved,
        Err(error) => {
            application.message = Some(error);
            None
        }
    }
}

/// Builds status-bar hints from `keymap` and tracks how long each has been available in `since`.
fn bar_hints(
    application: &app::App,
    keymap: &[keys::Binding],
    since: &mut std::collections::HashMap<&'static str, u128>,
    now: u128,
) -> Vec<ui::Hint> {
    keys::hints(keymap)
        .into_iter()
        .map(|(hint, actions)| {
            let (label, available) = hint_state(application, keymap, hint, &actions);

            let scope = actions
                .first()
                .map(|action| action.scope())
                .unwrap_or(app::Scope::Global);
            let rank = actions
                .first()
                .map(|action| action.rank())
                .unwrap_or(app::Rank::Working);

            let age_ms = match available {
                true => now.saturating_sub(*since.entry(hint).or_insert(now)),
                false => {
                    since.remove(hint);
                    0
                }
            };

            ui::Hint {
                key: hint,
                label,
                available,
                age_ms,
                scope,
                rank,
                action: (actions.len() == 1).then(|| actions[0]),
            }
        })
        .collect()
}

/// Resolves the label and availability of a status-bar hint in the current keyboard mode.
fn hint_state(
    application: &app::App,
    keymap: &[keys::Binding],
    hint: &'static str,
    actions: &[app::Action],
) -> (&'static str, bool) {
    use app::{Action, Direction};

    let label = actions[0].label();

    if application.mode().owns_the_keyboard() {
        return (label, false);
    }

    if application.cell_takes_text() && keys::shadowed_by_typing(keymap, hint) {
        return (label, false);
    }

    if let Some(&action) = actions.first().filter(|_| actions.len() == 1) {
        let (label, available) = application.reads_as(action);

        if label != action.label() {
            return (label, available);
        }
    }

    if application.cell_takes_text() && actions.contains(&Action::Edit) {
        return (
            if application.typing().is_some() {
                "choose"
            } else {
                label
            },
            true,
        );
    }

    if let Some(field) = application.typing() {
        if actions
            .iter()
            .any(|action| matches!(action, Action::MoveCursor(_)))
        {
            let available = actions.iter().any(|action| match action {
                Action::MoveCursor(Direction::Up) => field.at() > 0,
                Action::MoveCursor(Direction::Down) => field.at() + 1 < field.matches().len(),
                _ => false,
            });
            return ("choose", available);
        }

        if actions.contains(&Action::ClearCell) {
            return (label, true);
        }
    }

    (
        label,
        actions
            .iter()
            .any(|action| application.is_available(*action)),
    )
}

/// Prints raw key events as delivered by the terminal (`--keys`).
fn report_keys() -> Result<(), String> {
    use crossterm::event::{self, Event};

    crossterm::terminal::enable_raw_mode()
        .map_err(|e| format!("--keys needs to run in a terminal, not a pipe ({e})"))?;

    let enhanced = request_unambiguous_keys();

    println!(
        "terminal: TERM={} TERM_PROGRAM={}\r",
        std::env::var("TERM").unwrap_or_else(|_| "(unset)".into()),
        std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "(unset)".into())
    );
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
                format!("{:?}", key.modifiers)
                    .replace("KeyModifiers(", "")
                    .replace(')', "")
            };

            println!(
                "  code {:<12?} modifiers {:<20} kind {:?}\r",
                key.code, modifiers, key.kind
            );

            if key.code == crossterm::event::KeyCode::Char('q') {
                break;
            }
        }
    }

    release_unambiguous_keys();
    crossterm::terminal::disable_raw_mode().map_err(|e| e.to_string())?;
    Ok(())
}

/// Dispatches interactive actions through external editors, desktop viewers, and state updates,
/// settling any open surface afterward.
fn dispatch_actions<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    client: &mut Client,
    encoder: &mut Option<Client>,
    scratch: &Path,
    application: &mut app::App,
    reordering: &mut Option<wire::MoveCheckpoint>,
    actions: impl IntoIterator<Item = app::Action>,
) {
    for action in actions {
        if !application.is_available(action) {
            continue;
        }

        let Some(request) = application.act(action) else {
            continue;
        };

        let Some(request) = externalise(
            terminal,
            client,
            scratch,
            application,
            request,
        ) else {
            continue;
        };

        let Some(request) = hand_to_the_desktop(client, application, request) else {
            continue;
        };

        apply(
            client,
            encoder,
            application,
            request,
            reordering,
        );
    }

    if let Some(request) = application.settle_the_surface() {
        apply(
            client,
            encoder,
            application,
            request,
            reordering,
        );
    }
}

/// Takes over the terminal and runs the interactive event loop until quit.
#[allow(clippy::too_many_arguments)]
fn interactive(
    mut client: Client,
    mut encoder: Option<Client>,
    encoders: app::Encoders,
    state: State,
    opening_directory: Option<String>,
    mode: theme::Mode,
    measure: bool,
    scratch: &Path,
    supports_cover_art: bool,
) -> Result<(), String> {
    use crossterm::event::{self, Event};
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    use crossterm::terminal::{
        disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
    };
    use ratatui::backend::CrosstermBackend;
    use ratatui::Terminal;

    use app::{Action, App};

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_unambiguous_keys();
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        previous_hook(info);
    }));

    enable_raw_mode().map_err(|e| {
        format!("this needs a terminal; try --once to render a single frame instead ({e})")
    })?;
    request_unambiguous_keys();
    let mut out = std::io::stdout();
    if let Err(error) = crossterm::execute!(out, EnterAlternateScreen) {
        release_unambiguous_keys();
        let _ = disable_raw_mode();
        return Err(error.to_string());
    }
    let _ = crossterm::execute!(out, EnableMouseCapture);

    let mut terminal = match Terminal::new(CrosstermBackend::new(out)) {
        Ok(terminal) => terminal,
        Err(error) => {
            release_unambiguous_keys();
            let _ = disable_raw_mode();
            let mut out = std::io::stdout();
            let _ = crossterm::execute!(out, DisableMouseCapture, LeaveAlternateScreen);
            return Err(error.to_string());
        }
    };
    let keymap = keys::default_keymap();
    let mut application = App::starting_from(state, opening_directory);

    application.learn_cover_art(supports_cover_art);
    application.learn_encoders(encoders);
    application.knows_media(session::media_extensions(&mut client));
    application.learn_schema(
        client
            .ask(wire::TrackSchema {})
            .map(|schema| schema.properties)
            .unwrap_or_default(),
    );
    application.learn_desktop(mtx_tui::viewer::desktop());

    let mut pointer = mouse::Pointer::default();
    let mut drawn = ui::Drawn::default();
    let started_at = std::time::Instant::now();
    let mut hint_since: std::collections::HashMap<&'static str, u128> =
        std::collections::HashMap::new();

    application.measuring(measure);
    if !application.state.files.is_empty() {
        session::measure(&mut client, &mut application);
    }
    let base = Layout::default();
    let theme = mtx_tui::theme::Theme::of(mode);

    const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
    let mut watched_at = std::time::Instant::now();
    let mut reordering = None;

    let outcome = loop {
        let base = crate::layout::Layout {
            log_height: match application.log() {
                app::Log::Hidden | app::Log::Line => 0,
                app::Log::Viewer { .. } => 12,
            },
            ..base.clone()
        };
        let settings = base.fitted(&application.state);

        if !pointer.is_dragging() {
            reordering = None;
        }

        let panes = settings.split(
            terminal
                .size()
                .map(|size| Rect::new(0, 0, size.width, size.height))
                .unwrap_or_default(),
        );
        let track_rows = ui::inner(&settings, panes.tracks)
            .height
            .saturating_sub(settings.tracks_header.height()) as usize;
        let file_rows = panes
            .files
            .map(|area| ui::inner(&settings, area).height as usize)
            .unwrap_or(0);
        let properties = panes.editor.map(|area| ui::inner(&settings, area));
        let properties_rows = properties.map(|area| area.height as usize).unwrap_or(0);

        let properties_body = properties.map(|area| {
            ui::editor::lines_for(
                &application.state,
                application.schema(),
                &settings,
                &theme,
                application.current_track(),
                application.selected().len(),
                area.width,
                false,
            )
        });
        let properties_lines = properties_body
            .as_ref()
            .map(|body| body.lines.len())
            .unwrap_or(0);

        application.set_viewport(track_rows, file_rows, properties_rows, properties_lines);
        let mut property_lines = vec![None; properties_lines];
        if let Some(body) = properties_body {
            for (line, property) in body.properties {
                property_lines[line] = Some(property);
            }
        }
        application.set_property_lines(property_lines);

        let table = ui::inner(&settings, panes.tracks);
        application.set_editable_columns(
            settings
                .columns_for(table.width)
                .into_iter()
                .filter(|(column, _)| column.is_editable())
                .map(|(column, _)| column)
                .collect(),
        );

        let hints = bar_hints(
            &application,
            &keymap,
            &mut hint_since,
            started_at.elapsed().as_millis(),
        );

        let dragging = pointer.drag_request().map(|(pane, edge)| match edge {
            None => ui::DragFeedback::Held(pane),
            Some(direction) if application.is_available(app::Action::Reorder(direction)) => {
                ui::DragFeedback::Scrolling(pane, direction)
            }
            Some(direction) => ui::DragFeedback::Blocked(pane, direction),
        });

        let view = ui::View {
            messages: application.messages(),
            now_ms: app::Message::now(),
            state: &application.state,
            facts: application.facts(),
            schema: application.schema(),
            layout: &settings,
            theme: &theme,
            focus: application.focus(),
            row_cursor: application.tracks.cursor(),
            file_cursor: application.files.cursor(),
            track_offset: application.tracks.offset(),
            file_offset: application.files.offset(),
            properties_offset: application.properties.scroll(),
            properties_cursor: application.property_cursor(),
            measuring: application.spinning(),
            mode: application.mode(),
            progress: application.progress,
            encoding: application.encoding,
            mux_pace: application.mux_pace,
            cell_takes_text: application.cell_takes_text(),
            dragging,
            elapsed_ms: started_at.elapsed().as_millis(),
            cell: application.cell().map(|cell| cell.column()),
            selected: application.selected(),
            source_file: application.source_file(),
            message: application.message.clone(),
            log: application.log(),
            hints,
        };

        if let Err(error) = terminal.draw(|frame| drawn = ui::render(frame, &view)) {
            break Err(error.to_string());
        }

        if let Some(page) = drawn.help {
            application.set_help_viewport(page.rows, page.max_scroll);
        }

        if application.mode().owns_the_keyboard() {
            pointer.reset();
        }

        match event::poll(std::time::Duration::from_millis(120)) {
            Ok(false) => {
                drain_encoder(&mut client, &mut encoder, &mut application);
                if drain_notifications(&mut client, &mut application) {
                    continue;
                }

                if !application.mode().owns_the_keyboard()
                    && let Some(action) = pointer.autoscroll()
                    && application.is_available(action)
                    && let Some(request) = application.act(action)
                {
                    apply(
                        &mut client,
                        &mut encoder,
                        &mut application,
                        request,
                        &mut reordering,
                    );
                }

                if watched_at.elapsed() >= WATCH_EVERY {
                    watched_at = std::time::Instant::now();

                    match client.ask(wire::WholeState {}) {
                        Ok(state) => application.adopt(state),
                        Err(error) => application.message = Some(error.to_string()),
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

        drain_encoder(&mut client, &mut encoder, &mut application);
        drain_notifications(&mut client, &mut application);

        let actions: Vec<Action> = match event {
            Event::Key(key) => {
                if key.kind == crossterm::event::KeyEventKind::Release {
                    continue;
                }

                if application.mode().owns_the_keyboard() {
                    if let Some(request) = application.key_in_modal(key.code, key.modifiers) {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }
                    continue;
                }

                if application.cell_takes_text()
                    && language_key(
                        &mut client,
                        &mut encoder,
                        &mut application,
                        key,
                        &mut reordering,
                    )
                {
                    continue;
                }

                if let Some(page) = drawn.log.filter(|_| key.modifiers.is_empty()) {
                    use app::Direction;
                    use crossterm::event::KeyCode;

                    let scroll = match key.code {
                        KeyCode::PageUp => Some((Direction::Up, page.older_rows)),
                        KeyCode::PageDown => Some((Direction::Down, page.rows)),
                        KeyCode::End => Some((Direction::Down, usize::MAX)),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        application.scroll_log(direction, page.through, rows);
                        continue;
                    }
                }

                keys::action_for(&keymap, key).into_iter().collect()
            }

            Event::Mouse(mouse) => {
                let area = terminal.get_frame().area();

                if application.mode().owns_the_keyboard() {
                    pointer.reset();
                }

                if application.mode().helping().is_some() {
                    use crossterm::event::{MouseButton, MouseEventKind};
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            application.scroll_help(app::Direction::Down, 3);
                        }
                        MouseEventKind::ScrollUp => {
                            application.scroll_help(app::Direction::Up, 3);
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            let inside = drawn.help.is_some_and(|page| {
                                mouse.column >= page.area.x
                                    && mouse.column < page.area.x + page.area.width
                                    && mouse.row >= page.area.y
                                    && mouse.row < page.area.y + page.area.height
                            });
                            if !inside {
                                application.close_help();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if let Some(question) = application
                    .mode()
                    .confirming()
                    .map(|c| c.question().to_owned())
                {
                    use crossterm::event::{MouseButton, MouseEventKind};
                    if let (MouseEventKind::Down(MouseButton::Left), Some(Some(answer))) = (
                        mouse.kind,
                        ui::confirm::hit(area, &question, mouse.column, mouse.row),
                    ) && let Some(request) = application.answer(answer)
                    {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }

                    continue;
                }

                if let Some(field) = application.mode().opening() {
                    let landed = ui::open::hit(
                        area,
                        field,
                        &application.state,
                        mouse.column,
                        mouse.row,
                    );

                    use crossterm::event::{MouseButton, MouseEventKind};

                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            application.point_in_opening(entry);
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            application.step_opening(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            application.step_opening(false);
                        }
                        _ => {}
                    }

                    continue;
                }

                if let Some(field) = application.mode().saving() {
                    let landed = ui::save::hit(area, field, mouse.column, mouse.row);

                    use crossterm::event::{MouseButton, MouseEventKind};
                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            let action = entry >= field.save_at();
                            application.point_in_saving(entry);
                            if action
                                && let Some(request) = application.key_in_saving(
                                    crossterm::event::KeyCode::Enter,
                                    crossterm::event::KeyModifiers::NONE,
                                )
                            {
                                apply(
                                    &mut client,
                                    &mut encoder,
                                    &mut application,
                                    request,
                                    &mut reordering,
                                );
                            }
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            application.step_saving(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            application.step_saving(false);
                        }
                        _ => {}
                    }

                    continue;
                }

                if application.mode().encoding().is_some() {
                    use crossterm::event::MouseEventKind;
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            application.step_encode(true);
                        }
                        MouseEventKind::ScrollUp => {
                            application.step_encode(false);
                        }
                        _ => {}
                    }
                    continue;
                }

                if application.mode().owns_the_keyboard() {
                    continue;
                }

                if let Some(page) = drawn
                    .log
                    .filter(|page| page.area.contains((mouse.column, mouse.row).into()))
                {
                    use app::Direction;
                    use crossterm::event::MouseEventKind;

                    let scroll = match mouse.kind {
                        MouseEventKind::ScrollUp => Some((Direction::Up, page.older_rows.min(3))),
                        MouseEventKind::ScrollDown => Some((Direction::Down, page.rows.min(3))),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        application.scroll_log(direction, page.through, rows);
                        continue;
                    }
                }

                let holding = pointer.on_the_bar();
                let dragged = pointer.on_a_bar(mouse.kind, &drawn.bars, mouse.column, mouse.row);

                if holding || !dragged.is_empty() {
                    for action in dragged {
                        if application.is_available(action) {
                            application.act(action);
                        }
                    }

                    continue;
                }

                if let event::MouseEventKind::Down(event::MouseButton::Left) = mouse.kind
                    && let Some(spot) = drawn
                        .hints
                        .iter()
                        .find(|spot| spot.holds(mouse.column, mouse.row))
                {
                    vec![spot.action]
                } else {
                    let offsets = mouse::Offsets {
                        tracks: application.tracks.offset(),
                        files: application.files.offset(),
                        properties: application.properties.scroll(),
                    };
                    let landed = mouse::hit(&settings, area, offsets, mouse.column, mouse.row);
                    let over = landed.and_then(|landed| landed.row.map(|row| (landed.pane, row)));

                    let (cursor, target, movable) = match over {
                        Some((app::Pane::Tracks, row)) => (
                            application.tracks.cursor(),
                            Some(row),
                            application
                                .track_at_row(row)
                                .is_some_and(model::Track::has_a_place_in_the_order),
                        ),
                        Some((app::Pane::Files, row)) => (
                            application
                                .band_position(application.files.cursor())
                                .unwrap_or(0),
                            application.band_position(row),
                            row < application.state.files.len(),
                        ),
                        _ => (0, None, false),
                    };

                    let sticky_tags =
                        app::tags_captions_stuck(&application.rows(), application.tracks.offset());
                    let covered = application.mode().covers_the_panes();

                    let edge = landed.and_then(|landed| match landed.pane {
                        app::Pane::Tracks => mouse::drag_edge(
                            landed.pane,
                            landed.edge,
                            application.tracks.offset(),
                            track_rows,
                            application.rows().len(),
                        ),
                        app::Pane::Files => mouse::drag_edge(
                            landed.pane,
                            landed.edge,
                            application.files.offset(),
                            file_rows,
                            application.state.files.len(),
                        ),
                        app::Pane::Properties => None,
                    });

                    let actions = pointer.actions(
                        mouse.kind,
                        landed,
                        mouse::Under {
                            cursor,
                            target,
                            movable,
                            sticky_tags,
                            covered,
                        },
                    );
                    pointer.dragged_to(
                        if matches!(
                            mouse.kind,
                            crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
                        ) {
                            edge
                        } else {
                            None
                        },
                    );
                    actions
                }
            }

            Event::Resize(..) => {
                application.scroll_log(app::Direction::Down, 0, usize::MAX);
                Vec::new()
            }

            _ => Vec::new(),
        };

        dispatch_actions(
            &mut terminal,
            &mut client,
            &mut encoder,
            scratch,
            &mut application,
            &mut reordering,
            actions,
        );

        if !application.running {
            break Ok(());
        }
    };

    release_unambiguous_keys();
    let cleanup = disable_raw_mode().map_err(|e| e.to_string()).and_then(|_| {
        crossterm::execute!(
            terminal.backend_mut(),
            DisableMouseCapture,
            LeaveAlternateScreen
        )
        .map_err(|e| e.to_string())
    });

    if let Some(encoder) = encoder.as_mut() {
        encoder.shutdown();
    }
    client.shutdown();

    outcome.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_opening_remembers_its_last_files_directory() {
        assert_eq!(
            initial_opening_directory(
                &["/one/First.mkv".to_owned(), "/two/Second.mkv".to_owned(),]
            ),
            Some("/two/".to_owned())
        );
        assert_eq!(initial_opening_directory(&[]), None);
    }

    #[test]
    fn the_scratch_directory_goes_however_the_run_ends() {
        let path = {
            let scratch = Scratch::made().expect("a scratch directory");
            let path = scratch.path().to_path_buf();

            assert!(path.is_dir(), "the directory was not made");
            std::fs::write(path.join("something"), b"x").expect("a file in it");

            path
        };

        assert!(
            !path.exists(),
            "the directory outlived the guard: {}",
            path.display()
        );
    }

    #[test]
    fn the_probe_reports_the_cli_override() {
        let options = Options::try_parse_from(["mtx-tui", "--theme", "light", "--theme-probe"])
            .expect("valid theme options");

        assert_eq!(
            selected_theme(options.theme),
            ("--theme", theme::Mode::Light)
        );
    }

    #[test]
    fn an_unknown_cli_theme_is_an_error() {
        assert!(Options::try_parse_from(["mtx-tui", "--theme", "sepia"]).is_err());
    }

    #[test]
    fn the_focus_hint_answers_for_tab_and_names_the_letters() {
        let application = app::App::new(
            serde_json::from_str(r#"{"files":[],"tracks":[{"id":"t0","type":"video"}]}"#)
                .expect("a state"),
        );
        let keymap = keys::default_keymap();
        let (hint, actions) = keys::hints(&keymap)
            .into_iter()
            .find(|(hint, _)| *hint == "f/t/p/d")
            .expect("the focus hint");

        assert!(
            !application.is_available(app::Action::Focus(app::Pane::Files)),
            "there are no files to go to"
        );
        assert!(application.is_available(app::Action::Focus(app::Pane::Properties)));

        let lit = application.is_available(app::Action::CyclePane(app::Direction::Down))
            || application.is_available(app::Action::CyclePane(app::Direction::Up));
        assert_eq!(
            hint_state(&application, &keymap, hint, &actions),
            ("focus", lit),
            "the entry answers for tab"
        );
    }

    #[test]
    fn append_is_contextual_to_the_files_pane() {
        let mut application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let append = |application: &app::App| {
            bar_hints(
                application,
                &keymap,
                &mut std::collections::HashMap::new(),
                0,
            )
            .into_iter()
            .find(|hint| hint.action == Some(app::Action::Append))
            .expect("the append hint")
        };

        let hint = append(&application);
        assert_eq!(hint.scope, app::Scope::Contextual);
        assert!(
            !hint.available,
            "append was offered while the tracks pane had focus"
        );

        application.act(app::Action::Focus(app::Pane::Files));
        assert!(
            append(&application).available,
            "append disappeared from the files pane"
        );

        application.act(app::Action::Focus(app::Pane::Properties));
        assert!(
            !append(&application).available,
            "append was offered while the properties pane had focus"
        );
    }

    #[test]
    fn a_hint_that_comes_back_arrives_again() {
        let application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let mut since = std::collections::HashMap::new();

        let age_of = |hints: &[ui::Hint], key: &str| {
            hints
                .iter()
                .find(|hint| hint.key == key)
                .map(|hint| (hint.available, hint.age_ms))
        };

        let hints = bar_hints(&application, &keymap, &mut since, 1_000);
        assert_eq!(age_of(&hints, "q"), Some((true, 0)));

        let hints = bar_hints(&application, &keymap, &mut since, 1_250);
        assert_eq!(age_of(&hints, "q"), Some((true, 250)));

        let empty = app::App::new(
            serde_json::from_str(r#"{"global":{},"files":[],"tracks":[]}"#).expect("a state"),
        );
        let hints = bar_hints(&empty, &keymap, &mut since, 9_000);
        assert_eq!(age_of(&hints, "s"), Some((false, 0)));

        let hints = bar_hints(&application, &keymap, &mut since, 9_100);
        assert_eq!(age_of(&hints, "s"), Some((true, 0)));
    }

    #[test]
    fn a_hint_that_names_a_pair_still_carries_its_rank() {
        let application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let hints = bar_hints(
            &application,
            &keymap,
            &mut std::collections::HashMap::new(),
            0,
        );

        for (key, actions) in keys::hints(&keymap) {
            let hint = hints
                .iter()
                .find(|hint| hint.key == key)
                .expect("every hint is built");

            assert_eq!(
                hint.rank,
                actions[0].rank(),
                "{key} does not carry the rank of {:?}",
                actions[0]
            );
        }

        let named = |wanted| {
            hints
                .iter()
                .find(|hint| hint.key == wanted)
                .expect("a named hint")
        };

        for pair in ["arrows", "f/t/p/d"] {
            assert!(
                named(pair).action.is_none(),
                "{pair} names one action, so it is not the case this is about"
            );
            assert_eq!(
                named(pair).rank,
                app::Rank::Spellable,
                "{pair} outranks the keys that act on a row"
            );
        }
    }

    #[test]
    fn a_key_that_means_something_else_here_is_labelled_by_what_it_would_do() {
        use app::Action;

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true},
                              {"id":"t1","type":"tags","file":"f0","for":"t0","copy":true}]}"#,
            )
            .expect("a state"),
        );
        application.set_viewport(10, 10, 10, 10);
        let keymap = keys::default_keymap();
        let hints = keys::hints(&keymap);
        let named = |wanted| {
            hints
                .iter()
                .find(|(hint, _)| *hint == wanted)
                .expect("a named hint")
        };

        application.act(Action::Focus(app::Pane::Files));
        assert_eq!(
            application.delegation_of(Action::ClearCell),
            Some(Action::CloseFile),
            "the fixture does not delegate, so this proves nothing"
        );

        let (clear, clearing) = named("ctrl+u");
        assert_eq!(
            hint_state(&application, &keymap, clear, clearing).0,
            "close",
            "ctrl+u is labelled for the wrong pane"
        );

        application.act(Action::Focus(app::Pane::Tracks));
        assert_eq!(
            application.delegation_of(Action::ClearCell),
            None,
            "it should not delegate in the table"
        );
        assert_eq!(
            hint_state(&application, &keymap, clear, clearing).0,
            "clear"
        );

        let captions = application
            .rows()
            .iter()
            .position(|row| matches!(row, app::Row::TagsCaptions))
            .expect("the fixture should have a captions row");
        application.tracks.move_to(captions, 10, 10);

        assert_eq!(
            application.delegation_of(Action::ToggleCopy),
            Some(Action::ToggleAllTags),
            "the cursor is not on the captions row, so this proves nothing"
        );

        let (space, copying) = named("space");
        assert_eq!(
            hint_state(&application, &keymap, space, copying).0,
            "all tags",
            "space is labelled for one row"
        );

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","name":"x","language":"en"},
                              {"id":"t1","type":"chapters","file":"f0"}]}"#,
            )
            .expect("a state"),
        );
        application.set_viewport(10, 10, 10, 10);
        application.set_editable_columns(vec![layout::Column::Name]);
        application.learn_schema(vec![]);

        let (edit, editing) = named("x");
        assert_eq!(
            hint_state(&application, &keymap, edit, editing).0,
            "edit track",
            "x is not labelled for a track"
        );

        application.tracks.move_to(1, 10, 10);
        assert_eq!(
            hint_state(&application, &keymap, edit, editing).0,
            "edit chapters",
            "x opens the chapters on a chapters row and should say so"
        );
    }

    #[test]
    fn language_and_modal_modes_report_the_keys_that_really_receive_events() {
        use app::{Action, Direction};

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mka"}],
                    "tracks":[{"id":"t0","type":"audio","language":"und","file":"f0"}]}"#,
            )
            .expect("a state"),
        );
        application.set_editable_columns(vec![layout::Column::Language]);
        let keymap = keys::default_keymap();
        let hints = keys::hints(&keymap);
        let named = |wanted| {
            hints
                .iter()
                .find(|(hint, _)| *hint == wanted)
                .expect("a named hint")
        };

        let (enter, edit) = named("enter");
        assert!(
            !application.is_available(Action::Edit),
            "App itself does not query the language vocabulary"
        );
        assert_eq!(
            hint_state(&application, &keymap, enter, edit),
            ("change", true),
            "the event loop does"
        );

        application.type_into_cell(
            String::new(),
            vec![
                model::Language {
                    tag: "en".to_owned(),
                    name: "English".to_owned(),
                    common: true,
                },
                model::Language {
                    tag: "fi".to_owned(),
                    name: "Finnish".to_owned(),
                    common: true,
                },
            ],
        );
        let (arrows, movement) = named("arrows");
        assert!(movement.contains(&Action::MoveCursor(Direction::Down)));
        assert_eq!(
            hint_state(&application, &keymap, arrows, movement),
            ("choose", true)
        );
        assert_eq!(
            hint_state(&application, &keymap, enter, edit),
            ("choose", true)
        );

        application.stop_typing();

        let fresh = || {
            let mut application = app::App::new(
                serde_json::from_str(
                    r#"{"files":[{"id":"f0","fileName":"/tmp/a.mka"}],
                        "tracks":[{"id":"t0","type":"audio","language":"und","file":"f0","copy":true}],
                        "global":{"destination":"/tmp/out.mkv","destinationExists":true}}"#,
                )
                .expect("a state"),
            );
            application.set_editable_columns(vec![layout::Column::Language]);
            application.learn_encoders(app::Encoders::Ready(vec![app::Encoder {
                name: Some("libopus".to_owned()),
                description: "Opus".to_owned(),
                common: true,
                lossless: false,
            }]));
            application
        };

        type Opener = fn(&mut app::App);

        let openers: [(&str, Opener); 6] = [
            ("the destination box", |application| {
                application.act(Action::EditDestination);
            }),
            ("the open box", |application| {
                application.act(Action::Open);
            }),
            ("the save box", |application| {
                application.act(Action::Save);
            }),
            ("the re-encode box", |application| {
                application.open_encode(app::Source {
                    channels: Some(6),
                    bitrate_bps: Some(448_000),
                });
            }),
            ("the overwrite question", |application| {
                application.act(Action::Mux);
            }),
            ("the help overlay", |application| {
                application.act(Action::Help);
            }),
        ];

        for (surface, open) in openers {
            let mut application = fresh();
            open(&mut application);

            assert!(
                application.mode().owns_the_keyboard(),
                "{surface} did not open, so this proves nothing"
            );

            for (hint, actions) in &hints {
                assert!(
                    !hint_state(&application, &keymap, hint, actions).1,
                    "{hint} is lit over {surface}"
                );
            }
        }

        let application = fresh();
        assert!(
            !application.mode().owns_the_keyboard(),
            "browsing is not a surface"
        );
        assert!(
            hints
                .iter()
                .any(|(hint, actions)| hint_state(&application, &keymap, hint, actions).1),
            "nothing is lit while merely browsing"
        );
    }

    #[cfg(unix)]
    #[test]
    fn default_core_path_prefers_bundled_sibling_through_symlink() {
        let root = tempfile::tempdir().expect("a temporary root");
        let bundle = root.path().join("libexec/mtx-tui");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bundle).expect("bundle dir");
        std::fs::create_dir_all(&bin).expect("bin dir");

        let real_tui = bundle.join("mtx-tui");
        let bundled_core = bundle.join("mkvtoolnix-core");
        let link = bin.join("mtx-tui");
        std::fs::write(&real_tui, []).expect("stand-in mtx-tui");
        std::fs::write(&bundled_core, []).expect("stand-in core");
        std::os::unix::fs::symlink(&real_tui, &link).expect("symlink in bin");

        let repo = root.path().join("repo");
        assert_eq!(
            core_path_for(Some(&link), Some(&repo)),
            bundled_core.canonicalize().expect("canonical core"),
            "installed symlink should find its bundled mkvtoolnix-core"
        );

        std::fs::remove_file(&bundled_core).expect("remove bundled core");
        assert_eq!(
            core_path_for(Some(&link), Some(&repo)),
            repo.join("src/mkvtoolnix-core/mkvtoolnix-core"),
            "missing sibling should fall back to the build tree"
        );
    }

    #[test]
    fn repeat_key_events_are_preserved_and_release_is_dropped() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

        let key_press =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Press);
        let key_repeat =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Repeat);
        let key_release =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Release);

        assert_ne!(key_press.kind, KeyEventKind::Release);
        assert_ne!(key_repeat.kind, KeyEventKind::Release);
        assert_eq!(key_release.kind, KeyEventKind::Release);

        let keymap = keys::default_keymap();
        assert_eq!(keys::action_for(&keymap, key_press), Some(app::Action::Quit));
        assert_eq!(keys::action_for(&keymap, key_repeat), Some(app::Action::Quit));
    }

    #[test]
    fn normal_interactive_runs_do_not_force_test_mode_env() {
        let scratch = Path::new("/tmp/example-scratch");
        assert!(
            core_env(false, scratch).is_empty(),
            "normal interactive runs must inherit user settings/cache and caller env"
        );

        let isolated = core_env(true, scratch);
        assert_eq!(
            isolated,
            vec![
                ("MTXCORE_TEST_MODE", "1".to_owned()),
                ("MKVTOOLNIX_GUI_STATE_DIR", "/tmp/example-scratch".to_owned()),
                (
                    "MKVTOOLNIX_GUI_CONFIG_FILE",
                    "/tmp/example-scratch/prefs.ini".to_owned()
                ),
            ]
        );
    }
}
