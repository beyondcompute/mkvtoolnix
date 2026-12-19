use crate::command::{AfterExtract, ExtractKind, Request};

use super::dialogs::Confirm;
use super::surface::{SurfaceBinding, find_surface_action, surface_ctrl, surface_key, surface_keys_row, surface_plain};
use super::text::{TextField, sanitize_pasted_line};
use super::{App, Mode};

/// State of the Save configuration, output destination, or Extract dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Saving {
    pub(super) purpose: SavingPurpose,
    pub(super) dir_field: TextField,
    pub(super) name_field: TextField,
    pub(super) matches: Vec<crate::paths::Entry>,
    pub(super) directory_error: Option<String>,
    pub(super) validation_error: Option<String>,
    pub(super) creating: Option<DirectoryName>,
    pub(super) spot: Spot,
}

/// Focused zone within the Save / Destination / Extract dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    Directory,
    Name,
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
    Directory,
    Parent,
    DirectoryEntry(usize),
    FileEntry(usize),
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
        self.dir_field.as_str()
    }

    pub fn directory_caret(&self) -> usize {
        self.dir_field.caret()
    }

    pub fn name(&self) -> &str {
        self.name_field.as_str()
    }

    pub fn name_caret(&self) -> usize {
        self.name_field.caret()
    }

    pub fn value(&self) -> String {
        self.active_field().as_str().to_owned()
    }

    pub fn caret(&self) -> usize {
        self.active_field().caret()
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

    pub fn validation_error(&self) -> Option<&str> {
        self.validation_error.as_deref()
    }

    /// Non-blocking inline warning shown when there is no blocking error.
    pub fn warning(&self) -> Option<String> {
        if self.creating.is_some()
            || self.directory_error.is_some()
            || self.validation_error.is_some()
            || !self.can_save()
        {
            return None;
        }
        let name = self.name();
        match &self.purpose {
            SavingPurpose::Destination => {
                let abs_dir = crate::paths::absolutize(&self.listing_dir());
                let candidate = std::path::Path::new(&abs_dir).join(name);
                (!candidate.is_dir() && std::fs::symlink_metadata(&candidate).is_ok()).then(|| {
                    format!("{name} exists — mux will ask before overwriting")
                })
            }
            SavingPurpose::Extract {
                kind: ExtractKind::Subtitle { extension, accepted },
                ..
            } => crate::paths::mismatched_subtitle_extension(name, accepted).map(|typed_ext| {
                let format = crate::paths::subtitle_format_label(extension);
                format!("writes {format} as-is — .{typed_ext} will not convert it")
            }),
            _ => None,
        }
    }

    pub fn has_parent(&self) -> bool {
        crate::paths::parent_directory(&self.listing_dir()).is_some()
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
        Some(if self.has_extract_and_add() {
            self.save_at() + 2
        } else {
            self.save_at() + 1
        })
    }

    pub fn can_save(&self) -> bool {
        let name = self.name();
        self.directory_error.is_none()
            && !name.trim().is_empty()
            && !matches!(name, "." | ".." | "~")
            && !name.contains(std::path::is_separator)
    }

    pub fn on_directory(&self) -> bool {
        self.creating.is_none() && self.spot == Spot::Directory
    }

    pub fn on_name(&self) -> bool {
        self.creating.is_none() && self.spot == Spot::Name
    }

    pub fn on_field(&self) -> bool {
        matches!(self.spot, Spot::Directory | Spot::Name)
    }

    pub fn list_at(&self) -> usize {
        match self.spot {
            Spot::Row(row) => row,
            Spot::Directory | Spot::Name | Spot::Button(_) => 0,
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
            Spot::Directory => SavingTarget::Directory,
            Spot::Name | Spot::Button(0) => SavingTarget::Save,
            Spot::Row(row) => match row.checked_sub(usize::from(self.has_parent())) {
                None => SavingTarget::Parent,
                Some(listed) => match self.matches.get(listed) {
                    Some(entry) if entry.directory => SavingTarget::DirectoryEntry(listed),
                    Some(_) => SavingTarget::FileEntry(listed),
                    None => SavingTarget::Save,
                },
            },
            Spot::Button(1) if self.has_extract_and_add() => SavingTarget::ExtractAndAdd,
            Spot::Button(_) => SavingTarget::NewDirectory,
        }
    }

    fn active_field(&self) -> &TextField {
        if let Some(creating) = &self.creating {
            &creating.field
        } else if self.spot == Spot::Directory {
            &self.dir_field
        } else {
            &self.name_field
        }
    }

    fn active_field_mut(&mut self) -> &mut TextField {
        if let Some(creating) = &mut self.creating {
            &mut creating.field
        } else if self.spot == Spot::Directory {
            &mut self.dir_field
        } else {
            &mut self.name_field
        }
    }

    fn accept(&mut self, character: char) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            if !std::path::is_separator(character) {
                creating.field.insert(character);
                creating.error = None;
            }
            self.spot = Spot::Name;
            return;
        }

        if self.spot == Spot::Directory {
            self.dir_field.insert(character);
            self.relist();
            return;
        }

        self.spot = Spot::Name;
        let was_dot = self.name().starts_with('.');
        self.name_field.insert(character);
        if std::path::is_separator(character) {
            self.absorb_path_from_name();
        } else {
            self.relist_if_dot_visibility_changed(was_dot);
        }
    }

    fn paste(&mut self, raw: &str) {
        self.validation_error = None;
        let text = sanitize_pasted_line(raw);
        if text.is_empty() {
            return;
        }

        if let Some(creating) = &mut self.creating {
            creating.field.insert_str(&text);
            creating.error = None;
            self.spot = Spot::Name;
            return;
        }

        if self.spot == Spot::Directory {
            if is_absolute_or_tilde(&text) {
                self.dir_field.set(text);
            } else {
                self.dir_field.insert_str(&text);
            }
            self.relist();
            return;
        }

        self.spot = Spot::Name;
        if text == "~" {
            let home = crate::paths::absolutize(&crate::paths::with_separator(
                std::path::Path::new(&crate::paths::expand("~")),
            ));
            self.dir_field.set(home);
            self.relist();
            return;
        }

        if is_absolute_or_tilde(&text) || text.contains(std::path::is_separator) {
            let resolved_dir = if is_absolute_or_tilde(&text) {
                let expanded = crate::paths::expand(&text);
                if text.ends_with(std::path::is_separator)
                    || std::path::Path::new(&expanded).is_dir()
                {
                    Some(crate::paths::absolutize(&crate::paths::with_separator(
                        std::path::Path::new(&expanded),
                    )))
                } else {
                    None
                }
            } else {
                let base = crate::paths::absolutize(&self.listing_dir());
                let joined = std::path::Path::new(&base).join(&text);
                if text.ends_with(std::path::is_separator) || joined.is_dir() {
                    Some(crate::paths::absolutize(&crate::paths::with_separator(
                        &joined,
                    )))
                } else {
                    None
                }
            };

            if let Some(dir) = resolved_dir {
                self.dir_field.set(dir);
                self.relist();
                return;
            }

            if let Some(slash) = text.rfind(std::path::is_separator) {
                let dir_part = &text[..=slash];
                let name_part = &text[slash + 1..];
                self.apply_path_to_fields(dir_part, name_part, None);
                return;
            }
        }

        let was_dot = self.name().starts_with('.');
        self.name_field.insert_str(&text);
        self.relist_if_dot_visibility_changed(was_dot);
    }

    fn absorb_path_from_name(&mut self) {
        let value = self.name_field.as_str().to_owned();
        let old_caret = self.name_field.caret();
        let Some(slash) = value.rfind(std::path::is_separator) else {
            self.relist();
            return;
        };
        let dir_part = &value[..=slash];
        let name_part = &value[slash + 1..];
        let prefix_graphemes = super::text::graphemes_before(&value, slash + 1);
        let new_caret = old_caret.saturating_sub(prefix_graphemes);
        self.apply_path_to_fields(dir_part, name_part, Some(new_caret));
    }

    fn apply_path_to_fields(&mut self, dir_part: &str, name_part: &str, caret: Option<usize>) {
        let next_dir = if is_absolute_or_tilde(dir_part) {
            let expanded = crate::paths::expand(dir_part);
            crate::paths::absolutize(&crate::paths::with_separator(std::path::Path::new(
                &expanded,
            )))
        } else {
            let base = crate::paths::absolutize(&self.listing_dir());
            let joined = std::path::Path::new(&base).join(dir_part);
            crate::paths::absolutize(&crate::paths::with_separator(&joined))
        };
        self.dir_field.set(next_dir);
        self.name_field.set(name_part);
        if let Some(caret) = caret {
            self.name_field.set_caret(caret);
        }
        self.spot = Spot::Name;
        self.relist();
    }

    fn backspace(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.backspace();
            creating.error = None;
            self.spot = Spot::Name;
            return;
        }

        if self.spot == Spot::Directory {
            self.dir_field.backspace();
            self.relist();
            return;
        }

        self.spot = Spot::Name;
        let was_dot = self.name().starts_with('.');
        self.name_field.backspace();
        self.relist_if_dot_visibility_changed(was_dot);
    }

    fn backspace_word(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.delete_word_backward();
            creating.error = None;
            self.spot = Spot::Name;
            return;
        }

        if self.spot == Spot::Directory {
            self.dir_field.delete_word_backward();
            self.relist();
            return;
        }

        self.spot = Spot::Name;
        let was_dot = self.name().starts_with('.');
        self.name_field.delete_word_backward();
        self.relist_if_dot_visibility_changed(was_dot);
    }

    fn delete(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.delete();
            creating.error = None;
            self.spot = Spot::Name;
            return;
        }

        if self.spot == Spot::Directory {
            self.dir_field.delete();
            self.relist();
            return;
        }

        self.spot = Spot::Name;
        let was_dot = self.name().starts_with('.');
        self.name_field.delete();
        self.relist_if_dot_visibility_changed(was_dot);
    }

    fn clear(&mut self) {
        self.validation_error = None;
        if let Some(creating) = &mut self.creating {
            creating.field.clear();
            creating.error = None;
            self.spot = Spot::Name;
        }
    }

    fn confirm_directory(&mut self) {
        self.validation_error = None;
        self.relist();
        if self.directory_error.is_some() {
            self.spot = Spot::Directory;
            return;
        }
        let normalized = crate::paths::absolutize(&self.listing_dir());
        let changed = normalized != self.dir_field.as_str();
        self.dir_field.set(normalized);
        self.spot = Spot::Name;
        if changed {
            self.relist();
        }
    }

    fn relist_if_dot_visibility_changed(&mut self, was_dot: bool) {
        let had_error = self.directory_error.is_some();
        if was_dot != self.name().starts_with('.') {
            self.relist();
            return;
        }
        if self.check_directory_error().is_some() {
            self.matches.clear();
            if matches!(self.spot, Spot::Row(_)) {
                self.spot = Spot::Directory;
            }
        } else if had_error {
            self.relist();
        }
    }

    fn check_directory_error(&mut self) -> Option<&str> {
        let expanded = crate::paths::expand(self.raw_directory());
        self.directory_error = std::fs::read_dir(&expanded).err().map(|error| {
            use std::io::ErrorKind;
            match error.kind() {
                ErrorKind::NotFound => "directory does not exist".to_owned(),
                ErrorKind::NotADirectory => "directory portion is not a directory".to_owned(),
                ErrorKind::PermissionDenied => "directory cannot be read".to_owned(),
                _ => format!("cannot read directory: {error}"),
            }
        });
        self.directory_error.as_deref()
    }

    fn walk_to(&mut self, directory: String) {
        self.dir_field.set(directory);
        self.spot = Spot::Name;
        self.relist();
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
            self.spot = Spot::Name;
        }
        self.active_field_mut().step(right);
    }

    fn step_word(&mut self, right: bool) {
        self.validation_error = None;
        if self.creating.is_some() || !matches!(self.spot, Spot::Directory) {
            self.spot = Spot::Name;
        }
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

    fn raw_directory(&self) -> &str {
        let trimmed = self.dir_field.as_str().trim();
        if trimmed.is_empty() { "." } else { trimmed }
    }

    fn listing_dir(&self) -> String {
        let expanded = crate::paths::expand(self.raw_directory());
        crate::paths::with_separator(std::path::Path::new(&expanded))
    }

    pub(super) fn relist(&mut self) {
        self.validation_error = None;
        if self.check_directory_error().is_some() {
            self.matches.clear();
            if matches!(self.spot, Spot::Row(_)) {
                self.spot = Spot::Directory;
            }
            return;
        }
        let expanded = crate::paths::expand(self.raw_directory());

        let directory = crate::paths::with_separator(std::path::Path::new(&expanded));
        let purpose = self.purpose.clone();
        let query = if self.name().starts_with('.') {
            format!("{directory}.")
        } else {
            directory
        };
        self.matches = crate::paths::matching_where(
            &query,
            usize::MAX,
            &std::collections::HashSet::new(),
            |entry| {
                if entry.directory {
                    return true;
                }
                match &purpose {
                    SavingPurpose::Configuration => crate::paths::is_configuration(&entry.name),
                    SavingPurpose::Destination => crate::paths::is_output_container(&entry.name),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Subtitle { extension, .. },
                        ..
                    } => crate::paths::has_extension(&entry.name, extension),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Chapters { .. },
                        ..
                    } => crate::paths::has_extension(&entry.name, "xml"),
                    SavingPurpose::Extract {
                        kind: ExtractKind::Attachment,
                        ..
                    } => true,
                }
            },
        );
        if let Spot::Row(row) = self.spot {
            if self.list_rows() == 0 {
                self.spot = Spot::Name;
            } else if row >= self.list_rows() {
                self.spot = Spot::Row(self.list_rows() - 1);
            }
        }
    }

    pub(super) fn step(&mut self, down: bool) {
        self.validation_error = None;
        let last_row = self.list_rows().saturating_sub(1);
        self.spot = match (self.spot, down) {
            (Spot::Directory, true) => Spot::Name,
            (Spot::Directory, false) => Spot::Directory,

            (Spot::Name, true) => self.below_the_field(),
            (Spot::Name, false) if self.creating.is_none() => Spot::Directory,
            (Spot::Name, false) => Spot::Name,

            (Spot::Row(row), true) if row < last_row => Spot::Row(row + 1),
            (Spot::Row(_), true) => Spot::Button(0),
            (Spot::Row(0), false) => Spot::Name,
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
            true => Spot::Name,
            false => Spot::Row(self.list_rows().saturating_sub(1)),
        }
    }

    pub(super) fn cycle(&mut self, forwards: bool) {
        self.validation_error = None;
        if self.creating.is_some() {
            self.spot = match self.spot {
                Spot::Button(_) => Spot::Name,
                Spot::Directory | Spot::Name | Spot::Row(_) => Spot::Button(0),
            };
            return;
        }

        let has_rows = self.list_rows() > 0;
        self.spot = match (self.spot, forwards) {
            (Spot::Directory, true) => Spot::Name,
            (Spot::Name, true) if has_rows => Spot::Row(0),
            (Spot::Name, true) => Spot::Button(0),
            (Spot::Row(_), true) => Spot::Button(0),
            (Spot::Button(_), true) => Spot::Directory,

            (Spot::Directory, false) => Spot::Button(0),
            (Spot::Name, false) => Spot::Directory,
            (Spot::Row(_), false) => Spot::Name,
            (Spot::Button(_), false) if has_rows => Spot::Row(0),
            (Spot::Button(_), false) => Spot::Name,
        };
    }

    pub(super) fn focus_field(&mut self, field_index: usize) -> bool {
        self.validation_error = None;
        if self.creating.is_some() {
            if field_index == 1 {
                self.spot = Spot::Name;
                return true;
            }
            return false;
        }
        match field_index {
            0 => {
                self.spot = Spot::Directory;
                true
            }
            1 => {
                self.spot = Spot::Name;
                true
            }
            _ => false,
        }
    }

    pub(super) fn point(&mut self, row: usize) -> bool {
        self.validation_error = None;
        let spot = self.spot_of(row.min(self.rows().saturating_sub(1)));
        if self.creating.is_some() && !matches!(spot, Spot::Button(_)) {
            return false;
        }
        self.spot = spot;
        true
    }

    fn begin_creating_directory(&mut self) -> bool {
        self.validation_error = None;
        if self.creating.is_some() || self.directory_error.is_some() {
            return false;
        }
        self.creating = Some(DirectoryName {
            field: TextField::new(),
            error: None,
        });
        self.spot = Spot::Name;
        true
    }

    fn confine(&mut self) {
        if self.creating.is_some() && matches!(self.spot, Spot::Directory | Spot::Row(_)) {
            self.spot = Spot::Name;
        }
    }

    pub(super) fn actions(&self) -> usize {
        if self.creating.is_some() {
            1
        } else if self.has_extract_and_add() {
            3
        } else {
            2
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

fn is_absolute_or_tilde(path: &str) -> bool {
    path == "~"
        || path
            .strip_prefix('~')
            .is_some_and(|rest| rest.starts_with(std::path::is_separator))
        || std::path::Path::new(path).is_absolute()
        || path.starts_with(std::path::is_separator)
}

/// Actions inside the Save / Destination / Extract dialog.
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
            Self::NewDirectory => !creating,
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
    surface_plain(crossterm::event::KeyCode::Up, SavingAction::Step(false), None),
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
    surface_plain(
        crossterm::event::KeyCode::Tab,
        SavingAction::Cycle(true),
        Some("tab"),
    ),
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
        SavingAction::Activate => match field.target() {
            SavingTarget::CreateDirectory => "create",
            SavingTarget::Directory | SavingTarget::DirectoryEntry(_) => "open dir",
            SavingTarget::Parent => "go up",
            SavingTarget::FileEntry(_) => "use name",
            SavingTarget::Save => match &field.purpose {
                SavingPurpose::Destination => "use",
                SavingPurpose::Configuration => "save",
                SavingPurpose::Extract {
                    kind: ExtractKind::Chapters { overridden: true },
                    ..
                } => "extract orig",
                SavingPurpose::Extract { .. } => "extract",
            },
            SavingTarget::ExtractAndAdd => "extract & add",
            SavingTarget::NewDirectory => "new dir",
        },
        SavingAction::Cycle(_) => "move",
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
        let mut field = Saving {
            purpose: SavingPurpose::Destination,
            dir_field: TextField::with_value(directory),
            name_field: TextField::with_value_at_stem(name),
            matches: Vec::new(),
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Name,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub(super) fn begin_saving(&mut self) {
        let (directory, name) = if let Some(project) = self.project_path.as_deref() {
            let path = std::path::Path::new(project);
            let directory = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
                .map(|parent| crate::paths::absolutize(&crate::paths::with_separator(parent)))
                .or_else(|| self.opened_in.clone())
                .unwrap_or_else(crate::paths::current_directory);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "configuration.mtxcfg".to_owned());
            (directory, name)
        } else {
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
            (directory, name)
        };

        let mut field = Saving {
            purpose: SavingPurpose::Configuration,
            dir_field: TextField::with_value(directory),
            name_field: TextField::with_value_at_stem(name),
            matches: Vec::new(),
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Name,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub(super) fn begin_extract(&mut self, track_id: String, kind: ExtractKind) {
        let Some(track) = self.state.tracks.iter().find(|track| track.id == track_id) else {
            return;
        };
        let source_file = self
            .state
            .source_of(track)
            .map(|file| file.file_name.clone());
        let directory = source_file
            .as_deref()
            .and_then(|src| self.extracted_in.get(src))
            .filter(|dir| std::path::Path::new(dir).is_dir())
            .cloned()
            .or_else(|| {
                source_file
                    .as_deref()
                    .and_then(|src| std::path::Path::new(src).parent())
                    .and_then(|parent| {
                        (!parent.as_os_str().is_empty()).then(|| {
                            crate::paths::absolutize(&crate::paths::with_separator(parent))
                        })
                    })
            })
            .or_else(|| self.opened_in.clone())
            .unwrap_or_else(crate::paths::current_directory);
        let name = match &kind {
            ExtractKind::Subtitle { extension, .. } => {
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
            dir_field: TextField::with_value(directory),
            name_field: TextField::with_value_at_stem(name),
            matches: Vec::new(),
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Name,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    pub fn saving(&self) -> Option<&Saving> {
        self.mode.saving()
    }

    pub fn paste_in_saving(&mut self, text: &str) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        self.notice = None;
        field.paste(text);
        field.confine();
        true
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
                    field.spot = Spot::Name;
                    return None;
                }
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
        let current = field.listing_dir();
        let Some((above, left)) = crate::paths::parent_directory(&current) else {
            return false;
        };
        if above == current {
            return false;
        }
        field.walk_to(above);
        field.select_directory(&left);
        true
    }

    pub fn focus_saving_field(&mut self, field_index: usize) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        field.focus_field(field_index)
    }

    pub fn point_in_saving(&mut self, entry: usize) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
        field.point(entry)
    }

    pub fn click_in_saving(&mut self, entry: usize) -> Option<Request> {
        if !self.point_in_saving(entry) {
            return None;
        }
        self.clear_message();
        self.activate_saving()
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
            SavingTarget::Directory => {
                if let Mode::Saving(field) = &mut self.mode {
                    field.confirm_directory();
                }
                None
            }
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
            SavingTarget::DirectoryEntry(listed) => {
                let Mode::Saving(field) = &mut self.mode else {
                    return None;
                };
                let entry = field.matches.get(listed)?.clone();
                let into = crate::paths::taken(&field.listing_dir(), &entry);
                field.walk_to(into);
                None
            }
            SavingTarget::FileEntry(listed) => {
                let Mode::Saving(field) = &mut self.mode else {
                    return None;
                };
                let entry = field.matches.get(listed)?.clone();
                field.validation_error = None;
                let was_dot = field.name().starts_with('.');
                field.name_field.set_at_stem(entry.name);
                field.spot = Spot::Name;
                field.relist_if_dot_visibility_changed(was_dot);
                None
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

            let directory = crate::paths::absolutize(&field.listing_dir());
            let raw_path = std::path::Path::new(&directory)
                .join(field.name())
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
                        ExtractKind::Subtitle { extension, .. } => {
                            crate::paths::subtitle_name(&raw_path, extension)
                        }
                        ExtractKind::Chapters { .. } => {
                            if crate::paths::has_extension(&raw_path, "xml") {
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

        let previous = match std::mem::replace(&mut self.mode, Mode::Browsing) {
            Mode::Saving(saving) => saving,
            _ => unreachable!(),
        };

        let (confirm_path, question, initial_then, overwrite_then) = match resolved {
            ResolvedSave::Destination(path) => {
                if path == self.state.global.destination {
                    return None;
                }
                return Some(Request::SetGlobal {
                    key: "destination".to_owned(),
                    value: path,
                });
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

        let parent = crate::paths::absolutize(&field.listing_dir());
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
        app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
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

        // Activating an existing configuration fills its name into the field and returns focus to Name,
        // so a second Enter follows the same replacement confirmation as typing it.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "selecting an existing configuration from the list must not commit immediately"
        );
        let field = app.saving().expect("still saving after picking file row");
        assert!(field.on_name());
        assert_eq!(field.name(), "old.mtxcfg");
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "an existing configuration was replaced without confirmation"
        );
        assert!(
            app.mode().confirming().is_some(),
            "confirming an existing configuration did not ask to replace it"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn relative_destination_resolves_to_absolute_path() {
        let at = scratch("save-relative-dest");
        let mut app = saving_at(&at, "suggested");
        app.act(Action::EditDestination);

        // Clear the directory field to empty (resolves against cwd) and set a new filename.
        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        assert!(app.saving().expect("saving").on_directory());
        let dir_len = app.saving().expect("saving").directory().chars().count();
        for _ in 0..dir_len {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        clear_save_name(&mut app);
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

    #[test]
    fn path_separators_typed_or_pasted_into_file_name_move_the_directory_instead_of_dropping() {
        let at = scratch("save-slash");
        let exports = at.join("exports");
        std::fs::create_dir(&exports).expect("exports dir");

        let mut app = saving_at(&at, "Film");
        app.act(Action::Save);
        clear_save_name(&mut app);
        typed_save(&mut app, "exports/job");

        let field = app.saving().expect("still open");
        assert_eq!(field.directory(), crate::paths::with_separator(&exports));
        assert_eq!(field.name(), "job");
        assert!(field.directory_error().is_none());

        let req = app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            req,
            Some(Request::SaveConfig {
                path: exports.join("job.mtxcfg").to_string_lossy().into_owned(),
            })
        );

        // Nonexistent relative directory reports an error instead of silently concatenating.
        app.act(Action::Save);
        clear_save_name(&mut app);
        typed_save(&mut app, "missing/job");
        let field = app.saving().expect("still open");
        assert!(field.directory().ends_with("missing/"));
        assert_eq!(field.name(), "job");
        assert_eq!(field.directory_error(), Some("directory does not exist"));
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);

        // Pasting an absolute file path splits cleanly across both fields even when name is non-empty.
        app.act(Action::Save);
        assert!(app.paste_in_saving(&format!("{}/pasted.mtxcfg\n", exports.display())));
        let field = app.saving().expect("still open");
        assert_eq!(field.directory(), crate::paths::with_separator(&exports));
        assert_eq!(field.name(), "pasted.mtxcfg");

        // Pasting an existing directory path updates `directory` and preserves `file name`.
        assert!(app.paste_in_saving(&format!("{}\n", at.display())));
        let field = app.saving().expect("still open");
        assert_eq!(field.directory(), crate::paths::with_separator(&at));
        assert_eq!(field.name(), "pasted.mtxcfg");

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn directory_field_enter_normalizes_and_focuses_file_name_without_committing() {
        let at = scratch("save-dir-enter");
        let exports = at.join("exports");
        std::fs::create_dir(&exports).expect("exports dir");

        let mut app = saving_at(&at, "Film");
        app.act(Action::Save);
        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        assert!(app.saving().unwrap().on_directory());
        assert_eq!(saving_label(SavingAction::Activate, app.saving().unwrap()), Some("open dir"));

        // Edit directory without a trailing slash; Enter normalizes it and moves to `file name` (does not save).
        typed_save(&mut app, "exports");
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        let field = app.saving().expect("dialog stayed open");
        assert!(field.on_name());
        assert_eq!(field.directory(), crate::paths::with_separator(&exports));
        assert_eq!(field.name(), "Film.mtxcfg");

        // Invalid directory keeps focus in `directory` with an error.
        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        typed_save(&mut app, "nope");
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        let field = app.saving().expect("dialog stayed open");
        assert!(field.on_directory());
        assert_eq!(field.directory_error(), Some("directory does not exist"));

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn esc_keeps_browsing_local_and_save_and_extract_remember_their_own_paths() {
        let at = scratch("save-local-browse");
        let exports = at.join("exports");
        let subs = at.join("subs");
        let other_dir = at.join("other");
        std::fs::create_dir(&exports).expect("exports");
        std::fs::create_dir(&subs).expect("subs");
        std::fs::create_dir(&other_dir).expect("other");
        let film_a = at.join("FilmA.mkv");
        let film_b = other_dir.join("FilmB.mkv");
        std::fs::write(&film_a, "a").expect("film a");
        std::fs::write(&film_b, "b").expect("film b");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [
                    {"id": "f0", "fileName": film_a, "container": "Matroska"},
                    {"id": "f1", "fileName": film_b, "container": "Matroska"}
                ],
                "tracks": [
                    {"id": "t0", "type": "subtitles", "file": "f0", "trackId": 0, "codec": "SubRip/SRT", "language": "en", "copy": true, "extractableExtension": "srt"},
                    {"id": "t1", "type": "subtitles", "file": "f1", "trackId": 0, "codec": "SubRip/SRT", "language": "fr", "copy": true, "extractableExtension": "srt"}
                ],
                "global": {"destination": at.join("FilmA (1).mkv")}
            }))
            .expect("state"),
            Some(crate::paths::with_separator(&at)),
        );

        // Enter `exports/` inside Extract, then cancel with Esc -> Save must still start in `at/`.
        app.act(Action::Extract);
        let exports_row = app
            .saving()
            .unwrap()
            .matches()
            .iter()
            .position(|e| e.name == "exports")
            .expect("exports listed")
            + 1;
        app.click_in_saving(exports_row);
        assert_eq!(app.saving().unwrap().directory(), crate::paths::with_separator(&exports));
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        app.act(Action::Save);
        assert_eq!(
            app.saving().unwrap().directory(),
            crate::paths::with_separator(&at),
            "Esc in Extract leaked its directory into Save"
        );
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        // Remembering a project path makes Save suggest that folder and filename.
        let project = exports.join("my_job.mtxcfg");
        app.remember_project_path(project.to_string_lossy().into_owned());
        app.act(Action::Save);
        assert_eq!(app.saving().unwrap().directory(), crate::paths::with_separator(&exports));
        assert_eq!(app.saving().unwrap().name(), "my_job.mtxcfg");
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        // Remembering an extract folder for FilmA applies to FilmA only, leaving FilmB beside FilmB
        // and leaving Save at `exports/my_job.mtxcfg`.
        app.remember_extracted_in(
            film_a.to_string_lossy().into_owned(),
            &subs.join("FilmA.en.srt").to_string_lossy(),
        );
        app.act(Action::Extract);
        assert_eq!(app.saving().unwrap().directory(), crate::paths::with_separator(&subs));
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        app.act(Action::MoveCursor(crate::app::Direction::Down));
        app.act(Action::Extract);
        assert_eq!(app.saving().unwrap().directory(), crate::paths::with_separator(&other_dir));
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        app.act(Action::Save);
        assert_eq!(app.saving().unwrap().directory(), crate::paths::with_separator(&exports));
        assert_eq!(app.saving().unwrap().name(), "my_job.mtxcfg");

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn directories_past_200_are_reachable_without_truncation() {
        let at = scratch("save-over-200");
        for i in 1..=205 {
            std::fs::create_dir(at.join(format!("a{i:03}"))).expect("numbered dir");
        }

        let mut app = saving_at(&at, "Film");
        app.act(Action::Save);
        assert_eq!(app.saving().unwrap().matches().len(), 205);

        // Jump into the list and press End -> reaches `a205/`.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
        let field = app.saving().unwrap();
        let last_entry = &field.matches()[field.list_at() - 1];
        assert_eq!(last_entry.name, "a205");

        // Pressing Enter enters `a205/`.
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.saving().unwrap().directory().ends_with("a205/"));

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn subtitle_extract_lists_only_matching_extension_shows_format_and_warns_on_mismatch() {
        let at = scratch("extract-sub-format");
        let movie = at.join("Film.mkv");
        std::fs::write(&movie, "mkv").expect("source");
        std::fs::write(at.join("Film.de.srt"), "srt").expect("matching srt");
        std::fs::write(at.join("other.ass"), "ass").expect("mismatched ass");
        std::fs::create_dir(at.join("subs")).expect("subs dir");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": movie, "container": "Matroska"}],
                "tracks": [{
                    "id": "t0",
                    "type": "subtitles",
                    "file": "f0",
                    "trackId": 0,
                    "codec": "SubRip/SRT",
                    "language": "en",
                    "copy": true,
                    "extractableExtension": "srt"
                }],
                "global": {"destination": at.join("Film (1).mkv")}
            }))
            .expect("state"),
            None,
        );
        app.act(Action::Extract);

        let field = app.saving().expect("extract dialog");
        let names: Vec<&str> = field.matches().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["subs", "Film.de.srt"]);
        assert!(field.warning().is_none());

        // Render title shows actual subtitle format `(SRT)` and no stale `first 200` hint.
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
        let rendered: String = (0..24)
            .map(|y| (0..80).map(|x| terminal.backend().buffer()[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains(" extract subtitle (SRT) "), "{rendered}");

        // Typing a mismatched subtitle extension warns live without blocking.
        clear_save_name(&mut app);
        typed_save(&mut app, "other.ass");
        let field = app.saving().expect("still open");
        assert!(field.can_save());
        assert_eq!(
            field.warning().as_deref(),
            Some("writes SRT as-is — .ass will not convert it")
        );

        // Picking matching file row `Film.de.srt` fills `file name` and leaves both Extract actions usable.
        let srt_row = field
            .matches()
            .iter()
            .position(|e| e.name == "Film.de.srt")
            .expect("Film.de.srt")
            + 1;
        assert_eq!(app.click_in_saving(srt_row), None);
        let field = app.saving().expect("still open after picking file");
        assert!(field.on_name());
        assert_eq!(field.name(), "Film.de.srt");
        assert!(field.warning().is_none());

        // Clicking `[ Extract & add ]` acts on `Film.de.srt` (and confirms overwrite since it exists).
        let add_btn = field.extract_and_add_at().expect("Extract & add button");
        assert_eq!(app.click_in_saving(add_btn), None);
        assert!(app.mode().confirming().is_some());
        assert_eq!(
            app.key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE),
            Some(Request::Extract {
                track: "t0".to_owned(),
                path: at.join("Film.de.srt").to_string_lossy().into_owned(),
                overwrite: true,
                after: AfterExtract::AddUnselected,
            })
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn save_dialog_supports_new_directory_and_all_focus_footers_fit_70_cells() {
        const ROOM: usize = 70;
        let at = scratch("save-new-dir-footers");
        std::fs::create_dir(at.join("sub")).expect("sub");
        std::fs::write(at.join("prev.mtxcfg"), "{}").expect("prev");
        std::fs::write(at.join("Film.de.srt"), "srt").expect("srt");
        let movie = at.join("Film.mkv");
        std::fs::write(&movie, "mkv").expect("mkv");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": movie, "container": "Matroska"}],
                "tracks": [
                    {"id": "t0", "type": "subtitles", "file": "f0", "trackId": 0, "codec": "SubRip/SRT", "language": "en", "copy": true, "extractableExtension": "srt"},
                    {"id": "t1", "type": "chapters", "file": "f0", "entries": 2, "overridden": true, "replacement": "/tmp/edited.txt", "copy": true}
                ],
                "global": {"destination": at.join("Film.mkv")}
            }))
            .expect("state"),
            Some(crate::paths::with_separator(&at)),
        );

        // Save supports Ctrl+N new directory.
        app.act(Action::Save);
        assert!(app.saving().unwrap().new_directory_at().is_some());
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        typed_save(&mut app, "configs");
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(at.join("configs").is_dir());
        assert!(app.saving().unwrap().directory().ends_with("configs/"));
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        // Sweep every focus spot across Save, Destination, Extract subtitle, and Extract overridden chapters.
        let check_all_spots = |app: &mut App, label: &str| {
            let field = app.saving().expect(label);
            let mut spots = vec![Spot::Directory, Spot::Name];
            for r in 0..field.list_rows() {
                spots.push(Spot::Row(r));
            }
            for b in 0..field.actions() {
                spots.push(Spot::Button(b));
            }
            for spot in spots {
                let mut probe = field.clone();
                probe.spot = spot;
                let row = format!(" {}", saving_keys_row(&probe));
                let width = crate::ui::display_width(&row);
                assert!(
                    width <= ROOM,
                    "{label} at {spot:?} exceeded {ROOM} cells ({width}): {row:?}"
                );
            }
        };

        for (action, name) in [
            (Action::Save, "save"),
            (Action::EditDestination, "destination"),
            (Action::Extract, "extract-sub"),
        ] {
            app.act(action);
            check_all_spots(&mut app, name);
            app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        }

        app.act(Action::MoveCursor(crate::app::Direction::Down));
        app.act(Action::Extract);
        check_all_spots(&mut app, "extract-overridden-chapters");
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn file_dialogs_preserve_exact_filenames_with_leading_or_trailing_spaces() {
        let at = scratch("leading-space-save");
        let spaced_cfg = at.join(" job.mtxcfg");
        let plain_cfg = at.join("job.mtxcfg");
        std::fs::write(&spaced_cfg, "{\"spaced\":true}").expect("spaced cfg");
        std::fs::write(&plain_cfg, "{\"plain\":true}").expect("plain cfg");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": at.join("Film.mkv"), "container": "Matroska"}],
                "tracks": [],
                "global": {"destination": at.join("Film.mkv")}
            }))
            .expect("state"),
            Some(crate::paths::with_separator(&at)),
        );

        // 1. Remembered project `" job.mtxcfg"` keeps its leading space and prompts for that exact file.
        app.remember_project_path(spaced_cfg.to_string_lossy().into_owned());
        app.act(Action::Save);
        assert_eq!(app.saving().unwrap().name(), " job.mtxcfg");
        assert!(app.saving().unwrap().can_save());

        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        let question = app
            .mode()
            .confirming()
            .expect("overwrite confirm")
            .question()
            .to_owned();
        assert_eq!(question, " job.mtxcfg already exists — replace it?");
        let req = app
            .key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE)
            .expect("save request");
        assert_eq!(
            req,
            Request::SaveConfig {
                path: crate::paths::absolutize(&spaced_cfg.to_string_lossy()),
            }
        );

        // 2. Selecting `" job.mtxcfg"` from the file list preserves its exact name when both spellings exist.
        app.project_path = None;
        app.act(Action::Save);
        let row_idx = app
            .saving()
            .unwrap()
            .matches()
            .iter()
            .position(|entry| entry.name == " job.mtxcfg")
            .expect("spaced entry listed");
        let list_target = usize::from(app.saving().unwrap().has_parent()) + row_idx;
        assert!(app.point_in_saving(list_target));
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert_eq!(app.saving().unwrap().name(), " job.mtxcfg");
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        let selected_question = app
            .mode()
            .confirming()
            .expect("selected overwrite confirm")
            .question()
            .to_owned();
        assert_eq!(selected_question, " job.mtxcfg already exists — replace it?");
        let selected_req = app
            .key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE)
            .expect("selected save request");
        assert_eq!(
            selected_req,
            Request::SaveConfig {
                path: crate::paths::absolutize(&spaced_cfg.to_string_lossy()),
            }
        );

        // 3. Destination warning checks the exact spaced filename, and whitespace-only names are refused.
        let clear_name = |app: &mut App| {
            app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
            while !app.saving().unwrap().name().is_empty() {
                app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
            }
        };
        let spaced_mkv = at.join(" movie.mkv");
        std::fs::write(&spaced_mkv, "mkv").expect("spaced mkv");
        app.act(Action::EditDestination);
        clear_name(&mut app);
        typed_save(&mut app, " movie.mkv");
        assert_eq!(app.saving().unwrap().name(), " movie.mkv");
        assert_eq!(
            app.saving().unwrap().warning().as_deref(),
            Some(" movie.mkv exists — mux will ask before overwriting")
        );
        clear_name(&mut app);
        typed_save(&mut app, "movie.mkv");
        assert_eq!(app.saving().unwrap().warning(), None);
        clear_name(&mut app);
        typed_save(&mut app, "   ");
        assert!(!app.saving().unwrap().can_save());

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn filename_edits_reuse_cached_listing_unless_dot_visibility_or_folder_changes_and_keep_live_overwrite_checks() {
        let at = scratch("reuse-listing");
        std::fs::write(at.join("existing.mkv"), "mkv").expect("existing mkv");
        std::fs::write(at.join(".hidden.mkv"), "hidden").expect("hidden mkv");
        std::fs::write(at.join(".hidden.mtxcfg"), "{}").expect("hidden cfg");

        let mut app = App::starting_from(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": at.join("Film.mkv"), "container": "Matroska"}],
                "tracks": [],
                "global": {"destination": at.join("Film.mkv")}
            }))
            .expect("state"),
            Some(crate::paths::with_separator(&at)),
        );

        app.act(Action::EditDestination);
        assert!(app.saving().unwrap().matches().iter().all(|e| e.name != ".hidden.mkv"));

        // Add a new file on disk after opening the dialog, then type an ordinary character.
        std::fs::write(at.join("added_later.mkv"), "late").expect("late mkv");
        std::fs::write(at.join("Film_x.mkv"), "late").expect("late overwrite target");
        // Move caret before `.mkv` (caret is at stem `"Film"`).
        app.key_in_saving(KeyCode::Char('_'), KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(
            app.saving().unwrap().matches().iter().all(|e| e.name != "added_later.mkv"),
            "ordinary filename edits must reuse the cached listing instead of rescanning"
        );
        // Live Destination overwrite warning still sees `Film_x.mkv` added after opening.
        assert_eq!(
            app.saving().unwrap().warning().as_deref(),
            Some("Film_x.mkv exists — mux will ask before overwriting")
        );

        // Save dialog live overwrite confirmation also detects files created after opening.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        assert!(app.saving().unwrap().matches().iter().all(|e| e.name != ".hidden.mtxcfg"));
        std::fs::write(at.join("Film_z.mtxcfg"), "{}").expect("late cfg");
        app.key_in_saving(KeyCode::Char('_'), KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Char('z'), KeyModifiers::NONE);
        assert!(
            app.saving().unwrap().matches().iter().all(|e| e.name != "Film_z.mtxcfg"),
            "ordinary filename edits in Save must not rescan"
        );
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(
            app.mode()
                .confirming()
                .is_some_and(|c| c.question() == "Film_z.mtxcfg already exists — replace it?"),
            "live overwrite prompt must still trigger for files created after opening"
        );
        app.key_in_confirm(KeyCode::Char('n'), KeyModifiers::NONE);

        // Typing a leading `.` refreshes dotfile visibility; removing it hides dotfiles again.
        app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Char('.'), KeyModifiers::NONE);
        assert!(
            app.saving().unwrap().matches().iter().any(|e| e.name == ".hidden.mtxcfg"),
            "leading '.' must refresh dotfile visibility"
        );
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            app.saving().unwrap().matches().iter().all(|e| e.name != ".hidden.mtxcfg"),
            "removing leading '.' must hide dotfiles again"
        );

        // Deleting first char via Delete to reveal leading `.` refreshes too.
        app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Char('.'), KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(app.saving().unwrap().matches().iter().all(|e| e.name != ".hidden.mtxcfg"));
        app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Delete, KeyModifiers::NONE);
        assert!(app.saving().unwrap().matches().iter().any(|e| e.name == ".hidden.mtxcfg"));

        // Creating a new folder refreshes into the new folder.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        typed_save(&mut app, "new_sub");
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.saving().unwrap().directory().ends_with("new_sub/"));
        assert!(app.saving().unwrap().matches().is_empty());

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn save_action_is_unavailable_while_muxing_or_extracting_and_available_when_idle() {
        let mut mux_app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0", "codec": "AAC", "copy": true}],
                "muxing": true
            }))
            .expect("muxing state"),
        );
        assert_eq!(mux_app.activity(), crate::app::Activity::Muxing);
        assert!(!mux_app.is_available(Action::Save));
        assert_eq!(mux_app.act(Action::Save), None);

        let mut ext_app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska"}],
                "tracks": [{"id": "t0", "type": "subtitles", "file": "f0", "codec": "SubRip/SRT", "copy": true}],
                "extracting": true
            }))
            .expect("extracting state"),
        );
        assert_eq!(ext_app.activity(), crate::app::Activity::Extracting);
        assert!(!ext_app.is_available(Action::Save));
        assert_eq!(ext_app.act(Action::Save), None);

        let mut idle_app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0", "codec": "AAC", "copy": true}],
            }))
            .expect("idle state"),
        );
        assert_eq!(idle_app.activity(), crate::app::Activity::Idle);
        assert!(idle_app.is_available(Action::Save));
        assert_eq!(idle_app.act(Action::Save), None);
        assert!(idle_app.saving().is_some());
    }

    #[test]
    fn non_matroska_ssa_accepts_both_ass_and_ssa_without_mismatch_warning() {
        let mut avi_app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/tmp/a.avi", "container": "AVI"}],
                "tracks": [{"id": "t0", "type": "subtitles", "file": "f0", "trackId": 0, "codec": "SubStationAlpha", "language": "en", "copy": true, "extractableExtension": "ass", "properties": {}}]
            }))
            .expect("avi state"),
        );
        assert_eq!(avi_app.act(Action::Extract), None);
        avi_app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
        for _ in 0..3 {
            avi_app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        for ch in "ssa".chars() {
            avi_app.key_in_saving(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert!(avi_app.saving().unwrap().name().ends_with(".ssa"));
        assert_eq!(avi_app.saving().unwrap().warning(), None);

        let mut mkv_app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f1", "fileName": "/tmp/b.mkv", "container": "Matroska"}],
                "tracks": [{"id": "t1", "type": "subtitles", "file": "f1", "trackId": 0, "codec": "SubStationAlpha", "language": "en", "copy": true, "extractableExtension": "ass", "properties": {"codec_id": "S_TEXT/ASS"}}]
            }))
            .expect("mkv state"),
        );
        assert_eq!(mkv_app.act(Action::Extract), None);
        mkv_app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
        for _ in 0..3 {
            mkv_app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        for ch in "ssa".chars() {
            mkv_app.key_in_saving(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert!(mkv_app.saving().unwrap().name().ends_with(".ssa"));
        assert!(
            mkv_app
                .saving()
                .unwrap()
                .warning()
                .is_some_and(|w| w.contains(".ssa will not convert"))
        );
    }
}
