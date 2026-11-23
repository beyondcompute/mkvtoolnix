//! mtx-tui — a terminal front-end for MKVToolNix.
//!
//! Not interactive yet. What works today: connect to `mkvtoolnix-core`, add
//! files, and render the result. That is deliberately a whole vertical slice
//! rather than a pretty shell over nothing -- the state on screen comes from the
//! core, through the protocol, with no merge logic on this side.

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

    /// Pin the theme instead of asking the terminal whether it is light or dark.
    #[arg(long, value_enum)]
    theme: Option<theme::Mode>,

    /// Seed the message log with fictional entries: three in history and a
    /// fourth posted, so the pane has something to show while its design is
    /// being looked at. Changes nothing else.
    #[arg(long)]
    demo_log: bool,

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

    /// How tags are shown: "stacked" in their own table, "rows" as mkvmerge
    /// reports them, or "sub" under the track they belong to.
    #[arg(long, value_enum, default_value = "stacked")]
    tags: layout::TagsTreatment,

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
            (
                "rule under header — one row more per pane",
                Layout {
                    header: HeaderStyle::Rule,
                    ..Layout::default()
                },
            ),
            (
                "bare header — least furniture",
                Layout {
                    header: HeaderStyle::Bare,
                    ..Layout::default()
                },
            ),
            (
                "no borders",
                Layout {
                    borders: BorderStyle::None,
                    gutter: 1,
                    files_height: 4,
                    ..Layout::default()
                },
            ),
            (
                "no side pane",
                Layout {
                    editor_position: EditorPosition::Hidden,
                    ..Layout::default()
                },
            ),
        ] {
            println!("\n════ {name} ════\n");
            println!("{}", preview::render_with(&layout, width, height));
        }
        return std::process::ExitCode::SUCCESS;
    }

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

/// The run's scratch directory, removed however the run ends.
///
/// A guard rather than a call at each exit. There were four such calls and three
/// early returns above the first of them -- a core that will not start, a handshake
/// that fails, a protocol number that disagrees -- so every failed start left a
/// directory behind. Measured on a real machine: three hundred and twenty-one of
/// them, all empty, which is exactly what a failed start leaves.
///
/// Drop also covers a panic, which no amount of remembering does.
///
/// Not the directory viewed attachments go to. That one deliberately outlives the
/// run, because a desktop handler may open the file after this process is gone --
/// see `paths::viewing`.
struct Scratch(PathBuf);

impl Scratch {
    fn made() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("mtx-tui-{}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|error| format!("{}: {error}", path.display()))?;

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

fn run(options: &Options, width: u16, height: u16) -> Result<Option<String>, String> {
    let mode = selected_theme(options.theme).1;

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

    // Its own scratch directory for settings, so a run cannot disturb the real
    // GUI's configuration or its job queue. HOME is deliberately left alone:
    // overriding it defeats Qt's test mode and puts the identification cache
    // back in the user's real one.
    // Held for the whole run; dropping it is what removes the directory.
    let workspace = Scratch::made()?;
    let scratch = workspace.path();

    let config = scratch.join("prefs.ini");
    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch.to_str().unwrap_or("")),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap_or("")),
    ];

    let mut client = Client::spawn(&binary, &env, scratch).map_err(|e| e.to_string())?;

    // Checked before anything else: a version mismatch should be reported as
    // one, not as a confusing failure three calls later.
    // Required rather than defaulted to zero, which is what indexing gave: a
    // handshake with no protocol number in it is not a handshake, and reading it
    // as "protocol 0" turned a malformed greeting into a version complaint.
    client
        .ask_with_timeout(
            wire::Hello {
                check_mkvmerge: true,
            },
            std::time::Duration::from_secs(5),
        )
        .map_err(|e| describe(&client, e))?
        .check_core()?;

    // Best effort, and deliberately not fatal: a machine with no encoder is a
    // supported machine. The key that opens the box stays dark, which is the
    // honest answer and the one `encode.probe` exists to give.
    let (encoder, encoders) = mtx_tui::encoder::start(scratch);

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

        // `merge.new`, not `merge.addFiles`: these files are the configuration the
        // session starts from rather than an edit to one, and saying so is what
        // keeps them off the undo stack. Sent through it even though nothing is
        // open yet -- what makes them a starting point is being named here, not
        // the configuration happening to be empty.
        let opening_directory = initial_opening_directory(&paths);
        let state = client
            .ask(wire::NewConfig { paths })
            .map_err(|e| describe(&client, e))?;
        (state, opening_directory)
    };

    let treatment = options.tags;
    let diagnostic_layout = Layout {
        tags: treatment,
        ..Layout::default()
    };
    let track = options.cursor.min(state.tracks.len().saturating_sub(1));

    if options.inspect {
        let text = preview::inspect(&state, &diagnostic_layout, width, mode);
        client.shutdown();
        return Ok(Some(text));
    }

    if options.gallery {
        let text = preview::gallery(&state, width, height, track);
        client.shutdown();
        return Ok(Some(text));
    }

    if options.once {
        let row = preview::row_for_track(&state, track, &diagnostic_layout).unwrap_or(0);
        let frame = preview::render_state(&state, &diagnostic_layout, width, height, row);
        client.shutdown();
        return Ok(Some(frame));
    }

    let outcome = interactive(
        client,
        encoder,
        encoders,
        state,
        opening_directory,
        mode,
        !options.no_measure,
        treatment,
        scratch,
        options.demo_log,
    );
    outcome.map(|()| None)
}

/// Where the Open dialog starts after files named on the command line have
/// established the session. This is captured alongside `merge.new`, whose whole
/// point is that those paths are the non-undoable starting configuration.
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

/// Resolves the CLI override in the same place for normal startup and
/// `--theme-probe`, so the diagnostic reports the theme the application would
/// actually use.
fn selected_theme(chosen: Option<theme::Mode>) -> (&'static str, theme::Mode) {
    chosen.map_or_else(theme::detected, |mode| ("--theme", mode))
}

/// A keystroke on the language cell. Returns whether the field took it.
///
/// The field is a search box: what is typed does not have to be a tag, and what
/// is stored is the tag of whichever match is highlighted. A keystroke that
/// would leave the box matching nothing is refused rather than shown and
/// rejected on the way out -- which is the whole of "you cannot type foo", and
/// needs no rule here about which letter may follow which.
/// What the key means and what that does to the state are both decided in
/// `app.rs`, which is pure and tested. What is left here is the one part that
/// cannot be: asking the core for the list.
///
/// That is the reason for the split rather than a nicety. This function is in the
/// binary, where no test reaches it -- and the nine-armed match it used to hold
/// ended in a catch-all that stored the highlighted match for every key it did not
/// recognise, so `U` set a language *and* redid the last change.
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
            // The core, because a field's list is not part of the state -- which
            // is why enter used to fall through to the keymap and land on a
            // placeholder saying editing had not arrived.
            match languages(client, &query) {
                // Nothing is named that: refused, and the field keeps what it had.
                // Silently, because a banner per keystroke is worse than a key
                // that plainly does not go in.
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
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::PopKeyboardEnhancementFlags
    );
}

/// Runs `$EDITOR` on whatever the request names, and turns what comes back into
/// an ordinary request.
///
/// Here rather than in `session::apply` because of what it needs: the terminal,
/// which this loop owns, and the `Terminal` handle, which has to be cleared
/// afterwards because the child drew over everything. Every other request is a
/// message and a reply.
/// Writes an attachment out and asks the desktop to open it.
///
/// Here rather than in the session for one reason: it spawns. Everything a test
/// can reach must not start an application on the machine running the test, and
/// this loop is the one place no test reaches. The round trip itself is ordinary
/// and lives in `session::view`.
///
/// Answers nothing either way -- there is no follow-up request, because looking at
/// a file changes no configuration. What it leaves behind is a message, and both
/// outcomes need one: the launcher accepts a request before the application has
/// opened anything, so a silent success and a silent refusal look identical from
/// the outside, and a key that appears to do nothing is worse than one that says
/// it cannot.
///
/// Passes anything else straight through, so the call site stays one line.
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
        // What it turned out to be, not what the file called it: the name and the
        // type in the container are the two things about an attachment that cannot
        // be believed, so repeating either would be passing a stranger's claim on
        // as though we had checked it.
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

/// Passes anything else straight through, so the call site stays one line.
fn externalise<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    // Chapters are the one target that has to be fetched before the editor opens:
    // a chapters row reports a count, and the chapters themselves live in the
    // file. Everything else is already in the state.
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

        // Tags, which is the chapters case again with one difference: the core
        // writes the file, because the document is XML and there is nothing this
        // side could usefully build it from. So the round trip is the file's own
        // text rather than something rendered from a structured answer.
        //
        // No parsing on the way back either. mkvmerge reads the XML and complains
        // about it far better than a second parser here would, and a front-end that
        // half-understood the format would be the one thing worse than not
        // understanding it.
        Target::Tags(row) => {
            // The core writes the file, the editor edits *that* file, and it is the
            // one mkvmerge reads. One file rather than three: there is nothing this
            // side could rebuild the XML from, so a copy would only ever be a copy.
            //
            // Its own directory per edit, and that is not tidiness. The core names the
            // file after the row, so two edits of one row would be the same path --
            // and the configuration is pointing at that path from the first edit. The
            // second extraction overwrote it, so opening the editor again and then
            // *cancelling* threw the first edit away with nothing said. Measured: the
            // edited string was gone from the file after a second `editTags`.
            //
            // A fresh directory means an extraction can never land on a file the
            // configuration is using. They live in the scratch directory and go with
            // it.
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
                // Edit what is active. Extracting from the source again would
                // silently discard the first edit on the second visit.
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

        // The one target whose text has to be asked for, and the one whose result
        // is not a set of values: an edited chapter list is a *file*, and what
        // uses it is `--chapters`.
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

            // Unchanged is not a change, and an emptied file means leave them
            // alone: both are `None`, and both are decided in `document` where a
            // test can reach the decision.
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

            // A fresh path for every accepted edit. The current configuration
            // can still point at the preceding one until the atomic replacement
            // succeeds; overwriting it first would mutate the active job even if
            // validation then rejected the new contents.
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
            // `copy` is the one column with no schema entry, because it is not a
            // setTrack property. See `document::the_copy_column`.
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

            // Cloned, because the editor runs for as long as somebody takes to
            // think and the borrow cannot last that long.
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
            // Named, and nothing applied -- the discipline setTrack already has.
            // The file is gone by now, which is the rough edge: the message has
            // to carry enough to retype.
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

/// The part that touches the terminal: hand it over, take it back, redraw.
///
/// `None` when the editor was quit without saving or could not be run. The first
/// is silent -- somebody who typed `:cq` knows what they did, and a banner saying
/// so is the program explaining itself back -- and the second says why.
/// The editor on a file that already exists, and whether it changed.
///
/// For a document this side did not write and cannot rebuild: a tags row's XML comes
/// from the core, so the file the core wrote is the file to edit and the file to hand
/// over. There were three -- the core's, a copy `write_out` made for the editor, and
/// a third for the mux to read -- and now there is one, which means what mkvmerge
/// reads is what you edited rather than a copy of a copy.
///
/// Changed is decided by comparing the bytes, not by the exit code: `:wq` with
/// nothing altered exits zero, and a save that changed nothing is not a change. A
/// non-zero exit is still respected -- that is how you cancel out of vim -- and then
/// the file is left as it was.
fn through_editor_in_place<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    path: &Path,
    application: &mut app::App,
) -> Option<bool> {
    let before = std::fs::read(path).ok();

    let saved = mtx_tui::editor::edit_in_place(path);

    // Whatever happened, the child owned the screen.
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

    // Whatever happened, the child owned the screen. Redrawn from nothing rather
    // than from the diff ratatui remembers, which describes a screen that is no
    // longer there.
    terminal.clear().ok();

    match saved {
        Ok(saved) => saved,
        Err(error) => {
            application.message = Some(error);
            None
        }
    }
}

/// The bar's hints, built from the keymap and what the application can do now.
///
/// Its own function so it can be tested. Every field here is derived from the
/// actions a hint names, and one of them was not: `rank` was read off `Hint.action`,
/// which is `None` for a hint that names a pair -- and every pair on this bar is
/// navigation, the cheapest thing on it. They ranked as though they were about the
/// row, so the bar dropped `x edit track` and kept `arrows move`.
/// The hints, and how long each has been available.
///
/// `since` is the caller's, and outlives one frame on purpose: a hint that has
/// just become possible is drawn arriving, and nothing inside a frame can know
/// that a hint was absent from the frame before it.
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

            // A hint's scope is its actions'. They agree by construction -- a hint
            // groups an action with its counterpart, and a direction does not
            // change what a key is about. Rank is read the same way and for the
            // same reason.
            let scope = actions
                .first()
                .map(|action| action.scope())
                .unwrap_or(app::Scope::Global);
            let rank = actions
                .first()
                .map(|action| action.rank())
                .unwrap_or(app::Rank::Working);

            // Noted when it arrives and forgotten when it goes, so a key that
            // comes back is new again rather than resuming an old age.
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
                // Only when it names one thing. A hint covering a pair -- the
                // arrows, or reorder's two directions -- cannot be pressed, because
                // a press cannot say which of the two was meant.
                action: (actions.len() == 1).then(|| actions[0]),
            }
        })
        .collect()
}

/// What one status-bar hint truthfully means in the keyboard mode that will
/// receive the next event.
fn hint_state(
    application: &app::App,
    keymap: &[keys::Binding],
    hint: &'static str,
    actions: &[app::Action],
) -> (&'static str, bool) {
    use app::{Action, Direction};

    let label = actions[0].label();

    // A surface that owns every key draws its own instructions. Leaving the
    // ordinary commands lit underneath it advertises keys the event loop
    // deliberately never sends to the keymap.
    //
    // Asked of `Mode` rather than listed here. Listed here it named three of the
    // four, and the missing one -- the open box -- left `o open  a append  q quit`
    // lit and recorded as clickable over a box that swallows them.
    if application.mode().owns_the_keyboard() {
        return (label, false);
    }

    // A bare lower-case letter is text in the language cell, not a command.
    if application.cell_takes_text() && keys::shadowed_by_typing(keymap, hint) {
        return (label, false);
    }

    // A key whose word depends on what is under the cursor is described by what it
    // would do here -- `App::reads_as`, which reads the delegation and the row.
    //
    // This was one hand-written case, for `ToggleAppended`, and everything else got
    // the static name. So `ctrl+u` was labelled "clear" in a pane where it closes a
    // file, `space` was labelled "copy" on the row where it drops every tags row,
    // and `x` was labelled "row" on a chapters row, where what it opens is the
    // chapters. One question, asked once.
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

        // ctrl+u closes the active search even if the stored language was
        // already empty, so its availability is about the field, not the cell.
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

/// Prints what the terminal actually delivers.
fn report_keys() -> Result<(), String> {
    use crossterm::event::{self, Event};

    // Reading keys needs a terminal. Piped or redirected, raw mode fails with
    // "Device not configured", which explains nothing to anyone who has not seen
    // it before.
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

            // The kind is the whole point of the probe: without Release events
            // there is no such thing as a held key.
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
    opening_directory: Option<String>,
    mode: theme::Mode,
    measure: bool,
    tags: layout::TagsTreatment,
    // Where a file handed to $EDITOR is written. The run's own directory, so it
    // goes when the run does.
    scratch: &Path,
    // Fictional messages, for looking at the log pane's design against a real
    // file. Off by default and touches nothing else.
    demo_log: bool,
) -> Result<(), String> {
    use crossterm::event::{self, Event};
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    use crossterm::terminal::{
        disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
    };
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
    // The one place the arrangement is chosen. The layout below is built from
    // the same value, so the list the cursor counts and the list on screen are
    // the same list -- which is the whole point of App::rows.
    application.tags = tags;

    application.learn_encoders(encoders);

    if demo_log {
        // Three behind and one posted, so the pane opens on a line and the
        // history has something in it when `l` opens the viewer. The ages are
        // spread across the boundaries the pane groups on.
        let hour = 60 * 60 * 1_000u128;
        let now = app::Message::now();
        for (ago, severity, text) in [
            (
                29 * hour,
                app::Severity::Refused,
                "cannot append to Show.S01E01.part2.mkv: it is already appended to another file",
            ),
            (
                2 * hour,
                app::Severity::Failed,
                "mux failed: no space left on device",
            ),
            (
                90 * 60 * 1_000,
                app::Severity::Refused,
                "give the output a file name",
            ),
        ] {
            application.post(severity, text, now.saturating_sub(ago));
        }

        application.post(
            app::Severity::Refused,
            "could not read tags: not a Matroska file",
            now,
        );
    }

    // Asked once, here rather than per keystroke: it is a fact about the build, and
    // the open box would otherwise spend a round trip to dim a file name.
    application.knows_media(session::media_extensions(&mut client));

    // What a track may carry, asked once for the same reason. Empty when the
    // core will not say, and then both editor keys are dark rather than offering
    // a file whose lines nothing would accept.
    application.learn_schema(
        client
            .ask(wire::TrackSchema {})
            .map(|schema| schema.properties)
            .unwrap_or_default(),
    );

    // Asked once, like the schema and the encoder list: it is a fact about the
    // session, not about the row under the cursor, and asking per keystroke would
    // read three environment variables to answer a question whose answer cannot
    // change while the program runs.
    application.learn_desktop(mtx_tui::viewer::desktop());

    let mut pointer = mouse::Pointer::default();
    // What the frame now on screen offers the pointer -- its buttons and its
    // scrollbars -- as the renderer reported while drawing it. Read by the next
    // mouse event, which is about that frame: hints move as the bar wraps and
    // thumbs move as lists scroll, and the only moment either is known is when
    // they are drawn.
    let mut drawn = ui::Drawn::default();
    // One clock for everything that animates, so two spinners turn together.
    let started_at = std::time::Instant::now();

    // When each hint became available, so a band can be drawn arriving. Outside
    // the loop because that is the whole of what it is for: a frame cannot know
    // that a hint was absent from the one before it.
    let mut hint_since: std::collections::HashMap<&'static str, u128> =
        std::collections::HashMap::new();

    // Started here rather than before the application exists, because the reply
    // says which files it began on and that list is what the spinners are drawn
    // from. Not waited for: the numbers arrive later, as notifications.
    // The flag lives on the application from here on, because files arrive later
    // too and every one of them asks the same question.
    application.measuring(measure);
    if !application.state.files.is_empty() {
        session::measure(&mut client, &mut application);
    }
    let base = Layout {
        tags,
        ..Layout::default()
    };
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
    let mut reordering = None;

    let outcome = loop {
        // Refitted every pass rather than once at startup: the narrow columns
        // are sized to the tracks on screen, and the tracks on screen change
        // when a file is added. One binding, so the renderer and the hit-testing
        // below cannot disagree about how wide anything is.
        // The log takes rows only while it is showing, so a session that says
        // nothing looks exactly as it did before there was a log.
        let base = crate::layout::Layout {
            // The posted line is the bar's own row, which costs no pane and no
            // border. Only the history takes rows.
            log_height: match application.log() {
                app::Log::Hidden | app::Log::Line => 0,
                app::Log::Viewer { .. } => 12,
            },
            ..base.clone()
        };
        let settings = base.fitted(&application.state);

        // The gesture is over the moment the button is: a keyboard reorder after
        // a drag is a new edit, not a continuation of it.
        if !pointer.is_dragging() {
            reordering = None;
        }

        // Scrolling depends on the terminal's current size, so it is settled
        // here, against the same split the renderer will use, rather than in the
        // action layer -- which is deliberately size-unaware.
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
            // No header row: the files pane's captions live in its border.
            .map(|area| ui::inner(&settings, area).height as usize)
            .unwrap_or(0);
        let properties = panes.editor.map(|area| ui::inner(&settings, area));
        let properties_rows = properties.map(|area| area.height as usize).unwrap_or(0);

        // Measured before the view is built, because the extent decides the
        // offset and the offset is what the view carries. Same function the
        // renderer uses, so "how far can this scroll" and "what is on screen"
        // cannot disagree.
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

        // After both viewport and cell have been settled for this frame. Doing
        // this before them made edit/clear hints describe the row and columns
        // from the preceding frame after navigation or a resize.
        //
        // A hint is live when *any* action it labels is: "reorder" should not
        // grey out at the top of the list, where up is impossible but down is
        // not.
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

        // Polled rather than blocked on, because keystrokes are not the only
        // thing that changes the screen. A measurement finishing arrives as a
        // notification on the client's own thread, and a blocking read would
        // hold the old frame until the next key -- the numbers would appear
        // whenever you happened to press something, which reads as a bug.
        match event::poll(std::time::Duration::from_millis(120)) {
            Ok(false) => {
                // Nothing typed. Anything the core said in the meantime?
                drain_encoder(&mut client, &mut encoder, &mut application);
                if drain_notifications(&mut client, &mut application) {
                    continue;
                }

                // A terminal sends motion, not "the pointer is still held at
                // the edge". The idle poll supplies that missing clock: one
                // ordinary reorder per tick carries the held row past the fold,
                // and the viewport follows its cursor on the next frame.
                if let Some(action) = pointer.autoscroll()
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
                    if let Some(request) = application.key_in_confirm(key.code, key.modifiers) {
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

                // The re-encode box owns the keyboard the same way a question
                // does, and for the same reason: it is a form over the panes,
                // and a key that reached the table underneath would act on a
                // row you cannot see.
                // The path field owns the keyboard, as every box here does.
                if application.opening().is_some() {
                    if let Some(request) = application.key_in_opening(key.code, key.modifiers) {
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

                if application.saving().is_some() {
                    if let Some(request) = application.key_in_saving(key.code, key.modifiers) {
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

                if application.encoding().is_some() {
                    if let Some(request) = application.key_in_encode(key.code, key.modifiers) {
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

                // A prompt owns the keyboard outright, arrows included: it is
                // free text, so the arrows are a caret. That is the mode the
                // language cell exists to avoid, and the reason a name does not
                // get the same treatment.
                if application.prompt().is_some() {
                    if let Some(request) = application.key_in_prompt(key.code, key.modifiers) {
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

            // The pointer's geometry is worked out against the same split and
            // the same column widths the renderer used, so a click cannot land
            // on a row the screen does not show there.
            Event::Mouse(mouse) => {
                let area = terminal.get_frame().area();

                // A box owns the pointer while it is on screen, as it already owns
                // the keyboard. Its list is its own, so it answers for itself --
                // and a click *beside* the box is neither its business nor the
                // table's, which is why `hit` distinguishes the two.
                // A question owns the pointer as it owns the keyboard. Its
                // buttons are pressable though Enter is not bound: a click is a
                // deliberate gesture, where a repeated Enter is the accident
                // that binding one would invite.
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
                        settings.borders,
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
                        // Over the box, wherever in it: a wheel is about the list,
                        // and the list is the only thing in here that moves. It
                        // walks the choice rather than a window, because the
                        // window follows the choice -- there is no second position
                        // to scroll.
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
                    let landed =
                        ui::save::hit(area, settings.borders, field, mouse.column, mouse.row);

                    use crossterm::event::{MouseButton, MouseEventKind};
                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            // A button is pressed by clicking it; a list row is
                            // only selected, as it is in the open box. `save_at`
                            // is the first row past the listing, so this asks the
                            // field where its buttons start rather than counting.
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

                // A hint is a button. Pressed before the panes are consulted,
                // because a hint drawn in a pane's border -- the files pane keeps
                // its own two there -- is over that pane and would otherwise be a
                // click on the frame beside a name.
                //
                // The action alone: no cursor placed, no pane focused. Pressing
                // "o open" is pressing `o`, and `o` does not move the cursor.
                // The scrollbars first: each is drawn in a pane's own border, so
                // every cell of one is also a cell of that pane, and asking the
                // pane would select the row beside it.
                // Asked before the event is handled, because handling it is what
                // ends the drag: the button coming up while a bar is held is the
                // release, and it belongs to the bar rather than to the row it
                // happens to be over.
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
                    if application.is_available(spot.action)
                        && let Some(request) = application.act(spot.action)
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

                let offsets = mouse::Offsets {
                    tracks: application.tracks.offset(),
                    files: application.files.offset(),
                    properties: application.properties.scroll(),
                };
                let landed = mouse::hit(&settings, area, offsets, mouse.column, mouse.row);

                // Whether the row under the pointer can be picked up, and which
                // cursor a drag counts its steps against. Both asked of the pane
                // the pointer is over: the two lists have their own cursors, and
                // "can this move" means different things in each.
                //
                // Read here rather than inside the pointer, which knows about rows
                // and columns and deliberately nothing about tracks or files.
                let over = landed.and_then(|landed| landed.row.map(|row| (landed.pane, row)));

                // Positions in the units a step of that list moves: rows for the
                // table, band places for the files pane. See `App::band_position`.
                let (cursor, target, movable) = match over {
                    // A hit names a displayed row. Stacked and sub-tag layouts
                    // deliberately do not use state.tracks numbering, so map it
                    // through the same arrangement as the renderer and cursor.
                    Some((app::Pane::Tracks, row)) => (
                        application.tracks.cursor(),
                        Some(row),
                        application
                            .track_at_row(row)
                            .is_some_and(model::Track::has_a_place_in_the_order),
                    ),
                    // Every file can be dragged; whether a particular *step* would
                    // only reorder it is asked of each step, in `effect_of`, the
                    // same way the core is asked about a track.
                    Some((app::Pane::Files, row)) => (
                        application
                            .band_position(application.files.cursor())
                            .unwrap_or(0),
                        application.band_position(row),
                        row < application.state.files.len(),
                    ),
                    _ => (0, None, false),
                };

                // Whether the header is a control at this moment, which the
                // pointer cannot know: it is a fact about how far this pane has
                // scrolled and what its arrangement puts at the top.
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

            Event::Resize(..) => {
                // Wrapped rows are measured at the old width.
                application.scroll_log(app::Direction::Down, 0, usize::MAX);
                Vec::new()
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

            let Some(request) = application.act(action) else {
                continue;
            };

            // The one request the session cannot carry out: it wants the
            // terminal, and the terminal belongs to this loop. What comes back
            // is an ordinary request, or nothing if the editor was quit without
            // saving.
            let Some(request) = externalise(
                &mut terminal,
                &mut client,
                scratch,
                &mut application,
                request,
            ) else {
                continue;
            };

            // The other request the session cannot carry out. It wants no terminal
            // -- the desktop launcher returns at once -- but it does start a
            // process, and a test of the session must not open an application on
            // whoever is running it. So it is done here, where no test reaches.
            let Some(request) = hand_to_the_desktop(&mut client, &mut application, request) else {
                continue;
            };

            apply(
                &mut client,
                &mut encoder,
                &mut application,
                request,
                &mut reordering,
            );
        }

        // After them, and for all of them: a surface belongs to the rows it was
        // opened for, and an action can move the cursor off them without ever
        // passing through that surface's own keys. See `settle_the_surface`.
        if let Some(request) = application.settle_the_surface() {
            apply(
                &mut client,
                &mut encoder,
                &mut application,
                request,
                &mut reordering,
            );
        }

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
        // It used to go at four exits, and three early returns sat above the first of
        // them -- a core that will not start, a handshake that fails, a protocol
        // number that disagrees. So every failed start left one behind: measured at
        // three hundred and twenty-one on a real machine, all empty, which is what a
        // failed start leaves.
        //
        // The guard is what makes the question "does this exit path clean up?"
        // unaskable. Tested on the type rather than through the binary, because what
        // is being claimed is about `Drop` and not about any one exit.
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
    fn an_unknown_tags_arrangement_is_an_error() {
        assert!(Options::try_parse_from(["mtx-tui", "--tags", "row"]).is_err());
    }

    #[test]
    fn the_focus_hint_answers_for_tab_and_names_the_letters() {
        // One entry for every direct focus key -- `f/t/p/d focus` -- and its
        // availability is tab's, not the group's. The letters are named in the
        // text and carry no hint of their own.
        //
        // Which is a compromise, and this is where it is recorded: with the empty
        // files pane below, `f` would do nothing while the entry is lit. The
        // alternative is worse. A shared hint is dimmed when any bare letter it
        // names is shadowed by a cell taking text, so grouping the letters in would
        // put the entry out while tab still worked -- the mirror of the defect that
        // split `u/U` apart, and one that misleads in a mode people are in far more
        // often than they are looking at an empty pane.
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

    /// A hint's age starts when it becomes available and resets when it goes.
    ///
    /// The band is drawn arriving, so a key that comes back after being absent
    /// has to arrive again rather than resuming an age it accrued last time it
    /// was on screen.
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

        // First seen now, so no age at all: the band starts on the page.
        let hints = bar_hints(&application, &keymap, &mut since, 1_000);
        assert_eq!(age_of(&hints, "q"), Some((true, 0)));

        // Still there a moment later, and older by exactly that moment.
        let hints = bar_hints(&application, &keymap, &mut since, 1_250);
        assert_eq!(age_of(&hints, "q"), Some((true, 250)));

        // An unavailable hint keeps no age, and forgets what it had -- so the
        // clock cannot run on while a key is off the bar.
        let empty = app::App::new(
            serde_json::from_str(r#"{"global":{},"files":[],"tracks":[]}"#).expect("a state"),
        );
        let hints = bar_hints(&empty, &keymap, &mut since, 9_000);
        assert_eq!(age_of(&hints, "s"), Some((false, 0)));

        // And when it returns it is new, rather than nine seconds old.
        let hints = bar_hints(&application, &keymap, &mut since, 9_100);
        assert_eq!(age_of(&hints, "s"), Some((true, 0)));
    }

    #[test]
    fn a_hint_that_names_a_pair_still_carries_its_rank() {
        // `Hint.action` is `None` for a hint naming two keys -- the arrows, tab,
        // `< >` -- because a click cannot say which was meant. Rank was being read
        // off that field, so all three fell back to the default and ranked as
        // though they were about the row under the cursor. Every pair on this bar
        // is navigation, which is the cheapest thing on it, so the effect was the
        // exact inversion: the bar dropped `x edit track` and kept `arrows move`.
        //
        // Found by measuring a realistic bar rather than a golden, and caught by
        // nothing -- the goldens would have shifted, which is the sort of diff that
        // gets re-recorded rather than read.
        let application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let hints = bar_hints(
            &application,
            &keymap,
            &mut std::collections::HashMap::new(),
            0,
        );

        // Every hint, pair or not, carries the rank of the action it names. Stated
        // over the whole keymap rather than for the three pairs, because "the pairs
        // are navigation" is not true either -- `< >` names a pair *and* acts on
        // the row, so it is `Working` and the default happened to be right for it.
        // A default that is right by luck for one of three is the thing to remove.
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

        // And not vacuous: the two that were wrong are the two the bar can afford
        // to drop, and they name no single action to have read it from.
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

        // `ctrl+u` means "get rid of what is here", and in a pane of files what is
        // here is a file. `space` toggles the tick under the cursor, and on the tags
        // captions row that tick is the keep-or-drop-all one. Both delegate, both
        // have for a long time, and the bar described the key they delegate *from*:
        // "ctrl+u clear" over a key that closes a file, "space copy" over one that
        // drops every tags row.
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

        // In the files pane, where the thing to get rid of is the file.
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

        // And back in the table, where it clears a cell and says so.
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

        // The tags captions row, where the tick under the cursor is the
        // keep-or-drop-all one.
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

        // And `x`, whose object is different on every kind of row: a track's
        // properties on one, a file's chapters on another. It was labelled "row",
        // which named a cell of a table and said neither -- nor that pressing it
        // opens an editor at all.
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

        // With a file, because the destination box below needs one: the core
        // derives a destination from the files, so the key that edits it is dark
        // on an empty configuration. The fixture had a track and no file, which no
        // core sends.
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

        // Every surface that owns the keyboard, not only the one that used to be
        // checked here. The list this reads named three of the four, and the missing
        // one -- the open box -- left `o open  a append  q quit` lit and recorded as
        // clickable over a box that swallows them.
        //
        // Driven by `Mode::owns_the_keyboard`, so a surface added later is covered
        // by having answered the question rather than by being remembered.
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

        // The re-encode box is not opened by its key alone: `e` asks the core to
        // probe the source first, and the box opens when that answers. So it is
        // opened the way the reply opens it. Found by the assertion below, which is
        // why the assertion is there.
        // Named, because clippy is right that the tuple-of-function-pointer array
        // is a mouthful, and the name says what the list is for.
        type Opener = fn(&mut app::App);

        let openers: [(&str, Opener); 5] = [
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
        ];

        for (surface, open) in openers {
            let mut application = fresh();
            open(&mut application);

            // Asserted, because a surface that failed to open would make every
            // claim below pass for the wrong reason.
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

        // And the converse, or "every hint is dark" would be satisfiable by a bar
        // that is always dark. The language cell shares the keyboard on purpose.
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
}
