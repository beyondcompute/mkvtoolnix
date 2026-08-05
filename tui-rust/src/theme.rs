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

/// Every colour here is chosen by rule rather than by eye, and the rule is:
///
///  * three neutral steps -- `strong`, `muted`, `subtle` -- from the greyscale
///    ramp, picked for a target contrast against a representative ground (a
///    dark terminal is taken as #1c1c1c and a light one as #eeeeee, both
///    conservative, so the real contrast is better than the computed one);
///  * one step per hue -- accent, destination, alert -- taken as the cube colour
///    nearest that hue which clears 4.5:1 against the same ground;
///  * a role binds to a step. It never picks its own colour.
///
/// The rule exists because the alternative is what was here before: a dozen
/// colours added one at a time, each answering a complaint, with no
/// relationship between them and no way to say what the next one should be.
/// Three greys that meant three different things and read as one, and a light
/// theme whose captions sat at 2.68:1 -- unreadable, and nobody noticed because
/// nothing checked.
///
/// `themes_meet_their_contrast_targets` is that check, and it is why this cannot
/// drift back.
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
    /// The ground under a cell that *can* be.
    ///
    /// One step off the terminal's own, so a column you can act on reads as a
    /// lane rather than as a highlight. A terminal can do this where a GUI
    /// settles for dimming everything else, and marking what is live is a
    /// kinder signal than greying what is not: the greyed cells still carry the
    /// values you came to read.
    pub editable_ground: Color,
    /// The bar between two editable cells, drawn on the lane rather than in a
    /// column of its own.
    ///
    /// White, in both themes, by instruction.
    ///
    /// `Indexed(231)` rather than `Rgb(255, 255, 255)`: index 231 is the white
    /// corner of the 256-colour cube, and Terminal.app -- which is 256-colour
    /// only -- approximates a 24-bit white into a grey. Nor `Indexed(255)`,
    /// which is the top of the *greyscale ramp* and is `#eeeeee`, not white.
    pub divider: Color,
    /// What a value on the editable lane is written in.
    ///
    /// Set with the lane, never left to the terminal. `text` is `Color::Reset`
    /// -- deliberately, so ordinary text is whatever the user's scheme says --
    /// but the moment we paint a background we own both halves of the contrast.
    /// Left alone, a light terminal foreground landed on the light theme's lane
    /// and the tick all but vanished.
    pub editable_text: Color,

    /// The blue the chapters and tags glyphs are drawn in.
    ///
    /// Per theme, unlike the other glyph hues, because blue is the one the
    /// sixteen ANSI colours do not give in a form that survives both grounds:
    /// plain blue is navy and vanishes on a dark terminal, and the bright one
    /// comes out violet in several common profiles -- Terminal.app's among them.
    pub glyph_blue: Color,
    /// The frame of a pane that is not the one you are working in.
    ///
    /// Nearer the page than any colour carrying text, and deliberately: a border
    /// is furniture, findable rather than read. Not checked against the text
    /// contrast floor for the same reason -- holding it to a ratio meant for
    /// words is what made every unfocused frame as loud as its own captions.
    pub border_idle: Color,

    /// Captions, borders, anything secondary.
    pub secondary: Color,
    /// A track that is not going into the output.
    ///
    /// Its own hue rather than a grey, and this is the second attempt. The
    /// first dimmed the row -- `secondary` -- which never reached the screen:
    /// every cell overwrites the foreground afterwards (`read_only` for the
    /// ones you cannot change, `editable_text` for the ones you can), and on
    /// both themes `secondary` and `read_only` are the same colour anyway. The
    /// comment saying the row was dimmed outlived the effect by months.
    ///
    /// A hue survives that, because it is applied last and on purpose. Red
    /// because "not in the output" is the one destructive-looking state in the
    /// table, and because nothing else here is red except an actual alert.
    pub excluded: Color,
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
    /// The lane, where the row is already wearing a band.
    ///
    /// One step further from the page than the band itself, so the editable
    /// cells stay visible on the row you are actually working on. Skipping the
    /// lane there was the obvious thing and the wrong one: the row you are on is
    /// the row whose cells you are about to change, and it was the only row that
    /// would not say which ones those were.
    pub cursor_focused_lane: Color,
    pub cursor_idle_lane: Color,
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
            read_only: Color::Indexed(245),
            editable_ground: Color::Indexed(237),
            editable_text: Color::Indexed(231),
            divider: Color::Indexed(231),
            // Light enough to carry on a dark ground. 19 is navy: on black it is
            // barely a shade off the background.
            glyph_blue: Color::Indexed(33),
            border_idle: Color::Indexed(240),
            secondary: Color::Indexed(245),
            // The dimmest red that clears every floor below -- searched for
            // rather than guessed at, twice now, because the 256-colour cube
            // does not read off the index. Dusty rather than bright. It has two jobs that pull apart: it
            // must be findable, and it must be quieter than the rows that *are*
            // going into the output -- a dropped track is the row you are not
            // interested in. The first try was Indexed(217), a pink lighter
            // than the page's own text, which made the excluded rows the
            // loudest thing on the screen and said the opposite.
            //
            // It cannot go much darker either: the tints a row can be wearing
            // -- the editable lane, the cursor bands -- are lighter than the
            // page on this theme, so a deep red clears the page and vanishes on
            // everything drawn over it.
            excluded: Color::Indexed(181),
            // Brighter than the text it sits over, which is the direction that
            // reads as emphasis on a dark background.
            heading: Color::Indexed(245),
            accent: Color::Indexed(45),
            destination: Color::Indexed(34),
            cursor_idle: Color::Indexed(238),
            cursor_idle_lane: Color::Indexed(241),
            cursor_focused: Color::Indexed(243),
            cursor_focused_lane: Color::Indexed(246),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
            // Bright enough to carry on a dark ground without glowing: a
            // straight red disappears into a dark terminal's own black.
            alert: Color::Indexed(167),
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
            // Dark, for the same reason the dark theme's is pale: it has to
            // hold up over the tints, which on white are darker than the page.
            // The lightest red that does, so that it stays quieter than the
            // near-black the kept rows are written in.
            excluded: Color::Indexed(124),
            read_only: Color::Indexed(241),
            editable_ground: Color::Indexed(252),
            editable_text: Color::Indexed(232),
            divider: Color::Indexed(231),
            glyph_blue: Color::Indexed(19),
            border_idle: Color::Indexed(250),
            secondary: Color::Indexed(241),
            heading: Color::Indexed(241),
            // A blue-leaning teal rather than ANSI blue. Terminal.app renders
            // blue distinctly purple, and on white it reads as a violet frame
            // rather than as "this pane is live". Numbered for the same reason
            // as the greys above: the sixteen have no blue-green that survives a
            // white background -- 6 is too pale and 4 is the purple being
            // avoided.
            accent: Color::Indexed(23),
            // A leaf green: enough blue in it not to be the signal green of a
            // passing test, dark enough to read on white.
            destination: Color::Indexed(22),
            cursor_idle: Color::Indexed(251),
            cursor_idle_lane: Color::Indexed(248),
            cursor_focused: Color::Indexed(247),
            cursor_focused_lane: Color::Indexed(244),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
            // Dark enough to read as red on white rather than as pink, and its
            // ground pale enough that black-red text sits on it comfortably.
            alert: Color::Indexed(160),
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

    pub fn divider(&self) -> Style {
        Style::default().fg(self.divider).add_modifier(Modifier::BOLD)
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
mod contrast {
    use super::*;

    /// The 256-colour cube, as sRGB.
    fn rgb(colour: Color) -> Option<(f64, f64, f64)> {
        let index = match colour {
            Color::Indexed(index) => index,
            Color::Black => 16,
            Color::Yellow => 11,
            // Reset is the terminal's own colour, which is the user's business
            // and not ours to check.
            _ => return None,
        };

        let value = |v: u8| f64::from(v);

        Some(match index {
            0..=15 => {
                let base: [(u8, u8, u8); 16] = [
                    (0, 0, 0), (128, 0, 0), (0, 128, 0), (128, 128, 0),
                    (0, 0, 128), (128, 0, 128), (0, 128, 128), (192, 192, 192),
                    (128, 128, 128), (255, 0, 0), (0, 255, 0), (255, 255, 0),
                    (0, 0, 255), (255, 0, 255), (0, 255, 255), (255, 255, 255),
                ];
                let (r, g, b) = base[index as usize];
                (value(r), value(g), value(b))
            }
            16..=231 => {
                let steps = [0u8, 95, 135, 175, 215, 255];
                let at = index - 16;
                (
                    value(steps[(at / 36) as usize]),
                    value(steps[((at / 6) % 6) as usize]),
                    value(steps[(at % 6) as usize]),
                )
            }
            _ => {
                let grey = value(8 + (index - 232) * 10);
                (grey, grey, grey)
            }
        })
    }

    fn luminance(colour: Color) -> Option<f64> {
        let channel = |v: f64| {
            let v = v / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let (r, g, b) = rgb(colour)?;

        Some(0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b))
    }

    fn ratio(a: Color, b: Color) -> Option<f64> {
        let (a, b) = (luminance(a)?, luminance(b)?);
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };

        Some((hi + 0.05) / (lo + 0.05))
    }

    /// What the palette is built against, and what it is checked against.
    ///
    /// Not pure black and pure white: a real dark terminal is nearer #1c1c1c and
    /// a real light one nearer #eeeeee, and computing against the extremes
    /// flatters every colour. These are the conservative grounds, so the
    /// contrast a user actually gets is better than the number here.
    const DARK_GROUND: Color = Color::Indexed(234);
    const LIGHT_GROUND: Color = Color::Indexed(255);

    /// Every colour that carries text clears the ratio text needs, on the ground
    /// it is drawn against.
    ///
    /// This test is the reason the palette can stay a palette. The state it
    /// replaced had a dozen colours added one at a time, and the light theme's
    /// captions sat at 2.68:1 -- unreadable, for months, because nothing looked.
    #[test]
    fn themes_meet_their_contrast_targets() {
        for (theme, ground, which) in
            [(Theme::dark(), DARK_GROUND, "dark"), (Theme::light(), LIGHT_GROUND, "light")]
        {
            for (name, colour, floor) in [
                ("secondary", theme.secondary, 4.5),
                ("read_only", theme.read_only, 4.5),
                ("heading", theme.heading, 4.5),
                ("accent", theme.accent, 4.5),
                ("destination", theme.destination, 4.5),
                ("alert", theme.alert, 4.5),
                ("excluded", theme.excluded, 4.5),
            ] {
                let got = ratio(colour, ground).unwrap_or(f64::INFINITY);
                assert!(got >= floor, "{which} {name}: {got:.2}:1, wants {floor}");
            }

            // `excluded` is the one text colour that has to clear the floor on
            // more than the page, because the row it colours is also a row you
            // can edit and a row you can put the cursor on -- so it is drawn
            // over the tints as often as over the page.
            //
            // The focused band is not in the list. Nothing clears 4.5 on it:
            // it is a light grey on the dark theme, and the ordinary text over
            // it manages 4.05. Holding one colour to a bar the whole design
            // misses would be picking a worse red to satisfy a number.
            for (name, ground, floor) in [
                // 3:1 rather than 4.5. Text over these still has to be read,
                // but the hue is not what makes it readable -- the tint under
                // it is a lighter ground than the page, which is the direction
                // that helps. Held to 4.5 the colour has to be bright enough to
                // out-shout the kept rows, which is the fault this replaced.
                ("the editable lane", theme.editable_ground, 3.0),
                // Lower, and on purpose. Over a cursor band the hue is not the
                // only thing saying the track is dropped -- the empty tick in
                // the copy column is, and the properties pane spells it out --
                // so this is a state signal rather than the text's legibility,
                // which is the bar non-text contrast is set at. Held to 4.5 it
                // would force a red pale enough to stop reading as red.
                ("the idle cursor band", theme.cursor_idle, 3.0),
                ("the idle lane", theme.cursor_idle_lane, 3.0),
            ] {
                let got = ratio(theme.excluded, ground).unwrap_or(f64::INFINITY);
                assert!(got >= floor, "{which} excluded on {name}: {got:.2}:1, wants {floor}");
            }

            // Pairs that bring their own ground.
            //
            // Anywhere we paint a background we owe a foreground: `text` is
            // `Color::Reset`, so leaving one out puts the user's own terminal
            // colour on our grey. That is how the tick on the editable lane came
            // to be near-invisible under one theme and fine under the other.
            for (name, fg, bg) in [
                ("alert", theme.alert_text, theme.alert_background),
                ("notice", theme.notice_text, theme.notice_background),
                ("editable lane", theme.editable_text, theme.editable_ground),
            ] {
                let got = ratio(fg, bg).unwrap_or(f64::INFINITY);
                assert!(got >= 4.5, "{which} {name} pair: {got:.2}:1");
            }

            // The grounds that sit under ordinary text have two bounds, and only
            // one of them was ever checked.
            //
            // A ceiling, so a tint stays a tint rather than becoming a slab. And
            // a floor, which is the one that was missing: `editable_ground` sat
            // at 1.10:1 in the light theme and 1.13:1 in the dark one -- the
            // faintest thing in the palette, on the lane that has to be seen on
            // every row. Nothing failed, because nothing asked.
            for (name, tint) in [("editable", theme.editable_ground), ("cursor idle", theme.cursor_idle)] {
                let got = ratio(tint, ground).unwrap_or(1.0);
                assert!(got >= 1.3, "{which} {name} ground is {got:.2}:1 from the page -- invisible");
                assert!(got <= 2.0, "{which} {name} ground is {got:.2}:1 from the page -- too loud for a tint");
            }

            // A lane has to be visible over the band it sits on, or the row the
            // cursor is on is the one row that will not say which of its cells
            // can be changed. Visible, and no more: it is still a ground under
            // text, not a second cursor.
            for (name, band, lane) in [
                ("focused", theme.cursor_focused, theme.cursor_focused_lane),
                ("idle", theme.cursor_idle, theme.cursor_idle_lane),
            ] {
                let got = ratio(lane, band).unwrap_or(1.0);
                assert!(got >= 1.10, "{which} {name} lane is {got:.2}:1 from its band -- invisible");
                assert!(got <= 1.8, "{which} {name} lane is {got:.2}:1 from its band -- a second cursor");
            }
        }
    }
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
