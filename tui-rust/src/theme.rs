//! Dark, light and plain palettes, contrast rules, and terminal background detection.

use ratatui::style::{Color, Modifier, Style};

use crate::app::Severity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Dark,
    Light,
    /// No colour at all: every state is carried by a terminal modifier.
    Plain,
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

/// Theme palette for dark, light or colourless terminals.
///
/// Every text-bearing token clears ≥4.5:1 WCAG contrast against conservative
/// terminal grounds (`Indexed(234)` `#1c1c1c` for dark, `Indexed(255)` `#eeeeee`
/// for light), enforced by `themes_meet_their_contrast_targets`. The palette is
/// private: callers ask for a semantic `Style`, so a colour is never paired with
/// the wrong ground. `Theme::plain` holds only `Color::Reset`.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    mode: Mode,
    /// Ordinary values (`Color::Reset` to respect the user's terminal foreground).
    text: Color,
    /// Values that cannot be edited.
    read_only: Color,
    /// Background lane under editable cells.
    editable_ground: Color,
    /// Background band under status-bar hints that open a surface.
    handover_ground: Color,
    /// Divider bar between adjacent editable cells; must stay visible on `editable_ground`.
    divider: Color,
    /// Explicit foreground on `editable_ground` and `handover_ground`.
    editable_text: Color,
    /// Foreground of an empty (placeholder) value on `editable_ground`.
    empty_editable_text: Color,
    /// Foreground of an empty value inside an `accent`-backed control.
    empty_focused_text: Color,
    /// Border colour for unfocused panes.
    border_idle: Color,
    /// Foreground colour of the scrollbar thumb when its pane has focus or not.
    scrollbar_thumb_focused: Color,
    scrollbar_thumb_idle: Color,
    /// Captions, borders, and secondary labels.
    secondary: Color,
    /// Caption over an editable column.
    heading: Color,
    /// Focused pane border and active accent.
    accent: Color,
    /// Destination path colour.
    destination: Color,
    /// Directory gutter markers (`■` / `↑`, non-text UI graphics).
    directory: Color,
    /// Distinct highlight for `.mtxcfg` configuration files in Open.
    configuration: Color,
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
    /// Softer foreground text on an excluded row's cursor band or lane.
    excluded_cursor_text: Color,
    /// Transient completion banner foreground and background.
    ok_notice_text: Color,
    ok_notice_background: Color,
    /// Transient status notice foreground and background.
    notice_text: Color,
    notice_background: Color,
    /// Persistent data alert colour and notice pair.
    alert: Color,
    alert_text: Color,
    alert_background: Color,
    /// Foreground text inside an active `accent`-backed control.
    accent_text: Color,
    /// Track-kind glyph colours on the theme's own ground.
    kind_video: Color,
    kind_audio: Color,
    kind_subtitles: Color,
    kind_meta: Color,
    kind_attachment: Color,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            mode: Mode::Dark,
            text: Color::Reset,
            read_only: Color::Indexed(245),
            editable_ground: Color::Indexed(237),
            handover_ground: Color::Indexed(241),
            editable_text: Color::Indexed(231),
            empty_editable_text: Color::Indexed(249),
            empty_focused_text: Color::Indexed(236),
            divider: Color::Indexed(231),
            border_idle: Color::Indexed(240),
            scrollbar_thumb_focused: Color::Indexed(37),
            scrollbar_thumb_idle: Color::Indexed(244),
            secondary: Color::Indexed(245),
            heading: Color::Indexed(245),
            accent: Color::Indexed(45),
            destination: Color::Indexed(34),
            directory: Color::Indexed(31),
            configuration: Color::Indexed(68),
            cursor_idle: Color::Indexed(238),
            held: Color::Indexed(24),
            cursor_idle_lane: Color::Indexed(241),
            cursor_focused: Color::Indexed(240),
            cursor_focused_lane: Color::Indexed(243),
            cursor_text: Color::Indexed(231),
            excluded_cursor_text: Color::Indexed(252),
            ok_notice_text: Color::Indexed(194),
            ok_notice_background: Color::Indexed(22),
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
            alert: Color::Indexed(167),
            alert_text: Color::Indexed(224),
            alert_background: Color::Indexed(52),
            accent_text: Color::Indexed(232),
            kind_video: Color::Indexed(213),
            kind_audio: Color::Indexed(80),
            kind_subtitles: Color::Indexed(221),
            kind_meta: Color::Indexed(39),
            kind_attachment: Color::Indexed(114),
        }
    }

    pub fn light() -> Self {
        Self {
            mode: Mode::Light,
            text: Color::Reset,
            read_only: Color::Indexed(241),
            editable_ground: Color::Indexed(252),
            handover_ground: Color::Indexed(253),
            editable_text: Color::Indexed(232),
            empty_editable_text: Color::Indexed(239),
            empty_focused_text: Color::Indexed(252),
            divider: Color::Indexed(231),
            border_idle: Color::Indexed(250),
            scrollbar_thumb_focused: Color::Indexed(66),
            scrollbar_thumb_idle: Color::Indexed(246),
            secondary: Color::Indexed(241),
            heading: Color::Indexed(241),
            accent: Color::Indexed(23),
            destination: Color::Indexed(22),
            directory: Color::Indexed(31),
            configuration: Color::Indexed(25),
            cursor_idle: Color::Indexed(254),
            held: Color::Indexed(153),
            cursor_idle_lane: Color::Indexed(252),
            cursor_focused: Color::Indexed(253),
            cursor_focused_lane: Color::Indexed(250),
            cursor_text: Color::Indexed(232),
            excluded_cursor_text: Color::Indexed(238),
            ok_notice_text: Color::Indexed(22),
            ok_notice_background: Color::Indexed(194),
            notice_text: Color::Indexed(232),
            notice_background: Color::Indexed(220),
            alert: Color::Indexed(160),
            alert_text: Color::Indexed(88),
            alert_background: Color::Indexed(224),
            accent_text: Color::Indexed(231),
            kind_video: Color::Indexed(90),
            kind_audio: Color::Indexed(23),
            kind_subtitles: Color::Indexed(58),
            kind_meta: Color::Indexed(19),
            kind_attachment: Color::Indexed(22),
        }
    }

    /// No colour codes at all (`NO_COLOR`, `TERM=dumb`, `--theme plain`).
    /// Focus, cursors, controls and alerts are told apart by modifiers alone.
    pub fn plain() -> Self {
        let reset = Color::Reset;

        Self {
            mode: Mode::Plain,
            text: reset,
            read_only: reset,
            editable_ground: reset,
            handover_ground: reset,
            editable_text: reset,
            empty_editable_text: reset,
            empty_focused_text: reset,
            divider: reset,
            border_idle: reset,
            scrollbar_thumb_focused: reset,
            scrollbar_thumb_idle: reset,
            secondary: reset,
            heading: reset,
            accent: reset,
            destination: reset,
            directory: reset,
            configuration: reset,
            cursor_idle: reset,
            held: reset,
            cursor_idle_lane: reset,
            cursor_focused: reset,
            cursor_focused_lane: reset,
            cursor_text: reset,
            excluded_cursor_text: reset,
            ok_notice_text: reset,
            ok_notice_background: reset,
            notice_text: reset,
            notice_background: reset,
            alert: reset,
            alert_text: reset,
            alert_background: reset,
            accent_text: reset,
            kind_video: reset,
            kind_audio: reset,
            kind_subtitles: reset,
            kind_meta: reset,
            kind_attachment: reset,
        }
    }

    pub fn of(mode: Mode) -> Self {
        match mode {
            Mode::Dark => Self::dark(),
            Mode::Light => Self::light(),
            Mode::Plain => Self::plain(),
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Adds `modifier` only on the colourless theme, where it is the sole carrier of meaning.
    fn plain_only(&self, style: Style, modifier: Modifier) -> Style {
        match self.mode {
            Mode::Plain => style.add_modifier(modifier),
            _ => style,
        }
    }

    pub fn normal(&self) -> Style {
        Style::default().fg(self.text)
    }

    pub fn dim(&self) -> Style {
        let style = Style::default().fg(self.secondary);
        self.plain_only(style, Modifier::DIM)
    }

    /// Secondary text that keeps regular weight inside a bold (focused) title.
    pub fn caveat(&self) -> Style {
        self.dim().remove_modifier(Modifier::BOLD)
    }

    pub fn read_only(&self) -> Style {
        let style = Style::default().fg(self.read_only);
        self.plain_only(style, Modifier::DIM)
    }

    /// Foreground for emphasis and the active accent (focused border, spinner, estimate).
    pub fn accent(&self) -> Style {
        let style = Style::default().fg(self.accent);
        self.plain_only(style, Modifier::BOLD)
    }

    /// Destination paths and output progress.
    pub fn destination(&self) -> Style {
        let style = Style::default().fg(self.destination);
        self.plain_only(style, Modifier::ITALIC)
    }

    /// Non-text directory markers (`■` / `↑`) in file browsers (≥ 3.0:1 UI graphic).
    pub fn directory(&self) -> Style {
        let style = Style::default().fg(self.directory);
        self.plain_only(style, Modifier::BOLD)
    }

    /// Distinct text highlight for `.mtxcfg` configuration files in Open (≥ 4.5:1 AA).
    pub fn configuration(&self) -> Style {
        let style = Style::default().fg(self.configuration);
        self.plain_only(style, Modifier::BOLD)
    }

    /// Muted green tint for unmarked attachable files in Open (distinct from grey junk).
    pub fn attachable_dim(&self) -> Style {
        match self.mode {
            Mode::Dark | Mode::Light => Style::default().fg(Color::Indexed(65)),
            Mode::Plain => Style::default().add_modifier(Modifier::DIM | Modifier::ITALIC),
        }
    }

    /// Solid background block for the 1-cell `+` attachment mark in Open and Attach.
    pub fn attachment_mark(&self, chosen: bool) -> Style {
        match self.mode {
            Mode::Dark => Style::default()
                .bg(self.kind_attachment)
                .fg(Color::Indexed(232))
                .add_modifier(Modifier::BOLD),
            Mode::Light => Style::default()
                .bg(self.kind_attachment)
                .fg(Color::Indexed(231))
                .add_modifier(Modifier::BOLD),
            Mode::Plain if chosen => Style::default().add_modifier(Modifier::BOLD),
            Mode::Plain => Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
        }
    }

    /// Right-aligned ` Attachment! ` pill on marked attachment rows in Open.
    pub fn attachment_tag(&self, chosen: bool) -> Style {
        self.attachment_mark(chosen)
    }

    /// Pane border, bold and accented when the pane has focus.
    pub fn border(&self, focused: bool) -> Style {
        match focused {
            true => self.accent().add_modifier(Modifier::BOLD),
            false => self.plain_only(Style::default().fg(self.border_idle), Modifier::DIM),
        }
    }

    /// Horizontal rule under a table header: accented with focus, but never bold.
    pub fn rule(&self, focused: bool) -> Style {
        match focused {
            true => self.accent(),
            false => self.border(false),
        }
    }

    /// The filled part of a progress bar (draw it as spaces).
    pub fn progress_fill(&self) -> Style {
        let style = Style::default().bg(self.accent);
        self.plain_only(style, Modifier::REVERSED)
    }

    /// Scrollbar thumb (`║`) coloured to harmonize with the pane border when focused
    /// and stay subdued when unfocused.
    pub fn scrollbar_thumb(&self, focused: bool) -> Style {
        let color = if focused {
            self.scrollbar_thumb_focused
        } else {
            self.scrollbar_thumb_idle
        };
        let style = Style::default().fg(color);
        if focused {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    }

    /// Mark and colour of a log line of the given severity.
    pub fn severity(&self, severity: Severity) -> Style {
        match severity {
            Severity::Refused => self.normal(),
            Severity::Warning => self.accent(),
            Severity::Failed => self.alert_foreground(),
        }
    }

    /// Glyph style for a track kind. Light mode keeps the glyph hue on its pale
    /// cursor bands (every kind clears ≥4.5:1 there); dark mode uses the row's
    /// own cursor text colour because its mid-grey band would break hue contrast.
    pub fn track_kind(&self, kind: &str, cursor: CursorState) -> Style {
        let colour = match kind {
            "video" => self.kind_video,
            "audio" => self.kind_audio,
            "subtitles" => self.kind_subtitles,
            "chapters" | "tags" | "global-tags" => self.kind_meta,
            "attachment" => self.kind_attachment,
            _ => self.text,
        };

        match (self.mode, cursor) {
            (_, CursorState::None) => Style::default().fg(colour),
            (Mode::Light, _) if colour != self.text => self.row(cursor).fg(colour),
            _ => self.row(cursor),
        }
    }

    /// Markers that stand in for a cursor band when there is no colour to draw one with.
    fn cursor_marker(&self, cursor: CursorState) -> Modifier {
        match (self.mode, cursor) {
            (Mode::Plain, CursorState::Idle) => Modifier::BOLD | Modifier::UNDERLINED,
            (Mode::Plain, CursorState::Focused) => Modifier::REVERSED,
            _ => Modifier::empty(),
        }
    }

    /// Base style for a table row.
    pub fn row(&self, cursor: CursorState) -> Style {
        let band = match cursor {
            CursorState::None => return self.normal(),
            CursorState::Idle => self.cursor_idle,
            CursorState::Focused => self.cursor_focused,
        };

        Style::default()
            .fg(self.cursor_text)
            .bg(band)
            .add_modifier(self.cursor_marker(cursor))
    }

    /// Style for a row currently being dragged by the pointer.
    pub fn held_row(&self) -> Style {
        let style = Style::default()
            .fg(self.cursor_text)
            .bg(self.held)
            .add_modifier(Modifier::BOLD);
        self.plain_only(style, Modifier::REVERSED | Modifier::ITALIC)
    }

    /// A row whose track or file is left out of the output: `DIM` over ordinary text,
    /// softer non-bold upright text on a cursor row.
    pub fn excluded_row(&self, cursor: CursorState) -> Style {
        self.excluded_cell(self.row(cursor), cursor)
    }

    /// Marks one cell of an excluded row. Off-cursor cells use clean upright `DIM`
    /// (desaturating glyphs and resetting read-only text so grey is not double-dimmed);
    /// cursor cells use a softer non-bold upright foreground (`excluded_cursor_text`)
    /// on the uniform cursor band.
    pub fn excluded_cell(&self, style: Style, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => {
                let without_editable_bg =
                    style.bg.is_none() || style.bg == Some(Color::Reset);
                let style = if without_editable_bg {
                    style.fg(self.text)
                } else {
                    style.fg(self.editable_text)
                };
                style
                    .remove_modifier(Modifier::BOLD | Modifier::ITALIC)
                    .add_modifier(Modifier::DIM)
            }
            CursorState::Idle | CursorState::Focused => {
                let mut style = style
                    .fg(self.excluded_cursor_text)
                    .remove_modifier(Modifier::BOLD | Modifier::ITALIC);
                if self.mode == Mode::Plain {
                    style = style.add_modifier(Modifier::DIM);
                } else {
                    style = style.remove_modifier(Modifier::DIM);
                    if let Some(bg) = self.row(cursor).bg {
                        style = style.bg(bg);
                    }
                }
                style
            }
        }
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
            CursorState::None => style.patch(self.accent()),
            _ => style,
        };

        self.plain_only(style, Modifier::ITALIC)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM)
    }

    /// Editable cell style in or out of a cursor row.
    pub fn editable_cell(&self, cursor: CursorState) -> Style {
        let lane = match cursor {
            CursorState::None => {
                let style = Style::default()
                    .fg(self.editable_text)
                    .bg(self.editable_ground);
                return self.plain_only(style, Modifier::UNDERLINED);
            }
            CursorState::Idle => self.cursor_idle_lane,
            CursorState::Focused => self.cursor_focused_lane,
        };

        Style::default()
            .fg(self.cursor_text)
            .bg(lane)
            .add_modifier(self.cursor_marker(cursor))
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
        let marked = match (self.mode, takes_text) {
            (Mode::Plain, takes_text) => {
                // A plain focused row is already `REVERSED`, so the cell steps out of it.
                let flipped = match style.add_modifier.contains(Modifier::REVERSED) {
                    true => style.remove_modifier(Modifier::REVERSED),
                    false => style.add_modifier(Modifier::REVERSED),
                };

                match takes_text {
                    true => flipped.add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                    false => flipped,
                }
            }
            (_, true) => style.patch(self.text_entry()),
            (_, false) => style.add_modifier(Modifier::REVERSED),
        };

        marked.remove_modifier(Modifier::DIM)
    }

    /// A control that is active but not taking text: a focused button, option or choice.
    pub fn active_control(&self) -> Style {
        let style = Style::default()
            .fg(self.accent_text)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD);
        self.plain_only(style, Modifier::REVERSED)
    }

    /// Style for a cell actively accepting text input: an `active_control` that is underlined.
    pub fn text_entry(&self) -> Style {
        self.active_control().add_modifier(Modifier::UNDERLINED)
    }

    /// An empty value on an editable or focused control still needs readable contrast.
    pub fn empty_control_value(&self, focused: bool) -> Style {
        let (style, colour) = match focused {
            false => (
                self.plain_only(self.editable_cell(CursorState::None), Modifier::DIM),
                self.empty_editable_text,
            ),
            true => (self.active_control(), self.empty_focused_text),
        };
        style.fg(colour).add_modifier(Modifier::ITALIC)
    }

    /// Subdued style for an unset value in an editable table cell (e.g. `und` language).
    pub fn empty_editable_cell(&self, cursor: CursorState) -> Style {
        let base = self.editable_cell(cursor);
        match cursor {
            CursorState::None => self
                .plain_only(base, Modifier::DIM)
                .fg(self.empty_editable_text)
                .add_modifier(Modifier::ITALIC),
            CursorState::Idle | CursorState::Focused => match self.mode {
                Mode::Light => base
                    .fg(self.excluded_cursor_text)
                    .add_modifier(Modifier::ITALIC),
                Mode::Dark | Mode::Plain => base.add_modifier(Modifier::ITALIC),
            },
        }
    }

    /// Subdued focused text-entry cell style when resting on an unset value (e.g. `und`).
    pub fn empty_cursor_text_cell(&self, style: Style) -> Style {
        self.cursor_cell(style, true)
            .fg(self.empty_focused_text)
            .add_modifier(Modifier::ITALIC)
    }

    /// Background for the unfilled portion of a progress bar.
    pub fn editable_background(&self) -> Style {
        Style::default().bg(self.editable_ground)
    }

    /// Status-bar hint style for actions that open a modal surface.
    pub fn handover(&self) -> Style {
        let style = Style::default()
            .fg(self.editable_text)
            .bg(self.handover_ground);
        self.plain_only(style, Modifier::REVERSED)
    }

    pub fn divider(&self) -> Style {
        Style::default()
            .fg(self.divider)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::UNDERLINED | Modifier::ITALIC)
    }

    /// Column caption style over editable columns.
    pub fn heading(&self) -> Style {
        Style::default()
            .fg(self.heading)
            .add_modifier(Modifier::BOLD)
    }

    /// Clean completion banner (e.g., muxing, extraction, re-encoding, or save succeeded).
    pub fn ok_notice(&self) -> Style {
        let style = Style::default()
            .fg(self.ok_notice_text)
            .bg(self.ok_notice_background);
        self.plain_only(style, Modifier::BOLD)
    }

    pub fn notice(&self) -> Style {
        let style = Style::default()
            .fg(self.notice_text)
            .bg(self.notice_background);
        self.plain_only(style, Modifier::REVERSED)
    }

    pub fn alert_notice(&self) -> Style {
        let style = Style::default()
            .fg(self.alert_text)
            .bg(self.alert_background);
        self.plain_only(
            style,
            Modifier::REVERSED | Modifier::BOLD | Modifier::UNDERLINED,
        )
    }

    pub fn footer(&self) -> Style {
        self.dim()
    }

    /// Persistent data alert, off a cursor row.
    fn alert_foreground(&self) -> Style {
        let style = Style::default().fg(self.alert);
        self.plain_only(style, Modifier::BOLD | Modifier::UNDERLINED)
    }

    pub fn alert_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.alert_foreground(),
            _ => self.alert_notice(),
        }
    }

    /// Highlight mark on the source file of the currently selected track.
    pub fn source_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.accent(),
            _ => self.row(cursor),
        }
    }

    /// Spinner style on a file row currently being measured.
    pub fn working_mark(&self, cursor: CursorState) -> Style {
        match cursor {
            CursorState::None => self.accent().add_modifier(Modifier::BOLD),
            _ => self.row(cursor).add_modifier(Modifier::BOLD),
        }
    }
}

/// Guard that ensures raw mode is disabled when dropped, even on panic or early return.
#[cfg(unix)]
struct TtyRawGuard {
    fd: libc::c_int,
    original: libc::termios,
}

#[cfg(unix)]
impl TtyRawGuard {
    fn enter(fd: libc::c_int) -> Option<Self> {
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut original) } != 0 {
            return None;
        }
        let mut raw = original;
        unsafe { libc::cfmakeraw(&mut raw) };
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return None;
        }
        Some(Self { fd, original })
    }
}

#[cfg(unix)]
impl Drop for TtyRawGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.original);
        }
    }
}

/// Returns true if `reply` contains a primary Device Attributes (DA1) response.
///
/// DA1 responses start with `\x1b[` (or `\x1b[?`) followed by at least one
/// parameter byte and end with `c` (so an echoed bare `\x1b[c` query is ignored).
pub fn has_da1_reply(reply: &[u8]) -> bool {
    let mut i = 0;
    while i < reply.len() {
        if reply[i..].starts_with(b"\x1b[") {
            let start = i + 2;
            let mut j = start;
            if j < reply.len() && reply[j] == b'?' {
                j += 1;
            }
            while j < reply.len() && (reply[j].is_ascii_digit() || reply[j] == b';') {
                j += 1;
            }
            if j > start && j < reply.len() && reply[j] == b'c' {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[cfg(unix)]
fn is_ssh_session() -> bool {
    ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

fn has_incomplete_escape_reply(reply: &[u8]) -> bool {
    reply.windows(2).any(|w| w == b"\x1b]" || w == b"\x1b[") && !has_da1_reply(reply)
}

fn drain_background_reply_with<F>(
    deadline: std::time::Duration,
    grace: std::time::Duration,
    mut wait_and_read: F,
) -> Option<Mode>
where
    F: FnMut(&mut [u8], std::time::Duration) -> std::io::Result<usize>,
{
    let started = std::time::Instant::now();
    let mut end = deadline;
    let mut extended = false;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 64];

    loop {
        let elapsed = started.elapsed();
        if elapsed >= end {
            if !extended && has_incomplete_escape_reply(&reply) && !grace.is_zero() {
                extended = true;
                end += grace;
            } else {
                return parse_background(&String::from_utf8_lossy(&reply));
            }
        }

        let left = end.saturating_sub(elapsed);
        match wait_and_read(&mut chunk, left) {
            Ok(0) => return parse_background(&String::from_utf8_lossy(&reply)),
            Ok(read) => {
                reply.extend_from_slice(&chunk[..read]);
                if has_da1_reply(&reply) || reply.len() > 4096 {
                    return parse_background(&String::from_utf8_lossy(&reply));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                if !extended && has_incomplete_escape_reply(&reply) && !grace.is_zero() {
                    extended = true;
                    end += grace;
                    continue;
                }
                return parse_background(&String::from_utf8_lossy(&reply));
            }
            Err(_) => return parse_background(&String::from_utf8_lossy(&reply)),
        }
    }
}

#[cfg(unix)]
fn select_readable(fd: libc::c_int, left: std::time::Duration) -> std::io::Result<()> {
    if fd < 0 || (fd as usize) >= libc::FD_SETSIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "tty fd exceeds FD_SETSIZE",
        ));
    }
    // SAFETY: `fd_set` is a plain C struct of integer bitmasks; `fd` was bounds-checked above.
    let mut readfds: libc::fd_set = unsafe { std::mem::zeroed() };
    unsafe {
        libc::FD_ZERO(&mut readfds);
        libc::FD_SET(fd, &mut readfds);
    }
    let clamped = left.max(std::time::Duration::from_millis(1));
    let mut timeout = libc::timeval {
        tv_sec: clamped.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
        tv_usec: clamped.subsec_micros() as libc::suseconds_t,
    };
    let ready = unsafe {
        libc::select(
            fd + 1,
            &mut readfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut timeout,
        )
    };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if ready == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
    }
    Ok(())
}

#[cfg(unix)]
fn wait_for_tty_readable(fd: libc::c_int, left: std::time::Duration) -> std::io::Result<()> {
    let mut poller = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout_ms = left.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
    // SAFETY: one initialised pollfd, and a count that matches it.
    let ready = unsafe { libc::poll(&mut poller, 1, timeout_ms) };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if ready == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
    }
    if (poller.revents & libc::POLLNVAL) != 0 {
        // On macOS (Darwin), `poll(2)` does not support `/dev/tty` and returns
        // immediately with `POLLNVAL`. Fall back to `select(2)`, which honors
        // the timeout on the controlling terminal device.
        return select_readable(fd, left);
    }
    if (poller.revents & libc::POLLIN) == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    }
    Ok(())
}

/// Queries the terminal's background colour via OSC 11 (`\x1b]11;?\x07`).
///
/// Uses a longer deadline over SSH links (`400ms` vs `120ms` locally) and extends
/// up to `150ms` when a partial escape response has started arriving without its
/// trailing DA1 (`\x1b[c`) sentinel, preventing late reply bytes from leaking
/// into `crossterm::event::read()`.
#[cfg(unix)]
pub fn query_background() -> Option<Mode> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    let mut terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;

    let fd = terminal.as_raw_fd();
    let _guard = TtyRawGuard::enter(fd)?;

    // Send OSC 11 background query followed immediately by DA1 sentinel.
    terminal.write_all(b"\x1b]11;?\x07\x1b[c").ok()?;
    terminal.flush().ok()?;

    let deadline = if is_ssh_session() {
        std::time::Duration::from_millis(400)
    } else {
        std::time::Duration::from_millis(120)
    };
    let grace = std::time::Duration::from_millis(150);

    drain_background_reply_with(deadline, grace, |chunk, left| {
        wait_for_tty_readable(fd, left)?;
        terminal.read(chunk)
    })
}

#[cfg(not(unix))]
pub fn query_background() -> Option<Mode> {
    None
}

/// Parses a terminated OSC 11 reply (`\x1b]11;rgb:RRRR/GGGG/BBBB` ended by BEL or ST) into `Mode::Light` or `Mode::Dark`.
pub fn parse_background(reply: &str) -> Option<Mode> {
    const PREFIX: &str = "\x1b]11;rgb:";
    let osc11_idx = reply.find(PREFIX)?;
    let rest = &reply[osc11_idx + PREFIX.len()..];
    let bel = rest.find('\x07');
    let st = rest.find("\x1b\\");
    let end = match (bel, st) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    let body = &rest[..end];
    let mut components = body.split('/').map(str::trim);

    let mut channel = || -> Option<f64> {
        let part = components.next()?;
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }

        // Parse up to 4 significant hex digits to prevent 16u64.pow overflow on >= 16 digits.
        let s = if part.len() > 4 { &part[..4] } else { part };

        let value = u32::from_str_radix(s, 16).ok()? as f64;
        let full = (16u64.pow(s.len() as u32) - 1) as f64;
        Some(value / full)
    };

    let (red, green, blue) = (channel()?, channel()?, channel()?);
    if components.next().is_some() {
        return None;
    }

    Some(mode_for_rgb(red, green, blue))
}

/// WCAG 2.1 relative luminance of sRGB channels in `0.0..=1.0`.
fn relative_luminance(red: f64, green: f64, blue: f64) -> f64 {
    let linear = |channel: f64| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };

    0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
}

/// Chooses `Mode::Light` when relative sRGB luminance exceeds the 0.179 WCAG midpoint.
fn mode_for_rgb(red: f64, green: f64, blue: f64) -> Mode {
    if relative_luminance(red, green, blue) > 0.179 {
        Mode::Light
    } else {
        Mode::Dark
    }
}

/// Detects the theme mode; see [`detected`] for the order of precedence.
pub fn detect() -> Mode {
    detected().1
}

/// The environment variables that choose a theme, as read (`None` when unset).
#[derive(Debug, Default, Clone, Copy)]
pub struct Environment<'a> {
    pub mkvtui_theme: Option<&'a str>,
    pub no_color: Option<&'a str>,
    pub term: Option<&'a str>,
    pub colorfgbg: Option<&'a str>,
}

/// Same as [`detect`], returning the detection source description for `--theme-probe`.
///
/// Precedence: `MKVTUI_THEME`, then `NO_COLOR` (set and non-empty, per no-color.org),
/// `TERM=dumb`, the terminal's own background (OSC 11), `COLORFGBG`, and finally dark.
pub fn detected() -> (&'static str, Mode) {
    let read = |name: &str| std::env::var(name).ok();
    let (theme, no_color, term, colorfgbg) = (
        read("MKVTUI_THEME"),
        read("NO_COLOR"),
        read("TERM"),
        read("COLORFGBG"),
    );

    choose(
        Environment {
            mkvtui_theme: theme.as_deref(),
            no_color: no_color.as_deref(),
            term: term.as_deref(),
            colorfgbg: colorfgbg.as_deref(),
        },
        query_background,
    )
}

/// Same as [`detected`], but without probing the terminal via OSC 11 (`/dev/tty`).
///
/// Suitable for non-interactive commands (`--once`, `--inspect`) where querying
/// the terminal in raw mode is undesirable.
pub fn detected_offline() -> (&'static str, Mode) {
    let read = |name: &str| std::env::var(name).ok();
    let (theme, no_color, term, colorfgbg) = (
        read("MKVTUI_THEME"),
        read("NO_COLOR"),
        read("TERM"),
        read("COLORFGBG"),
    );

    choose(
        Environment {
            mkvtui_theme: theme.as_deref(),
            no_color: no_color.as_deref(),
            term: term.as_deref(),
            colorfgbg: colorfgbg.as_deref(),
        },
        || None,
    )
}

/// Same as [`detect`], but without probing the terminal via OSC 11.
pub fn detect_offline() -> Mode {
    detected_offline().1
}

/// [`detected`] with the environment and the (slow, terminal-touching) OSC 11 query passed in.
/// A colourless choice never runs `query`.
pub fn choose(env: Environment, query: impl FnOnce() -> Option<Mode>) -> (&'static str, Mode) {
    if let Some(mode) = env.mkvtui_theme.and_then(Mode::parse) {
        return ("MKVTUI_THEME", mode);
    }

    if env.no_color.is_some_and(|value| !value.is_empty()) {
        return ("NO_COLOR", Mode::Plain);
    }

    if env.term == Some("dumb") {
        return ("TERM=dumb", Mode::Plain);
    }

    if let Some(mode) = query() {
        return ("the terminal's own background (OSC 11)", mode);
    }

    let Some(value) = env.colorfgbg else {
        return (
            "nothing -- neither the terminal nor the environment said",
            Mode::Dark,
        );
    };

    match colorfgbg_mode(value) {
        Some(mode) => ("COLORFGBG", mode),
        None => ("COLORFGBG, which did not parse", Mode::Dark),
    }
}

/// Reads the background slot (the last `;` field) of a `COLORFGBG` value.
fn colorfgbg_mode(value: &str) -> Option<Mode> {
    let background = value.rsplit(';').next()?.parse::<u8>().ok()?;

    Some(match is_light(background) {
        true => Mode::Light,
        false => Mode::Dark,
    })
}

impl Mode {
    pub fn parse(name: &str) -> Option<Mode> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Mode::Light),
            "dark" => Some(Mode::Dark),
            "plain" => Some(Mode::Plain),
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

/// Conservative dark terminal background colour used for contrast checks.
pub const DARK_GROUND: Color = Color::Indexed(234);

/// Conservative light terminal background colour used for contrast checks.
pub const LIGHT_GROUND: Color = Color::Indexed(255);

/// Conservative contrast reference background for a theme [`Mode`], or `None` for [`Mode::Plain`].
pub fn ground_for(mode: Mode) -> Option<Color> {
    match mode {
        Mode::Dark => Some(DARK_GROUND),
        Mode::Light => Some(LIGHT_GROUND),
        Mode::Plain => None,
    }
}

/// Converts an xterm 256-colour index to `(red, green, blue)` bytes `(0..=255)`.
pub fn indexed_rgb_u8(index: u8) -> (u8, u8, u8) {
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
            base[index as usize]
        }
        16..=231 => {
            let steps = [0u8, 95, 135, 175, 215, 255];
            let at = index - 16;
            (
                steps[(at / 36) as usize],
                steps[((at / 6) % 6) as usize],
                steps[(at % 6) as usize],
            )
        }
        _ => {
            let grey = 8 + (index - 232) * 10;
            (grey, grey, grey)
        }
    }
}

/// Converts an xterm 256-colour index to sRGB channels `(0.0..=255.0)`.
fn indexed_rgb(index: u8) -> (f64, f64, f64) {
    let (red, green, blue) = indexed_rgb_u8(index);
    (f64::from(red), f64::from(green), f64::from(blue))
}

/// Computes the WCAG 2.1 contrast ratio between two indexed terminal colours.
///
/// Returns `None` if either colour is not `Color::Indexed(_)`.
pub fn contrast_ratio(a: Color, b: Color) -> Option<f64> {
    let luminance = |colour: Color| -> Option<f64> {
        let Color::Indexed(index) = colour else {
            return None;
        };
        let (red, green, blue) = indexed_rgb(index);
        Some(relative_luminance(red / 255.0, green / 255.0, blue / 255.0))
    };

    let (a, b) = (luminance(a)?, luminance(b)?);
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };

    Some((hi + 0.05) / (lo + 0.05))
}

#[cfg(test)]
mod contrast {
    use super::contrast_ratio as ratio;
    use super::*;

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

    const KINDS: [&str; 6] = [
        "video",
        "audio",
        "subtitles",
        "chapters",
        "attachment",
        "tags",
    ];

    fn themes() -> [(Theme, Color, &'static str); 2] {
        [
            (Theme::dark(), DARK_GROUND, "dark"),
            (Theme::light(), LIGHT_GROUND, "light"),
        ]
    }

    #[test]
    fn themes_meet_their_contrast_targets() {
        for (theme, ground, which) in themes() {
            for (name, colour) in [
                ("secondary", theme.secondary),
                ("read_only", theme.read_only),
                ("heading", theme.heading),
                ("accent", theme.accent),
                ("destination", theme.destination),
                ("configuration", theme.configuration),
                ("alert", theme.alert),
                ("video kind", theme.kind_video),
                ("audio kind", theme.kind_audio),
                ("subtitles kind", theme.kind_subtitles),
                ("meta kind", theme.kind_meta),
                ("attachment kind", theme.kind_attachment),
            ] {
                assert_contrast(which, name, colour, ground, 4.5);
            }

            // Non-text UI graphics (directory `■`/`↑` markers and focused scrollbar thumb)
            // follow WCAG 1.4.11 ≥ 3.0:1; idle chrome stays clearly legible against ground.
            assert_contrast(which, "directory marker", theme.directory, ground, 3.0);
            assert_contrast(
                which,
                "scrollbar thumb (focused)",
                theme.scrollbar_thumb_focused,
                ground,
                3.0,
            );
            assert_contrast(
                which,
                "scrollbar thumb (idle)",
                theme.scrollbar_thumb_idle,
                ground,
                2.5,
            );
            assert_contrast(which, "idle border", theme.border_idle, ground, 1.5);

            for (name, style) in [
                ("editable cell", theme.editable_cell(CursorState::None)),
                ("empty editable control", theme.empty_control_value(false)),
                ("empty focused control", theme.empty_control_value(true)),
                (
                    "empty editable cell (none)",
                    theme.empty_editable_cell(CursorState::None),
                ),
                (
                    "empty editable cell (idle)",
                    theme.empty_editable_cell(CursorState::Idle),
                ),
                (
                    "empty editable cell (focused)",
                    theme.empty_editable_cell(CursorState::Focused),
                ),
                (
                    "empty cursor text cell",
                    theme.empty_cursor_text_cell(theme.empty_editable_cell(CursorState::Focused)),
                ),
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
                ("held row", theme.held_row()),
                ("active control", theme.active_control()),
                ("text entry", theme.text_entry()),
                ("handover band", theme.handover()),
                ("ok notice", theme.ok_notice()),
                ("notice", theme.notice()),
                ("alert notice", theme.alert_notice()),
                ("idle excluded row", theme.excluded_row(CursorState::Idle)),
                (
                    "focused excluded row",
                    theme.excluded_row(CursorState::Focused),
                ),
                (
                    "idle excluded lane",
                    theme.excluded_cell(theme.editable_cell(CursorState::Idle), CursorState::Idle),
                ),
                (
                    "focused excluded lane",
                    theme.excluded_cell(
                        theme.editable_cell(CursorState::Focused),
                        CursorState::Focused,
                    ),
                ),
                ("attachment mark (idle)", theme.attachment_mark(false)),
                ("attachment mark (chosen)", theme.attachment_mark(true)),
                ("attachment tag (idle)", theme.attachment_tag(false)),
                ("attachment tag (chosen)", theme.attachment_tag(true)),
            ] {
                assert_style_contrast(which, name, style);
            }

            assert_contrast(
                which,
                "attachable dim",
                fg_of(theme.attachable_dim()),
                ground,
                3.0,
            );

            for kind in KINDS {
                for cursor in [CursorState::Idle, CursorState::Focused] {
                    let name = format!("{kind} glyph on a {cursor:?} cursor row");
                    assert_style_contrast(which, &name, theme.track_kind(kind, cursor));
                }
            }

            // Dividers only sit inside editable lanes (or held rows), where white acts as a
            // clean cutout slit between adjacent cells on both dark and light themes.
            let divider_floor = match theme.mode() {
                Mode::Dark => 3.0,
                Mode::Light | Mode::Plain => 1.4,
            };
            for (name, background) in [
                ("editable ground", theme.editable_ground),
                ("idle cursor lane", theme.cursor_idle_lane),
                ("focused cursor lane", theme.cursor_focused_lane),
                ("held row", theme.held),
            ] {
                let name = format!("divider on {name}");
                assert_contrast(which, &name, theme.divider, background, divider_floor);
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

    fn fg_of(style: Style) -> Color {
        style.fg.expect("a foreground")
    }

    #[test]
    fn an_excluded_row_is_faded_off_the_cursor_and_italic_on_it() {
        for (theme, _, which) in themes() {
            let off = theme.excluded_row(CursorState::None);
            assert_eq!(off.fg, Some(Color::Reset), "{which}: ordinary text");
            assert!(off.add_modifier.contains(Modifier::DIM), "{which}");
            assert!(!off.add_modifier.contains(Modifier::ITALIC), "{which}");

            for cursor in [CursorState::Idle, CursorState::Focused] {
                let on = theme.excluded_row(cursor);
                assert_eq!(on.fg, Some(theme.excluded_cursor_text), "{which}");
                assert!(!on.add_modifier.contains(Modifier::ITALIC), "{which}");
                assert!(!on.add_modifier.contains(Modifier::BOLD), "{which}");
                assert!(
                    !on.add_modifier.contains(Modifier::DIM),
                    "{which}: DIM would break the cursor band's contrast"
                );
            }
        }
    }

    #[test]
    fn a_muted_cell_is_not_faded_a_second_time() {
        for (theme, _, which) in themes() {
            let muted =
                theme.excluded_cell(theme.read_only_cell(CursorState::None), CursorState::None);
            assert_eq!(muted.fg, Some(theme.text), "{which}: resets to ordinary text");
            assert!(muted.add_modifier.contains(Modifier::DIM), "{which}");
            assert!(!muted.add_modifier.contains(Modifier::ITALIC), "{which}");

            for kind in KINDS {
                let kind_cell = theme.excluded_cell(
                    theme.track_kind(kind, CursorState::None),
                    CursorState::None,
                );
                assert_eq!(kind_cell.fg, Some(theme.text), "{which}: {kind} desaturates to text");
                assert!(kind_cell.add_modifier.contains(Modifier::DIM), "{which}");
                assert!(!kind_cell.add_modifier.contains(Modifier::ITALIC), "{which}");
            }

            let editable =
                theme.excluded_cell(theme.editable_cell(CursorState::None), CursorState::None);
            assert_eq!(editable.fg, Some(theme.editable_text), "{which}");
            assert!(editable.add_modifier.contains(Modifier::DIM), "{which}");
            assert!(!editable.add_modifier.contains(Modifier::ITALIC), "{which}");
        }
    }

    #[test]
    fn the_five_kinds_are_told_apart_by_colour() {
        for (theme, _, which) in themes() {
            let mut seen = Vec::new();
            for kind in ["video", "audio", "subtitles", "chapters", "attachment"] {
                let colour = theme.track_kind(kind, CursorState::None).fg;
                assert!(!seen.contains(&colour), "{which}: {kind} repeats a hue");
                seen.push(colour);
            }

            assert_eq!(
                theme.track_kind("tags", CursorState::None),
                theme.track_kind("chapters", CursorState::None),
                "{which}: chapters and tags share a hue"
            );
            assert_eq!(
                theme.track_kind("something else", CursorState::None).fg,
                Some(Color::Reset),
                "{which}: an unknown kind is ordinary text"
            );
        }
    }

    #[test]
    fn the_divider_cuts_a_white_gap_through_light_editable_lanes() {
        let light = Theme::light();

        assert_eq!(light.divider, Color::Indexed(231), "white cutout slit");
        assert!(
            ratio(light.divider, light.editable_ground).expect("fixed colours") >= 1.4,
            "must visibly separate adjacent light editable cells"
        );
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
    fn parse_background_validates_osc11_prefix() {
        assert_eq!(parse_background("rgb:ffff/ffff/ffff"), None);
        assert_eq!(parse_background("rgb:ffff/ffff/ffff\x07"), None);
        assert_eq!(parse_background("\x1b]10;rgb:ffff/ffff/ffff\x07"), None);
        assert_eq!(parse_background("\x1b]12;rgb:ffff/ffff/ffff\x07"), None);
        assert_eq!(
            parse_background("\x1b]11;rgb:ffff/ffff/ffff\x07"),
            Some(Mode::Light)
        );
    }

    #[test]
    fn parse_background_handles_long_and_leading_zero_hex_without_overflow() {
        // 16 or more leading-zero hex digits would overflow 16u64.pow without protection
        let sixteen_zeros = "\x1b]11;rgb:0000000000000000/0000000000000000/0000000000000000\x07";
        assert_eq!(parse_background(sixteen_zeros), Some(Mode::Dark));

        let thirty_two_zeros = "\x1b]11;rgb:00000000000000000000000000000000/00000000000000000000000000000000/00000000000000000000000000000000\x07";
        assert_eq!(parse_background(thirty_two_zeros), Some(Mode::Dark));

        let sixteen_fs = "\x1b]11;rgb:ffffffffffffffff/ffffffffffffffff/ffffffffffffffff\x07";
        assert_eq!(parse_background(sixteen_fs), Some(Mode::Light));

        // Mixed with leading zeros
        let leading_zero_dark = "\x1b]11;rgb:0000ffff/0000ffff/0000ffff\x07";
        assert_eq!(parse_background(leading_zero_dark), Some(Mode::Dark));
    }

    #[test]
    fn da1_bounded_reply_and_parsing() {
        assert!(has_da1_reply(b"\x1b[?62;1;2c"));
        assert!(has_da1_reply(b"\x1b[?1;0c"));
        assert!(has_da1_reply(b"\x1b[0c"));
        assert!(!has_da1_reply(b"\x1b[c"));
        assert!(!has_da1_reply(b"\x1b]11;rgb:ffff/ffff/ffff\x07"));
        assert!(!has_da1_reply(b"\x1b[?62;1;"));

        // Echoed query before actual reply, and truncated unterminated reply.
        assert_eq!(
            parse_background("\x1b]11;?\x07\x1b]11;rgb:ffff/ffff/ffff\x07"),
            Some(Mode::Light)
        );
        assert_eq!(parse_background("\x1b]11;rgb:ffff/ffff/0"), None);

        // OSC 11 response followed by DA1 response
        let combined = "\x1b]11;rgb:0000/0000/0000\x07\x1b[?62;1;2c";
        assert!(has_da1_reply(combined.as_bytes()));
        assert_eq!(parse_background(combined), Some(Mode::Dark));

        let combined_light = "\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?1;2c";
        assert!(has_da1_reply(combined_light.as_bytes()));
        assert_eq!(parse_background(combined_light), Some(Mode::Light));

        // Terminal that ignores OSC 11 and only answers DA1
        let da1_alone = "\x1b[?62;1;2c";
        assert!(has_da1_reply(da1_alone.as_bytes()));
        assert_eq!(parse_background(da1_alone), None);
    }

    #[test]
    fn an_explicit_theme_beats_the_guess() {
        assert_eq!(Mode::parse("light"), Some(Mode::Light));
        assert_eq!(Mode::parse("Dark"), Some(Mode::Dark));
        assert_eq!(Mode::parse("  LIGHT "), Some(Mode::Light));
        assert_eq!(Mode::parse("plain"), Some(Mode::Plain));
        assert_eq!(Mode::parse(" PLAIN "), Some(Mode::Plain));

        assert_eq!(Mode::parse("lite"), None);
        assert_eq!(Mode::parse(""), None);
    }

    #[test]
    fn ordinary_text_is_the_terminals_own_foreground() {
        for theme in [Theme::dark(), Theme::light(), Theme::plain()] {
            assert_eq!(theme.text, Color::Reset, "in {:?} mode", theme.mode());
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
                theme.mode()
            );
            assert_ne!(heading.fg, text.fg, "a caption should recede, not match");
        }
    }

    #[test]
    fn read_only_is_always_a_different_colour_from_ordinary_text() {
        for theme in [Theme::dark(), Theme::light()] {
            assert_ne!(theme.read_only, theme.text, "in {:?} mode", theme.mode());
        }
    }

    #[test]
    fn colorfgbg_is_read_when_it_is_there_and_guessed_at_when_not() {
        assert_eq!(colorfgbg_mode("15;0"), Some(Mode::Dark), "white on black");
        assert_eq!(colorfgbg_mode("0;15"), Some(Mode::Light), "black on white");
        assert_eq!(
            colorfgbg_mode("0;7"),
            Some(Mode::Light),
            "black on light grey"
        );
        assert_eq!(
            colorfgbg_mode("15;234"),
            Some(Mode::Dark),
            "a dark 256-colour background"
        );
        assert_eq!(
            colorfgbg_mode("0;255"),
            Some(Mode::Light),
            "a light 256-colour background"
        );
        assert_eq!(colorfgbg_mode("nonsense"), None, "an unparseable value");
    }

    fn no_terminal() -> Option<Mode> {
        panic!("a colourless or explicit choice must not query the terminal");
    }

    #[test]
    fn no_color_asks_for_the_plain_theme_without_touching_the_terminal() {
        let env = Environment {
            no_color: Some("1"),
            colorfgbg: Some("0;15"),
            ..Environment::default()
        };

        assert_eq!(choose(env, no_terminal), ("NO_COLOR", Mode::Plain));
    }

    #[test]
    fn an_empty_no_color_is_the_same_as_none() {
        let env = Environment {
            no_color: Some(""),
            ..Environment::default()
        };

        assert_eq!(
            choose(env, || Some(Mode::Light)),
            ("the terminal's own background (OSC 11)", Mode::Light)
        );
    }

    #[test]
    fn a_dumb_terminal_gets_the_plain_theme_without_touching_the_terminal() {
        let env = Environment {
            term: Some("dumb"),
            ..Environment::default()
        };
        assert_eq!(choose(env, no_terminal), ("TERM=dumb", Mode::Plain));

        let env = Environment {
            term: Some("xterm-256color"),
            ..Environment::default()
        };
        assert_eq!(choose(env, || Some(Mode::Dark)).1, Mode::Dark);
    }

    #[test]
    fn detection_follows_its_documented_precedence() {
        let everything = Environment {
            mkvtui_theme: Some("light"),
            no_color: Some("1"),
            term: Some("dumb"),
            colorfgbg: Some("15;0"),
        };
        assert_eq!(
            choose(everything, no_terminal),
            ("MKVTUI_THEME", Mode::Light)
        );

        let plain_by_choice = Environment {
            mkvtui_theme: Some("plain"),
            ..Environment::default()
        };
        assert_eq!(
            choose(plain_by_choice, no_terminal),
            ("MKVTUI_THEME", Mode::Plain)
        );

        let unusable_choice = Environment {
            mkvtui_theme: Some("sepia"),
            no_color: Some("1"),
            ..Environment::default()
        };
        assert_eq!(choose(unusable_choice, no_terminal).1, Mode::Plain);

        let asked = Environment {
            colorfgbg: Some("15;0"),
            ..Environment::default()
        };
        assert_eq!(
            choose(asked, || Some(Mode::Light)).1,
            Mode::Light,
            "the terminal's own answer beats COLORFGBG"
        );
        assert_eq!(
            choose(asked, || None),
            ("COLORFGBG", Mode::Dark),
            "COLORFGBG answers when the terminal does not"
        );

        let garbled = Environment {
            colorfgbg: Some("nonsense"),
            ..Environment::default()
        };
        assert_eq!(
            choose(garbled, || None),
            ("COLORFGBG, which did not parse", Mode::Dark)
        );
        assert_eq!(choose(Environment::default(), || None).1, Mode::Dark);
    }

    /// Every style `Theme` hands out, for a sweep over all of them.
    fn every_style(theme: &Theme) -> Vec<(String, Style)> {
        let mut styles: Vec<(String, Style)> = vec![
            ("normal".into(), theme.normal()),
            ("dim".into(), theme.dim()),
            ("caveat".into(), theme.caveat()),
            ("read_only".into(), theme.read_only()),
            ("accent".into(), theme.accent()),
            ("destination".into(), theme.destination()),
            ("directory".into(), theme.directory()),
            ("configuration".into(), theme.configuration()),
            ("border(true)".into(), theme.border(true)),
            ("border(false)".into(), theme.border(false)),
            ("progress_fill".into(), theme.progress_fill()),
            ("scrollbar_thumb(false)".into(), theme.scrollbar_thumb(false)),
            ("scrollbar_thumb(true)".into(), theme.scrollbar_thumb(true)),
            ("held_row".into(), theme.held_row()),
            ("active_control".into(), theme.active_control()),
            ("text_entry".into(), theme.text_entry()),
            (
                "empty_control_value(false)".into(),
                theme.empty_control_value(false),
            ),
            (
                "empty_control_value(true)".into(),
                theme.empty_control_value(true),
            ),
            ("editable_background".into(), theme.editable_background()),
            ("handover".into(), theme.handover()),
            ("divider".into(), theme.divider()),
            ("heading".into(), theme.heading()),
            ("ok_notice".into(), theme.ok_notice()),
            ("notice".into(), theme.notice()),
            ("alert_notice".into(), theme.alert_notice()),
            ("footer".into(), theme.footer()),
            (
                "cursor_cell(text)".into(),
                theme.cursor_cell(theme.normal(), true),
            ),
            (
                "cursor_cell(reversed)".into(),
                theme.cursor_cell(theme.normal(), false),
            ),
            (
                "empty_cursor_text_cell".into(),
                theme.empty_cursor_text_cell(theme.empty_editable_cell(CursorState::Focused)),
            ),
            ("attachable_dim".into(), theme.attachable_dim()),
            ("attachment_mark(false)".into(), theme.attachment_mark(false)),
            ("attachment_mark(true)".into(), theme.attachment_mark(true)),
            ("attachment_tag(false)".into(), theme.attachment_tag(false)),
            ("attachment_tag(true)".into(), theme.attachment_tag(true)),
        ];

        for severity in [Severity::Refused, Severity::Warning, Severity::Failed] {
            styles.push((format!("severity({severity:?})"), theme.severity(severity)));
        }

        for cursor in [CursorState::None, CursorState::Idle, CursorState::Focused] {
            for (name, style) in [
                ("row", theme.row(cursor)),
                ("excluded_row", theme.excluded_row(cursor)),
                (
                    "excluded_cell",
                    theme.excluded_cell(theme.editable_cell(cursor), cursor),
                ),
                ("read_only_cell", theme.read_only_cell(cursor)),
                ("editable_cell", theme.editable_cell(cursor)),
                ("empty_editable_cell", theme.empty_editable_cell(cursor)),
                ("secondary_cell", theme.secondary_cell(cursor)),
                (
                    "changed_value",
                    theme.changed_value(theme.row(cursor), cursor),
                ),
                ("alert_mark", theme.alert_mark(cursor)),
                ("source_mark", theme.source_mark(cursor)),
                ("working_mark", theme.working_mark(cursor)),
            ] {
                styles.push((format!("{name}({cursor:?})"), style));
            }

            for kind in [
                "video",
                "audio",
                "subtitles",
                "chapters",
                "tags",
                "attachment",
                "?",
            ] {
                styles.push((
                    format!("track_kind({kind}, {cursor:?})"),
                    theme.track_kind(kind, cursor),
                ));
            }
        }

        styles
    }

    #[test]
    fn the_plain_theme_emits_no_colour_at_all() {
        let theme = Theme::plain();
        let colourless = |colour: Option<Color>| matches!(colour, None | Some(Color::Reset));

        let debug = format!("{theme:?}");
        assert!(
            !debug.contains("Indexed") && !debug.contains("Rgb"),
            "a palette entry is not Color::Reset: {debug}"
        );

        for (name, style) in every_style(&theme) {
            assert!(colourless(style.fg), "plain {name} has fg {:?}", style.fg);
            assert!(colourless(style.bg), "plain {name} has bg {:?}", style.bg);
            assert!(
                colourless(style.underline_color),
                "plain {name} has underline colour {:?}",
                style.underline_color
            );
        }
    }

    #[test]
    fn the_colour_themes_still_use_colour() {
        for theme in [Theme::dark(), Theme::light()] {
            let coloured = every_style(&theme)
                .into_iter()
                .filter(|(_, style)| matches!(style.fg, Some(Color::Indexed(_))))
                .count();

            assert!(coloured > 20, "{:?} has gone grey", theme.mode());
        }
    }

    #[test]
    fn plain_tells_states_apart_by_modifier_alone() {
        let theme = Theme::plain();
        let modifiers = |style: Style| style.add_modifier;

        let (none, idle, focused) = (
            modifiers(theme.row(CursorState::None)),
            modifiers(theme.row(CursorState::Idle)),
            modifiers(theme.row(CursorState::Focused)),
        );
        assert_ne!(none, idle, "an idle cursor row looks like no cursor");
        assert_ne!(idle, focused, "focus is not visible on the cursor row");
        assert!(focused.contains(Modifier::REVERSED));
        let editable = theme.editable_cell(CursorState::None);
        assert!(
            editable.add_modifier.contains(Modifier::UNDERLINED),
            "plain editable fields should show an underline"
        );
        assert_ne!(
            modifiers(editable),
            modifiers(theme.normal()),
            "plain editable fields must differ from normal text"
        );
        assert_ne!(
            modifiers(editable),
            modifiers(theme.read_only_cell(CursorState::None)),
            "plain editable fields must differ from read-only text"
        );
        assert_ne!(
            modifiers(editable),
            idle,
            "plain off-cursor editable fields must differ from idle cursor row"
        );
        assert_eq!(
            modifiers(theme.editable_cell(CursorState::Focused)),
            focused,
            "the lane follows its row"
        );

        assert!(
            theme
                .active_control()
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert!(
            theme
                .text_entry()
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
        assert_ne!(
            modifiers(theme.active_control()),
            modifiers(theme.text_entry()),
            "taking text looks like merely being active"
        );

        assert!(theme.handover().add_modifier.contains(Modifier::REVERSED));
        assert_ne!(
            modifiers(theme.ok_notice()),
            modifiers(theme.normal()),
            "an ok banner is plain text"
        );
        assert_ne!(
            modifiers(theme.ok_notice()),
            modifiers(theme.notice()),
            "an ok banner is styled like a warning"
        );
        assert_ne!(
            modifiers(theme.ok_notice()),
            modifiers(theme.alert_notice()),
            "an ok banner is styled like an alert"
        );
        assert_ne!(
            modifiers(theme.notice()),
            modifiers(theme.alert_notice()),
            "an alert is only a notice"
        );
        assert_ne!(
            modifiers(theme.alert_mark(CursorState::None)),
            modifiers(theme.normal()),
            "an alert mark is plain text"
        );
        assert_ne!(
            modifiers(theme.border(true)),
            modifiers(theme.border(false)),
            "the focused pane is not marked"
        );
        assert!(theme.read_only().add_modifier.contains(Modifier::DIM));
        assert_ne!(
            modifiers(theme.changed_value(theme.normal(), CursorState::None)),
            modifiers(theme.normal())
        );

        let excluded = theme.excluded_row(CursorState::None);
        assert!(excluded.add_modifier.contains(Modifier::DIM));
        let excluded_on = theme.excluded_row(CursorState::Focused);
        assert!(excluded_on.add_modifier.contains(Modifier::DIM));
        assert!(!excluded_on.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn a_plain_cursor_cell_stands_out_of_a_reversed_row() {
        let theme = Theme::plain();
        let row = theme.row(CursorState::Focused);

        let cell = theme.cursor_cell(row, false);
        assert!(
            !cell.add_modifier.contains(Modifier::REVERSED)
                && cell.sub_modifier.contains(Modifier::REVERSED),
            "reversing a reversed row would hide the cursor"
        );

        let typing = theme.cursor_cell(row, true);
        assert!(typing.add_modifier.contains(Modifier::UNDERLINED));
        assert_ne!(typing, cell, "taking text looks like merely being there");
    }

    #[test]
    fn background_probe_drains_late_escape_chunks_during_grace_period() {
        let chunks: &[Result<&[u8], std::io::ErrorKind>] = &[
            Ok(b"\x1b]11;rgb:ffff/"),
            Err(std::io::ErrorKind::TimedOut),
            Ok(b"ffff/ffff\x07\x1b[?62;22c"),
        ];
        let mut idx = 0usize;
        let mode = drain_background_reply_with(
            std::time::Duration::from_millis(5),
            std::time::Duration::from_millis(50),
            |buf, _left| {
                let item = chunks.get(idx).copied().unwrap_or(Ok(&[]));
                idx += 1;
                match item {
                    Ok(bytes) => {
                        let n = bytes.len().min(buf.len());
                        buf[..n].copy_from_slice(&bytes[..n]);
                        Ok(n)
                    }
                    Err(kind) => Err(std::io::Error::from(kind)),
                }
            },
        );
        assert_eq!(mode, Some(Mode::Light));
        assert_eq!(idx, 3, "trailing DA1 chunk should be drained before exit");
    }

    #[test]
    fn scrollbar_thumb_distinguishes_focus_in_every_theme() {
        for theme in [Theme::dark(), Theme::light(), Theme::plain()] {
            let focused = theme.scrollbar_thumb(true);
            let idle = theme.scrollbar_thumb(false);
            assert_ne!(
                focused,
                idle,
                "scrollbar thumb should distinguish focus in {:?} mode",
                theme.mode()
            );
            assert!(
                focused.add_modifier.contains(Modifier::BOLD),
                "focused scrollbar thumb should carry BOLD in {:?} mode",
                theme.mode()
            );
            if theme.mode() != Mode::Plain {
                assert_ne!(
                    focused.fg,
                    idle.fg,
                    "focused and idle scrollbar thumbs must use distinct colours in {:?} mode",
                    theme.mode()
                );
            }
        }
    }
}
