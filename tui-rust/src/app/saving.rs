use crate::command::{AfterExtract, ExtractKind, Request};

use super::dialogs::Confirm;
use super::surface::{SurfaceBinding, find_surface_action, surface_ctrl, surface_key, surface_keys_row, surface_plain};
use super::text::TextField;
use super::{App, Mode};

/// State of the Save configuration or output destination dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Saving {
    pub(super) purpose: SavingPurpose,
    pub(super) directory: String,
    pub(super) name: String,
    pub(super) field: TextField,
    pub(super) matches: Vec<crate::paths::Entry>,
    pub(super) truncated: bool,
    pub(super) directory_error: Option<String>,
    pub(super) validation_error: Option<String>,
    pub(super) creating: Option<DirectoryName>,
    pub(super) spot: Spot,
}

/// Focused zone within the Save dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    Field,
    /// Listing row (`0` is `../`, `n` is `matches[n - 1]`).
    Row(usize),
    /// Action button below the listing.
    Button(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryName {
    field: TextField,
    error: Option<String>,
}

impl DirectoryName {
    pub fn value(&self) -> &str {
        self.field.as_str()
    }

    pub fn caret(&self) -> usize {
        self.field.caret()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SavingPurpose {
    Configuration,
    Destination,
    Extract {
        track: String,
        kind: ExtractKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SavingTarget {
    Parent,
    Entry(usize),
    Save,
    ExtractAndAdd,
    NewDirectory,
    CreateDirectory,
}

impl Saving {
    pub fn is_destination(&self) -> bool {
        self.purpose == SavingPurpose::Destination
    }

    pub fn is_extract(&self) -> bool {
        matches!(self.purpose, SavingPurpose::Extract { .. })
    }

    pub fn extract_kind(&self) -> Option<&ExtractKind> {
        match &self.purpose {
            SavingPurpose::Extract { kind, .. } => Some(kind),
            _ => None,
        }
    }

    pub fn has_extract_and_add(&self) -> bool {
        matches!(
            self.extract_kind(),
            Some(ExtractKind::Subtitle { .. } | ExtractKind::Chapters { .. })
        )
    }

    pub fn extract_track(&self) -> Option<&str> {
        match &self.purpose {
            SavingPurpose::Extract { track, .. } => Some(track),
            _ => None,
        }
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> String {
        self.field.as_str().to_owned()
    }

    pub fn caret(&self) -> usize {
        self.field.caret()
    }

    pub fn matches(&self) -> &[crate::paths::Entry] {
        &self.matches
    }

    pub fn directory_error(&self) -> Option<&str> {
        self.directory_error.as_deref()
    }

    pub fn creating_directory(&self) -> Option<&DirectoryName> {
        self.creating.as_ref()
    }

    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn validation_error(&self) -> Option<&str> {
        self.validation_error.as_deref()
    }

    pub fn has_parent(&self) -> bool {
        crate::paths::parent_directory(self.listing()).is_some()
    }

    pub fn rows(&self) -> usize {
        self.list_rows() + self.actions()
    }

    pub fn save_at(&self) -> usize {
        self.list_rows()
    }

    pub fn extract_and_add_at(&self) -> Option<usize> {
        (self.has_extract_and_add() && self.creating.is_none()).then(|| self.save_at() + 1)
    }

    pub fn new_directory_at(&self) -> Option<usize> {
        if self.creating.is_some() {
            return None;
        }
        match &self.purpose {
            SavingPurpose::Destination => Some(self.save_at() + 1),
            SavingPurpose::Extract { .. } if self.has_extract_and_add() => Some(self.save_at() + 2),
            SavingPurpose::Extract { .. } => Some(self.save_at() + 1),
            SavingPurpose::Configuration => None,
        }
    }

    pub fn can_save(&self) -> bool {
        let trimmed = self.name.trim();
        self.directory_error.is_none()
            && !trimmed.is_empty()
            && !matches!(trimmed, "." | ".." | "~")
            && !self.name.contains(std::path::is_separator)
    }

    pub fn on_field(&self) -> bool {
        self.spot == Spot::Field
    }

    pub fn list_at(&self) -> usize {
        match self.spot {
            Spot::Row(row) => row,
            Spot::Field | Spot::Button(_) => 0,
        }
    }

    pub fn is_chosen(&self, at: usize) -> bool {
        self.spot == self.spot_of(at)
    }

    fn spot_of(&self, at: usize) -> Spot {
        match at.checked_sub(self.list_rows()) {
            Some(button) => Spot::Button(button),
            None => Spot::Row(at),
        }
    }

    pub(super) fn target(&self) -> SavingTarget {
        if self.creating.is_some() {
            return SavingTarget::CreateDirectory;
        }

        match self.spot {
            Spot::Field | Spot::Button(0) => SavingTarget::Save,
            Spot::Row(row) => match row.checked_sub(usize::from(self.has_parent())) {
                None => SavingTarget::Parent,
                Some(listed) => SavingTarget::Entry(listed),
            },
            Spot::Button(1) if self.has_extract_and_add() => SavingTarget::ExtractAndAdd,
            Spot::Button(_) => SavingTarget::NewDirectory,
        }
    }

    fn active_field_mut(&mut self) -> &mut TextField {
        match &mut self.creating {
            Some(creating) => &mut creating.field,
            None => &mut self.field,
        }
    }

    fn accept(&mut self, character: char) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            if !std::path::is_separator(character) {
                creating.field.insert(character);
                creating.error = None;
            }
            self.spot = Spot::Field;
            return;
        }

        if !self.is_destination() && std::path::is_separator(character) {
            self.spot = Spot::Field;
            return;
        }

        self.field.insert(character);
        self.sync_from_field();
    }

    fn backspace(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.backspace();
            creating.error = None;
            self.spot = Spot::Field;
            return;
        }

        self.field.backspace();
        self.sync_from_field();
    }

    fn backspace_word(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.delete_word_backward();
            creating.error = None;
            self.spot = Spot::Field;
            return;
        }

        self.spot = Spot::Field;
        self.field.delete_word_backward();
        self.sync_from_field();
    }

    fn delete(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.delete();
            creating.error = None;
            self.spot = Spot::Field;
            return;
        }

        self.field.delete();
        self.sync_from_field();
    }

    fn clear(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.clear();
            creating.error = None;
            self.spot = Spot::Field;
        }
    }

    fn sync_from_field(&mut self) {
        let value = self.field.as_str().to_owned();
        match &self.purpose {
            SavingPurpose::Configuration | SavingPurpose::Extract { .. } => self.name = value,
            SavingPurpose::Destination => {
                let (directory, name) = value.rfind(std::path::is_separator).map_or_else(
                    || (String::new(), value.clone()),
                    |slash| (value[..=slash].to_owned(), value[slash + 1..].to_owned()),
                );
                self.directory = directory;
                self.name = name;
            }
        }
        self.relist();
    }

    fn sync_to_field(&mut self) {
        let value = match &self.purpose {
            SavingPurpose::Configuration | SavingPurpose::Extract { .. } => self.name.clone(),
            SavingPurpose::Destination => format!("{}{}", self.directory, self.name),
        };
        self.field.set(value);
    }

    fn walk_to(&mut self, directory: String) {
        self.directory = directory;
        self.relist();
        self.sync_to_field();
    }

    pub(super) fn sideways(&mut self, right: bool) {
        self.validation_error = None;
        if let Spot::Button(button) = self.spot {
            let last = self.actions().saturating_sub(1);
            self.spot = Spot::Button(if right {
                (button + 1).min(last)
            } else {
                button.saturating_sub(1)
            });
            return;
        }

        if matches!(self.spot, Spot::Row(_)) {
            self.spot = Spot::Field;
        }
        self.active_field_mut().step(right);
    }

    fn step_word(&mut self, right: bool) {
        self.validation_error = None;
        self.spot = Spot::Field;
        self.active_field_mut().step_word(right);
    }

    fn jump_caret(&mut self, end: bool) {
        self.validation_error = None;
        if matches!(self.spot, Spot::Row(_)) && self.creating.is_none() && self.list_rows() > 0 {
            self.spot = Spot::Row(if end { self.list_rows() - 1 } else { 0 });
            return;
        }
        self.active_field_mut().jump(end);
    }

    fn listing(&self) -> &str {
        match self.directory.is_empty() {
            true => "./",
            false => &self.directory,
        }
    }

    pub(super) fn relist(&mut self) {
        self.validation_error = None;
        let directory = self.listing().to_owned();
        let expanded = crate::paths::expand(&directory);
        self.directory_error = std::fs::read_dir(&expanded).err().map(|error| {
            use std::io::ErrorKind;
            match error.kind() {
                ErrorKind::NotFound => "directory does not exist".to_owned(),
                ErrorKind::NotADirectory => "directory portion is not a directory".to_owned(),
                ErrorKind::PermissionDenied => "directory cannot be read".to_owned(),
                _ => format!("cannot read directory: {error}"),
            }
        });
        if self.directory_error.is_some() {
            self.matches.clear();
            self.truncated = false;
            self.spot = Spot::Field;
            return;
        }

        let purpose = self.purpose.clone();
        let query = if self.name.starts_with('.') {
            format!("{directory}.")
        } else {
            directory
        };
        self.matches = crate::paths::matching_where(
            &query,
            201,
            &std::collections::HashSet::new(),
            |entry| {
                if entry.directory {
                    return true;
                }
                match purpose {
                    SavingPurpose::Configuration => crate::paths::is_configuration(&entry.name),
                    SavingPurpose::Destination => crate::paths::is_output_container(&entry.name),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Subtitle { .. },
                        ..
                    } => crate::paths::is_subtitle_file(&entry.name),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Chapters { .. },
                        ..
                    } => std::path::Path::new(&entry.name)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml")),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Attachment,
                        ..
                    } => true,
                }
            },
        );
        self.truncated = self.matches.len() > 200;
        self.matches.truncate(200);
        self.spot = Spot::Field;
    }

    pub(super) fn step(&mut self, down: bool) {
        self.validation_error = None;
        let last_row = self.list_rows().saturating_sub(1);
        self.spot = match (self.spot, down) {
            (Spot::Field, true) => self.below_the_field(),
            (Spot::Field, false) => Spot::Field,

            (Spot::Row(row), true) if row < last_row => Spot::Row(row + 1),
            (Spot::Row(_), true) => Spot::Button(0),
            (Spot::Row(0), false) => Spot::Field,
            (Spot::Row(row), false) => Spot::Row(row - 1),

            (Spot::Button(button), true) => Spot::Button(button),
            (Spot::Button(_), false) => self.above_the_buttons(),
        };
    }

    pub(super) fn page(&mut self, down: bool) {
        self.validation_error = None;
        if self.creating.is_some() || self.list_rows() == 0 {
            return;
        }
        let last = self.list_rows() - 1;
        const PAGE: usize = 10;
        self.spot = match self.spot {
            Spot::Row(row) => Spot::Row(if down {
                (row + PAGE).min(last)
            } else {
                row.saturating_sub(PAGE)
            }),
            _ => Spot::Row(if down { 0 } else { last }),
        };
    }

    fn below_the_field(&self) -> Spot {
        match self.creating.is_some() || self.list_rows() == 0 {
            true => Spot::Button(0),
            false => Spot::Row(0),
        }
    }

    fn above_the_buttons(&self) -> Spot {
        match self.creating.is_some() || self.list_rows() == 0 {
            true => Spot::Field,
            false => Spot::Row(self.list_rows().saturating_sub(1)),
        }
    }

    pub(super) fn cycle(&mut self, forwards: bool) {
        self.validation_error = None;
        if self.creating.is_some() {
            self.spot = match self.spot {
                Spot::Button(_) => Spot::Field,
                Spot::Field | Spot::Row(_) => Spot::Button(0),
            };
            return;
        }

        let has_rows = self.list_rows() > 0;
        self.spot = match (self.spot, forwards) {
            (Spot::Field, true) if has_rows => Spot::Row(0),
            (Spot::Field, true) => Spot::Button(0),
            (Spot::Row(_), true) => Spot::Button(0),
            (Spot::Button(_), true) => Spot::Field,
            (Spot::Field, false) => Spot::Button(0),
            (Spot::Row(_), false) => Spot::Field,
            (Spot::Button(_), false) if has_rows => Spot::Row(0),
            (Spot::Button(_), false) => Spot::Field,
        };
    }

    pub(super) fn point(&mut self, row: usize) {
        self.validation_error = None;
        let spot = self.spot_of(row.min(self.rows().saturating_sub(1)));
        if self.creating.is_some() && !matches!(spot, Spot::Button(_)) {
            return;
        }
        self.spot = spot;
    }

    fn begin_creating_directory(&mut self) -> bool {
        self.validation_error = None;
        if self.creating.is_some()
            || !(self.is_destination() || self.is_extract())
            || self.directory_error.is_some()
        {
            return false;
        }
        self.creating = Some(DirectoryName {
            field: TextField::new(),
            error: None,
        });
        self.spot = Spot::Field;
        true
    }

    fn confine(&mut self) {
        if self.creating.is_some() && matches!(self.spot, Spot::Row(_)) {
            self.spot = Spot::Field;
        }
    }

    pub(super) fn actions(&self) -> usize {
        if self.creating.is_some() {
            1
        } else {
            match &self.purpose {
                SavingPurpose::Configuration => 1,
                SavingPurpose::Destination => 2,
                SavingPurpose::Extract { .. } if self.has_extract_and_add() => 3,
                SavingPurpose::Extract { .. } => 2,
            }
        }
    }

    pub(super) fn list_rows(&self) -> usize {
        self.matches.len() + usize::from(self.has_parent())
    }

    pub(super) fn select_directory(&mut self, name: &str) -> bool {
        let Some(at) = self
            .matches
            .iter()
            .position(|entry| entry.directory && entry.name == name)
        else {
            return false;
        };
        self.spot = Spot::Row(at + usize::from(self.has_parent()));
        true
    }
}

/// Actions inside the Save configuration or output destination dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SavingAction {
    Leave,
    Activate,
    Step(bool),
    Page(bool),
    Sideways(bool),
    StepWord(bool),
    Cycle(bool),
    Jump(bool),
    Upwards,
    NewDirectory,
    Clear,
    Backspace,
    BackspaceWord,
    Delete,
}

impl SavingAction {
    pub(super) fn available(self, field: &Saving) -> bool {
        let creating = field.creating.is_some();
        match self {
            Self::NewDirectory => (field.is_destination() || field.is_extract()) && !creating,
            Self::Page(_) | Self::Upwards => !creating,
            Self::Clear => creating,
            _ => true,
        }
    }
}

pub(super) const SAVING_KEYS: &[SurfaceBinding<SavingAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Enter,
        SavingAction::Activate,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Up,
        SavingAction::Step(false),
        Some("arrows, tab"),
    ),
    surface_plain(crossterm::event::KeyCode::Down, SavingAction::Step(true), None),
    surface_plain(
        crossterm::event::KeyCode::PageUp,
        SavingAction::Page(false),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::PageDown,
        SavingAction::Page(true),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::Left,
        SavingAction::Sideways(false),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::Right,
        SavingAction::Sideways(true),
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Tab, SavingAction::Cycle(true), None),
    surface_plain(
        crossterm::event::KeyCode::BackTab,
        SavingAction::Cycle(false),
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Home, SavingAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, SavingAction::Jump(true), None),
    surface_ctrl('n', SavingAction::NewDirectory, Some("ctrl+n")),
    surface_plain(
        crossterm::event::KeyCode::Backspace,
        SavingAction::Backspace,
        None,
    ),
    surface_key(
        crossterm::event::KeyCode::Backspace,
        crossterm::event::KeyModifiers::ALT,
        SavingAction::BackspaceWord,
    ),
    surface_ctrl('w', SavingAction::BackspaceWord, None),
    surface_key(
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::ALT,
        SavingAction::StepWord(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::ALT,
        SavingAction::StepWord(true),
    ),
    surface_key(
        crossterm::event::KeyCode::Char('b'),
        crossterm::event::KeyModifiers::ALT,
        SavingAction::StepWord(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Char('f'),
        crossterm::event::KeyModifiers::ALT,
        SavingAction::StepWord(true),
    ),
    surface_plain(crossterm::event::KeyCode::Delete, SavingAction::Delete, None),
    surface_ctrl('u', SavingAction::Upwards, Some("ctrl+u")),
    surface_ctrl('u', SavingAction::Clear, Some("ctrl+u")),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        SavingAction::Leave,
        Some("esc"),
    ),
];

pub(super) fn saving_label(action: SavingAction, field: &Saving) -> Option<&'static str> {
    let creating = field.creating.is_some();
    Some(match action {
        SavingAction::Leave if creating => "back",
        SavingAction::Leave => "cancel",
        SavingAction::Activate if creating => "create",
        SavingAction::Activate => "choose",
        SavingAction::Step(_) => "move",
        SavingAction::NewDirectory => "new dir",
        SavingAction::Clear => "clear",
        SavingAction::Upwards => "up",
        _ => return None,
    })
}

pub fn saving_keys_row(field: &Saving) -> String {
    surface_keys_row(SAVING_KEYS, |action| {
        action
            .available(field)
            .then(|| saving_label(action, field))
            .flatten()
    })
}

impl App {
    pub(super) fn begin_destination(&mut self) {
        let shown = self.state.global.destination.clone();
        let path = std::path::Path::new(&shown);
        let directory = path
            .parent()
            .map_or_else(crate::paths::current_directory, |parent| {
                match parent.to_string_lossy().as_ref() {
                    "" | "." => crate::paths::current_directory(),
                    _ => crate::paths::absolutize(&crate::paths::with_separator(parent)),
                }
            });
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output.mkv".to_owned());
        let field_value = format!("{directory}{name}");
        let mut field = Saving {
            purpose: SavingPurpose::Destination,
            directory,
            name,
            field: TextField::with_value(field_value),
            matches: Vec::new(),
            truncated: false,
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Field,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub(super) fn begin_saving(&mut self) {
        let directory = self
            .opened_in
            .clone()
            .unwrap_or_else(crate::paths::current_directory);
        let name = std::path::Path::new(&self.state.global.destination)
            .file_stem()
            .or_else(|| {
                self.state
                    .files
                    .last()
                    .and_then(|file| std::path::Path::new(&file.file_name).file_stem())
            })
            .map(|stem| format!("{}.mtxcfg", stem.to_string_lossy()))
            .unwrap_or_else(|| "configuration.mtxcfg".to_owned());

        let mut field = Saving {
            purpose: SavingPurpose::Configuration,
            directory,
            field: TextField::with_value(name.clone()),
            name,
            matches: Vec::new(),
            truncated: false,
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Field,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub(super) fn begin_extract(&mut self, track_id: String, kind: ExtractKind) {
        let Some(track) = self.state.tracks.iter().find(|track| track.id == track_id) else {
            return;
        };
        let directory = self
            .state
            .source_of(track)
            .and_then(|file| std::path::Path::new(&file.file_name).parent())
            .and_then(|parent| {
                (!parent.as_os_str().is_empty())
                    .then(|| crate::paths::absolutize(&crate::paths::with_separator(parent)))
            })
            .or_else(|| self.opened_in.clone())
            .unwrap_or_else(crate::paths::current_directory);
        let name = match &kind {
            ExtractKind::Subtitle { extension } => {
                track.default_subtitle_filename(&self.state.files, extension)
            }
            ExtractKind::Chapters { .. } => self
                .state
                .source_of(track)
                .and_then(|file| std::path::Path::new(&file.file_name).file_stem())
                .map(|stem| format!("{}.chapters.xml", stem.to_string_lossy()))
                .unwrap_or_else(|| "chapters.xml".to_owned()),
            ExtractKind::Attachment => {
                let raw = track.name_display();
                let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
                if leaf.is_empty() || matches!(leaf, "." | "..") {
                    "attachment.bin".to_owned()
                } else {
                    leaf.to_owned()
                }
            }
        };

        let mut field = Saving {
            purpose: SavingPurpose::Extract {
                track: track_id,
                kind,
            },
            directory,
            field: TextField::with_value(name.clone()),
            name,
            matches: Vec::new(),
            truncated: false,
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Field,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub fn saving(&self) -> Option<&Saving> {
        self.mode.saving()
    }

    pub fn key_in_saving(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        use crossterm::event::{KeyCode, KeyModifiers};

        self.mode.saving()?;
        self.clear_message();
        let field = self.mode.saving()?;

        let Some(action) = find_surface_action(SAVING_KEYS, key, modifiers, |action| {
            action.available(field)
        }) else {
            if let KeyCode::Char(character) = key
                && !modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                )
                && let Mode::Saving(field) = &mut self.mode
            {
                field.accept(character);
            }
            return None;
        };

        match action {
            SavingAction::Activate => return self.activate_saving(),
            SavingAction::Upwards => {
                self.upwards_in_saving();
            }
            SavingAction::NewDirectory => self.open_new_directory(),
            SavingAction::Leave => {
                if let Mode::Saving(field) = &mut self.mode
                    && field.creating.take().is_some()
                {
                    field.spot = Spot::Field;
                    return None;
                }
                self.remember_saving();
                self.mode = Mode::Browsing;
            }
            other => {
                let Mode::Saving(field) = &mut self.mode else {
                    return None;
                };
                match other {
                    SavingAction::Step(down) => field.step(down),
                    SavingAction::Page(down) => field.page(down),
                    SavingAction::Sideways(right) => field.sideways(right),
                    SavingAction::StepWord(right) => field.step_word(right),
                    SavingAction::Cycle(forwards) => field.cycle(forwards),
                    SavingAction::Jump(end) => field.jump_caret(end),
                    SavingAction::Clear => field.clear(),
                    SavingAction::Backspace => field.backspace(),
                    SavingAction::BackspaceWord => field.backspace_word(),
                    SavingAction::Delete => field.delete(),
                    SavingAction::Activate
                    | SavingAction::Upwards
                    | SavingAction::NewDirectory
                    | SavingAction::Leave => unreachable!("handled above"),
                }
                field.confine();
            }
        }

        None
    }

    fn open_new_directory(&mut self) {
        let Mode::Saving(field) = &mut self.mode else {
            return;
        };
        if field.begin_creating_directory() {
            return;
        }
        if field.directory_error.is_some() {
            field.validation_error = Some("there is no directory here to create one in".to_owned());
        }
    }

    fn upwards_in_saving(&mut self) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        field.validation_error = None;
        let Some((above, left)) = crate::paths::parent_directory(field.listing()) else {
            return false;
        };
        if above == field.directory {
            return false;
        }
        field.walk_to(above);
        field.select_directory(&left);
        true
    }

    fn remember_saving(&mut self) {
        let Some(field) = self.mode.saving() else {
            return;
        };
        if field.directory_error().is_none() && !field.directory().is_empty() {
            self.opened_in = Some(crate::paths::absolutize(field.directory()));
        }
    }

    pub fn point_in_saving(&mut self, entry: usize) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        field.point(entry);
        true
    }

    pub fn step_saving(&mut self, down: bool) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        field.step(down);
        true
    }

    fn activate_saving(&mut self) -> Option<Request> {
        match self.mode.saving()?.target() {
            SavingTarget::Save => self.commit_saving(false),
            SavingTarget::ExtractAndAdd => self.commit_saving(true),
            SavingTarget::NewDirectory => {
                self.open_new_directory();
                None
            }
            SavingTarget::CreateDirectory => {
                self.create_directory();
                None
            }
            SavingTarget::Parent => {
                self.upwards_in_saving();
                None
            }
            SavingTarget::Entry(listed) => {
                let Mode::Saving(field) = &mut self.mode else {
                    return None;
                };
                let entry = field.matches.get(listed)?.clone();
                if entry.directory {
                    let into = crate::paths::taken(field.listing(), &entry);
                    field.walk_to(into);
                    return None;
                }

                field.name = entry.name;
                field.sync_to_field();
                field.spot = Spot::Field;
                self.commit_saving(false)
            }
        }
    }

    fn matches_open_source(files: &[crate::model::File], candidate: &str) -> bool {
        let abs_candidate = crate::paths::absolutize(candidate);
        let canon_candidate = std::fs::canonicalize(&abs_candidate).ok();
        files.iter().any(|file| {
            let abs_source = crate::paths::absolutize(&file.file_name);
            if abs_candidate == abs_source {
                return true;
            }
            match (&canon_candidate, std::fs::canonicalize(&abs_source).ok()) {
                (Some(left), Some(right)) => *left == right,
                _ => false,
            }
        })
    }

    fn commit_saving(&mut self, add_after: bool) -> Option<Request> {
        enum ResolvedSave {
            Destination(String),
            Configuration(String),
            Extract {
                track: String,
                path: String,
                after: AfterExtract,
            },
        }

        let resolved = {
            let files = &self.state.files;
            let Mode::Saving(field) = &mut self.mode else {
                return None;
            };

            if let Some(error) = field.directory_error() {
                field.validation_error = Some(error.to_owned());
                return None;
            }
            if !field.can_save() {
                field.validation_error = Some(match &field.purpose {
                    SavingPurpose::Destination => "give the output a file name".to_owned(),
                    SavingPurpose::Configuration => "give the configuration a file name".to_owned(),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Subtitle { .. },
                        ..
                    } => "give the subtitle a file name".to_owned(),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Chapters { .. },
                        ..
                    } => "give the chapters a file name".to_owned(),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Attachment,
                        ..
                    } => "give the attachment a file name".to_owned(),
                });
                return None;
            }

            let directory = crate::paths::absolutize(field.listing());
            let raw_path = std::path::Path::new(&directory)
                .join(field.name().trim())
                .to_string_lossy()
                .into_owned();

            match &field.purpose {
                SavingPurpose::Destination => {
                    if std::path::Path::new(&raw_path).is_dir() {
                        field.validation_error = Some("that name is a directory".to_owned());
                        return None;
                    }
                    ResolvedSave::Destination(raw_path)
                }
                SavingPurpose::Configuration => {
                    let path = crate::paths::configuration_name(&raw_path);
                    if std::path::Path::new(&path).is_dir() {
                        field.validation_error = Some("that name is a directory".to_owned());
                        return None;
                    }
                    ResolvedSave::Configuration(path)
                }
                SavingPurpose::Extract { track, kind } => {
                    let path = match kind {
                        ExtractKind::Subtitle { extension } => {
                            crate::paths::subtitle_name(&raw_path, extension)
                        }
                        ExtractKind::Chapters { .. } => {
                            if std::path::Path::new(&raw_path)
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
                            {
                                raw_path
                            } else {
                                format!("{raw_path}.xml")
                            }
                        }
                        ExtractKind::Attachment => raw_path,
                    };
                    if std::path::Path::new(&path).is_dir() {
                        field.validation_error = Some("that name is a directory".to_owned());
                        return None;
                    }
                    if Self::matches_open_source(files, &path) {
                        field.validation_error =
                            Some("that path is an open source file".to_owned());
                        return None;
                    }
                    let after = if !add_after {
                        AfterExtract::Nothing
                    } else {
                        match kind {
                            ExtractKind::Subtitle { .. } => AfterExtract::AddUnselected,
                            ExtractKind::Chapters { .. } => AfterExtract::ImportChapters,
                            ExtractKind::Attachment => AfterExtract::Nothing,
                        }
                    };
                    ResolvedSave::Extract {
                        track: track.clone(),
                        path,
                        after,
                    }
                }
            }
        };

        self.remember_saving();
        let previous = match std::mem::replace(&mut self.mode, Mode::Browsing) {
            Mode::Saving(saving) => saving,
            _ => unreachable!(),
        };

        let (confirm_path, question, initial_then, overwrite_then) = match resolved {
            ResolvedSave::Destination(path) => {
                if path == self.state.global.destination {
                    return None;
                }
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                let req = Request::SetGlobal {
                    key: "destination".to_owned(),
                    value: path.clone(),
                };
                (
                    path,
                    format!("{name} already exists — overwrite it when muxing?"),
                    req.clone(),
                    req,
                )
            }
            ResolvedSave::Configuration(path) => {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                let req = Request::SaveConfig { path: path.clone() };
                (
                    path,
                    format!("{name} already exists — replace it?"),
                    req.clone(),
                    req,
                )
            }
            ResolvedSave::Extract { track, path, after } => {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                (
                    path.clone(),
                    format!("{name} already exists — overwrite it?"),
                    Request::Extract {
                        track: track.clone(),
                        path: path.clone(),
                        overwrite: false,
                        after,
                    },
                    Request::Extract {
                        track,
                        path,
                        overwrite: true,
                        after,
                    },
                )
            }
        };

        if std::fs::symlink_metadata(&confirm_path).is_ok() {
            self.mode = Mode::Confirming(Confirm {
                question,
                then: overwrite_then,
                chosen: None,
                on_cancel: Some(Box::new(Mode::Saving(previous))),
            });
            return None;
        }

        Some(initial_then)
    }

    fn create_directory(&mut self) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        let Some(creating) = &field.creating else {
            return false;
        };
        let name = creating.value().trim().to_owned();

        let refuse = |field: &mut Saving, why: &str| {
            if let Some(creating) = &mut field.creating {
                creating.error = Some(why.to_owned());
            }
            false
        };

        if name.is_empty()
            || matches!(name.as_str(), "." | "..")
            || name.contains(std::path::is_separator)
        {
            return refuse(field, "enter one directory name");
        }

        let parent = crate::paths::absolutize(field.listing());
        let target = std::path::Path::new(&parent).join(&name);
        match std::fs::create_dir(&target) {
            Ok(()) => {
                let into = crate::paths::with_separator(&target);
                field.creating = None;
                field.walk_to(into);
                true
            }
            Err(error) => refuse(
                field,
                &match error.kind() {
                    std::io::ErrorKind::AlreadyExists => "that name already exists".to_owned(),
                    std::io::ErrorKind::PermissionDenied => {
                        "cannot create a directory here".to_owned()
                    }
                    _ => format!("could not create directory: {error}"),
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Action, Effect};
    use crossterm::event::{KeyCode, KeyModifiers};

    fn scratch(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mtx-open-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    fn typed_save(app: &mut App, text: &str) {
        for character in text.chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
    }

    fn saving_at(directory: &std::path::Path, stem: &str) -> App {
        App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": directory.join("movie.mkv")}],
                "tracks": [],
                "global": {"destination": directory.join(format!("{stem}.mkv"))}
            }))
            .expect("a state"),
            Some(format!("{}/", directory.display())),
        )
    }

    fn clear_save_name(app: &mut App) {
        let count = app.saving().expect("saving").name().chars().count();
        for _ in 0..count {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
    }


    #[test]
    fn save_uses_the_path_field_and_supplies_the_configuration_extension() {
        let at = scratch("save");
        let mut app = saving_at(&at, "suggested");

        assert_ne!(app.effect_of(Action::Save), Effect::Nothing);
        app.act(Action::Save);
        assert!(app.saving().is_some(), "the save surface did not open");

        clear_save_name(&mut app);
        typed_save(&mut app, "new-job");
        let request = app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&request, Some(Request::SaveConfig { path }) if path == &format!("{}/new-job.mtxcfg", at.display())),
            "saving produced the wrong request: {request:?}"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn replacing_a_saved_configuration_is_confirmed() {
        let at = scratch("save-replace");
        let target = at.join("job.mtxcfg");
        std::fs::write(&target, "the old configuration").expect("an existing configuration");

        let mut app = saving_at(&at, "suggested");
        app.act(Action::Save);
        clear_save_name(&mut app);
        typed_save(&mut app, "job");

        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "an existing file was replaced without asking"
        );
        let request = app.key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE);
        assert_eq!(
            request,
            Some(Request::SaveConfig {
                path: target.to_string_lossy().into_owned(),
            })
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn save_has_a_save_here_action_and_conventional_directory_rows() {
        let at = scratch("save-list");
        std::fs::write(at.join("movie.mkv"), "video").expect("a media file");
        std::fs::write(at.join("old.mtxcfg"), "configuration").expect("a configuration");
        std::fs::create_dir(at.join("elsewhere")).expect("a directory");

        let mut app = saving_at(&at, "movie");
        app.act(Action::Save);

        let field = app.saving().expect("the save surface");
        let names: Vec<&str> = field
            .matches()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["elsewhere", "old.mtxcfg"]);
        assert!(
            field.on_field(),
            "the box should open on the name, ready to be typed over"
        );

        // Save does not depend on where the list happens to start: the first, explicit row is the act and Enter on it saves in the shown directory.
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::SaveConfig {
                path: at.join("movie.mtxcfg").to_string_lossy().into_owned(),
            }),
            "save here did not save in the current directory"
        );

        // The browser starts at `..`; the directory follows it.
        let mut app = saving_at(&at, "movie");
        app.act(Action::Save);
        for _ in 0..2 {
            app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        }
        assert_eq!(app.saving().expect("still saving").list_at(), 1);
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            app.saving()
                .expect("the directory was entered")
                .directory()
                .ends_with("elsewhere/"),
            "Enter did not activate the highlighted directory"
        );
        assert!(
            app.saving().expect("still saving").on_field(),
            "a new directory should return to the name, where Enter saves"
        );

        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            app.saving()
                .expect("the parent directory was entered")
                .directory(),
            format!("{}/", at.display()),
            "the visible `..` row did not go to the parent"
        );
        let field = app.saving().expect("still saving");
        assert_eq!(
            field.matches()[field.list_at() - 1].name,
            "elsewhere",
            "the parent listing did not keep the directory just left selected"
        );

        // An existing configuration is an action too: activating it names the target and follows the same replacement confirmation as typing it.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "an existing configuration was replaced without confirmation"
        );
        assert!(
            app.mode().confirming().is_some(),
            "activating an existing configuration did not ask to replace it"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn relative_destination_resolves_to_absolute_path() {
        let at = scratch("save-relative-dest");
        let mut app = saving_at(&at, "suggested");
        app.act(Action::EditDestination);

        let len = app.saving().expect("saving").value().chars().count();
        for _ in 0..len {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        typed_save(&mut app, "definitely-not-existing-output-12345.mkv");

        let request = app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::SetGlobal { key, value }) = request else {
            panic!("expected SetGlobal destination, got {request:?}");
        };
        assert_eq!(key, "destination");
        let expected = std::env::current_dir()
            .expect("cwd")
            .join("definitely-not-existing-output-12345.mkv");
        assert_eq!(std::path::Path::new(&value), expected.as_path());
        assert!(std::path::Path::new(&value).is_absolute());

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn save_allows_dot_directory_navigation_and_rejects_invalid_names() {
        let at = scratch("save-dotdir");
        std::fs::create_dir(at.join(".config")).expect("dotdir");
        std::fs::create_dir(at.join("existing_dir.mtxcfg")).expect("dir colliding with name");

        let mut app = saving_at(&at, "movie");
        app.act(Action::Save);
        clear_save_name(&mut app);

        // Typing `.` reveals `.config/` so users can navigate into hidden directories.
        typed_save(&mut app, ".");
        assert!(
            app.saving()
                .unwrap()
                .matches()
                .iter()
                .any(|entry| entry.directory && entry.name == ".config"),
            "typing `.` should show .config directory"
        );
        assert!(
            !app.saving().unwrap().can_save(),
            "bare `.` must not be saveable as a file name"
        );

        // `..`, `~`, and whitespace-only names are also rejected.
        for bad in ["..", "~", "   "] {
            clear_save_name(&mut app);
            typed_save(&mut app, bad);
            assert!(
                !app.saving().unwrap().can_save(),
                "{bad:?} must not be saveable"
            );
        }

        // Existing directory with matching name is refused on commit.
        clear_save_name(&mut app);
        typed_save(&mut app, "existing_dir");
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(
            app.saving()
                .and_then(Saving::validation_error)
                .is_some_and(|m| m.contains("directory")),
            "expected directory refusal message, got {:?}",
            app.saving().and_then(Saving::validation_error)
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn subtitle_extraction_modal_supports_extract_extract_and_add_overwrite_and_source_guard() {
        let at = scratch("extract-subtitle");
        let movie = at.join("Episode.mkv");
        let existing = at.join("Episode.en.srt");
        std::fs::write(&movie, "mkv").expect("source");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [
                    {"id": "f0", "fileName": movie, "container": "Matroska"}
                ],
                "tracks": [
                    {"id": "t0", "type": "subtitles", "file": "f0", "trackId": 0, "codec": "SubRip/SRT", "language": "en", "copy": true, "extractableExtension": "srt", "properties": {"codec_id": "S_TEXT/UTF8"}}
                ],
                "global": {"destination": at.join("Episode (1).mkv")}
            }))
            .expect("state"),
            None,
        );
        app.learn_extract_subtitle(true);

        assert_eq!(app.reads_as(Action::Extract), ("extract", true));
        assert_eq!(app.act(Action::Extract), None);

        let field = app.saving().expect("extract dialog");
        assert!(field.is_extract());
        assert_eq!(field.name(), "Episode.en.srt");
        assert!(field.extract_and_add_at().is_some());
        assert!(field.new_directory_at().is_some());

        // Enter on field emits disk-only extract (`AfterExtract::Nothing`).
        let request = app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            request,
            Some(Request::Extract {
                track: "t0".to_owned(),
                path: existing.to_string_lossy().into_owned(),
                overwrite: false,
                after: AfterExtract::Nothing,
            })
        );

        // `Extract & add` button emits `AfterExtract::AddUnselected` (Tab -> Row -> Extract -> Right -> Extract & add).
        app.act(Action::Extract);
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        let add_request = app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            add_request,
            Some(Request::Extract {
                track: "t0".to_owned(),
                path: existing.to_string_lossy().into_owned(),
                overwrite: false,
                after: AfterExtract::AddUnselected,
            })
        );

        // Existing destination requires confirmation and sets `overwrite: true` on `'y'`.
        std::fs::write(&existing, "old srt").expect("existing");
        app.act(Action::Extract);
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(app.mode().confirming().is_some());
        assert_eq!(
            app.key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE),
            Some(Request::Extract {
                track: "t0".to_owned(),
                path: existing.to_string_lossy().into_owned(),
                overwrite: true,
                after: AfterExtract::Nothing,
            })
        );

        // Typing a path that matches an open source file is refused before submitting.
        let open_sub = at.join("OpenSub.srt");
        std::fs::write(&open_sub, "1\n00:00:00,000 --> 00:00:01,000\nOpen\n\n").expect("open sub");
        let mut guarded_app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [
                    {"id": "f0", "fileName": movie, "container": "Matroska"},
                    {"id": "f1", "fileName": open_sub, "container": "SRT subtitles"}
                ],
                "tracks": [
                    {"id": "t0", "type": "subtitles", "file": "f0", "trackId": 0, "codec": "SubRip/SRT", "language": "en", "copy": true, "extractableExtension": "srt", "properties": {"codec_id": "S_TEXT/UTF8"}}
                ],
                "global": {"destination": at.join("Episode (1).mkv")}
            }))
            .expect("state"),
            None,
        );
        guarded_app.learn_extract_subtitle(true);
        guarded_app.act(Action::Extract);
        clear_save_name(&mut guarded_app);
        typed_save(&mut guarded_app, "OpenSub.srt");
        assert_eq!(
            guarded_app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            None
        );
        assert!(
            guarded_app
                .saving()
                .and_then(Saving::validation_error)
                .is_some_and(|m| m.contains("open source file")),
            "expected open source file refusal, got {:?}",
            guarded_app.saving().and_then(Saving::validation_error)
        );
        let _ = std::fs::remove_file(&existing);
        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn extracting_activity_turns_e_into_stop_extract() {
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska"}],
                "tracks": [{"id": "t0", "type": "subtitles", "file": "f0", "codec": "SubRip/SRT", "language": "en", "copy": true}],
                "extracting": true
            }))
            .expect("state"),
        );
        app.learn_extract_subtitle(true);

        assert_eq!(app.activity(), crate::app::Activity::Extracting);
        assert_eq!(app.reads_as(Action::Extract), ("stop extract", true));
        assert_eq!(app.act(Action::Extract), Some(Request::AbortExtract));
    }

    #[test]
    fn r_reencodes_while_e_extracts_embedded_chapters_and_attachments_only() {
        let at = scratch("extract-kinds");
        let movie = at.join("Film.mkv");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": movie, "container": "Matroska"}],
                "tracks": [
                    {"id": "t0", "type": "audio", "file": "f0", "trackId": 1, "codec": "AC-3", "copy": true},
                    {"id": "t1", "type": "chapters", "file": "f0", "entries": 4, "copy": true},
                    {"id": "t2", "type": "attachment", "file": "f0", "trackId": 1, "name": "../dir/Font.ttf", "originalName": "Font.ttf", "bytes": 1024, "copy": true},
                    {"id": "att0", "type": "attachment", "name": "ext.png", "originalName": "ext.png", "path": "/tmp/ext.png", "bytes": 512, "copy": true},
                    {"id": "small-cover-t2", "type": "attachment", "name": "small_cover.jpg", "originalName": "small_cover.jpg", "bytes": 256, "copy": true, "properties": {"generatedCover": true}},
                    {"id": "chapters", "type": "chapters", "entries": 2, "path": "/tmp/ext_ch.xml", "name": "ext_ch.xml", "copy": true}
                ],
                "global": {"destination": at.join("Film (1).mkv")}
            }))
            .expect("state"),
            None,
        );
        app.learn_extract(true);

        // Row 0: audio -> `r` encodes (`"re-encode"`), `e` unavailable.
        assert_eq!(app.reads_as(Action::Encode), ("re-encode", true));
        assert!(!app.is_available(Action::Extract));

        // Row 1: embedded chapters -> `e` opens extract dialog with Extract & Extract & add + `.xml` suffix.
        app.act(Action::MoveCursor(crate::app::Direction::Down));
        assert_eq!(app.reads_as(Action::Extract), ("extract", true));
        assert!(!app.is_available(Action::Encode));
        assert_eq!(app.act(Action::Extract), None);
        let chap_field = app.saving().expect("chapters extract dialog");
        assert!(chap_field.is_extract());
        assert_eq!(chap_field.name(), "Film.chapters.xml");
        assert!(chap_field.has_extract_and_add());
        assert_eq!(chap_field.extract_and_add_at(), Some(chap_field.save_at() + 1));
        assert_eq!(chap_field.new_directory_at(), Some(chap_field.save_at() + 2));

        // Clicking/selecting Extract & add on chapters emits AfterExtract::ImportChapters; plain name appends .xml.
        clear_save_name(&mut app);
        typed_save(&mut app, "custom");
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::Extract {
                track: "t1".to_owned(),
                path: at.join("custom.xml").to_string_lossy().into_owned(),
                overwrite: false,
                after: AfterExtract::ImportChapters,
            })
        );

        // Row 2: standalone external chapters -> cannot be extracted (`rows_of` groups streams & chapters before attachments).
        app.act(Action::MoveCursor(crate::app::Direction::Down));
        assert!(!app.is_available(Action::Extract), "expected Extract unavailable on {:?}", app.current_track());

        // Row 4 (skipping AttachmentsRule): embedded attachment -> `e` opens extract dialog with Extract + New directory (NO Extract & add) and verbatim filename.
        app.act(Action::MoveCursor(crate::app::Direction::Down));
        assert_eq!(app.reads_as(Action::Extract), ("extract", true));
        assert_eq!(app.act(Action::Extract), None);
        let att_field = app.saving().expect("attachment extract dialog");
        assert_eq!(att_field.name(), "Font.ttf");
        assert!(!att_field.has_extract_and_add());
        assert_eq!(att_field.extract_and_add_at(), None);
        assert_eq!(att_field.new_directory_at(), Some(att_field.save_at() + 1));
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::Extract {
                track: "t2".to_owned(),
                path: at.join("Font.ttf").to_string_lossy().into_owned(),
                overwrite: false,
                after: AfterExtract::Nothing,
            })
        );

        // Rows 5, 6: external attachment and generated cover cannot be extracted.
        for _ in 0..2 {
            app.act(Action::MoveCursor(crate::app::Direction::Down));
            assert!(!app.is_available(Action::Extract), "expected Extract unavailable on {:?}", app.current_track());
        }

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn overridden_chapters_extract_dialog_marks_original_in_status_and_buttons() {
        let at = scratch("extract-overridden-chapters");
        let movie = at.join("Film.mkv");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": movie, "container": "Matroska"}],
                "tracks": [{
                    "id": "t1",
                    "type": "chapters",
                    "file": "f0",
                    "entries": 2,
                    "overridden": true,
                    "replacement": "/tmp/edited.txt",
                    "copy": true
                }],
                "global": {"destination": at.join("Film (1).mkv")}
            }))
            .expect("state"),
            None,
        );
        app.learn_extract(true);

        assert_eq!(app.reads_as(Action::Extract), ("extract original", true));
        assert_eq!(app.act(Action::Extract), None);

        let field = app.saving().expect("overridden chapters extract dialog");
        assert_eq!(
            field.extract_kind(),
            Some(&ExtractKind::Chapters { overridden: true })
        );

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let view = crate::ui::View::test_default(&app.state, app.facts(), &layout, &theme, app.mode());
        terminal
            .draw(|frame| {
                crate::ui::save::render(frame, frame.area(), &view);
            })
            .expect("draw");

        let buf = terminal.backend().buffer();
        let rendered: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains(" extract original chapters "),
            "missing dialog title:\n{rendered}"
        );
        assert!(
            rendered.contains("[ Extract orig ]"),
            "missing Extract orig button:\n{rendered}"
        );
        assert!(
            rendered.contains("[ Extract & add orig ]"),
            "missing Extract & add orig button:\n{rendered}"
        );

        let _ = std::fs::remove_dir_all(&at);
    }
}
