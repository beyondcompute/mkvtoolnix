//! mkvtui — a terminal front-end for MKVToolNix.

mod cover_preview;

use std::path::{Path, PathBuf};

use clap::Parser;
use mkvtui::core::client::Client;
use mkvtui::layout::Layout;
use mkvtui::model::State;
use mkvtui::session::describe;
use mkvtui::{preview, runtime, theme, wire};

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
        return match runtime::report_keys() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("mkvtui: {message}");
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
            eprintln!("mkvtui: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Per-run scratch directory removed on drop (distinct from `paths::viewing`, which outlives the process).
struct Scratch(PathBuf);

impl Scratch {
    fn made() -> Result<Self, String> {
        let path = mkvtui::paths::create_private_temp_dir("mkvtui")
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
fn core_env(isolated: bool, scratch: &Path) -> Result<Vec<(&'static str, String)>, String> {
    if !isolated {
        return Ok(Vec::new());
    }

    let config = scratch.join("prefs.ini");
    let scratch_str = scratch.to_str().ok_or_else(|| {
        format!(
            "non-UTF-8 scratch path is not supported: {}",
            scratch.display()
        )
    })?;
    let config_str = config.to_str().ok_or_else(|| {
        format!(
            "non-UTF-8 config path is not supported: {}",
            config.display()
        )
    })?;
    Ok(vec![
        ("MTXCORE_TEST_MODE", "1".to_owned()),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch_str.to_owned()),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config_str.to_owned()),
    ])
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

    let owned_env = core_env(options.isolated || !is_interactive, scratch)?;
    let env: Vec<(&str, &str)> = owned_env
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();

    let core_cwd = std::env::current_dir().unwrap_or_else(|_| scratch.to_path_buf());
    let mut client = Client::spawn(&binary, &env, &core_cwd).map_err(|e| e.to_string())?;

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
    let supports_add_files_attachments = greeting
        .capabilities
        .iter()
        .any(|name| name == "addFilesAttachments");
    let supports_extract = greeting.capabilities.iter().any(|name| name == "extract");
    let supports_extract_subtitle = greeting
        .capabilities
        .iter()
        .any(|name| name == "extractSubtitle");

    let (state, opening_directory, project_path, startup_notice): (
        State,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = if options.files.is_empty() {
        let state = client
            .ask(wire::WholeState {})
            .map_err(|e| describe(&client, e))?;
        (state, None, None, None)
    } else {
        let mut paths = Vec::with_capacity(options.files.len());
        for p in &options.files {
            let Some(utf8) = p.to_str() else {
                return Err(format!("non-UTF-8 path is not supported: {}", p.display()));
            };
            paths.push(mkvtui::paths::absolutize(utf8));
        }

        // Use `merge.open` for a single `.mtxcfg` argument (matching the interactive Open dialog);
        // otherwise `merge.new` establishes initial media files without entering the undo stack.
        let opening_directory = initial_opening_directory(&paths);
        if paths.len() == 1 && mkvtui::paths::is_configuration(&paths[0]) {
            let path = paths.into_iter().next().expect("checked len == 1");
            let state = client
                .ask(wire::OpenConfig { path: path.clone() })
                .map_err(|e| describe(&client, e))?;
            (state, opening_directory, Some(path), None)
        } else {
            let added = client
                .ask(wire::NewConfig { paths })
                .map_err(|e| describe(&client, e))?;
            let notice = (!added.notices.is_empty()).then(|| added.notices.join(" · "));
            (added.state, opening_directory, None, notice)
        }
    };

    let diagnostic_layout = Layout::default();
    let track = options.cursor.min(state.tracks.len().saturating_sub(1));

    if options.inspect {
        let schema = client
            .ask(wire::TrackSchema {})
            .map(|s| s.properties)
            .unwrap_or_default();
        let text = preview::inspect_with_schema(&state, &schema, &diagnostic_layout, width, mode);
        client.shutdown();
        return Ok(Some(text));
    }

    if options.once {
        let schema = client
            .ask(wire::TrackSchema {})
            .map(|s| s.properties)
            .unwrap_or_default();
        let row = preview::row_for_track(&state, track).unwrap_or(0);
        let frame = preview::render_state_with_schema(
            &state,
            &schema,
            &diagnostic_layout,
            width,
            height,
            row,
        );
        client.shutdown();
        return Ok(Some(frame));
    }

    // Best-effort sidecar start; machines without an encoder keep `e` dimmed/informative.
    let (encoder, encoders) = mkvtui::encoder::start(scratch);

    let outcome = runtime::interactive(
        client,
        encoder,
        encoders,
        state,
        opening_directory,
        project_path,
        startup_notice,
        mode,
        !options.no_measure,
        scratch,
        supports_cover_art,
        supports_add_files_attachments,
        supports_extract,
        supports_extract_subtitle,
    );
    outcome.map(|()| None)
}

/// Initial directory for the Open dialog when starting from command-line files.
fn initial_opening_directory(paths: &[String]) -> Option<String> {
    paths.last().and_then(|path| {
        let parent = Path::new(path).parent()?;
        let shown = parent.to_str()?;
        Some(match shown {
            "" | "." => format!(".{}", std::path::MAIN_SEPARATOR),
            _ => mkvtui::paths::with_separator(parent),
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

fn default_core_path() -> PathBuf {
    let exe = std::env::current_exe().ok();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    core_path_for(exe.as_deref(), root)
}

fn core_path_for(exe: Option<&Path>, manifest_root: Option<&Path>) -> PathBuf {
    let bin = format!("mkvtoolnix-core{}", std::env::consts::EXE_SUFFIX);
    if let Some(sibling) = exe
        .and_then(|path| path.canonicalize().ok().or_else(|| Some(path.to_path_buf())))
        .and_then(|path| path.parent().map(|dir| dir.join(&bin)))
        .filter(|path| path.is_file())
    {
        return sibling;
    }

    manifest_root
        .map(|root| root.join("src/mkvtoolnix-core").join(&bin))
        .unwrap_or_default()
}

fn parse_size(text: &str) -> (u16, u16) {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
        .unwrap_or((100, 24))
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
        let options = Options::try_parse_from(["mkvtui", "--theme", "light", "--theme-probe"])
            .expect("valid theme options");

        assert_eq!(
            selected_theme(options.theme),
            ("--theme", theme::Mode::Light)
        );
    }

    #[test]
    fn an_unknown_cli_theme_is_an_error() {
        assert!(Options::try_parse_from(["mkvtui", "--theme", "sepia"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn default_core_path_prefers_bundled_sibling_through_symlink() {
        let root = tempfile::tempdir().expect("a temporary root");
        let bundle = root.path().join("libexec/mkvtui");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bundle).expect("bundle dir");
        std::fs::create_dir_all(&bin).expect("bin dir");

        let real_tui = bundle.join("mkvtui");
        let bundled_core = bundle.join("mkvtoolnix-core");
        let link = bin.join("mkvtui");
        std::fs::write(&real_tui, []).expect("stand-in mkvtui");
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
    fn normal_interactive_runs_do_not_force_test_mode_env() {
        let scratch = Path::new("/tmp/example-scratch");
        assert!(
            core_env(false, scratch)
                .expect("non-isolated env")
                .is_empty(),
            "normal interactive runs must inherit user settings/cache and caller env"
        );

        let isolated = core_env(true, scratch).expect("isolated env");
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
