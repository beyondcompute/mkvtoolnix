use unicode_segmentation::UnicodeSegmentation;

/// Single-line grapheme-indexed text field with a caret.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    pub(super) value: String,
    pub(super) caret: usize,
}

impl TextField {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_value(value: impl Into<String>) -> Self {
        let value = value.into();
        let caret = value.graphemes(true).count();
        Self { value, caret }
    }

    pub fn with_value_at_stem(value: impl Into<String>) -> Self {
        let value = value.into();
        let caret = stem_caret(&value);
        Self { value, caret }
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn set_caret(&mut self, caret: usize) {
        self.caret = caret.min(self.len());
    }

    pub fn len(&self) -> usize {
        self.value.graphemes(true).count()
    }

    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.caret = 0;
    }

    pub fn set(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.end();
    }

    pub fn set_at_stem(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.caret = stem_caret(&self.value);
    }

    pub fn insert(&mut self, character: char) {
        let at = self.byte_at(self.caret);
        self.value.insert(at, character);
        let after = at + character.len_utf8();
        self.caret = graphemes_before(&self.value, after);
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let at = self.byte_at(self.caret);
        self.value.insert_str(at, text);
        let after = at + text.len();
        self.caret = graphemes_before(&self.value, after);
    }

    pub fn backspace(&mut self) {
        self.caret = self.caret.min(self.len());
        if self.caret == 0 {
            return;
        }
        let from = self.byte_at(self.caret - 1);
        let to = self.byte_at(self.caret);
        self.value.replace_range(from..to, "");
        self.caret -= 1;
    }

    pub fn delete(&mut self) {
        let Some((from, grapheme)) = self.value.grapheme_indices(true).nth(self.caret) else {
            return;
        };
        let to = from + grapheme.len();
        self.value.replace_range(from..to, "");
    }

    pub fn step(&mut self, right: bool) {
        if right {
            self.step_right();
        } else {
            self.step_left();
        }
    }

    pub fn step_left(&mut self) {
        self.caret = self.caret.min(self.len()).saturating_sub(1);
    }

    pub fn step_right(&mut self) {
        self.caret = (self.caret + 1).min(self.len());
    }

    pub fn step_word(&mut self, right: bool) {
        if right {
            self.step_word_right();
        } else {
            self.step_word_left();
        }
    }

    pub fn step_word_left(&mut self) {
        self.caret = self.word_left();
    }

    pub fn step_word_right(&mut self) {
        let graphemes: Vec<&str> = self.value.graphemes(true).collect();
        let mut pos = self.caret.min(graphemes.len());
        while pos < graphemes.len() && !is_word_grapheme(graphemes[pos]) {
            pos += 1;
        }
        while pos < graphemes.len() && is_word_grapheme(graphemes[pos]) {
            pos += 1;
        }
        self.caret = pos;
    }

    pub fn delete_word_backward(&mut self) {
        self.caret = self.caret.min(self.len());
        let target = self.word_left();
        if target == self.caret {
            return;
        }
        let from = self.byte_at(target);
        let to = self.byte_at(self.caret);
        self.value.replace_range(from..to, "");
        self.caret = target;
    }

    fn word_left(&self) -> usize {
        let caret = self.caret.min(self.len());
        let graphemes: Vec<&str> = self.value.graphemes(true).take(caret).collect();
        let mut pos = caret;
        while pos > 0 && !is_word_grapheme(graphemes[pos - 1]) {
            pos -= 1;
        }
        while pos > 0 && is_word_grapheme(graphemes[pos - 1]) {
            pos -= 1;
        }
        pos
    }

    pub fn jump(&mut self, end: bool) {
        if end {
            self.end();
        } else {
            self.home();
        }
    }

    pub fn home(&mut self) {
        self.caret = 0;
    }

    pub fn end(&mut self) {
        self.caret = self.len();
    }

    /// Applies standard single-line editing keys and returns `true` if handled.
    pub fn apply_edit_key(
        &mut self,
        code: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};

        match (code, modifiers) {
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => self.clear(),
            (KeyCode::Backspace, KeyModifiers::ALT) | (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                self.delete_word_backward();
            }
            (KeyCode::Backspace, KeyModifiers::NONE) => self.backspace(),
            (KeyCode::Delete, KeyModifiers::NONE) => self.delete(),
            (KeyCode::Left, KeyModifiers::ALT) | (KeyCode::Char('b'), KeyModifiers::ALT) => {
                self.step_word_left();
            }
            (KeyCode::Right, KeyModifiers::ALT) | (KeyCode::Char('f'), KeyModifiers::ALT) => {
                self.step_word_right();
            }
            (KeyCode::Left, KeyModifiers::NONE) => self.step_left(),
            (KeyCode::Right, KeyModifiers::NONE) => self.step_right(),
            (KeyCode::Home, KeyModifiers::NONE) => self.home(),
            (KeyCode::End, KeyModifiers::NONE) => self.end(),
            (KeyCode::Char(character), _)
                if !modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) =>
            {
                self.insert(character);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn byte_at(&self, caret: usize) -> usize {
        self.value
            .grapheme_indices(true)
            .nth(caret)
            .map_or(self.value.len(), |(at, _)| at)
    }
}

pub(super) fn graphemes_before(value: &str, byte: usize) -> usize {
    value
        .grapheme_indices(true)
        .filter(|(from, _)| *from < byte)
        .count()
}

fn is_word_grapheme(grapheme: &str) -> bool {
    grapheme.chars().any(char::is_alphanumeric)
}

/// Grapheme position just before the final `.ext` when both a non-empty stem
/// and extension exist; otherwise the end of `name`.
pub fn stem_caret(name: &str) -> usize {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => graphemes_before(name, dot),
        _ => name.graphemes(true).count(),
    }
}

/// Extracts the first non-empty line from pasted text and strips control characters.
pub fn sanitize_pasted_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control())
        .collect()
}
