//! Panic-free Unix VT/SGR/Kitty input parser.
//!
//! Replaces `crossterm 0.28.1`'s Unix byte parser on TTY stdin to avoid:
//! - `parse_csi_sgr_mouse` panicking with `0u16 - 1` underflow when macOS Terminal.app
//!   emits 0-based coordinates at the top or left edges (`\x1b[<35;0;yM`, `\x1b[<35;x;0M`).
//! - `mio.rs` spinning at 100% CPU on PTY EOF without `SIGHUP`.
//! - Hanging or spinning on unknown private CSI replies (e.g. `\x1b[?999;1R`).

use std::collections::VecDeque;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

const MAX_CSI_LEN: usize = 128;
const MAX_STRING_LEN: usize = 4096;
const MAX_PASTE_BYTES: usize = 4 * 1024 * 1024;
const PASTE_END: &[u8] = b"\x1b[201~";

/// Incremental, panic-free parser turning raw Unix terminal bytes into [`Event`]s.
#[derive(Debug, Default)]
pub struct VtParser {
    buf: Vec<u8>,
    paste_buf: Vec<u8>,
    in_paste: bool,
    queue: VecDeque<Event>,
}

enum Step {
    Consumed(usize),
    NeedMore,
}

impl VtParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw bytes from stdin and queues every complete event parsed so far.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.in_paste {
            self.paste_buf.extend_from_slice(bytes);
        } else {
            self.buf.extend_from_slice(bytes);
        }
        self.parse_available();
    }

    /// Pops the next parsed event, if any.
    pub fn next_event(&mut self) -> Option<Event> {
        self.queue.pop_front()
    }

    /// True when outside bracketed paste and waiting for more bytes of an escape sequence.
    pub fn has_pending_escape(&self) -> bool {
        !self.in_paste && self.buf.first() == Some(&0x1b)
    }

    /// Resolves a lone or truncated escape sequence after the escape timeout elapses.
    ///
    /// Emits `Esc`, `Alt+[`, or `Alt+O` for exact 1–2 byte prefixes and discards
    /// truncated longer sequences so raw coordinate digits never leak as keypresses.
    pub fn flush_escape(&mut self) {
        if !self.has_pending_escape() {
            return;
        }
        match self.buf.as_slice() {
            [0x1b] => {
                self.queue
                    .push_back(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
            }
            [0x1b, b'['] => {
                self.queue.push_back(Event::Key(KeyEvent::new(
                    KeyCode::Char('['),
                    KeyModifiers::ALT,
                )));
            }
            [0x1b, b'O'] => {
                self.queue.push_back(Event::Key(KeyEvent::new(
                    KeyCode::Char('O'),
                    KeyModifiers::SHIFT | KeyModifiers::ALT,
                )));
            }
            _ => {}
        }
        self.buf.clear();
    }

    fn parse_available(&mut self) {
        loop {
            if self.in_paste {
                if let Some(end) = find_subslice(&self.paste_buf, PASTE_END) {
                    let text = String::from_utf8_lossy(&self.paste_buf[..end]).into_owned();
                    self.queue.push_back(Event::Paste(text));
                    let tail_start = end.saturating_add(PASTE_END.len());
                    let tail = self.paste_buf.split_off(tail_start);
                    self.paste_buf.clear();
                    self.buf = tail;
                    self.in_paste = false;
                    continue;
                }
                if self.paste_buf.len() > MAX_PASTE_BYTES {
                    let text = String::from_utf8_lossy(&self.paste_buf).into_owned();
                    self.queue.push_back(Event::Paste(text));
                    self.paste_buf.clear();
                    self.in_paste = false;
                }
                break;
            }

            if self.buf.is_empty() {
                break;
            }

            let step = if self.buf[0] == 0x1b {
                self.parse_escape()
            } else {
                self.parse_non_escape()
            };

            match step {
                Step::Consumed(n) => {
                    let n = n.max(1).min(self.buf.len());
                    self.buf.drain(..n);
                }
                Step::NeedMore => break,
            }
        }
    }

    fn parse_non_escape(&mut self) -> Step {
        let Some(&b) = self.buf.first() else {
            return Step::NeedMore;
        };
        if b < 0x80 {
            if let Some(key) = decode_ascii_key(b) {
                self.queue.push_back(Event::Key(key));
            }
            return Step::Consumed(1);
        }

        match std::str::from_utf8(&self.buf) {
            Ok(valid) => {
                if let Some(ch) = valid.chars().next() {
                    self.queue
                        .push_back(Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)));
                    Step::Consumed(ch.len_utf8())
                } else {
                    Step::Consumed(1)
                }
            }
            Err(err) => {
                let valid_up_to = err.valid_up_to();
                if valid_up_to > 0 {
                    if let Ok(valid) = std::str::from_utf8(&self.buf[..valid_up_to])
                        && let Some(ch) = valid.chars().next()
                    {
                        self.queue.push_back(Event::Key(KeyEvent::new(
                            KeyCode::Char(ch),
                            KeyModifiers::NONE,
                        )));
                        return Step::Consumed(ch.len_utf8());
                    }
                    Step::Consumed(1)
                } else if err.error_len().is_none() {
                    Step::NeedMore
                } else {
                    // Invalid UTF-8 lead/continuation byte: skip one byte without panicking.
                    Step::Consumed(1)
                }
            }
        }
    }

    fn parse_escape(&mut self) -> Step {
        let Some(&second) = self.buf.get(1) else {
            return Step::NeedMore;
        };

        match second {
            0x1b => {
                self.queue
                    .push_back(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
                Step::Consumed(1)
            }
            b'[' => self.parse_csi(),
            b'O' => self.parse_ss3(),
            b']' | b'P' | b'_' | b'^' => self.parse_string_sequence(),
            b if b < 0x80 => {
                if let Some(mut key) = decode_ascii_key(b) {
                    key.modifiers |= KeyModifiers::ALT;
                    self.queue.push_back(Event::Key(key));
                }
                Step::Consumed(2)
            }
            _ => match std::str::from_utf8(&self.buf[1..]) {
                Ok(valid) => {
                    if let Some(ch) = valid.chars().next() {
                        self.queue.push_back(Event::Key(KeyEvent::new(
                            KeyCode::Char(ch),
                            KeyModifiers::ALT,
                        )));
                        Step::Consumed(1 + ch.len_utf8())
                    } else {
                        Step::Consumed(1)
                    }
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        if let Ok(valid) = std::str::from_utf8(&self.buf[1..1 + valid_up_to])
                            && let Some(ch) = valid.chars().next()
                        {
                            self.queue.push_back(Event::Key(KeyEvent::new(
                                KeyCode::Char(ch),
                                KeyModifiers::ALT,
                            )));
                            return Step::Consumed(1 + ch.len_utf8());
                        }
                        Step::Consumed(2)
                    } else if err.error_len().is_none() {
                        Step::NeedMore
                    } else {
                        Step::Consumed(2)
                    }
                }
            },
        }
    }

    fn parse_ss3(&mut self) -> Step {
        let Some(&code) = self.buf.get(2) else {
            return Step::NeedMore;
        };
        let key_code = match code {
            b'A' => Some(KeyCode::Up),
            b'B' => Some(KeyCode::Down),
            b'C' => Some(KeyCode::Right),
            b'D' => Some(KeyCode::Left),
            b'H' => Some(KeyCode::Home),
            b'F' => Some(KeyCode::End),
            b'P' => Some(KeyCode::F(1)),
            b'Q' => Some(KeyCode::F(2)),
            b'R' => Some(KeyCode::F(3)),
            b'S' => Some(KeyCode::F(4)),
            _ => None,
        };
        if let Some(key_code) = key_code {
            self.queue
                .push_back(Event::Key(KeyEvent::new(key_code, KeyModifiers::NONE)));
        }
        Step::Consumed(3)
    }

    fn parse_string_sequence(&self) -> Step {
        let limit = self.buf.len().min(MAX_STRING_LEN);
        let mut i = 2;
        while i < limit {
            let b = self.buf[i];
            if b == 0x07 {
                return Step::Consumed(i + 1);
            }
            if b == 0x1b {
                if let Some(&next) = self.buf.get(i + 1) {
                    if next == b'\\' {
                        return Step::Consumed(i + 2);
                    }
                    // Premature ESC interrupts a broken OSC/DCS/APC/PM sequence; resume at ESC.
                    return Step::Consumed(i);
                }
                return Step::NeedMore;
            }
            i += 1;
        }
        if self.buf.len() >= MAX_STRING_LEN {
            Step::Consumed(MAX_STRING_LEN)
        } else {
            Step::NeedMore
        }
    }

    fn parse_csi(&mut self) -> Step {
        // Legacy X10 normal mouse report: ESC [ M Cb Cx Cy (3 raw bytes after 'M').
        if self.buf.get(2) == Some(&b'M') {
            if self.buf.len() < 6 {
                return Step::NeedMore;
            }
            let cb = self.buf[3].saturating_sub(32);
            let col = u16::from(self.buf[4].saturating_sub(33));
            let row = u16::from(self.buf[5].saturating_sub(33));
            if let Some(mouse) = decode_x10_mouse(cb, col, row) {
                self.queue.push_back(Event::Mouse(mouse));
            }
            return Step::Consumed(6);
        }

        let limit = self.buf.len().min(MAX_CSI_LEN);
        let mut i = 2;
        while i < limit {
            let b = self.buf[i];
            if (0x40..=0x7e).contains(&b) {
                let mut params = [0u8; MAX_CSI_LEN];
                let param_len = i - 2;
                params[..param_len].copy_from_slice(&self.buf[2..i]);
                let consumed = i + 1;
                self.handle_csi(&params[..param_len], b, consumed);
                return Step::Consumed(consumed);
            }
            if !(0x20..=0x3f).contains(&b) {
                // Interrupted by ESC or a control byte; drop broken prefix and resume here.
                return Step::Consumed(i);
            }
            i += 1;
        }

        if self.buf.len() >= MAX_CSI_LEN {
            Step::Consumed(MAX_CSI_LEN)
        } else {
            Step::NeedMore
        }
    }

    fn handle_csi(&mut self, params: &[u8], final_byte: u8, consumed: usize) {
        if let Some(rest) = params.strip_prefix(b"<") {
            if (final_byte == b'M' || final_byte == b'm')
                && let Some(mouse) = parse_sgr_mouse(rest, final_byte == b'm')
            {
                self.queue.push_back(Event::Mouse(mouse));
            }
            return;
        }

        // Discard private CSI replies (DA1 `?62;c`, Kitty `?0u`, `?999;1R`, etc.).
        if matches!(params.first(), Some(b'?' | b'>' | b'=')) {
            return;
        }

        let Ok(param_str) = std::str::from_utf8(params) else {
            return;
        };

        if final_byte == b'u' {
            if let Some(key) = parse_kitty_key(param_str) {
                self.queue.push_back(Event::Key(key));
            }
            return;
        }

        if final_byte == b'~' {
            let mut parts = param_str.split(';');
            let first = parts.next().unwrap_or_default().parse::<u16>().unwrap_or(0);
            if first == 200 {
                let tail = self.buf.split_off(consumed);
                self.buf.clear();
                self.paste_buf = tail;
                self.in_paste = true;
                // `parse_available` clamps `n` to `self.buf.len()` (0), so its drain is a no-op.
                return;
            }
            if first == 201 {
                return;
            }
            if first == 27
                && let (Some(mod_s), Some(code_s)) = (parts.next(), parts.next())
                && let (Ok(m), Ok(cp)) = (mod_s.parse::<u8>(), code_s.parse::<u32>())
            {
                let mods = decode_csi_modifiers(m);
                if let Some(key_code) = special_or_char_code(cp, mods) {
                    self.queue.push_back(Event::Key(KeyEvent::new(key_code, mods)));
                }
                return;
            }
            let (mods, kind) = parse_csi_mod_and_kind(parts.next());
            let key_code = match first {
                1 | 7 => Some(KeyCode::Home),
                2 => Some(KeyCode::Insert),
                3 => Some(KeyCode::Delete),
                4 | 8 => Some(KeyCode::End),
                5 => Some(KeyCode::PageUp),
                6 => Some(KeyCode::PageDown),
                11 => Some(KeyCode::F(1)),
                12 => Some(KeyCode::F(2)),
                13 => Some(KeyCode::F(3)),
                14 => Some(KeyCode::F(4)),
                15 => Some(KeyCode::F(5)),
                17 => Some(KeyCode::F(6)),
                18 => Some(KeyCode::F(7)),
                19 => Some(KeyCode::F(8)),
                20 => Some(KeyCode::F(9)),
                21 => Some(KeyCode::F(10)),
                23 => Some(KeyCode::F(11)),
                24 => Some(KeyCode::F(12)),
                _ => None,
            };
            if let Some(key_code) = key_code {
                self.queue
                    .push_back(Event::Key(KeyEvent::new_with_kind(key_code, mods, kind)));
            }
            return;
        }

        if param_str.is_empty() {
            match final_byte {
                b'I' => {
                    self.queue.push_back(Event::FocusGained);
                    return;
                }
                b'O' => {
                    self.queue.push_back(Event::FocusLost);
                    return;
                }
                _ => {}
            }
        }

        let mut parts = param_str.split(';');
        let first_part = parts.next().unwrap_or_default();
        let mod_part = parts.next();
        let (mods, kind) = parse_csi_mod_and_kind(mod_part);

        let key = match final_byte {
            b'A' => Some(KeyEvent::new_with_kind(KeyCode::Up, mods, kind)),
            b'B' => Some(KeyEvent::new_with_kind(KeyCode::Down, mods, kind)),
            b'C' => Some(KeyEvent::new_with_kind(KeyCode::Right, mods, kind)),
            b'D' => Some(KeyEvent::new_with_kind(KeyCode::Left, mods, kind)),
            b'H' => Some(KeyEvent::new_with_kind(KeyCode::Home, mods, kind)),
            b'F' => Some(KeyEvent::new_with_kind(KeyCode::End, mods, kind)),
            b'Z' => Some(KeyEvent::new_with_kind(
                KeyCode::BackTab,
                mods | KeyModifiers::SHIFT,
                kind,
            )),
            b'P' => Some(KeyEvent::new_with_kind(KeyCode::F(1), mods, kind)),
            b'Q' => Some(KeyEvent::new_with_kind(KeyCode::F(2), mods, kind)),
            b'S' => Some(KeyEvent::new_with_kind(KeyCode::F(4), mods, kind)),
            // Only treat `ESC [ 1 ; <2..=16>[:<kind>] R` as modified F3; other `R` sequences
            // are cursor position reports (CPR) and are discarded cleanly.
            b'R' => {
                let is_modified_f3 = first_part == "1"
                    && mod_part
                        .and_then(|s| s.split(':').next())
                        .and_then(|s| s.parse::<u8>().ok())
                        .is_some_and(|m| (2..=16).contains(&m));
                is_modified_f3.then(|| KeyEvent::new_with_kind(KeyCode::F(3), mods, kind))
            }
            _ => None,
        };
        if let Some(key) = key {
            self.queue.push_back(Event::Key(key));
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn decode_ascii_key(b: u8) -> Option<KeyEvent> {
    let (code, mods) = match b {
        0x09 => (KeyCode::Tab, KeyModifiers::NONE),
        0x0a | 0x0d => (KeyCode::Enter, KeyModifiers::NONE),
        0x7f => (KeyCode::Backspace, KeyModifiers::NONE),
        0x00 => (KeyCode::Char(' '), KeyModifiers::CONTROL),
        0x01..=0x1a => (
            KeyCode::Char((b - 1 + b'a') as char),
            KeyModifiers::CONTROL,
        ),
        0x1c..=0x1f => (
            KeyCode::Char((b - 0x1c + b'4') as char),
            KeyModifiers::CONTROL,
        ),
        0x20..=0x7e => {
            let c = b as char;
            let mods = if c.is_ascii_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            (KeyCode::Char(c), mods)
        }
        _ => return None,
    };
    Some(KeyEvent::new(code, mods))
}

fn decode_csi_modifiers(raw: u8) -> KeyModifiers {
    let bits = raw.saturating_sub(1);
    let mut mods = KeyModifiers::NONE;
    if bits & 1 != 0 {
        mods |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        mods |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        mods |= KeyModifiers::CONTROL;
    }
    if bits & 8 != 0 {
        mods |= KeyModifiers::SUPER;
    }
    if bits & 16 != 0 {
        mods |= KeyModifiers::HYPER;
    }
    if bits & 32 != 0 {
        mods |= KeyModifiers::META;
    }
    mods
}

fn decode_event_kind(raw: u8) -> KeyEventKind {
    match raw {
        2 => KeyEventKind::Repeat,
        3 => KeyEventKind::Release,
        _ => KeyEventKind::Press,
    }
}

fn parse_csi_mod_and_kind(part: Option<&str>) -> (KeyModifiers, KeyEventKind) {
    let Some(part) = part else {
        return (KeyModifiers::NONE, KeyEventKind::Press);
    };
    let mut sub = part.split(':');
    let m = sub
        .next()
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(1);
    let kind = sub
        .next()
        .and_then(|s| s.parse::<u8>().ok())
        .map_or(KeyEventKind::Press, decode_event_kind);
    (decode_csi_modifiers(m), kind)
}

fn special_or_char_code(cp: u32, mods: KeyModifiers) -> Option<KeyCode> {
    match cp {
        9 => Some(if mods.contains(KeyModifiers::SHIFT) {
            KeyCode::BackTab
        } else {
            KeyCode::Tab
        }),
        13 => Some(KeyCode::Enter),
        27 => Some(KeyCode::Esc),
        127 => Some(KeyCode::Backspace),
        // Kitty functional/keypad PUA range: map keypad digits/ops/navigation, ignore modifiers.
        57399..=57408 => char::from_u32(u32::from(b'0') + (cp - 57399)).map(KeyCode::Char),
        57409 => Some(KeyCode::Char('.')),
        57410 => Some(KeyCode::Char('/')),
        57411 => Some(KeyCode::Char('*')),
        57412 => Some(KeyCode::Char('-')),
        57413 => Some(KeyCode::Char('+')),
        57414 => Some(KeyCode::Enter),
        57415 => Some(KeyCode::Char('=')),
        57417 => Some(KeyCode::Left),
        57418 => Some(KeyCode::Right),
        57419 => Some(KeyCode::Up),
        57420 => Some(KeyCode::Down),
        57421 => Some(KeyCode::PageUp),
        57422 => Some(KeyCode::PageDown),
        57423 => Some(KeyCode::Home),
        57424 => Some(KeyCode::End),
        57425 => Some(KeyCode::Insert),
        57426 => Some(KeyCode::Delete),
        57358..=57454 => None,
        _ => char::from_u32(cp).map(KeyCode::Char),
    }
}

fn parse_kitty_key(param_str: &str) -> Option<KeyEvent> {
    let mut parts = param_str.split(';');
    let code_part = parts.next()?;
    let mut code_fields = code_part.split(':');
    let cp = code_fields.next()?.parse::<u32>().ok()?;
    let shifted = code_fields
        .next()
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
        .and_then(char::from_u32);

    let (mut mods, kind) = parse_csi_mod_and_kind(parts.next());

    if let Some(shifted_ch) = shifted
        && mods.contains(KeyModifiers::SHIFT)
    {
        mods.remove(KeyModifiers::SHIFT);
        return Some(KeyEvent::new_with_kind(
            KeyCode::Char(shifted_ch),
            mods,
            kind,
        ));
    }

    let code = special_or_char_code(cp, mods)?;
    Some(KeyEvent::new_with_kind(code, mods, kind))
}

fn mouse_modifiers(cb: u8) -> KeyModifiers {
    let mut mods = KeyModifiers::NONE;
    if cb & 4 != 0 {
        mods |= KeyModifiers::SHIFT;
    }
    if cb & 8 != 0 {
        mods |= KeyModifiers::ALT;
    }
    if cb & 16 != 0 {
        mods |= KeyModifiers::CONTROL;
    }
    mods
}

fn parse_sgr_mouse(params: &[u8], released: bool) -> Option<MouseEvent> {
    let s = std::str::from_utf8(params).ok()?;
    let s = s.strip_suffix(';').unwrap_or(s);
    let mut parts = s.split(';');
    let cb = parts.next()?.parse::<u8>().ok()?;
    let cx = parts.next()?.parse::<u16>().ok()?;
    let cy = parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    // Clamp 0-based coordinates emitted by macOS Terminal.app at window edges.
    let column = cx.saturating_sub(1);
    let row = cy.saturating_sub(1);
    let modifiers = mouse_modifiers(cb);

    let kind = if cb & 64 != 0 {
        match cb & 3 {
            0 => MouseEventKind::ScrollUp,
            1 => MouseEventKind::ScrollDown,
            2 => MouseEventKind::ScrollLeft,
            _ => MouseEventKind::ScrollRight,
        }
    } else if cb & 128 != 0 {
        return None;
    } else if cb & 32 != 0 {
        match cb & 3 {
            0 => MouseEventKind::Drag(MouseButton::Left),
            1 => MouseEventKind::Drag(MouseButton::Middle),
            2 => MouseEventKind::Drag(MouseButton::Right),
            _ => MouseEventKind::Moved,
        }
    } else {
        match cb & 3 {
            0 => {
                if released {
                    MouseEventKind::Up(MouseButton::Left)
                } else {
                    MouseEventKind::Down(MouseButton::Left)
                }
            }
            1 => {
                if released {
                    MouseEventKind::Up(MouseButton::Middle)
                } else {
                    MouseEventKind::Down(MouseButton::Middle)
                }
            }
            2 => {
                if released {
                    MouseEventKind::Up(MouseButton::Right)
                } else {
                    MouseEventKind::Down(MouseButton::Right)
                }
            }
            _ => MouseEventKind::Up(MouseButton::Left),
        }
    };

    Some(MouseEvent {
        kind,
        column,
        row,
        modifiers,
    })
}

fn decode_x10_mouse(cb: u8, column: u16, row: u16) -> Option<MouseEvent> {
    let modifiers = mouse_modifiers(cb);
    let kind = if cb & 64 != 0 {
        match cb & 3 {
            0 => MouseEventKind::ScrollUp,
            1 => MouseEventKind::ScrollDown,
            2 => MouseEventKind::ScrollLeft,
            _ => MouseEventKind::ScrollRight,
        }
    } else if cb & 128 != 0 {
        return None;
    } else if cb & 32 != 0 {
        match cb & 3 {
            0 => MouseEventKind::Drag(MouseButton::Left),
            1 => MouseEventKind::Drag(MouseButton::Middle),
            2 => MouseEventKind::Drag(MouseButton::Right),
            _ => MouseEventKind::Moved,
        }
    } else {
        match cb & 3 {
            0 => MouseEventKind::Down(MouseButton::Left),
            1 => MouseEventKind::Down(MouseButton::Middle),
            2 => MouseEventKind::Down(MouseButton::Right),
            _ => MouseEventKind::Up(MouseButton::Left),
        }
    };

    Some(MouseEvent {
        kind,
        column,
        row,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(parser: &mut VtParser) -> Vec<Event> {
        let mut out = Vec::new();
        while let Some(ev) = parser.next_event() {
            out.push(ev);
        }
        out
    }

    fn parse_all(bytes: &[u8]) -> Vec<Event> {
        let mut parser = VtParser::new();
        parser.feed(bytes);
        parser.flush_escape();
        drain(&mut parser)
    }

    #[test]
    fn sgr_mouse_clamps_zero_coords_and_handles_all_kinds_and_malformed_inputs() {
        let cases = [
            (b"\x1b[<35;0;0M".as_slice(), MouseEventKind::Moved, 0, 0, KeyModifiers::NONE),
            (b"\x1b[<35;123;0M".as_slice(), MouseEventKind::Moved, 122, 0, KeyModifiers::NONE),
            (b"\x1b[<32;0;27M".as_slice(), MouseEventKind::Drag(MouseButton::Left), 0, 26, KeyModifiers::NONE),
            (b"\x1b[<0;1;1M".as_slice(), MouseEventKind::Down(MouseButton::Left), 0, 0, KeyModifiers::NONE),
            (b"\x1b[<0;10;5m".as_slice(), MouseEventKind::Up(MouseButton::Left), 9, 4, KeyModifiers::NONE),
            (b"\x1b[<2;10;5M".as_slice(), MouseEventKind::Down(MouseButton::Right), 9, 4, KeyModifiers::NONE),
            (b"\x1b[<64;3;4M".as_slice(), MouseEventKind::ScrollUp, 2, 3, KeyModifiers::NONE),
            (b"\x1b[<65;3;4;M".as_slice(), MouseEventKind::ScrollDown, 2, 3, KeyModifiers::NONE),
            (b"\x1b[<28;2;2M".as_slice(), MouseEventKind::Down(MouseButton::Left), 1, 1, KeyModifiers::ALT | KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        ];
        for (seq, kind, column, row, modifiers) in cases {
            assert_eq!(
                parse_all(seq),
                vec![Event::Mouse(MouseEvent {
                    kind,
                    column,
                    row,
                    modifiers,
                })],
                "failed for {seq:?}"
            );
        }

        // Extra buttons, negative coords, missing fields, and u16 overflow are dropped cleanly without panicking.
        for bad in [
            b"\x1b[<128;5;5M".as_slice(),
            b"\x1b[<35;-1;27M".as_slice(),
            b"\x1b[<35;70000;27M".as_slice(),
            b"\x1b[<35;1;2;3M".as_slice(),
            b"\x1b[<;;1;2M".as_slice(),
            b"\x1b[<1:2;1;2M".as_slice(),
        ] {
            assert_eq!(parse_all(bad), Vec::<Event>::new(), "expected drop for {bad:?}");
        }
    }

    #[test]
    fn split_one_byte_at_a_time_parses_mouse_keys_utf8_and_paste() {
        let stream = b"\x1b[<35;0;0M\x1b[117:85;2:2u\x1b[1;3D\xc3\xa9\x1b[200~hello\nworld\x1b[201~q";
        let mut parser = VtParser::new();
        for &byte in stream {
            parser.feed(&[byte]);
        }
        parser.flush_escape();
        assert_eq!(
            drain(&mut parser),
            vec![
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: 0,
                    row: 0,
                    modifiers: KeyModifiers::NONE,
                }),
                Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('U'),
                    KeyModifiers::NONE,
                    KeyEventKind::Repeat,
                )),
                Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT)),
                Event::Key(KeyEvent::new(KeyCode::Char('é'), KeyModifiers::NONE)),
                Event::Paste("hello\nworld".to_owned()),
                Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            ]
        );
    }

    #[test]
    fn key_decoding_matches_crossterm_contract() {
        assert_eq!(
            parse_all(b"\x08"),
            vec![Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL))]
        );
        assert_eq!(
            parse_all(b"\x7f"),
            vec![Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE))]
        );
        assert_eq!(
            parse_all(b"\x1b\x7f"),
            vec![Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT))]
        );
        assert_eq!(
            parse_all(b"\x1bb"),
            vec![Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT))]
        );
        assert_eq!(
            parse_all(b"U<"),
            vec![
                Event::Key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT)),
                Event::Key(KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE)),
            ]
        );
        assert_eq!(
            parse_all(b"\x1b[Z"),
            vec![Event::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))]
        );
        assert_eq!(
            parse_all(b"\x1b[117:85;6u"),
            vec![Event::Key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::CONTROL))]
        );
        assert_eq!(
            parse_all(b"\x1b[117;2:2u"),
            vec![Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('u'),
                KeyModifiers::SHIFT,
                KeyEventKind::Repeat,
            ))]
        );
        assert_eq!(
            parse_all(b"\x1b[13;1:3u"),
            vec![Event::Key(KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ))]
        );
        assert_eq!(
            parse_all(b"\x1b[27;5;117~"),
            vec![Event::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL))]
        );
        assert_eq!(
            parse_all(b"\x1bOH"),
            vec![Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE))]
        );
        assert_eq!(
            parse_all(b"\x1b[1;2R"),
            vec![Event::Key(KeyEvent::new(KeyCode::F(3), KeyModifiers::SHIFT))]
        );
    }

    #[test]
    fn filtered_replies_and_truncated_escapes_never_leak_or_jam_keys() {
        let noise = b"\x1b[?62;c\x1b[?0u\x1b[?999;1R\x1b[24;80R\x1b]11;rgb:ffff/ffff/ffff\x07\x1b]0;title\x1b\\a";
        assert_eq!(
            parse_all(noise),
            vec![Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))]
        );

        assert_eq!(
            parse_all(b"\x1b"),
            vec![Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))]
        );
        assert_eq!(
            parse_all(b"\x1b\x1b"),
            vec![
                Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ]
        );

        // Truncated SGR mouse sequence must be discarded cleanly rather than leaking `35;123`.
        let mut parser = VtParser::new();
        parser.feed(b"\x1b[<35;123");
        assert!(parser.has_pending_escape());
        assert_eq!(drain(&mut parser), Vec::<Event>::new());
        parser.flush_escape();
        assert!(!parser.has_pending_escape());
        assert_eq!(drain(&mut parser), Vec::<Event>::new());
    }
}
