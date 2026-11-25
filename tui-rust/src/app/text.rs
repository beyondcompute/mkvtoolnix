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

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn caret(&self) -> usize {
        self.caret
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

    pub fn insert(&mut self, character: char) {
        let at = self.byte_at(self.caret);
        self.value.insert(at, character);
        let after = at + character.len_utf8();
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
            (KeyCode::Backspace, KeyModifiers::NONE) => self.backspace(),
            (KeyCode::Delete, KeyModifiers::NONE) => self.delete(),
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
        .filter(|(from, grapheme)| from + grapheme.len() <= byte)
        .count()
}
