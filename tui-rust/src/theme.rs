//! Dark and light colour palettes, contrast rules, and terminal background detection.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Dark,
    Light,
}

/// Cursor highlight state for a table row.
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

/// Theme palette for dark or light terminal backgrounds.
///
/// Every text-bearing token clears ≥4.5:1 WCAG contrast against conservative
/// terminal grounds (`Indexed(234)` `#1c1c1c` for dark, `Indexed(255)` `#eeeeee`
/// for light), enforced by `themes_meet_their_contrast_targets`.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::manual_non_exhaustive)]
pub struct Theme {
    /// Seals the struct against literal construction outside this module (`Theme::of` is the entry point).
    _sealed: (),
    pub mode: Mode,
    /// Ordinary values (`Color::Reset` to respect the user's terminal foreground).
    pub text: Color,
    /// Values that cannot be edited.
    pub read_only: Color,
    /// Background lane under editable cells.
    editable_ground: Color,
    /// Background band under status-bar hints that open a surface.
    handover_ground: Color,
    /// Divider bar between adjacent editable cells (`Indexed(231)` white in the 256-colour cube).
    pub divider: Color,
    /// Explicit foreground on `editable_ground` and `handover_ground`.
    editable_text: Color,
    /// Per-theme blue for chapters and tags glyphs.
    pub glyph_blue: Color,
    /// Border colour for unfocused panes.
    pub border_idle: Color,
    /// Captions, borders, and secondary labels.
    pub secondary: Color,
    /// Caption over an editable column.
    pub heading: Color,
    /// Focused pane border and active accent.
    pub accent: Color,
    /// Destination path colour.
    pub destination: Color,
    /// Cursor row background in an unfocused pane.
    cursor_idle: Color,
    /// Background band for a row currently being dragged.
    held: Color,
    /// Editable lane background on a cursor row.
    cursor_focused_lane: Color,
    cursor_idle_lane: Color,
    /// Cursor row background in the focused pane.
    cursor_focused: Color,
    /// Foreground text on any cursor band or cursor lane.
    cursor_text: Color,
    /// Transient status notice foreground and background.
    notice_text: Color,
    notice_background: Color,
    /// Persistent data alert colour and notice pair.
    pub alert: Color,
    alert_text: Color,
    alert_background: Color,
    /// Foreground text inside an active `accent`-backed text entry cell.
    accent_text: Color,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            _sealed: (),
            mode: Mode::Dark,
            text: Color::Reset,
            read_only: Color::Indexed(245),
            editable_ground: Color::Indexed(237),
            handover_ground: Color::Indexed(241),
            editable_text: Color::Indexed(231),
            divider: Color::Indexed(231),
            glyph_blue: Color::Indexed(33),
            border_idle: Color::Indexed(240),
            secondary: Color::Indexed(245),
            heading: Color::Indexed(245),
            accent: Color::Indexed(45),
            destination: Color::Indexed(34),
            cursor_idle: Color::Indexed(238),
            held: Color::Indexed(24),
            cursor_idle_lane: Color::Indexed(241),
            cursor_focused: Color::Indexed(240),
            cursor_focused_lane: Color::Indexed(243),
            cursor_text: Color::Indexed(231),
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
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
            text: Color::Reset,
            read_only: Color::Indexed(241),
            editable_ground: Color::Indexed(252),
            handover_ground: Color::Indexed(253),
            editable_text: Color::Indexed(232),
            divider: Color::Indexed(231),
            glyph_blue: Color::Indexed(19),
            border_idle: Color::Indexed(250),
            secondary: Color::Indexed(241),
            heading: Color::Indexed(241),
            accent: Color::Indexed(23),
            destination: Color::Indexed(22),
            cursor_idle: Color::Indexed(251),
            held: Color::Indexed(153),
            cursor_idle_lane: Color::Indexed(248),
            cursor_focused: Color::Indexed(247),
            cursor_focused_lane: Color::Indexed(244),
            cursor_text: Color::Indexed(232),
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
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

    /// Base style for a table row.
    pub fn row(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.normal(),
            CursorState::Idle => Style::default().fg(self.cursor_text).bg(self.cursor_idle),
            CursorState::Focused => Style::default()
                .fg(self.cursor_text)
                .bg(self.cursor_focused),
        }
    }

    /// Style for a row currently being dragged by the pointer.
    pub fn held_row(&self) -> Style {
        Style::default()
            .fg(self.cursor_text)
            .bg(self.held)
            .add_modifier(Modifier::BOLD)
    }

    /// Read-only cell style in or out of a cursor row.
    pub fn read_only_cell(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.read_only(),
            _ => self.row(cursor),
        }
    }

    /// Emphasises an overridden metadata value (accent + bold off-cursor, bold on-cursor, never dimmed).
    pub fn changed_value(&self, style: Style, cursor: CursorState) -> Style {
        let style = match cursor {
            CursorState::None => style.fg(self.accent),
            _ => style,
        };

        style
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM)
    }

    /// Editable cell style in or out of a cursor row.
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

    /// Secondary label drawn on a table row.
    pub fn secondary_cell(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.dim(),
            _ => self.row(cursor),
        }
    }

    /// Marks the active cursor cell (`text_entry` when taking text, `REVERSED` otherwise)
    /// and strips `DIM` so reversed cells on excluded rows remain readable.
    pub fn cursor_cell(&self, style: Style, takes_text: bool) -> Style {
        let marked = match takes_text {
            true => style.patch(self.text_entry()),
            false => style.add_modifier(Modifier::REVERSED),
        };

        marked.remove_modifier(Modifier::DIM)
    }

    /// Style for a cell actively accepting text input.
    pub fn text_entry(&self) -> Style {
        Style::default()
            .fg(self.accent_text)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }

    /// An empty value on an editable or focused control still needs readable contrast.
    pub fn empty_control_value(&self, focused: bool) -> Style {
        let (style, gray) = match (self.mode, focused) {
            (Mode::Dark, false) => (self.editable_cell(CursorState::None), 249),
            (Mode::Light, false) => (self.editable_cell(CursorState::None), 239),
            (Mode::Dark, true) => (self.text_entry(), 236),
            (Mode::Light, true) => (self.text_entry(), 252),
        };
        style.fg(Color::Indexed(gray)).add_modifier(Modifier::ITALIC)
    }

    /// Background for the unfilled portion of a progress bar.
    pub fn editable_background(&self) -> Style {
        Style::default().bg(self.editable_ground)
    }

    /// Status-bar hint style for actions that open a modal surface.
    pub fn handover(&self) -> Style {
        Style::default()
            .fg(self.editable_text)
            .bg(self.handover_ground)
    }

    /// Greyscale ramp stops for easing in a newly available `handover` hint band.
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

    /// Style for a `handover` hint band `age_ms` after becoming available.
    pub fn handover_arriving(&self, age_ms: u128) -> Style {
        let text = Style::default().fg(self.editable_text);
        let ramp = self.arrival();

        let slices = ramp.len() as u128 + 1;
        let at = (age_ms.min(Self::ARRIVAL_MS) * slices / Self::ARRIVAL_MS) as usize;

        match at.checked_sub(1) {
            None => text,
            Some(stop) => text.bg(ramp[stop.min(ramp.len() - 1)]),
        }
    }

    /// Duration of the `handover` arrival fade in milliseconds.
    pub const ARRIVAL_MS: u128 = 400;

    pub fn divider(&self) -> Style {
        Style::default()
            .fg(self.divider)
            .add_modifier(Modifier::BOLD)
    }

    /// Column caption style over editable columns.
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

    pub fn footer(&self) -> Style {
        Style::default().fg(self.secondary)
    }

    pub fn alert_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default().fg(self.alert),
            _ => self.alert_notice(),
        }
    }

    /// Highlight mark on the source file of the currently selected track.
    pub fn source_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default().fg(self.accent),
            _ => self.row(cursor),
        }
    }

    /// Spinner style on a file row currently being measured.
    pub fn working_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => Style::default()
                .fg(self.accent)
                .add_modifier(Modifier::BOLD),
            _ => self.row(cursor).add_modifier(Modifier::BOLD),
        }
    }
}

/// Queries the terminal's background colour via OSC 11 (`\x1b]11;?\x07`) with a 120ms deadline.
#[cfg(unix)]
pub fn query_background() -> Option<Mode> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    let mut terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;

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

/// Parses an OSC 11 reply (`\x1b]11;rgb:RRRR/GGGG/BBBB`) into `Mode::Light` or `Mode::Dark`.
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

/// Chooses `Mode::Light` when relative sRGB luminance exceeds the 0.179 WCAG midpoint.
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

/// Detects the theme mode from `MTXTUI_THEME`, OSC 11 background query, or `COLORFGBG` (defaulting to `Mode::Dark`).
pub fn detect() -> Mode {
    detected().1
}

/// Same as [`detect`], returning the detection source description for `--theme-probe`.
pub fn detected() -> (&'static str, Mode) {
    if let Ok(chosen) = std::env::var("MTXTUI_THEME")
        && let Some(mode) = Mode::parse(&chosen)
    {
        return ("MTXTUI_THEME", mode);
    }

    if let Some(mode) = query_background() {
        return ("the terminal's own background (OSC 11)", mode);
    }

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
    pub fn parse(name: &str) -> Option<Mode> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Mode::Light),
            "dark" => Some(Mode::Dark),
            _ => None,
        }
    }
}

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

/// Converts an xterm 256-colour index to sRGB bytes `(0..=255)`.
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

    fn rgb(colour: Color) -> Option<(f64, f64, f64)> {
        let index = match colour {
            Color::Indexed(index) => index,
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

            for (name, style) in [
                ("editable cell", theme.editable_cell(CursorState::None)),
                ("empty editable control", theme.empty_control_value(false)),
                ("empty focused control", theme.empty_control_value(true)),
                (
                    "accent on editable cell",
                    theme.editable_cell(CursorState::None).fg(theme.accent),
                ),
                ("idle cursor row", theme.row(CursorState::Idle)),
                ("focused cursor row", theme.row(CursorState::Focused)),
                ("idle cursor lane", theme.editable_cell(CursorState::Idle)),
                (
                    "focused cursor lane",
                    theme.editable_cell(CursorState::Focused),
                ),
                ("text entry", theme.text_entry()),
                ("handover band", theme.handover()),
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

        assert_eq!(Mode::parse("lite"), None);
        assert_eq!(Mode::parse(""), None);
    }

    #[test]
    fn ordinary_text_is_the_terminals_own_foreground() {
        for theme in [Theme::dark(), Theme::light()] {
            assert_eq!(theme.text, Color::Reset, "in {:?} mode", theme.mode);
        }
    }

    #[test]
    fn the_two_themes_differ_where_it_matters() {
        assert_ne!(Theme::dark().read_only, Theme::light().read_only);
        assert_ne!(Theme::dark().secondary, Theme::light().secondary);
    }

    #[test]
    fn a_heading_is_distinguishable_from_the_text_it_sits_over() {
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
        for theme in [Theme::dark(), Theme::light()] {
            assert_ne!(theme.read_only, theme.text, "in {:?} mode", theme.mode);
        }
    }

    #[test]
    fn colorfgbg_is_read_when_it_is_there_and_guessed_at_when_not() {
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
