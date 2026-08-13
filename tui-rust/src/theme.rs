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

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Dark,
    Light,
}

/// How strongly the row containing a cell is marked.
///
/// Kept here rather than in the table renderer because a cursor is a complete
/// foreground/background treatment. Passing the state to the theme prevents a
/// renderer from painting one of the cursor backgrounds and accidentally
/// leaving a foreground chosen for the page underneath it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorState {
    None,
    Idle,
    Focused,
}

impl CursorState {
    pub fn for_row(cursor: bool, focused: bool) -> Self {
        match (cursor, focused) {
            (false, _) => Self::None,
            (true, false) => Self::Idle,
            (true, true) => Self::Focused,
        }
    }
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
    editable_ground: Color,
    /// The band under a bar hint that opens a surface.
    ///
    /// Its own colour rather than the editable lane's, which it borrowed at
    /// first: the lane is a ground under a table of values and is deliberately
    /// one step off the page, while this has to be found in a row of small grey
    /// words. Measured against `editable_text`, which is what it carries --
    /// there is room to go lighter still on the dark theme, and 243 is where
    /// the 4.5 floor stops it.
    handover_ground: Color,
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
    editable_text: Color,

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
    cursor_idle: Color,
    /// The band under a row being dragged. Lighter than either cursor band, so
    /// that a row in the hand reads as lifted off the page rather than as
    /// selected on it.
    held: Color,
    /// The lane, where the row is already wearing a band.
    ///
    /// One step further from the page than the band itself, so the editable
    /// cells stay visible on the row you are actually working on. Skipping the
    /// lane there was the obvious thing and the wrong one: the row you are on is
    /// the row whose cells you are about to change, and it was the only row that
    /// would not say which ones those were.
    cursor_focused_lane: Color,
    cursor_idle_lane: Color,
    /// The band under the cursor in the pane that *has* focus.
    ///
    /// A band rather than a reverse. Reversing turned the row's text into the
    /// background colour -- white on a grey slab, where every other row in the
    /// table is black on white -- so the row you are working on was the one row
    /// written in a different colour from everything else. One step louder than
    /// `cursor_idle` says the same thing without changing the alphabet.
    cursor_focused: Color,
    /// Text on any cursor band or lane.
    ///
    /// Cursor grounds are ours, so their foreground cannot remain
    /// `Color::Reset`. This also replaces the read-only grey on the cursor row:
    /// the absence of an editable lane still carries that distinction there.
    cursor_text: Color,
    /// Status messages: a transient thing the application is telling you.
    notice_text: Color,
    notice_background: Color,
    /// Something wrong with the data itself, rather than with what you just did.
    ///
    /// A separate pair from the notice one, and deliberately red rather than
    /// yellow: a status message interrupts and goes away, while a file that is
    /// not all there is a fact about the file that stays true. One hue for both
    /// the mark and the figures it refers to, so the two read as one statement
    /// rather than as two decorations.
    pub alert: Color,
    alert_text: Color,
    alert_background: Color,
    /// Text in the cell that is actively accepting input.
    ///
    /// This is not `editable_text`: the ordinary editable lane and the accent
    /// ground run in opposite luminance directions in both themes.
    accent_text: Color,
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
            handover_ground: Color::Indexed(241),
            editable_text: Color::Indexed(231),
            divider: Color::Indexed(231),
            // Light enough to carry on a dark ground. 19 is navy: on black it is
            // barely a shade off the background.
            glyph_blue: Color::Indexed(33),
            border_idle: Color::Indexed(240),
            secondary: Color::Indexed(245),
            // Brighter than the text it sits over, which is the direction that
            // reads as emphasis on a dark background.
            heading: Color::Indexed(245),
            accent: Color::Indexed(45),
            destination: Color::Indexed(34),
            cursor_idle: Color::Indexed(238),
            // Past both cursor bands, and off the grey ramp: a row in the hand is
            // not a row you are on, and on the dark theme the greys between 238
            // and the page are too close to tell apart.
            held: Color::Indexed(24),
            cursor_idle_lane: Color::Indexed(241),
            // Kept dark enough that the explicit white cursor text clears 4.5:1
            // on the band and on its lighter editable lane.
            cursor_focused: Color::Indexed(240),
            cursor_focused_lane: Color::Indexed(243),
            cursor_text: Color::Indexed(231),
            // Cube colours rather than the remappable ANSI pair: once both a
            // foreground and a background are painted, the contrast is ours.
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
            // Bright enough to carry on a dark ground without glowing: a
            // straight red disappears into a dark terminal's own black.
            alert: Color::Indexed(167),
            alert_text: Color::Indexed(224),
            alert_background: Color::Indexed(52),
            accent_text: Color::Indexed(232),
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
            read_only: Color::Indexed(241),
            editable_ground: Color::Indexed(252),
            handover_ground: Color::Indexed(253),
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
            // A step past the focused cursor rather than short of it: on white,
            // "lifted" has to be *more* than the band the row already wears.
            held: Color::Indexed(153),
            cursor_idle_lane: Color::Indexed(248),
            cursor_focused: Color::Indexed(247),
            cursor_focused_lane: Color::Indexed(244),
            cursor_text: Color::Indexed(232),
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
            // Dark enough to read as red on white rather than as pink, and its
            // ground pale enough that black-red text sits on it comfortably.
            alert: Color::Indexed(160),
            alert_text: Color::Indexed(88),
            alert_background: Color::Indexed(224),
            accent_text: Color::Indexed(231),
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

    /// The base treatment for a table row.
    pub fn row(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.normal(),
            CursorState::Idle => Style::default().fg(self.cursor_text).bg(self.cursor_idle),
            CursorState::Focused => Style::default()
                .fg(self.cursor_text)
                .bg(self.cursor_focused),
        }
    }

    /// A row in the hand: picked up by the pointer and being carried.
    ///
    /// A band of its own rather than the cursor's, and lighter than it, because a
    /// dragged row *is* the cursor row -- the cursor goes with what it carries --
    /// so the two bands would otherwise be the same band and say nothing extra.
    /// Lifting is what the drag has to show, and the two glyphs it had were a
    /// mark in a lane nobody was looking at.
    pub fn held_row(&self) -> Style {
        Style::default()
            .fg(self.cursor_text)
            .bg(self.held)
            .add_modifier(Modifier::BOLD)
    }

    /// A value that cannot be changed, in or out of a cursor row.
    pub fn read_only_cell(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.read_only(),
            _ => self.row(cursor),
        }
    }

    /// An effective value that comes from an edit rather than from the source.
    ///
    /// The value itself carries the distinction: no punctuation that changes a
    /// column's width, and no label whose meaning has to be learnt. On a cursor
    /// band its checked text colour wins; away from one the pane's accent and
    /// weight are the quiet but unambiguous signal. In either case the value is
    /// not faded when deliberately parked either: the rest of the row carries
    /// exclusion, while the value keeps saying that an edit still exists.
    pub fn changed_value(&self, style: Style, cursor: CursorState) -> Style {
        let style = match cursor {
            CursorState::None => style.fg(self.accent),
            _ => style,
        };

        style
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM)
    }

    /// A cell that can be changed, in or out of a cursor row.
    pub fn editable_cell(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default()
                .fg(self.editable_text)
                .bg(self.editable_ground),
            CursorState::Idle => Style::default()
                .fg(self.cursor_text)
                .bg(self.cursor_idle_lane),
            CursorState::Focused => Style::default()
                .fg(self.cursor_text)
                .bg(self.cursor_focused_lane),
        }
    }

    /// A secondary label drawn on a row rather than directly on the page.
    pub fn secondary_cell(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.dim(),
            _ => self.row(cursor),
        }
    }

    /// The cell the cursor is on, over whatever the row has already decided.
    ///
    /// Both marks in one place because they are one thing -- "you are here, in
    /// this cell" -- and because both have to undo the same thing on their way
    /// in.
    ///
    /// `DIM` is how a row says it is not being copied, and it is applied last so
    /// that it survives every foreground the row chose. That reasoning holds
    /// while the foreground is the text. `REVERSED` makes it the background, so a
    /// cell carrying both is a cell whose *block* is being faded and whose text
    /// is the band colour: white-on-grey at 4.54:1 became grey-on-white at about
    /// 1.94:1, and how far it actually falls is up to the terminal, since SGR 2
    /// is advisory. The cursor cell -- the one thing on screen whose whole job is
    /// to be found -- was the least readable cell in the table, on exactly the
    /// rows you visit to turn copying back on.
    ///
    /// So the fade comes off here rather than being kept off by whoever calls.
    /// The row still reads as dropped: every other cell on it is still faded, and
    /// the tick still says so. This is the same trade the grip already makes a
    /// few lines from where this is called -- an affordance you cannot see is not
    /// one.
    ///
    /// Apply this *after* the row's own fade, or it will have nothing to take
    /// off. `no_state_survives_a_cursor_cell` is the check.
    pub fn cursor_cell(&self, style: Style, takes_text: bool) -> Style {
        let marked = match takes_text {
            // A cell you can type into is a different kind of cell, not a louder
            // one: see `text_entry`.
            true => style.patch(self.text_entry()),
            false => style.add_modifier(Modifier::REVERSED),
        };

        marked.remove_modifier(Modifier::DIM)
    }

    /// The cell currently accepting text, and the completion that Enter would
    /// choose for it.
    pub fn text_entry(&self) -> Style {
        Style::default()
            .fg(self.accent_text)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }

    /// The unfilled half of a progress bar. It contains no text, so only the
    /// ground is set; text-bearing editable cells use `editable_cell` instead.
    pub fn editable_background(&self) -> Style {
        Style::default().bg(self.editable_ground)
    }

    /// A hint on the bar that puts another surface in front of you.
    ///
    /// A ground rather than a hue: the bar already spends its colours on the
    /// keys and their words, and a sixteenth colour among fifteen read as a
    /// fault rather than an emphasis when it was tried on `m`. A band behind
    /// the entry is a different axis, so it emphasises without competing.
    ///
    /// The lane's own pair, because painting a background means owning both
    /// halves of the contrast, and this is the pair already checked against
    /// both grounds. No bold: every key on the bar carries it, so it
    /// distinguishes nothing here, and the ground is already the difference.
    pub fn handover(&self) -> Style {
        Style::default()
            .fg(self.editable_text)
            .bg(self.handover_ground)
    }

    /// The same band, arriving.
    ///
    /// The words are there from the first frame and the ground eases in behind
    /// them, so a key that has just become possible catches the eye without the
    /// bar rearranging itself. It starts on the page -- no ground at all -- and
    /// ends on `handover` proper.
    ///
    /// How many stops there are is the palette's answer, not a number chosen
    /// here, and the two themes get different ones. A dark page is `234` and the
    /// band `241`, which leaves room for four; a light page is `255` and a band
    /// subtle enough to belong there is `253`, which leaves room for one. So the
    /// light theme's arrival is two steps and cannot be smoother without making
    /// the band heavier than it should be -- the limit is the terminal's greys,
    /// and no amount of time buys past it.
    fn arrival(&self) -> &'static [Color] {
        match self.mode {
            Mode::Dark => &[
                Color::Indexed(235),
                Color::Indexed(237),
                Color::Indexed(239),
                Color::Indexed(241),
            ],
            Mode::Light => &[Color::Indexed(254), Color::Indexed(253)],
        }
    }

    /// Where a band that appeared `age_ms` ago has got to.
    ///
    /// Read from the real elapsed time rather than counted per frame, so the
    /// pace does not depend on how often the loop happens to wake -- and so a
    /// theme with fewer stops takes the same two seconds over fewer of them
    /// rather than finishing early.
    pub fn handover_arriving(&self, age_ms: u128) -> Style {
        let text = Style::default().fg(self.editable_text);
        let ramp = self.arrival();

        // One slice for the page, then one per stop.
        let slices = ramp.len() as u128 + 1;
        let at = (age_ms.min(Self::ARRIVAL_MS) * slices / Self::ARRIVAL_MS) as usize;

        match at.checked_sub(1) {
            None => text,
            Some(stop) => text.bg(ramp[stop.min(ramp.len() - 1)]),
        }
    }

    /// Four tenths of a second: long enough to be seen arriving, short enough
    /// that it is finished by the time the eye reaches it.
    ///
    /// Near the floor of what the loop can draw. It polls on a 120 ms timeout,
    /// so an arrival this long is three or four frames however many stops the
    /// theme has -- the light theme's two land on separate frames, while the
    /// dark theme's four share them and some are skipped. Shorter than this and
    /// the fade is one frame, which is a pop.
    pub const ARRIVAL_MS: u128 = 400;

    pub fn divider(&self) -> Style {
        Style::default()
            .fg(self.divider)
            .add_modifier(Modifier::BOLD)
    }

    /// A caption over a column whose cells can be edited. Bold as well as
    /// coloured: bold survives a terminal whose palette makes the two greys
    /// closer than intended.
    pub fn heading(&self) -> Style {
        Style::default()
            .fg(self.heading)
            .add_modifier(Modifier::BOLD)
    }

    pub fn notice(&self) -> Style {
        Style::default()
            .fg(self.notice_text)
            .bg(self.notice_background)
    }

    pub fn alert_notice(&self) -> Style {
        Style::default()
            .fg(self.alert_text)
            .bg(self.alert_background)
    }

    /// The row of keys along the bottom of a box: passive help, not a control.
    /// It sits directly against the frame, so secondary text is enough to keep
    /// it attached to the dialog without turning it into a cursor-like band.
    pub fn footer(&self) -> Style {
        Style::default().fg(self.secondary)
    }

    /// A compact warning glyph on a table row. On the page its red foreground
    /// is enough; on a cursor band it becomes the checked alert pair rather
    /// than placing one arbitrary red over another theme-owned background.
    pub fn alert_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default().fg(self.alert),
            _ => self.alert_notice(),
        }
    }

    /// The file the row under the tracks cursor came from.
    ///
    /// The accent, which is what "this is the one you are looking at" is drawn in
    /// everywhere else -- the focused frame, the captions over editable columns.
    ///
    /// On a cursor band it is the band's own text, like every other mark here: a
    /// band is the louder statement, and two of them on one row is two answers to
    /// "where am I". The relation is still drawn there, by the glyph.
    pub fn source_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default().fg(self.accent),
            _ => self.row(cursor),
        }
    }

    /// Something happening to this row right now: the spinner on a file being
    /// read.
    ///
    /// The accent and bold, which is what the spinner in the table's header wears
    /// -- two spinners for one scan should not look like two different things. Not
    /// the alert pair the marks beside it use: nothing is wrong, the file is being
    /// read.
    ///
    /// On a cursor band the band's own text, as every mark here does.
    pub fn working_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default()
                .fg(self.accent)
                .add_modifier(Modifier::BOLD),
            _ => self.row(cursor).add_modifier(Modifier::BOLD),
        }
    }
}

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

    let mut terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;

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

            let mut poller = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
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
        let digits: String = components
            .next()?
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        if digits.is_empty() {
            return None;
        }

        let value = u32::from_str_radix(&digits, 16).ok()? as f64;
        let full = (16u64.pow(digits.len() as u32) - 1) as f64;
        Some(value / full)
    };

    let (red, green, blue) = (channel()?, channel()?, channel()?);

    Some(mode_for_rgb(red, green, blue))
}

/// Picks the palette whose text direction has the better contrast.
///
/// `0.179` is the relative luminance where black and white have equal WCAG
/// contrast. Above it, the dark text of the light palette is the safer side;
/// below it, the light text of the dark palette is. Components arrive as sRGB,
/// so they have to be linearised before applying the luminance weights.
fn mode_for_rgb(red: f64, green: f64, blue: f64) -> Mode {
    let linear = |channel: f64| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);

    if luminance > 0.179 {
        Mode::Light
    } else {
        Mode::Dark
    }
}

/// The theme to use, from an explicit choice if there is one and a guess if not.
///
/// The terminal is asked directly first, with `COLORFGBG` retained as a fallback
/// for terminals that do not answer OSC 11. Dark is the final default because
/// being wrong there is the milder failure: the dark theme on a light terminal
/// is drab, whereas the light theme on a dark one is glaring.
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

    // "foreground;background", where the background is an ANSI or 256-colour
    // index. The first sixteen need the conventional light/dark split; the rest
    // have fixed RGB values and can be classified directly.
    let Ok(value) = std::env::var("COLORFGBG") else {
        return (
            "nothing -- neither the terminal nor the environment said",
            Mode::Dark,
        );
    };

    let Some(background) = value.rsplit(';').next().and_then(|n| n.parse::<u8>().ok()) else {
        return ("COLORFGBG, which did not parse", Mode::Dark);
    };

    (
        "COLORFGBG",
        if is_light(background) {
            Mode::Light
        } else {
            Mode::Dark
        },
    )
}

impl Mode {
    /// From a name in the environment variable. Anything else is no answer
    /// rather than a wrong one, so a typo falls through to the terminal query
    /// instead of silently choosing.
    pub fn parse(name: &str) -> Option<Mode> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Mode::Light),
            "dark" => Some(Mode::Dark),
            _ => None,
        }
    }
}

/// ANSI colour 7 is light grey and 9-15 are the bright half of the palette. The
/// 256-colour extension is fixed, so its entries can be classified by their
/// actual RGB value rather than treating every index above 8 as light.
fn is_light(background: u8) -> bool {
    match background {
        7 | 9..=15 => true,
        0..=15 => false,
        index => {
            let (red, green, blue) = indexed_rgb(index);
            mode_for_rgb(red / 255.0, green / 255.0, blue / 255.0) == Mode::Light
        }
    }
}

/// The xterm 256-colour table as sRGB bytes.
fn indexed_rgb(index: u8) -> (f64, f64, f64) {
    let value = |v: u8| f64::from(v);

    match index {
        0..=15 => {
            let base: [(u8, u8, u8); 16] = [
                (0, 0, 0),
                (128, 0, 0),
                (0, 128, 0),
                (128, 128, 0),
                (0, 0, 128),
                (128, 0, 128),
                (0, 128, 128),
                (192, 192, 192),
                (128, 128, 128),
                (255, 0, 0),
                (0, 255, 0),
                (255, 255, 0),
                (0, 0, 255),
                (255, 0, 255),
                (0, 255, 255),
                (255, 255, 255),
            ];
            let (red, green, blue) = base[index as usize];
            (value(red), value(green), value(blue))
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
    }
}

#[cfg(test)]
mod contrast {
    use super::*;

    /// The 256-colour cube, as sRGB.
    fn rgb(colour: Color) -> Option<(f64, f64, f64)> {
        let index = match colour {
            Color::Indexed(index) => index,
            // Reset is the terminal's own colour, and the named ANSI colours
            // are remappable. Neither has a value this test can honestly claim
            // to know.
            _ => return None,
        };

        Some(indexed_rgb(index))
    }

    fn luminance(colour: Color) -> Option<f64> {
        let channel = |v: f64| {
            let v = v / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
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

    fn assert_contrast(which: &str, name: &str, foreground: Color, background: Color, floor: f64) {
        let got = ratio(foreground, background).unwrap_or_else(|| {
            panic!("{which} {name} uses a terminal-defined colour and cannot be checked")
        });
        assert!(got >= floor, "{which} {name}: {got:.2}:1, wants {floor}");
    }

    fn assert_style_contrast(which: &str, name: &str, style: Style) {
        let foreground = style
            .fg
            .unwrap_or_else(|| panic!("{which} {name} has no foreground"));
        let background = style
            .bg
            .unwrap_or_else(|| panic!("{which} {name} has no background"));
        assert_contrast(which, name, foreground, background, 4.5);
    }

    /// Every colour that carries text clears the ratio text needs, on the ground
    /// it is drawn against.
    ///
    /// This test is the reason the palette can stay a palette. The state it
    /// replaced had a dozen colours added one at a time, and the light theme's
    /// captions sat at 2.68:1 -- unreadable, for months, because nothing looked.
    #[test]
    fn themes_meet_their_contrast_targets() {
        for (theme, ground, which) in [
            (Theme::dark(), DARK_GROUND, "dark"),
            (Theme::light(), LIGHT_GROUND, "light"),
        ] {
            for (name, colour, floor) in [
                ("secondary", theme.secondary, 4.5),
                ("read_only", theme.read_only, 4.5),
                ("heading", theme.heading, 4.5),
                ("accent", theme.accent, 4.5),
                ("destination", theme.destination, 4.5),
                ("alert", theme.alert, 4.5),
            ] {
                assert_contrast(which, name, colour, ground, floor);
            }

            // Complete styles, not palette tokens in isolation. These are the
            // combinations the renderers actually paint, and checking them is
            // what catches a sound foreground being placed on the wrong ground.
            for (name, style) in [
                ("editable cell", theme.editable_cell(CursorState::None)),
                ("idle cursor row", theme.row(CursorState::Idle)),
                ("focused cursor row", theme.row(CursorState::Focused)),
                ("idle cursor lane", theme.editable_cell(CursorState::Idle)),
                (
                    "focused cursor lane",
                    theme.editable_cell(CursorState::Focused),
                ),
                ("text entry", theme.text_entry()),
                ("handover band", theme.handover()),
                // Past the page on both themes, which have different numbers of
                // stops: a third of the way in is still the page on the light
                // one, and a style with no ground is not a pair to check.
                (
                    "handover arriving, early",
                    theme.handover_arriving(Theme::ARRIVAL_MS / 2),
                ),
                (
                    "handover arriving, late",
                    theme.handover_arriving(Theme::ARRIVAL_MS * 3 / 4),
                ),
                ("notice", theme.notice()),
                ("alert notice", theme.alert_notice()),
            ] {
                assert_style_contrast(which, name, style);
            }

            // A lane has to be visible over the band it sits on, or the row the
            // cursor is on is the one row that will not say which of its cells
            // can be changed. Visible, and no more: it is still a ground under
            // text, not a second cursor.
            for (name, cursor) in [
                ("focused", CursorState::Focused),
                ("idle", CursorState::Idle),
            ] {
                let band = theme.row(cursor).bg.expect("a cursor band");
                let lane = theme
                    .editable_cell(cursor)
                    .bg
                    .expect("an editable cursor lane");
                let got = ratio(lane, band).expect("fixed cursor colours");
                assert!(
                    got >= 1.10,
                    "{which} {name} lane is {got:.2}:1 from its band -- invisible"
                );
                assert!(
                    got <= 1.8,
                    "{which} {name} lane is {got:.2}:1 from its band -- a second cursor"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_value_is_emphasised_without_a_new_symbolic_style() {
        let theme = Theme::dark();
        let base = theme.read_only().add_modifier(Modifier::DIM);
        let changed = theme.changed_value(base, CursorState::None);

        assert_eq!(changed.fg, Some(theme.accent));
        assert!(changed.add_modifier.contains(Modifier::BOLD));
        assert!(!changed.add_modifier.contains(Modifier::UNDERLINED));
        assert!(changed.sub_modifier.contains(Modifier::DIM));

        let cursor = theme.changed_value(theme.row(CursorState::Focused), CursorState::Focused);
        assert_eq!(cursor.fg, Some(theme.cursor_text));
        assert!(cursor.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_background_colour_becomes_a_theme() {
        // What the terminals actually send.
        assert_eq!(
            parse_background("\x1b]11;rgb:ffff/ffff/ffff\x07"),
            Some(Mode::Light),
            "white"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:0000/0000/0000\x1b\\"),
            Some(Mode::Dark),
            "black"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:1c1c/1c1c/1c1c\x07"),
            Some(Mode::Dark),
            "a dark grey"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:fdfd/f6f6/e3e3\x07"),
            Some(Mode::Light),
            "solarized light"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:0000/2b2b/3636\x07"),
            Some(Mode::Dark),
            "solarized dark"
        );

        // Around the middle, choose the side on which text has the greater
        // contrast rather than comparing gamma-encoded components with 0.5.
        assert_eq!(
            parse_background("\x1b]11;rgb:7777/7777/7777\x07"),
            Some(Mode::Light),
            "dark text wins on #777"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:7070/7070/7070\x07"),
            Some(Mode::Dark),
            "light text wins on #707070"
        );

        // Green is most of luminance and blue is almost none, so neither a
        // bright blue nor a dark green may be judged by brightness alone.
        assert_eq!(
            parse_background("\x1b]11;rgb:0000/0000/ffff\x07"),
            Some(Mode::Dark),
            "pure blue is dark"
        );
        assert_eq!(
            parse_background("\x1b]11;rgb:0000/ffff/0000\x07"),
            Some(Mode::Light),
            "pure green is light"
        );
    }

    #[test]
    fn components_are_scaled_by_their_own_width() {
        // Terminals differ on how many hex digits they send, and "f" and "ffff"
        // are the same white. Reading both as 15/65535 would call white black.
        for digits in ["f", "ff", "fff", "ffff"] {
            let reply = format!("\x1b]11;rgb:{digits}/{digits}/{digits}\x07");
            assert_eq!(
                parse_background(&reply),
                Some(Mode::Light),
                "{digits} should be white"
            );
        }
    }

    #[test]
    fn a_reply_that_is_not_one_is_no_answer() {
        // Nothing, or something else entirely: better to fall through to the
        // next source than to invent a theme from noise.
        assert_eq!(parse_background(""), None);
        assert_eq!(
            parse_background("\x1b]11;?\x07"),
            None,
            "our own question echoed back"
        );
        assert_eq!(parse_background("\x1b]11;rgb:zz/zz/zz\x07"), None);
        assert_eq!(
            parse_background("\x1b]11;rgb:ffff/ffff\x07"),
            None,
            "two components is not a colour"
        );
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
        assert_eq!(
            mode_for("15;234"),
            Mode::Dark,
            "a dark 256-colour background"
        );
        assert_eq!(
            mode_for("0;255"),
            Mode::Light,
            "a light 256-colour background"
        );
        assert_eq!(
            mode_for("nonsense"),
            Mode::Dark,
            "an unparseable value guesses dark"
        );
    }
}
