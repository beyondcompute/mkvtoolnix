//! Colours, as two named sets rather than one compromise.
//!
//! The earlier approach used only *relative* styling — `Color::Reset`, `DIM`,
//! `REVERSED` — so that one set of styles would render sensibly whatever the
//! terminal's background. That works, but it rules out any absolute colour: on
//! a dark terminal "black text" is invisible, so black can never be used even
//! when it is exactly right on a light one.
//!
//! Knowing which mode we are in lifts that restriction. A theme states its
//! colours outright, and the two differ where the difference matters.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy)]
// Not `#[non_exhaustive]`, which clippy suggests here: that seals a struct
// against other *crates*, and everything in this application is one crate. A
// private field seals it against other *modules*, which is where the mistake
// would be made.
#[allow(clippy::manual_non_exhaustive)]
pub struct Theme {
    /// Private, and that is the whole reason it exists: a struct with a private
    /// field cannot be written as a literal outside its own module, so
    /// `Theme { mode: Mode::Light, ..Theme::dark() }` -- a light theme wearing
    /// the dark palette -- stops being something anyone can write. `Theme::of`
    /// is the way in, and it is what pairs a mode with its colours.
    _sealed: (),
    pub mode: Mode,
    /// Ordinary values.
    pub text: Color,
    /// Values that cannot be changed.
    pub read_only: Color,
    /// Captions, borders, anything secondary.
    pub secondary: Color,
    /// A caption over an editable column.
    pub heading: Color,
    /// The focused pane's border.
    pub accent: Color,
    /// The file that is about to be written.
    ///
    /// Its own hue rather than the accent's. The two answer different questions
    /// -- "which pane am I in" and "what am I about to produce" -- and while
    /// they shared a colour, the second was easy to read as more of the first.
    /// Green because it is the output, and because nothing else here is green.
    pub destination: Color,
    /// The cursor row while its pane is not the focused one.
    ///
    /// A band rather than a full reverse: the properties pane describes whatever
    /// row this is, so losing it while reading that pane loses the link between
    /// the two. Quieter than the focused cursor, because two full-strength
    /// cursors on one screen is two answers to "where am I".
    ///
    /// The one place this file uses a 256-colour index rather than an ANSI name,
    /// and deliberately. The rule elsewhere is about *text*: a fixed foreground
    /// is unreadable on the wrong background. This is a background, and the two
    /// ANSI greys are the wrong distances -- 8 is nearly the dark theme's own
    /// background and 7 is nearly the light theme's foreground. What is wanted
    /// is a shade just off the terminal's own, which the greyscale ramp has and
    /// the sixteen colours do not.
    pub cursor_idle: Color,
    /// The band under the cursor in the pane that *has* focus.
    ///
    /// A band rather than a reverse. Reversing turned the row's text into the
    /// background colour -- white on a grey slab, where every other row in the
    /// table is black on white -- so the row you are working on was the one row
    /// written in a different colour from everything else. One step louder than
    /// `cursor_idle` says the same thing without changing the alphabet.
    pub cursor_focused: Color,
    /// Status messages: a transient thing the application is telling you.
    pub notice_text: Color,
    pub notice_background: Color,
    /// Something wrong with the data itself, rather than with what you just did.
    ///
    /// A separate pair from the notice one, and deliberately red rather than
    /// yellow: a status message interrupts and goes away, while a file that is
    /// not all there is a fact about the file that stays true. One hue for both
    /// the mark and the figures it refers to, so the two read as one statement
    /// rather than as two decorations.
    pub alert: Color,
    pub alert_text: Color,
    pub alert_background: Color,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            _sealed: (),
            mode: Mode::Dark,
            // The terminal's own foreground, whatever the user set it to.
            // Overriding this with a fixed grey was a mistake: it dulled every
            // value on screen in order to leave headroom for a brighter
            // heading, which is not a trade worth making with someone else's
            // colour scheme.
            text: Color::Reset,
            read_only: Color::DarkGray,
            secondary: Color::DarkGray,
            // Brighter than the text it sits over, which is the direction that
            // reads as emphasis on a dark background.
            heading: Color::DarkGray,
            accent: Color::Cyan,
            destination: Color::Indexed(114),
            cursor_idle: Color::Indexed(238),
            cursor_focused: Color::Indexed(243),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
            // Bright enough to carry on a dark ground without glowing: a
            // straight red disappears into a dark terminal's own black.
            alert: Color::Indexed(203),
            alert_text: Color::Indexed(224),
            alert_background: Color::Indexed(52),
        }
    }

    pub fn light() -> Self {
        Self {
            _sealed: (),
            mode: Mode::Light,
            // Likewise: whatever the terminal is set to.
            text: Color::Reset,
            // Numbered rather than named, because the ANSI greys are at the
            // wrong distances on white: 7 is so pale it reads as washed out
            // rather than as secondary, and 8 is so dark it reads as ordinary
            // text. The greyscale ramp has the middle these want.
            //
            // Three different greys, because they are three different jobs:
            // a value you cannot edit is still a value to read, a border is
            // furniture, and a heading is the darkest of the three because it
            // has to be found before what it labels.
            read_only: Color::Indexed(242),
            secondary: Color::Indexed(247),
            heading: Color::Indexed(238),
            // A blue-leaning teal rather than ANSI blue. Terminal.app renders
            // blue distinctly purple, and on white it reads as a violet frame
            // rather than as "this pane is live". Numbered for the same reason
            // as the greys above: the sixteen have no blue-green that survives a
            // white background -- 6 is too pale and 4 is the purple being
            // avoided.
            accent: Color::Indexed(31),
            // A leaf green: enough blue in it not to be the signal green of a
            // passing test, dark enough to read on white.
            destination: Color::Indexed(28),
            cursor_idle: Color::Indexed(254),
            cursor_focused: Color::Indexed(250),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
            // Dark enough to read as red on white rather than as pink, and its
            // ground pale enough that black-red text sits on it comfortably.
            alert: Color::Indexed(124),
            alert_text: Color::Indexed(88),
            alert_background: Color::Indexed(224),
        }
    }

    pub fn of(mode: Mode) -> Self {
        match mode {
            Mode::Dark => Self::dark(),
            Mode::Light => Self::light(),
        }
    }

    pub fn normal(&self) -> Style {
        Style::default().fg(self.text)
    }

    pub fn dim(&self) -> Style {
        Style::default().fg(self.secondary)
    }

    pub fn read_only(&self) -> Style {
        Style::default().fg(self.read_only)
    }

    /// A caption over a column whose cells can be edited. Bold as well as
    /// coloured: bold survives a terminal whose palette makes the two greys
    /// closer than intended.
    pub fn heading(&self) -> Style {
        Style::default().fg(self.heading).add_modifier(Modifier::BOLD)
    }

    /// The cursor. Reversed rather than a fixed pair of colours, because
    /// swapping foreground and background is right in either mode and cannot
    /// collide with whatever the cell already is.
    pub fn cursor(&self) -> Style {
        Style::default().add_modifier(Modifier::REVERSED)
    }

    pub fn notice(&self) -> Style {
        Style::default().fg(self.notice_text).bg(self.notice_background)
    }
}

/// Which mode the terminal appears to be in.
///
/// `COLORFGBG` is the only signal available without asking the terminal and
/// waiting for a reply. Querying with OSC 11 is more widely supported but needs
/// a write, a read with a timeout, and special handling under tmux and over
/// ssh — worth adding if the guess proves wrong often, and not before.
///
/// Dark is the default because it is what most terminals ship as, and because
/// being wrong there is the milder failure: the dark theme on a light terminal
/// is drab, whereas the light theme on a dark one is glaring.
/// Asks the terminal what colour its background is, and works out which theme
/// that means.
///
/// This is the detection that works. COLORFGBG below is a urxvt convention that
/// a handful of terminals copied and Terminal.app and iTerm2 do not; OSC 11 is
/// answered by essentially everything modern, and answers with the actual
/// colour rather than a palette index.
///
/// Three things make it fiddly, and all three are why it lives apart from
/// `detect`:
///
/// * The reply arrives on stdin, so the terminal has to be in raw mode or the
///   line discipline holds it until Enter and echoes it onto the screen.
/// * A terminal that does not implement OSC 11 says *nothing at all* rather
///   than refusing, so the read needs a deadline. A blocking read would hang
///   until the user pressed a key -- and would then eat that keypress.
/// * It is I/O, and `detect` is called from tests.
#[cfg(unix)]
pub fn query_background() -> Option<Mode> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    let mut terminal = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;

    // Raw mode for the duration, so the reply is readable rather than buffered
    // into a line nobody will complete.
    crossterm::terminal::enable_raw_mode().ok()?;
    let outcome = (|| {
        terminal.write_all(b"\x1b]11;?\x07").ok()?;
        terminal.flush().ok()?;

        let fd = terminal.as_raw_fd();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
        let mut reply = Vec::new();

        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return None;
            }

            let mut poller = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: one initialised pollfd, and a count that matches it.
            let ready = unsafe { libc::poll(&mut poller, 1, left.as_millis() as libc::c_int) };
            if ready <= 0 {
                return None;
            }

            let mut chunk = [0u8; 64];
            match terminal.read(&mut chunk) {
                Ok(0) | Err(_) => return None,
                Ok(read) => reply.extend_from_slice(&chunk[..read]),
            }

            // BEL or ST ends it, depending on the terminal.
            if reply.contains(&0x07) || reply.windows(2).any(|pair| pair == [0x1b, b'\\']) {
                return parse_background(&String::from_utf8_lossy(&reply));
            }
        }
    })();
    let _ = crossterm::terminal::disable_raw_mode();

    outcome
}

#[cfg(not(unix))]
pub fn query_background() -> Option<Mode> {
    None
}

/// Reads "\x1b]11;rgb:1c1c/1c1c/1c1c" and decides light or dark.
///
/// Components are one to four hex digits wide and terminals differ on which
/// they send, so each is scaled by its own width rather than assumed to be two
/// bytes -- "rgb:f/f/f" and "rgb:ffff/ffff/ffff" are the same white.
pub fn parse_background(reply: &str) -> Option<Mode> {
    let body = reply.split("rgb:").nth(1)?;
    let mut components = body.split('/').map(str::trim);

    let mut channel = || -> Option<f64> {
        let digits: String = components.next()?.chars().take_while(char::is_ascii_hexdigit).collect();
        if digits.is_empty() {
            return None;
        }

        let value = u32::from_str_radix(&digits, 16).ok()? as f64;
        let full = (16u64.pow(digits.len() as u32) - 1) as f64;
        Some(value / full)
    };

    let (red, green, blue) = (channel()?, channel()?, channel()?);

    // Relative luminance, the sRGB weights. A mid grey lands near 0.5 and could
    // go either way; erring towards dark keeps the previous behaviour for the
    // ambiguous case rather than flipping it.
    let luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue;

    Some(if luminance > 0.5 { Mode::Light } else { Mode::Dark })
}

/// The theme to use, from an explicit choice if there is one and a guess if not.
///
/// The guess is bad and cannot be made good from inside this function. COLORFGBG
/// is a urxvt convention that a handful of terminals copied; Terminal.app and
/// iTerm2 do not set it, so every user of those got the dark theme regardless of
/// what they were actually looking at -- which is exactly what happened here,
/// and it meant every colour decision was being judged against the wrong theme.
///
/// Asking the terminal directly (OSC 11) is the real answer and needs a raw-mode
/// read with a deadline, since a terminal that does not implement it says
/// nothing at all. Until that exists, an explicit choice is what makes the app
/// usable on a light terminal: MTXTUI_THEME=light, or --theme light.
pub fn detect() -> Mode {
    detected().1
}

/// The same, with the reason. For `--theme-probe`, so "why is it dark" is
/// answerable without reading this file.
pub fn detected() -> (&'static str, Mode) {
    if let Ok(chosen) = std::env::var("MTXTUI_THEME") {
        if let Some(mode) = Mode::parse(&chosen) {
            return ("MTXTUI_THEME", mode);
        }
    }

    // Before COLORFGBG, because it asks rather than guesses.
    if let Some(mode) = query_background() {
        return ("the terminal's own background (OSC 11)", mode);
    }

    // "foreground;background", where the background is an ANSI colour number.
    // 0-6 and 8 are dark; 7 and 9-15 are light.
    let Ok(value) = std::env::var("COLORFGBG") else {
        return ("nothing -- neither the terminal nor the environment said", Mode::Dark);
    };

    let Some(background) = value.rsplit(';').next().and_then(|n| n.parse::<u8>().ok()) else {
        return ("COLORFGBG, which did not parse", Mode::Dark);
    };

    ("COLORFGBG", if is_light(background) { Mode::Light } else { Mode::Dark })
}

impl Mode {
    /// From a name, for the flag and the environment variable. Anything else is
    /// no answer rather than a wrong one, so a typo falls through to the guess
    /// instead of silently choosing.
    pub fn parse(name: &str) -> Option<Mode> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Mode::Light),
            "dark" => Some(Mode::Dark),
            _ => None,
        }
    }
}

/// ANSI colour 7 is light grey and 9-15 are the bright half of the palette;
/// everything else is a dark background.
fn is_light(background: u8) -> bool {
    background == 7 || background >= 9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_colour_becomes_a_theme() {
        // What the terminals actually send.
        assert_eq!(parse_background("\x1b]11;rgb:ffff/ffff/ffff\x07"), Some(Mode::Light), "white");
        assert_eq!(parse_background("\x1b]11;rgb:0000/0000/0000\x1b\\"), Some(Mode::Dark), "black");
        assert_eq!(parse_background("\x1b]11;rgb:1c1c/1c1c/1c1c\x07"), Some(Mode::Dark), "a dark grey");
        assert_eq!(parse_background("\x1b]11;rgb:fdfd/f6f6/e3e3\x07"), Some(Mode::Light), "solarized light");
        assert_eq!(parse_background("\x1b]11;rgb:0000/2b2b/3636\x07"), Some(Mode::Dark), "solarized dark");

        // Green is most of luminance and blue is almost none, so neither a
        // bright blue nor a dark green may be judged by brightness alone.
        assert_eq!(parse_background("\x1b]11;rgb:0000/0000/ffff\x07"), Some(Mode::Dark), "pure blue is dark");
        assert_eq!(parse_background("\x1b]11;rgb:0000/ffff/0000\x07"), Some(Mode::Light), "pure green is light");
    }

    #[test]
    fn components_are_scaled_by_their_own_width() {
        // Terminals differ on how many hex digits they send, and "f" and "ffff"
        // are the same white. Reading both as 15/65535 would call white black.
        for digits in ["f", "ff", "fff", "ffff"] {
            let reply = format!("\x1b]11;rgb:{digits}/{digits}/{digits}\x07");
            assert_eq!(parse_background(&reply), Some(Mode::Light), "{digits} should be white");
        }
    }

    #[test]
    fn a_reply_that_is_not_one_is_no_answer() {
        // Nothing, or something else entirely: better to fall through to the
        // next source than to invent a theme from noise.
        assert_eq!(parse_background(""), None);
        assert_eq!(parse_background("\x1b]11;?\x07"), None, "our own question echoed back");
        assert_eq!(parse_background("\x1b]11;rgb:zz/zz/zz\x07"), None);
        assert_eq!(parse_background("\x1b]11;rgb:ffff/ffff\x07"), None, "two components is not a colour");
    }

    #[test]
    fn an_explicit_theme_beats_the_guess() {
        assert_eq!(Mode::parse("light"), Some(Mode::Light));
        assert_eq!(Mode::parse("Dark"), Some(Mode::Dark));
        assert_eq!(Mode::parse("  LIGHT "), Some(Mode::Light));

        // A typo is no answer rather than a wrong one: it falls through to the
        // guess instead of silently choosing the opposite of what was meant.
        assert_eq!(Mode::parse("lite"), None);
        assert_eq!(Mode::parse(""), None);
    }

    #[test]
    fn ordinary_text_is_the_terminals_own_foreground() {
        // Not a colour of ours. Someone chose their terminal's foreground; a
        // front-end that repaints every value in a grey of its own is
        // second-guessing that for no reason.
        for theme in [Theme::dark(), Theme::light()] {
            assert_eq!(theme.text, Color::Reset, "in {:?} mode", theme.mode);
        }
    }

    #[test]
    fn the_two_themes_differ_where_it_matters() {
        // The greys are where they must differ: a grey that reads as "faded"
        // against black is nearly invisible against white, and the other way
        // round.
        assert_ne!(Theme::dark().read_only, Theme::light().read_only);
        assert_ne!(Theme::dark().secondary, Theme::light().secondary);
    }

    #[test]
    fn a_heading_is_distinguishable_from_the_text_it_sits_over() {
        // By colour or by weight. On a light background the text is already the
        // darkest thing there is, so a heading has nowhere darker to go and the
        // difference has to be bold -- which is why this checks the rendered
        // style rather than the colour alone.
        for theme in [Theme::dark(), Theme::light()] {
            let heading = theme.heading();
            let text = theme.normal();

            assert!(
                heading.fg != text.fg || heading.add_modifier.contains(Modifier::BOLD),
                "a caption is indistinguishable from a value in {:?} mode",
                theme.mode
            );
            assert_ne!(heading.fg, text.fg, "a caption should recede, not match");
        }
    }

    #[test]
    fn read_only_is_always_a_different_colour_from_ordinary_text() {
        // This one cannot fall back to weight: it marks values, and making some
        // values bold would read as emphasis rather than as "fixed".
        for theme in [Theme::dark(), Theme::light()] {
            assert_ne!(theme.read_only, theme.text, "in {:?} mode", theme.mode);
        }
    }

    #[test]
    fn colorfgbg_is_read_when_it_is_there_and_guessed_at_when_not() {
        // The parsing, tested directly rather than through the environment,
        // which a test cannot set without racing every other test.
        fn mode_for(value: &str) -> Mode {
            match value.rsplit(';').next().and_then(|n| n.parse::<u8>().ok()) {
                Some(background) if is_light(background) => Mode::Light,
                _ => Mode::Dark,
            }
        }

        assert_eq!(mode_for("15;0"), Mode::Dark, "white on black");
        assert_eq!(mode_for("0;15"), Mode::Light, "black on white");
        assert_eq!(mode_for("0;7"), Mode::Light, "black on light grey");
        assert_eq!(mode_for("nonsense"), Mode::Dark, "an unparseable value guesses dark");
    }
}
