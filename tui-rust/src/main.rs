//! mtx-tui — a terminal front-end for MKVToolNix.
//!
//! Not interactive yet. What works today: connect to `mkvtoolnix-core`, add
//! files, and render the result. That is deliberately a whole vertical slice
//! rather than a pretty shell over nothing -- the state on screen comes from the
//! core, through the protocol, with no merge logic on this side.

mod core;
mod layout;
mod model;
mod preview;
mod ui;

use std::path::{Path, PathBuf};

use clap::Parser;
use serde_json::json;

use core::client::Client;
use layout::Layout;
use model::State;

#[derive(Parser)]
#[command(about = "A terminal front-end for MKVToolNix", version)]
struct Options {
    /// Media files to add.
    files: Vec<PathBuf>,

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
}

fn main() -> std::process::ExitCode {
    let options = Options::parse();
    let (width, height) = parse_size(&options.size);

    if options.preview {
        println!("{}", preview::render_to_text(&preview::sample_state(), &Layout::default(), width, height));
        return std::process::ExitCode::SUCCESS;
    }

    match run(&options, width, height) {
        Ok(frame) => {
            println!("{frame}");
            std::process::ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("mtx-tui: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(options: &Options, width: u16, height: u16) -> Result<String, String> {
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

    let frame = preview::render_state(&state, &Layout::default(), width, height);

    client.shutdown();
    let _ = std::fs::remove_dir_all(&scratch);

    Ok(frame)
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
