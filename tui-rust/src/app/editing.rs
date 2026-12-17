use crate::command::Request;

use super::surface::{SurfaceBinding, find_surface_action, surface_ctrl, surface_key, surface_plain};
use super::text::TextField;
use super::{Action, Anchor, App, Cell, Direction, Focus, Mode};

/// Command actions inside a free-text prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptAction {
    Cancel,
    Commit,
    Clear,
    Backspace,
    BackspaceWord,
    Delete,
    Step(bool),
    StepWord(bool),
    Jump(bool),
}

const PROMPT_KEYS: &[SurfaceBinding<PromptAction>] = &[
    surface_plain(crossterm::event::KeyCode::Esc, PromptAction::Cancel, None),
    surface_plain(crossterm::event::KeyCode::Enter, PromptAction::Commit, None),
    surface_ctrl('u', PromptAction::Clear, None),
    surface_ctrl('w', PromptAction::BackspaceWord, None),
    surface_plain(
        crossterm::event::KeyCode::Backspace,
        PromptAction::Backspace,
        None,
    ),
    surface_key(
        crossterm::event::KeyCode::Backspace,
        crossterm::event::KeyModifiers::ALT,
        PromptAction::BackspaceWord,
    ),
    surface_plain(crossterm::event::KeyCode::Delete, PromptAction::Delete, None),
    surface_plain(crossterm::event::KeyCode::Left, PromptAction::Step(false), None),
    surface_plain(crossterm::event::KeyCode::Right, PromptAction::Step(true), None),
    surface_key(
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::ALT,
        PromptAction::StepWord(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::ALT,
        PromptAction::StepWord(true),
    ),
    surface_key(
        crossterm::event::KeyCode::Char('b'),
        crossterm::event::KeyModifiers::ALT,
        PromptAction::StepWord(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Char('f'),
        crossterm::event::KeyModifiers::ALT,
        PromptAction::StepWord(true),
    ),
    surface_plain(crossterm::event::KeyCode::Home, PromptAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, PromptAction::Jump(true), None),
];

/// Which field a [`Prompt`] is editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Editing {
    #[default]
    Name,
    Property,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prompt {
    pub(super) what: Editing,
    pub(super) property: Option<String>,
    pub(super) label: String,
    pub(super) field: TextField,
    pub(super) tracks: Vec<String>,
    pub(super) was: String,
}

impl Prompt {
    pub fn what(&self) -> Editing {
        self.what
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn value(&self) -> &str {
        self.field.as_str()
    }

    pub fn caret(&self) -> usize {
        self.field.caret()
    }

    pub fn property(&self) -> Option<&str> {
        self.property.as_deref()
    }

    pub fn insert(&mut self, character: char) {
        self.field.insert(character);
    }

    pub fn backspace(&mut self) {
        self.field.backspace();
    }

    pub fn clear(&mut self) {
        self.field.clear();
    }

    pub fn step(&mut self, right: bool) {
        self.field.step(right);
    }

    pub fn jump(&mut self, end: bool) {
        self.field.jump(end);
    }

    #[cfg(test)]
    pub(super) fn byte_at(&self, caret: usize) -> usize {
        self.field.byte_at(caret)
    }
}

/// Inline language search box state for the Language column.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typing {
    pub(super) query: String,
    pub(super) matches: Vec<crate::model::Language>,
    pub(super) at: usize,
    pub(super) tracks: Vec<String>,
    pub(super) was: String,
}

impl Typing {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn matches(&self) -> &[crate::model::Language] {
        &self.matches
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn chosen(&self) -> Option<&crate::model::Language> {
        self.matches.get(self.at)
    }

    pub fn tracks(&self) -> &[String] {
        &self.tracks
    }

    pub fn accept(&mut self, query: String, matches: Vec<crate::model::Language>) -> bool {
        if matches.is_empty() {
            return false;
        }

        self.query = query;
        self.matches = matches;
        self.at = 0;

        true
    }

    pub fn step(&mut self, down: bool) {
        self.at = if down {
            (self.at + 1).min(self.matches.len().saturating_sub(1))
        } else {
            self.at.saturating_sub(1)
        };
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.matches.len() {
            return false;
        }
        self.at = index;
        true
    }
}

/// Interpreted meaning of a keystroke when the cursor is on the Language cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Open,
    Narrow(char),
    Widen,
    Deeper,
    Back,
    Store,
    Leave,
    Drop,
    Unrelated,
}

/// Whether `letter` can appear in an ISO 639 tag or English language name query.
pub fn takes_a_language_character(letter: char) -> bool {
    letter.is_alphanumeric() || " -(),.'".contains(letter)
}

impl Intent {
    pub fn of(key: crossterm::event::KeyEvent, open: bool) -> Intent {
        use crossterm::event::KeyCode::*;
        use crossterm::event::KeyModifiers;

        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return Intent::Unrelated;
        }

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let plain = key.modifiers.is_empty();

        match key.code {
            Char('u') if open && control && !shift => Intent::Drop,

            Char(letter)
                if !control
                    && !(shift && (letter.is_lowercase() || letter == ' '))
                    && !letter.is_uppercase()
                    && (open || letter != ' ')
                    && takes_a_language_character(letter) =>
            {
                Intent::Narrow(letter)
            }

            Enter if !open && plain => Intent::Open,
            _ if !open => Intent::Unrelated,

            Enter if plain => Intent::Store,
            Esc if plain => Intent::Drop,
            Backspace if plain => Intent::Widen,

            Up if plain => Intent::Deeper,
            Down if plain => Intent::Back,

            Left | Right | Home | End | PageUp | PageDown | Tab | BackTab if !control => {
                Intent::Leave
            }

            _ => Intent::Unrelated,
        }
    }
}

/// Outcome of handling a language-cell [`Intent`] in [`App::follow`].
#[derive(Debug, PartialEq)]
pub enum Next {
    Ask(String),
    Spent(Option<Request>),
    PassedOn(Option<Request>),
}

impl App {
    pub fn prompt(&self) -> Option<&Prompt> {
        self.mode.entering()
    }

    pub fn prompt_mut(&mut self) -> Option<&mut Prompt> {
        match &mut self.mode {
            Mode::Entering(prompt) => Some(prompt),
            _ => None,
        }
    }

    pub fn paste_in_prompt(&mut self, text: &str) -> bool {
        let Mode::Entering(prompt) = &mut self.mode else {
            return false;
        };
        self.notice = None;
        let clean = super::text::sanitize_pasted_line(text);
        if !clean.is_empty() {
            prompt.field.insert_str(&clean);
        }
        true
    }

    pub(super) fn begin_prompt(&mut self) {
        let Some(track) = self.current_track() else {
            return;
        };

        let name = track.name_display();
        let tracks = self.selected();

        self.mode = Mode::Entering(Prompt {
            what: Editing::Name,
            property: None,
            label: "name".to_owned(),
            was: name.clone(),
            field: TextField::with_value(name),
            tracks,
        });
    }

    pub(super) fn begin_property_prompt(&mut self) {
        let Some(property) = self.property_here().cloned() else {
            return;
        };
        let Some(track) = self.current_track() else {
            return;
        };
        let value = crate::document::current(track, &property.key);
        let tracks = self.selected();

        self.mode = Mode::Entering(Prompt {
            what: Editing::Property,
            property: Some(property.key),
            label: property.label.to_lowercase(),
            was: value.clone(),
            field: TextField::with_value(value),
            tracks,
        });
    }

    pub fn start_cover_art(&mut self, catalog: crate::wire::CoverCatalog, track: &str) -> bool {
        if let Some(editor) =
            crate::cover_session::Editing::open(catalog, track, self.opened_in.as_deref())
        {
            self.mode = Mode::CoverArt(Box::new(editor));
            return true;
        }
        false
    }

    pub fn learn_cover_art(&mut self, supported: bool) {
        self.supports_cover_art = supported;
    }

    pub fn cover_editor(&mut self) -> Option<&mut crate::cover_session::Editing> {
        match &mut self.mode {
            Mode::CoverArt(editor) => Some(editor),
            _ => None,
        }
    }

    pub fn finish_cover_art(&mut self) {
        self.mode = Mode::Browsing;
    }

    pub fn cancel_prompt(&mut self) {
        self.mode = Mode::Browsing;
    }

    pub fn key_in_prompt(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.entering()?;

        if let Some(action) = find_surface_action(PROMPT_KEYS, key, modifiers, |_| true) {
            match action {
                PromptAction::Cancel => self.cancel_prompt(),
                PromptAction::Commit => return self.commit_prompt(),
                PromptAction::Clear
                | PromptAction::Backspace
                | PromptAction::BackspaceWord
                | PromptAction::Delete
                | PromptAction::Step(_)
                | PromptAction::StepWord(_)
                | PromptAction::Jump(_) => {
                    if let Some(prompt) = self.prompt_mut() {
                        let _ = prompt.field.apply_edit_key(key, modifiers);
                    }
                }
            }

            return None;
        }

        if let Some(prompt) = self.prompt_mut() {
            let _ = prompt.field.apply_edit_key(key, modifiers);
        }

        None
    }

    pub fn commit_prompt(&mut self) -> Option<Request> {
        let Mode::Entering(prompt) = std::mem::take(&mut self.mode) else {
            return None;
        };

        let text = prompt.value();
        let value = text.trim();

        if text == prompt.was || value == prompt.was || prompt.tracks.is_empty() {
            return None;
        }

        let value = value.to_owned();
        let property = match prompt.what {
            Editing::Name => "name".to_owned(),
            Editing::Property => prompt.property?,
        };

        Some(Request::SetTrack {
            tracks: prompt.tracks,
            property,
            value: serde_json::Value::String(value),
        })
    }

    pub fn typing(&self) -> Option<&Typing> {
        self.mode.choosing()
    }

    pub fn cell_takes_text(&self) -> bool {
        self.focus == Focus::Tracks
            && self.cell.map(Cell::column) == Some(crate::layout::Column::Language)
            && self
                .current_track()
                .is_some_and(|track| crate::layout::Column::Language.is_editable_for(track))
    }

    pub fn type_into_cell(&mut self, query: String, matches: Vec<crate::model::Language>) -> bool {
        let mut field = match std::mem::take(&mut self.mode) {
            Mode::Choosing(field) => field,
            _ => Typing {
                tracks: self.selected(),
                was: self
                    .current_track()
                    .and_then(|track| track.stream())
                    .map(|stream| stream.language().to_owned())
                    .unwrap_or_default(),
                ..Typing::default()
            },
        };

        let accepted = field.accept(query, matches);
        self.mode = Mode::Choosing(field);

        accepted
    }

    pub fn step_match(&mut self, deeper: bool) -> bool {
        match &mut self.mode {
            Mode::Choosing(field) => {
                field.step(deeper);
                true
            }
            _ => false,
        }
    }

    pub fn select_match(&mut self, index: usize) -> Option<Request> {
        let selected = match &mut self.mode {
            Mode::Choosing(field) => field.select(index),
            _ => false,
        };
        if !selected {
            return None;
        }
        self.commit_typing()
    }

    fn at_the_nearest_match(&self) -> bool {
        self.typing().is_none_or(|field| field.at() == 0)
    }

    pub fn down_in_matches(&mut self) -> Option<Request> {
        if !self.at_the_nearest_match() {
            self.step_match(false);
            return None;
        }

        let stored = self.commit_typing();
        self.act(Action::MoveCursor(Direction::Down));

        stored
    }

    pub fn follow(&mut self, intent: Intent) -> Next {
        match intent {
            Intent::Open => Next::Ask(String::new()),

            Intent::Narrow(letter) => {
                let mut query = self
                    .typing()
                    .map(|field| field.query().to_owned())
                    .unwrap_or_default();
                if letter == ' ' && query.is_empty() {
                    return Next::Spent(None);
                }
                query.push(letter);
                Next::Ask(query)
            }

            Intent::Widen => {
                let mut query = self
                    .typing()
                    .map(|field| field.query().to_owned())
                    .unwrap_or_default();
                query.pop();

                if query.is_empty() {
                    self.stop_typing();
                    Next::Spent(None)
                } else {
                    Next::Ask(query)
                }
            }

            Intent::Deeper => {
                self.step_match(true);
                Next::Spent(None)
            }

            Intent::Back => Next::Spent(self.down_in_matches()),
            Intent::Store => Next::Spent(self.commit_typing()),
            Intent::Leave => Next::PassedOn(self.commit_typing()),

            Intent::Drop => {
                self.stop_typing();
                Next::Spent(None)
            }

            Intent::Unrelated => {
                self.stop_typing();
                Next::PassedOn(None)
            }
        }
    }

    pub fn stop_typing(&mut self) {
        if matches!(self.mode, Mode::Choosing(_)) {
            self.mode = Mode::Browsing;
        }
    }

    pub fn commit_typing(&mut self) -> Option<Request> {
        let Mode::Choosing(field) = std::mem::take(&mut self.mode) else {
            return None;
        };
        let tag = field.chosen()?.tag.clone();

        if (field.was == tag) || field.tracks.is_empty() {
            return None;
        }

        Some(Request::SetTrack {
            tracks: field.tracks,
            property: "language".to_owned(),
            value: serde_json::Value::String(tag),
        })
    }

    /// Settles an open inline `Mode::Choosing` before executing an action that
    /// leaves the language cell, replaces `self.mode`, or mutates track identity.
    pub fn settle_before(&mut self, action: Action) -> Option<Request> {
        if !matches!(self.mode, Mode::Choosing(_)) {
            return None;
        }

        match action {
            Action::Undo | Action::Redo | Action::ClearCell => {
                self.stop_typing();
                None
            }
            Action::ActivateCell(row, column)
                if column != crate::layout::Column::Language
                    || row != self.tracks.cursor() =>
            {
                self.commit_typing()
            }
            Action::PointCell(row, column)
                if column != crate::layout::Column::Language
                    || row != self.tracks.cursor() =>
            {
                self.commit_typing()
            }
            Action::Focus(pane) if pane != super::Pane::Tracks => self.commit_typing(),
            Action::FocusDestination
            | Action::Help
            | Action::Open
            | Action::OpenAttachments
            | Action::Save
            | Action::EditDestination
            | Action::EditRow
            | Action::EditColumn
            | Action::CoverArt
            | Action::Encode
            | Action::Extract
            | Action::Mux => self.commit_typing(),
            _ => None,
        }
    }

    /// Commits and closes any row-anchored surface if the cursor has moved off its anchored rows.
    pub fn settle_the_surface(&mut self) -> Option<Request> {
        let Anchor::Rows(anchored) = self.mode.anchor() else {
            return None;
        };

        let moved = self.selected() != anchored;
        let stranded = matches!(self.mode, Mode::Choosing(_)) && !self.cell_takes_text();

        if !moved && !stranded {
            return None;
        }

        match &self.mode {
            Mode::Choosing(_) => self.commit_typing(),
            Mode::Entering(_) => self.commit_prompt(),
            Mode::Encoding(_)
            | Mode::CoverArt(_)
            | Mode::Opening(_)
            | Mode::Saving(_)
            | Mode::Browsing
            | Mode::Confirming(_)
            | Mode::Help(_) => None,
        }
    }
}
