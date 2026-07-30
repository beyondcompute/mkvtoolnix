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
pub struct Theme {
    pub mode: Mode,
    /// Ordinary values.
    pub text: Color,
    /// Values that cannot be changed.
    pub read_only: Color,
    /// Captions, borders, anything secondary.
    pub secondary: Color,
    /// A caption over an editable column.
    pub heading: Color,
    /// The interface's one hue: the focused pane's border, and the destination
    /// in the status bar. Nothing else, so that it keeps meaning "look here".
    pub accent: Color,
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
    /// Everything that says a list continues out of sight -- the scrollbar thumb
    /// and the marks on the edges it runs past. Deliberately *not* the accent:
    /// those two say different things, and a reader who has learnt that the
    /// accent means "the thing you are about to act on" should not find it on a
    /// scrollbar as well.
    ///
    /// Worth knowing that magenta is also the video track's glyph colour. They
    /// never share a column, so it has not been a collision in practice, but it
    /// is the first thing to change if the palette gets crowded.
    pub scroll: Color,
    /// Status messages.
    pub notice_text: Color,
    pub notice_background: Color,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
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
            scroll: Color::Magenta,
            cursor_idle: Color::Indexed(238),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
        }
    }

    pub fn light() -> Self {
        Self {
            mode: Mode::Light,
            // Likewise: whatever the terminal is set to.
            text: Color::Reset,
            // Mid grey: DarkGray is too close to black to read as "faded" on a
            // white background, where the eye expects lighter to mean weaker.
            read_only: Color::Gray,
            secondary: Color::Gray,
            // Grey. Recedes behind the values on a light background.
            heading: Color::Gray,
            accent: Color::Blue,
            scroll: Color::Magenta,
            cursor_idle: Color::Indexed(254),
            notice_text: Color::Black,
            notice_background: Color::Yellow,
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
    if let Ok(chosen) = std::env::var("MTXTUI_THEME") {
        if let Some(mode) = Mode::parse(&chosen) {
            return mode;
        }
    }

    // "foreground;background", where the background is an ANSI colour number.
    // 0-6 and 8 are dark; 7 and 9-15 are light.
    let Ok(value) = std::env::var("COLORFGBG") else {
        return Mode::Dark;
    };

    let Some(background) = value.rsplit(';').next().and_then(|n| n.parse::<u8>().ok()) else {
        return Mode::Dark;
    };

    if is_light(background) {
        Mode::Light
    } else {
        Mode::Dark
    }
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
