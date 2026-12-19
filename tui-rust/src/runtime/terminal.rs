//! Raw-mode terminal session, Kitty keyboard diagnostics, and the interactive event loop.

use crossterm::event::{KeyCode, KeyModifiers};
use std::path::Path;

use crate::command::Request;
use crate::core::client::Client;
use crate::model::State;
use crate::session::{apply, drain_encoder, drain_notifications, languages};
use crate::{app, keys, session, theme, wire};

use super::dispatch::Host;
use super::external::{externalize, hand_to_the_desktop};
use super::stage::Stage;

struct LiveTerminalHost<'a, B: ratatui::backend::Backend> {
    terminal: &'a mut ratatui::Terminal<B>,
    client: &'a mut Client,
    encoder: &'a mut Option<Client>,
    encoder_startup: &'a mut Option<crate::encoder::BackgroundStart>,
    scratch: &'a Path,
}

fn poll_encoder_startup(
    encoder: &mut Option<Client>,
    startup: &mut Option<crate::encoder::BackgroundStart>,
    application: &mut app::App,
) -> bool {
    let Some((client, encoders)) = startup
        .as_mut()
        .and_then(crate::encoder::BackgroundStart::try_take)
    else {
        return false;
    };
    *startup = None;
    *encoder = client;
    application.learn_encoders(encoders);
    true
}

fn wait_encoder_startup(
    encoder: &mut Option<Client>,
    startup: &mut Option<crate::encoder::BackgroundStart>,
    application: &mut app::App,
) {
    let Some((client, encoders)) = startup
        .as_mut()
        .and_then(crate::encoder::BackgroundStart::wait_take)
    else {
        return;
    };
    *startup = None;
    *encoder = client;
    application.learn_encoders(encoders);
}

impl<B: ratatui::backend::Backend> Host for LiveTerminalHost<'_, B> {
    fn apply(
        &mut self,
        application: &mut app::App,
        request: Request,
        reordering: &mut Option<wire::MoveCheckpoint>,
    ) {
        if self.encoder_startup.is_some()
            && matches!(
                request,
                Request::ProbeSource { .. }
                    | Request::Encode { .. }
                    | Request::AbortEncode
                    | Request::LoadAllEncoders
            )
        {
            wait_encoder_startup(self.encoder, self.encoder_startup, application);
        }
        apply(self.client, self.encoder, application, request, reordering);
    }

    fn languages(&mut self, query: &str) -> Result<Vec<crate::model::Language>, String> {
        languages(self.client, query)
    }

    fn externalize(&mut self, application: &mut app::App, request: Request) -> Option<Request> {
        externalize(self.terminal, self.client, self.scratch, application, request)
    }

    fn view(&mut self, application: &mut app::App, request: Request) -> Option<Request> {
        hand_to_the_desktop(self.client, application, request)
    }

    fn drain(&mut self, application: &mut app::App) -> bool {
        poll_encoder_startup(self.encoder, self.encoder_startup, application);
        drain_encoder(self.client, self.encoder, application);
        drain_notifications(self.client, application)
    }

    fn draw(&mut self, draw: &mut dyn FnMut(&mut ratatui::Frame)) {
        let _ = self.terminal.draw(|frame| draw(frame));
    }
}

/// Requests the Kitty keyboard enhancement protocol for unambiguous modifiers and release events.
fn request_unambiguous_keys() -> bool {
    keys::push_keyboard_enhancement()
}

fn release_unambiguous_keys() {
    keys::pop_keyboard_enhancement();
}

#[cfg(unix)]
mod signals {
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicBool, Ordering};

    static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_termination_signal(_sig: libc::c_int) {
        TERMINATION_REQUESTED.store(true, Ordering::SeqCst);
    }

    pub fn requested() -> bool {
        TERMINATION_REQUESTED.load(Ordering::SeqCst)
    }

    pub struct Guard {
        prev_term: Option<libc::sigaction>,
        prev_hup: Option<libc::sigaction>,
    }

    impl Guard {
        pub fn install() -> Self {
            TERMINATION_REQUESTED.store(false, Ordering::SeqCst);
            Self {
                prev_term: install_handler(libc::SIGTERM),
                prev_hup: install_handler(libc::SIGHUP),
            }
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(prev) = self.prev_term {
                // SAFETY: `prev` came verbatim from `libc::sigaction`.
                unsafe { libc::sigaction(libc::SIGTERM, &prev, std::ptr::null_mut()) };
            }
            if let Some(prev) = self.prev_hup {
                // SAFETY: `prev` came verbatim from `libc::sigaction`.
                unsafe { libc::sigaction(libc::SIGHUP, &prev, std::ptr::null_mut()) };
            }
        }
    }

    fn install_handler(signal: libc::c_int) -> Option<libc::sigaction> {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handle_termination_signal as *const () as usize;
        // Leave SA_RESTART clear so poll/read wakes up promptly on EINTR.
        action.sa_flags = 0;
        unsafe { libc::sigemptyset(&mut action.sa_mask) };

        let mut prev = MaybeUninit::<libc::sigaction>::uninit();
        // SAFETY: valid initialized `sigaction` struct and stack `prev` pointer.
        if unsafe { libc::sigaction(signal, &action, prev.as_mut_ptr()) } == 0 {
            Some(unsafe { prev.assume_init() })
        } else {
            None
        }
    }
}

#[cfg(not(unix))]
mod signals {
    pub fn requested() -> bool {
        false
    }

    pub struct Guard;

    impl Guard {
        pub fn install() -> Self {
            Self
        }
    }
}

/// Prints raw key events as delivered by the terminal (`--keys`).
pub fn report_keys() -> Result<(), String> {
    use crossterm::event::{self, Event};

    struct ReportKeysGuard;
    impl Drop for ReportKeysGuard {
        fn drop(&mut self) {
            release_unambiguous_keys();
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }

    crossterm::terminal::enable_raw_mode()
        .map_err(|e| format!("--keys needs to run in a terminal, not a pipe ({e})"))?;
    let _guard = ReportKeysGuard;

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
        match event::read() {
            Ok(Event::Key(key)) => {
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

                if key.code == KeyCode::Char('q')
                    || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL)
                {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    Ok(())
}

/// Takes over the terminal and runs the interactive event loop until quit.
#[allow(clippy::too_many_arguments)]
pub fn interactive(
    mut client: Client,
    encoder_startup: crate::encoder::BackgroundStart,
    state: State,
    opening_directory: Option<String>,
    project_path: Option<String>,
    startup_notice: Option<String>,
    mode: theme::Mode,
    measure: bool,
    scratch: &Path,
) -> Result<(), String> {
    use crossterm::event;
    use crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    };
    use crossterm::terminal::{
        disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
    };
    use ratatui::backend::CrosstermBackend;
    use ratatui::Terminal;

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_unambiguous_keys();
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(
            std::io::stdout(),
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen
        );
        previous_hook(info);
    }));

    let _signal_guard = signals::Guard::install();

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
    let _ = crossterm::execute!(out, EnableMouseCapture, EnableBracketedPaste);

    let mut terminal = match Terminal::new(CrosstermBackend::new(out)) {
        Ok(terminal) => terminal,
        Err(error) => {
            release_unambiguous_keys();
            let _ = disable_raw_mode();
            let mut out = std::io::stdout();
            let _ = crossterm::execute!(
                out,
                DisableBracketedPaste,
                DisableMouseCapture,
                LeaveAlternateScreen
            );
            return Err(error.to_string());
        }
    };
    let mut application = app::App::starting_from(state, opening_directory);
    if let Some(project_path) = project_path {
        application.remember_project_path(project_path);
    }

    let mut encoder: Option<Client> = None;
    let mut encoder_startup = Some(encoder_startup);
    application.learn_encoders(app::Encoders::Starting);
    application.learn_desktop(crate::viewer::desktop());
    if !signals::requested() {
        application.knows_media(session::media_extensions(&mut client));
        application.learn_schema(
            client
                .ask(wire::TrackSchema {})
                .map(|schema| schema.properties)
                .unwrap_or_default(),
        );
    }

    let mut stage = Stage::new(application, theme::Theme::of(mode));
    let started_at = std::time::Instant::now();
    stage.app.measuring(measure);
    if !signals::requested() && !stage.app.state.files.is_empty() {
        session::measure(&mut client, &mut stage.app);
    }
    if let Some(notice) = startup_notice {
        stage.app.set_notice(notice);
    }

    const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
    let mut watched_at = std::time::Instant::now();

    poll_encoder_startup(&mut encoder, &mut encoder_startup, &mut stage.app);

    let outcome = loop {
        if signals::requested() {
            break Ok(());
        }

        poll_encoder_startup(&mut encoder, &mut encoder_startup, &mut stage.app);

        stage.elapsed_ms = started_at.elapsed().as_millis();
        stage.now_ms = app::Message::now();

        if let Err(error) = stage.render(&mut terminal) {
            break Err(error);
        }

        let wait = if encoder_startup.is_some() {
            std::time::Duration::from_millis(50)
        } else if stage.app.activity().is_busy() || !stage.app.spinning().is_empty() {
            std::time::Duration::from_millis(80)
        } else {
            std::time::Duration::from_millis(120)
        };
        match event::poll(wait) {
            Ok(false) => {
                let mut host = LiveTerminalHost {
                    terminal: &mut terminal,
                    client: &mut client,
                    encoder: &mut encoder,
                    encoder_startup: &mut encoder_startup,
                    scratch,
                };
                if stage.step_tick(&mut host) {
                    continue;
                }

                if watched_at.elapsed() >= WATCH_EVERY {
                    watched_at = std::time::Instant::now();
                    let incomplete: std::collections::HashSet<String> = stage
                        .app
                        .state
                        .files
                        .iter()
                        .filter(|file| file.is_incomplete() || file.is_missing())
                        .map(|file| file.id.clone())
                        .collect();

                    match client.ask(wire::WholeState {}) {
                        Ok(state) => {
                            let completed = !incomplete.is_empty()
                                && state.files.iter().any(|file| {
                                    file.completeness == crate::model::FileCompleteness::Complete
                                        && incomplete.contains(&file.id)
                                });
                            stage.app.adopt(state);
                            if completed {
                                session::measure(&mut client, &mut stage.app);
                            }
                        }
                        Err(error) => stage.app.set_error(error.user_message()),
                    }
                }

                continue;
            }
            Err(error) => {
                if signals::requested() {
                    break Ok(());
                }
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(error.to_string());
            }
            Ok(true) => {}
        }

        let event = match event::read() {
            Ok(event) => event,
            Err(error) => {
                if signals::requested() {
                    break Ok(());
                }
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(error.to_string());
            }
        };

        stage.elapsed_ms = started_at.elapsed().as_millis();
        stage.now_ms = app::Message::now();
        let mut host = LiveTerminalHost {
            terminal: &mut terminal,
            client: &mut client,
            encoder: &mut encoder,
            encoder_startup: &mut encoder_startup,
            scratch,
        };
        stage.step_event(event, &mut host);

        if !stage.app.running {
            break Ok(());
        }
    };

    release_unambiguous_keys();
    let raw_err = disable_raw_mode().err().map(|e| e.to_string());
    let screen_err = crossterm::execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    )
    .err()
    .map(|e| e.to_string());
    let cleanup = match (raw_err, screen_err) {
        (None, None) => Ok(()),
        (Some(e), _) | (None, Some(e)) => Err(e),
    };

    if let Some(mut startup) = encoder_startup.take() {
        startup.shutdown();
    }
    if let Some(encoder) = encoder.as_mut() {
        encoder.shutdown();
    }
    client.shutdown();

    outcome.and(cleanup)
}
