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
                Request::ProbeSource { .. } | Request::Encode { .. } | Request::AbortEncode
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

    static TERMINATE: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_termination_signal(_sig: libc::c_int) {
        TERMINATE.store(true, Ordering::Release);
    }

    pub fn requested() -> bool {
        TERMINATE.load(Ordering::Acquire)
    }

    pub struct Guard {
        prev_term: Option<libc::sigaction>,
        prev_hup: Option<libc::sigaction>,
    }

    impl Guard {
        pub fn install() -> Self {
            TERMINATE.store(false, Ordering::Release);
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

/// Restores previous `SIGTERM`/`SIGHUP` handlers when dropped.
pub struct SignalGuard(#[allow(dead_code)] signals::Guard);

impl SignalGuard {
    /// Installs termination handlers without `SA_RESTART`.
    pub fn install() -> Self {
        Self(signals::Guard::install())
    }
}

/// Result of polling the terminal for input while guarding against PTY hangups.
#[derive(Debug)]
pub enum PollOutcome {
    /// An input event was read from the terminal.
    Event(crossterm::event::Event),
    /// The poll deadline elapsed with no input.
    Timeout,
    /// A termination signal, watchdog trigger, or PTY EOF/hangup was observed.
    Terminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyPollAction {
    Continue,
    Backoff(std::time::Duration),
    Exit,
}

const FAST_EMPTY_BACKOFF_AFTER: u32 = 4;
const FAST_EMPTY_EXIT_AFTER: u32 = 16;
const FAST_EMPTY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(10);

fn classify_empty_poll(
    elapsed: std::time::Duration,
    wait: std::time::Duration,
    fast_streak: &mut u32,
    hung_up: bool,
) -> EmptyPollAction {
    if hung_up {
        return EmptyPollAction::Exit;
    }
    if elapsed >= wait / 2 {
        *fast_streak = 0;
        return EmptyPollAction::Continue;
    }
    *fast_streak = fast_streak.saturating_add(1);
    if *fast_streak >= FAST_EMPTY_EXIT_AFTER {
        EmptyPollAction::Exit
    } else if *fast_streak >= FAST_EMPTY_BACKOFF_AFTER {
        EmptyPollAction::Backoff(FAST_EMPTY_BACKOFF)
    } else {
        EmptyPollAction::Continue
    }
}

fn classify_io_error(error: std::io::Error) -> std::io::Result<PollOutcome> {
    if signals::requested() || stdin_pty_hung_up() {
        Ok(PollOutcome::Terminate)
    } else if error.kind() == std::io::ErrorKind::Interrupted {
        Ok(PollOutcome::Timeout)
    } else {
        Err(error)
    }
}

#[cfg(unix)]
enum StdinWait {
    Ready,
    Timeout,
    Interrupted,
    Hangup,
}

#[cfg(unix)]
fn wait_stdin(remaining: std::time::Duration) -> std::io::Result<StdinWait> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
    let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if ready < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(StdinWait::Interrupted)
        } else {
            Err(err)
        };
    }
    if ready == 0 {
        return Ok(StdinWait::Timeout);
    }

    if (pfd.revents & libc::POLLNVAL) != 0 {
        // On Darwin, poll(2) reports POLLNVAL on a valid open /dev/tty fd.
        if unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_GETFD) } < 0 {
            return Ok(StdinWait::Hangup);
        }
        return match select_stdin_readable(remaining) {
            Ok(true) => Ok(StdinWait::Ready),
            Ok(false) => Ok(StdinWait::Timeout),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                Ok(StdinWait::Interrupted)
            }
            Err(err) => Err(err),
        };
    }
    if (pfd.revents & (libc::POLLHUP | libc::POLLERR)) != 0 {
        return Ok(StdinWait::Hangup);
    }
    if (pfd.revents & libc::POLLIN) == 0 {
        return Ok(StdinWait::Timeout);
    }
    Ok(StdinWait::Ready)
}

#[cfg(unix)]
fn stdin_pty_hung_up() -> bool {
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 0 {
        return false;
    }
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
    if ready <= 0 {
        return false;
    }
    if (pfd.revents & libc::POLLNVAL) != 0 {
        return unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_GETFD) } < 0;
    }
    if (pfd.revents & (libc::POLLHUP | libc::POLLERR)) != 0 {
        return true;
    }
    if (pfd.revents & libc::POLLIN) != 0 {
        let mut available: libc::c_int = 0;
        if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &mut available) } == 0
            && available == 0
        {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn terminal_window_size() -> Option<(u16, u16)> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ as _, &mut ws) } == 0
        && ws.ws_col > 0
        && ws.ws_row > 0
    {
        Some((ws.ws_col, ws.ws_row))
    } else {
        None
    }
}

#[cfg(unix)]
fn select_stdin_readable(remaining: std::time::Duration) -> std::io::Result<bool> {
    let fd = libc::STDIN_FILENO;
    if fd < 0 || (fd as usize) >= libc::FD_SETSIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "stdin fd exceeds FD_SETSIZE",
        ));
    }
    let mut rfds: libc::fd_set = unsafe { std::mem::zeroed() };
    unsafe {
        libc::FD_ZERO(&mut rfds);
        libc::FD_SET(fd, &mut rfds);
    }
    let mut tv = libc::timeval {
        tv_sec: remaining.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
        tv_usec: remaining.subsec_micros() as libc::suseconds_t,
    };
    let ready = unsafe {
        libc::select(
            fd + 1,
            &mut rfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut tv,
        )
    };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(ready > 0)
}

#[cfg(not(unix))]
fn stdin_pty_hung_up() -> bool {
    false
}

#[cfg(unix)]
const ESC_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(25);

/// Polls terminal events while exiting cleanly on signals, PTY hangup, or tight EOF spins.
#[derive(Debug)]
pub struct TerminalPoller {
    fast_empty_streak: u32,
    #[cfg(unix)]
    parser: super::vt_input::VtParser,
    #[cfg(unix)]
    esc_since: Option<std::time::Instant>,
    #[cfg(unix)]
    last_size: Option<(u16, u16)>,
}

impl Default for TerminalPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalPoller {
    /// Creates a new poller with empty spin tracking state.
    pub fn new() -> Self {
        Self {
            fast_empty_streak: 0,
            #[cfg(unix)]
            parser: super::vt_input::VtParser::new(),
            #[cfg(unix)]
            esc_since: None,
            #[cfg(unix)]
            last_size: terminal_window_size(),
        }
    }

    fn handle_empty_poll(
        &mut self,
        elapsed: std::time::Duration,
        wait: std::time::Duration,
    ) -> PollOutcome {
        match classify_empty_poll(elapsed, wait, &mut self.fast_empty_streak, stdin_pty_hung_up()) {
            EmptyPollAction::Exit => PollOutcome::Terminate,
            EmptyPollAction::Backoff(delay) => {
                std::thread::sleep(delay);
                PollOutcome::Timeout
            }
            EmptyPollAction::Continue => PollOutcome::Timeout,
        }
    }

    #[cfg(unix)]
    fn take_resize_event(&mut self) -> Option<crossterm::event::Event> {
        let size = terminal_window_size()?;
        if self.last_size == Some(size) {
            return None;
        }
        self.last_size = Some(size);
        Some(crossterm::event::Event::Resize(size.0, size.1))
    }

    #[cfg(unix)]
    fn update_esc_timer(&mut self, now: std::time::Instant) {
        if self.parser.has_pending_escape() {
            self.esc_since.get_or_insert(now);
        } else {
            self.esc_since = None;
        }
    }

    #[cfg(unix)]
    fn pop_parsed_event(&mut self) -> Option<crossterm::event::Event> {
        let ev = self.parser.next_event()?;
        if !self.parser.has_pending_escape() {
            self.esc_since = None;
        }
        Some(ev)
    }

    #[cfg(unix)]
    fn poll_unix_tty(&mut self, wait: std::time::Duration) -> std::io::Result<PollOutcome> {
        use std::time::Instant;

        if let Some(ev) = self.pop_parsed_event() {
            return Ok(PollOutcome::Event(ev));
        }
        if signals::requested() {
            return Ok(PollOutcome::Terminate);
        }
        if let Some(ev) = self.take_resize_event() {
            return Ok(PollOutcome::Event(ev));
        }

        let deadline = Instant::now() + wait;
        let mut buf = [0u8; 4096];
        loop {
            if signals::requested() {
                return Ok(PollOutcome::Terminate);
            }

            let now = Instant::now();
            let esc_left = if self.parser.has_pending_escape() {
                let started = *self.esc_since.get_or_insert(now);
                let left = ESC_TIMEOUT.saturating_sub(now.saturating_duration_since(started));
                if left.is_zero() {
                    self.parser.flush_escape();
                    self.esc_since = None;
                    if let Some(ev) = self.pop_parsed_event() {
                        return Ok(PollOutcome::Event(ev));
                    }
                    None
                } else {
                    Some(left)
                }
            } else {
                self.esc_since = None;
                None
            };

            let remaining = deadline.saturating_duration_since(Instant::now());
            let step_wait = esc_left.map_or(remaining, |left| remaining.min(left));

            match wait_stdin(step_wait)? {
                StdinWait::Hangup => return Ok(PollOutcome::Terminate),
                StdinWait::Timeout => {
                    let now = Instant::now();
                    if self.parser.has_pending_escape()
                        && let Some(started) = self.esc_since
                        && now.saturating_duration_since(started) >= ESC_TIMEOUT
                    {
                        self.parser.flush_escape();
                        self.esc_since = None;
                        if let Some(ev) = self.pop_parsed_event() {
                            return Ok(PollOutcome::Event(ev));
                        }
                    }
                    if now >= deadline {
                        return Ok(self
                            .take_resize_event()
                            .map_or(PollOutcome::Timeout, PollOutcome::Event));
                    }
                }
                StdinWait::Interrupted => {
                    if signals::requested() {
                        return Ok(PollOutcome::Terminate);
                    }
                    if let Some(ev) = self.take_resize_event() {
                        return Ok(PollOutcome::Event(ev));
                    }
                    if Instant::now() >= deadline {
                        return Ok(PollOutcome::Timeout);
                    }
                }
                StdinWait::Ready => {
                    let n = unsafe {
                        libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len())
                    };
                    if n == 0 {
                        return Ok(PollOutcome::Terminate);
                    }
                    if n < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.kind() == std::io::ErrorKind::Interrupted
                            || err.kind() == std::io::ErrorKind::WouldBlock
                        {
                            continue;
                        }
                        return classify_io_error(err);
                    }
                    self.fast_empty_streak = 0;
                    self.parser.feed(&buf[..n as usize]);
                    self.update_esc_timer(Instant::now());
                    if let Some(ev) = self.pop_parsed_event() {
                        return Ok(PollOutcome::Event(ev));
                    }
                }
            }
        }
    }

    /// Waits up to `wait` for a terminal event, returning [`PollOutcome::Terminate`]
    /// on `SIGTERM`/`SIGHUP`, watchdog expiry, PTY hangup, or repeated zero-time empty polls.
    pub fn poll(&mut self, wait: std::time::Duration) -> std::io::Result<PollOutcome> {
        use crossterm::event;

        if signals::requested() || stdin_pty_hung_up() {
            return Ok(PollOutcome::Terminate);
        }

        #[cfg(unix)]
        if unsafe { libc::isatty(libc::STDIN_FILENO) } != 0 {
            return self.poll_unix_tty(wait);
        }

        let started = std::time::Instant::now();
        match event::poll(wait) {
            Ok(true) => match event::read() {
                Ok(ev) => {
                    self.fast_empty_streak = 0;
                    Ok(PollOutcome::Event(ev))
                }
                Err(error) => classify_io_error(error),
            },
            Ok(false) => Ok(self.handle_empty_poll(started.elapsed(), wait)),
            Err(error) => classify_io_error(error),
        }
    }
}

/// Prints raw key events as delivered by the terminal (`--keys`).
pub fn report_keys() -> Result<(), String> {
    use crossterm::event::Event;

    struct ReportKeysGuard;
    impl Drop for ReportKeysGuard {
        fn drop(&mut self) {
            release_unambiguous_keys();
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }

    let _signal_guard = SignalGuard::install();
    if signals::requested() || stdin_pty_hung_up() {
        return Ok(());
    }
    crossterm::terminal::enable_raw_mode()
        .map_err(|e| format!("--keys needs to run in a terminal, not a pipe ({e})"))?;
    let _guard = ReportKeysGuard;

    let enhanced = if !signals::requested() && !stdin_pty_hung_up() {
        request_unambiguous_keys()
    } else {
        false
    };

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

    let mut poller = TerminalPoller::new();
    loop {
        match poller.poll(std::time::Duration::from_millis(120)) {
            Ok(PollOutcome::Terminate) => break,
            Ok(PollOutcome::Timeout) => continue,
            Ok(PollOutcome::Event(Event::Key(key))) => {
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
            Ok(PollOutcome::Event(_)) => {}
            Err(_) => break,
        }
    }

    Ok(())
}

static TERMINAL_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PANIC_HOOK_INSTALLED: std::sync::Once = std::sync::Once::new();

fn restore_terminal(flush_stdin: bool) -> Result<(), String> {
    use crossterm::event::DisableBracketedPaste;
    use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};
    use std::sync::atomic::Ordering;

    if !TERMINAL_ACTIVE.swap(false, Ordering::AcqRel) {
        return Ok(());
    }

    release_unambiguous_keys();
    let mut out = std::io::stdout();
    let paste_err = crossterm::execute!(out, DisableBracketedPaste).err();
    let mouse_err = keys::disable_mouse_capture(&mut out).err();
    let screen_err = crossterm::execute!(out, LeaveAlternateScreen).err();

    #[cfg(unix)]
    if flush_stdin {
        // Discard queued mouse/escape bytes so a crash cannot dump them onto the shell prompt.
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
        }
    }
    #[cfg(not(unix))]
    let _ = flush_stdin;

    // Disable raw mode last so escape sequences above stay unbuffered and ECHO stays off until reset.
    let raw_err = disable_raw_mode().err();

    paste_err
        .or(mouse_err)
        .or(screen_err)
        .or(raw_err)
        .map_or(Ok(()), |e| Err(e.to_string()))
}

struct InteractiveTerminalGuard;

impl Drop for InteractiveTerminalGuard {
    fn drop(&mut self) {
        let _ = restore_terminal(false);
    }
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
    use crossterm::event::EnableBracketedPaste;
    use crossterm::terminal::{enable_raw_mode, EnterAlternateScreen};
    use ratatui::backend::CrosstermBackend;
    use ratatui::Terminal;
    use std::sync::atomic::Ordering;

    PANIC_HOOK_INSTALLED.call_once(|| {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = restore_terminal(true);
            previous_hook(info);
        }));
    });

    let _signal_guard = SignalGuard::install();
    if signals::requested() || stdin_pty_hung_up() {
        return Ok(());
    }

    enable_raw_mode().map_err(|e| {
        format!("this needs a terminal; try --once to render a single frame instead ({e})")
    })?;
    TERMINAL_ACTIVE.store(true, Ordering::Release);
    let _terminal_guard = InteractiveTerminalGuard;

    if !signals::requested() && !stdin_pty_hung_up() {
        request_unambiguous_keys();
    }
    let mut out = std::io::stdout();
    if let Err(error) = crossterm::execute!(out, EnterAlternateScreen) {
        let _ = restore_terminal(false);
        return Err(error.to_string());
    }
    let _ = keys::enable_mouse_capture(&mut out);
    let _ = crossterm::execute!(out, EnableBracketedPaste);

    let mut terminal = match Terminal::new(CrosstermBackend::new(out)) {
        Ok(terminal) => terminal,
        Err(error) => {
            let _ = restore_terminal(false);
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

    let mut poller = TerminalPoller::new();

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
        let event = match poller.poll(wait) {
            Ok(PollOutcome::Terminate) => break Ok(()),
            Ok(PollOutcome::Timeout) => {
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
            Ok(PollOutcome::Event(event)) => event,
            Err(error) => break Err(error.to_string()),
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

    let cleanup = restore_terminal(false);

    if let Some(mut startup) = encoder_startup.take() {
        startup.shutdown();
    }
    if let Some(encoder) = encoder.as_mut() {
        encoder.shutdown();
    }
    client.shutdown();

    outcome.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::{
        EmptyPollAction, FAST_EMPTY_BACKOFF, FAST_EMPTY_BACKOFF_AFTER, FAST_EMPTY_EXIT_AFTER,
        classify_empty_poll,
    };
    use std::time::Duration;

    #[test]
    fn classify_empty_poll_handles_hangup_backoff_spin_exit_and_reset() {
        let wait = Duration::from_millis(120);
        let mut streak = 0;

        // Normal timeout clears streak and continues without delay.
        assert_eq!(
            classify_empty_poll(Duration::from_millis(118), wait, &mut streak, false),
            EmptyPollAction::Continue
        );
        assert_eq!(streak, 0);

        // Immediate hangup exits on the very first poll.
        assert_eq!(
            classify_empty_poll(Duration::from_millis(118), wait, &mut streak, true),
            EmptyPollAction::Exit
        );

        // Consecutive fast empty polls trigger backoff, then exit.
        for expected_streak in 1..FAST_EMPTY_EXIT_AFTER {
            let action = classify_empty_poll(Duration::ZERO, wait, &mut streak, false);
            assert_eq!(streak, expected_streak);
            if expected_streak < FAST_EMPTY_BACKOFF_AFTER {
                assert_eq!(action, EmptyPollAction::Continue);
            } else {
                assert_eq!(action, EmptyPollAction::Backoff(FAST_EMPTY_BACKOFF));
            }
        }
        assert_eq!(
            classify_empty_poll(Duration::ZERO, wait, &mut streak, false),
            EmptyPollAction::Exit
        );

        // A normal timeout resets the spin streak.
        assert_eq!(
            classify_empty_poll(Duration::from_millis(80), wait, &mut streak, false),
            EmptyPollAction::Continue
        );
        assert_eq!(streak, 0);
    }
}
