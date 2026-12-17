use crate::command::Request;

use super::dialogs::Confirm;
use super::surface::{SurfaceBinding, find_surface_action, surface_ctrl, surface_key, surface_keys_row, surface_plain};
use super::text::TextField;
use super::{App, Mode};

/// Whether the Open browser adds files beside existing ones or appends onto a target file.
#[derive(Debug, Clone, PartialEq)]
pub enum Opens {
    Beside,
    Attachments,
    After(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRole {
    Parent,
    Directory,
    Project,
    Media,
    Attachment,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct MarkedFile {
    pub(super) path: String,
    pub(super) attachment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttachmentSupport {
    Combined,
    StandaloneOnly,
    BlockedWebm,
    Unavailable,
}

/// State of the Open / Append file browser dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub(super) query: TextField,
    pub(super) matches: Vec<crate::paths::Entry>,
    pub(super) truncated: bool,
    pub(super) at: usize,
    /// Whether `at` names an active list row rather than a typed path with no completion.
    pub(super) row_chosen: bool,
    pub(super) what: Opens,
    pub(super) files: OpeningFiles,
    pub(super) attachment_support: AttachmentSupport,
    /// Marked absolute file paths in selection order.
    pub(super) marked: Vec<MarkedFile>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum OpeningFiles {
    Media(std::collections::HashSet<String>),
    CoverImages,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpeningTarget {
    TypedPath,
    Parent,
    Directory,
    File,
}

pub enum ImagePickerOutcome {
    Continue,
    Selected(std::path::PathBuf),
    Cancel,
}

impl Opening {
    pub(super) fn new(
        query: String,
        what: Opens,
        files: OpeningFiles,
        attachment_support: AttachmentSupport,
    ) -> Self {
        let mut field = Self {
            query: TextField::with_value(query),
            matches: Vec::new(),
            truncated: false,
            at: 0,
            row_chosen: false,
            what,
            files,
            attachment_support,
            marked: Vec::new(),
            error: None,
        };
        field.relist();
        field
    }

    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn cover_images() -> Self {
        Self::cover_images_in(crate::paths::current_directory())
    }

    pub fn cover_images_in(directory: String) -> Self {
        Self::new(
            directory,
            Opens::Beside,
            OpeningFiles::CoverImages,
            AttachmentSupport::Unavailable,
        )
    }

    pub fn query(&self) -> &str {
        self.query.as_str()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn role(&self, entry: &crate::paths::Entry) -> EntryRole {
        if entry.directory {
            return if entry.name == ".." {
                EntryRole::Parent
            } else {
                EntryRole::Directory
            };
        }

        if matches!(self.what, Opens::Attachments) {
            return EntryRole::Attachment;
        }
        if matches!(self.files, OpeningFiles::CoverImages) {
            return EntryRole::Media;
        }
        if crate::paths::is_configuration(&entry.name) {
            return EntryRole::Project;
        }
        if entry.media {
            return EntryRole::Media;
        }
        if matches!(self.what, Opens::Beside)
            && matches!(
                self.attachment_support,
                AttachmentSupport::Combined | AttachmentSupport::StandaloneOnly
            )
            && crate::paths::is_attachable(&entry.name)
        {
            return EntryRole::Attachment;
        }

        EntryRole::Other
    }

    pub fn can_mark(&self, entry: &crate::paths::Entry) -> bool {
        matches!(self.role(entry), EntryRole::Media | EntryRole::Attachment)
    }

    pub fn marked(&self) -> usize {
        self.marked.len()
    }

    pub fn marked_media(&self) -> usize {
        self.marked.iter().filter(|item| !item.attachment).count()
    }

    pub fn marked_attachments(&self) -> usize {
        self.marked.iter().filter(|item| item.attachment).count()
    }

    fn marked_entry(&self, entry: &crate::paths::Entry) -> Option<&MarkedFile> {
        let path = self.absolute(entry)?;
        self.marked.iter().find(|marked| marked.path == path)
    }

    pub fn is_marked(&self, entry: &crate::paths::Entry) -> bool {
        self.marked_entry(entry).is_some()
    }

    pub fn is_marked_attachment(&self, entry: &crate::paths::Entry) -> bool {
        self.marked_entry(entry).is_some_and(|item| item.attachment)
    }

    /// 1-based position of `entry` among marked media files (never for attachments).
    pub fn media_mark_of(&self, entry: &crate::paths::Entry) -> Option<usize> {
        let path = self.absolute(entry)?;

        self.marked
            .iter()
            .filter(|item| !item.attachment)
            .position(|marked| marked.path == path)
            .map(|at| at + 1)
    }

    pub fn blocked_attachment(&self, entry: &crate::paths::Entry) -> bool {
        !entry.directory
            && matches!(self.what, Opens::Beside)
            && self.attachment_support == AttachmentSupport::BlockedWebm
            && !crate::paths::is_configuration(&entry.name)
            && !entry.media
            && crate::paths::is_attachable(&entry.name)
    }

    pub(super) fn absolute(&self, entry: &crate::paths::Entry) -> Option<String> {
        (!entry.directory)
            .then(|| crate::paths::absolutize(&crate::paths::taken(self.query.as_str(), entry)))
    }

    pub fn matches(&self) -> &[crate::paths::Entry] {
        &self.matches
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn what(&self) -> &Opens {
        &self.what
    }

    pub fn label(&self) -> &'static str {
        match self.what {
            Opens::Beside => "open",
            Opens::Attachments => "add attachments",
            Opens::After(_) => "append to",
        }
    }

    pub fn dims(&self, entry: &crate::paths::Entry) -> bool {
        matches!(self.role(entry), EntryRole::Other)
            || (matches!(self.role(entry), EntryRole::Attachment)
                && matches!(self.what, Opens::Beside)
                && !self.is_marked(entry))
    }

    pub fn attachable_dim(&self, entry: &crate::paths::Entry) -> bool {
        matches!(self.role(entry), EntryRole::Attachment)
            && matches!(self.what, Opens::Beside)
            && !self.is_marked(entry)
    }

    pub fn chosen(&self) -> Option<&crate::paths::Entry> {
        match self.row_chosen {
            true => self.matches.get(self.at),
            false => None,
        }
    }

    pub fn is_chosen(&self, at: usize) -> bool {
        self.row_chosen && self.at == at
    }

    pub(super) fn target(&self) -> OpeningTarget {
        match self.chosen() {
            None => OpeningTarget::TypedPath,
            Some(entry) if entry.directory && entry.name == ".." => OpeningTarget::Parent,
            Some(entry) if entry.directory => OpeningTarget::Directory,
            Some(_) => OpeningTarget::File,
        }
    }

    /// Appends a character to the query, restarting at a path separator or `~` when typed after a directory slash.
    fn accept(&mut self, character: char) {
        let restarting =
            self.query.as_str().ends_with(std::path::is_separator) || self.query.is_empty();

        match (character, restarting) {
            (sep, true) if std::path::is_separator(sep) => self.query.set(sep.to_string()),
            ('~', true) => self.query.set("~"),
            _ => self.query.insert(character),
        }

        self.relist();
    }

    /// Inserts a pasted line into the query, replacing it when pasting an absolute or `~` path.
    pub(crate) fn paste(&mut self, raw: &str) {
        let text = super::text::sanitize_pasted_line(raw);
        if text.is_empty() {
            return;
        }
        let replaces = text == "~"
            || text
                .strip_prefix('~')
                .is_some_and(|rest| rest.starts_with(std::path::is_separator))
            || std::path::Path::new(&text).is_absolute()
            || text.starts_with(std::path::is_separator);
        if replaces {
            self.query.set(text);
        } else {
            self.query.insert_str(&text);
        }
        self.relist();
    }

    fn backspace(&mut self) {
        self.query.backspace();
        self.relist();
    }

    fn relist(&mut self) {
        self.error = None;
        let query = self.query.as_str();
        self.matches = match &self.files {
            OpeningFiles::Media(media) => crate::paths::matching(query, 201, media),
            OpeningFiles::CoverImages => {
                crate::paths::matching_where(query, 201, &std::collections::HashSet::new(), |entry| {
                    entry.directory
                        || std::path::Path::new(&entry.name)
                            .extension()
                            .and_then(std::ffi::OsStr::to_str)
                            .is_some_and(|suffix| {
                                ["jpg", "jpeg", "png"]
                                    .iter()
                                    .any(|image| suffix.eq_ignore_ascii_case(image))
                            })
                })
            }
        };
        self.truncated = self.matches.len() > 200;
        self.matches.truncate(200);
        let has_parent = crate::paths::parent_directory(query).is_some();
        if has_parent {
            self.matches.insert(
                0,
                crate::paths::Entry {
                    name: "..".to_owned(),
                    directory: true,
                    media: false,
                },
            );
        }

        let browsing = query.is_empty() || query.ends_with(std::path::is_separator);
        let first_match = usize::from(has_parent);
        if browsing && !self.matches.is_empty() {
            self.at = 0;
            self.row_chosen = true;
        } else if first_match < self.matches.len() {
            self.at = first_match;
            self.row_chosen = true;
        } else {
            self.at = 0;
            self.row_chosen = false;
        }
    }

    pub(crate) fn step(&mut self, down: bool) {
        self.error = None;
        if self.matches.is_empty() {
            return;
        }

        if !self.row_chosen {
            self.at = if down { 0 } else { self.matches.len() - 1 };
            self.row_chosen = true;
            return;
        }

        self.at = match down {
            true => (self.at + 1).min(self.matches.len() - 1),
            false => self.at.saturating_sub(1),
        };
    }

    fn jump(&mut self, end: bool) {
        self.error = None;
        if self.matches.is_empty() {
            return;
        }
        self.at = if end { self.matches.len() - 1 } else { 0 };
        self.row_chosen = true;
    }

    fn page(&mut self, down: bool) {
        self.error = None;
        if self.matches.is_empty() {
            return;
        }
        if !self.row_chosen {
            self.at = if down { 0 } else { self.matches.len() - 1 };
            self.row_chosen = true;
            return;
        }
        const PAGE: usize = 10;
        self.at = match down {
            true => (self.at + PAGE).min(self.matches.len() - 1),
            false => self.at.saturating_sub(PAGE),
        };
        self.row_chosen = true;
    }

    pub(crate) fn point(&mut self, entry: usize) -> bool {
        self.error = None;
        if self.matches.is_empty() {
            return false;
        }
        self.at = entry.min(self.matches.len() - 1);
        self.row_chosen = true;
        true
    }

    fn select_directory(&mut self, name: &str) -> bool {
        let Some(at) = self
            .matches
            .iter()
            .position(|entry| entry.directory && entry.name == name)
        else {
            return false;
        };
        self.at = at;
        self.row_chosen = true;
        true
    }

    fn navigate(&mut self, action: OpeningAction) {
        match action {
            OpeningAction::Step(down) => self.step(down),
            OpeningAction::Jump(end) => self.jump(end),
            OpeningAction::Page(down) => self.page(down),
            OpeningAction::Backspace => self.backspace(),
            OpeningAction::Complete => self.complete(),
            OpeningAction::Upwards => self.upwards(),
            OpeningAction::Commit | OpeningAction::Mark | OpeningAction::Leave => {}
        }
    }

    fn upwards(&mut self) {
        let current = self.query.as_str();
        if current.is_empty()
            || current.ends_with(std::path::is_separator)
            || current == ".."
            || current.ends_with("/..")
            || current.ends_with("\\..")
            || current == "~"
        {
            self.parent();
            return;
        }
        let Some(cut) = current.rfind(std::path::is_separator) else {
            self.parent();
            return;
        };
        let above = &current[..=cut];
        if above == current {
            self.parent();
            return;
        }
        self.query.set(above.to_owned());
        self.relist();
    }

    fn parent(&mut self) {
        if let Some((parent, left)) = crate::paths::parent_directory(self.query.as_str()) {
            self.query.set(parent);
            self.relist();
            self.select_directory(&left);
        }
    }

    fn complete(&mut self) {
        if self.target() == OpeningTarget::Parent {
            self.parent();
        } else if let Some(entry) = self.chosen() {
            let taken = crate::paths::taken(self.query.as_str(), entry);
            self.query.set(taken);
            self.relist();
        }
    }

    fn walk_if_directory(&mut self) -> bool {
        match self.target() {
            OpeningTarget::Parent | OpeningTarget::Directory => {
                self.complete();
                true
            }
            OpeningTarget::File | OpeningTarget::TypedPath => false,
        }
    }

    fn chosen_path(&self) -> String {
        let path = match self.chosen() {
            Some(entry) => crate::paths::taken(self.query.as_str(), entry),
            None => crate::paths::expand(self.query.as_str()),
        };
        if path.is_empty() {
            path
        } else {
            crate::paths::absolutize(&path)
        }
    }

    pub fn key_in_image_picker(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> ImagePickerOutcome {
        use crossterm::event::{KeyCode, KeyModifiers};
        let action = find_surface_action(OPENING_KEYS, key, modifiers, |action| {
            action != OpeningAction::Mark
        });
        match action {
            Some(OpeningAction::Leave) => return ImagePickerOutcome::Cancel,
            Some(OpeningAction::Commit) => {
                if !self.walk_if_directory() {
                    let path = self.chosen_path();
                    if !path.is_empty() {
                        return ImagePickerOutcome::Selected(path.into());
                    }
                }
            }
            Some(action) => self.navigate(action),
            None => {
                if let KeyCode::Char(character) = key
                    && !modifiers.intersects(
                        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                    )
                {
                    self.accept(character);
                }
            }
        }
        ImagePickerOutcome::Continue
    }
}

/// Actions inside the Open / Append file browser dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpeningAction {
    Leave,
    Commit,
    Mark,
    Complete,
    Step(bool),
    Jump(bool),
    Page(bool),
    Upwards,
    Backspace,
}

pub(super) const OPENING_KEYS: &[SurfaceBinding<OpeningAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Enter,
        OpeningAction::Commit,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Char(' '),
        OpeningAction::Mark,
        Some("space"),
    ),
    surface_ctrl('u', OpeningAction::Upwards, Some("ctrl+u")),
    surface_ctrl('w', OpeningAction::Upwards, None),
    surface_key(
        crossterm::event::KeyCode::Backspace,
        crossterm::event::KeyModifiers::ALT,
        OpeningAction::Upwards,
    ),
    surface_plain(
        crossterm::event::KeyCode::Tab,
        OpeningAction::Complete,
        Some("tab"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        OpeningAction::Leave,
        Some("esc"),
    ),
    surface_plain(crossterm::event::KeyCode::Up, OpeningAction::Step(false), None),
    surface_plain(crossterm::event::KeyCode::Down, OpeningAction::Step(true), None),
    surface_plain(crossterm::event::KeyCode::Home, OpeningAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, OpeningAction::Jump(true), None),
    surface_plain(crossterm::event::KeyCode::PageUp, OpeningAction::Page(false), None),
    surface_plain(crossterm::event::KeyCode::PageDown, OpeningAction::Page(true), None),
    surface_plain(
        crossterm::event::KeyCode::Backspace,
        OpeningAction::Backspace,
        None,
    ),
];

pub(super) fn opening_label(action: OpeningAction, field: &Opening) -> Option<&'static str> {
    let marked = field.marked();
    let media = field.marked_media();
    let attachments = field.marked_attachments();
    let cover_images = matches!(field.files, OpeningFiles::CoverImages);
    let chosen_role = field.chosen().map(|entry| field.role(entry));

    Some(match action {
        OpeningAction::Commit if cover_images => "choose image",
        OpeningAction::Commit if marked > 0 => match (field.what(), media, attachments) {
            (Opens::Attachments, _, _) => "attach",
            (Opens::Beside, 0, _) => "attach",
            (Opens::Beside, _, 0) if media == 1 => "open it",
            (Opens::Beside, _, 0) => "open them",
            (Opens::Beside, _, _) => "open & attach",
            (Opens::After(_), 1, _) => "append it",
            (Opens::After(_), _, _) => "append them",
        },
        OpeningAction::Commit => match chosen_role {
            None => "open what is typed",
            Some(EntryRole::Parent) => "go up",
            Some(EntryRole::Directory) => "open dir",
            Some(EntryRole::Project) => "load project",
            Some(EntryRole::Attachment) => "attach",
            Some(EntryRole::Media) => match field.what() {
                Opens::After(_) => "append",
                _ => "open",
            },
            Some(EntryRole::Other) => return None,
        },

        OpeningAction::Leave if marked > 0 => "clear",
        OpeningAction::Leave => "cancel",

        OpeningAction::Mark if cover_images => return None,
        OpeningAction::Mark
            if field
                .chosen()
                .is_some_and(|entry| field.is_marked(entry)) =>
        {
            "unmark"
        }
        OpeningAction::Mark if field.chosen().is_some_and(|entry| field.can_mark(entry)) => "mark",
        OpeningAction::Mark => return None,

        OpeningAction::Complete if marked > 0 => match chosen_role {
            Some(EntryRole::Parent) => "go up",
            Some(EntryRole::Directory) => "open dir",
            _ => return None,
        },
        OpeningAction::Upwards if marked > 0 => return None,
        OpeningAction::Upwards if field.chosen().is_none() => return None,
        OpeningAction::Upwards => "up",
        OpeningAction::Complete if field.chosen().is_none() => return None,
        OpeningAction::Complete => "complete",

        OpeningAction::Step(_)
        | OpeningAction::Jump(_)
        | OpeningAction::Page(_)
        | OpeningAction::Backspace => return None,
    })
}

pub fn opening_keys_row(field: &Opening) -> String {
    let keys = surface_keys_row(OPENING_KEYS, |action| opening_label(action, field));
    let media = field.marked_media();
    let attachments = field.marked_attachments();
    let prefix = match (field.what(), media, attachments) {
        (_, 0, 0) => {
            return if field.chosen().is_some_and(|entry| field.blocked_attachment(entry)) {
                format!("WebM: no attachments  {keys}")
            } else {
                keys
            };
        }
        (Opens::Attachments, _, _) => format!("{} marked", field.marked()),
        (_, m, 0) => format!("{m} media"),
        (_, 0, 1) => "1 attach".to_owned(),
        (_, 0, a) => format!("{a} attach"),
        (_, m, a) => format!("{m} media · {a} attach"),
    };
    format!("{prefix}  {keys}")
}

impl App {
    pub(super) fn begin_opening(&mut self, what: Opens) {
        let query = self
            .opened_in
            .clone()
            .unwrap_or_else(crate::paths::current_directory);

        let attachment_support = match what {
            Opens::Attachments => AttachmentSupport::StandaloneOnly,
            Opens::After(_) => AttachmentSupport::Unavailable,
            Opens::Beside if self.state.global.is_webm_output() => AttachmentSupport::BlockedWebm,
            Opens::Beside if self.supports_add_files_attachments => AttachmentSupport::Combined,
            Opens::Beside if self.supports_cover_art => AttachmentSupport::StandaloneOnly,
            Opens::Beside => AttachmentSupport::Unavailable,
        };

        let media = if matches!(what, Opens::Attachments) {
            std::collections::HashSet::new()
        } else {
            self.media.clone()
        };
        self.mode = Mode::Opening(Opening::new(
            query,
            what,
            OpeningFiles::Media(media),
            attachment_support,
        ));
    }

    pub fn opening(&self) -> Option<&Opening> {
        self.mode.opening()
    }

    pub fn paste_in_opening(&mut self, text: &str) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };
        self.notice = None;
        field.paste(text);
        true
    }

    pub fn finish_opening(&mut self) {
        if matches!(self.mode, Mode::Opening(_)) {
            self.remember_opening();
            self.mode = Mode::Browsing;
        }
    }

    pub fn fail_opening(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Mode::Opening(field) = &mut self.mode {
            field.error = Some(message);
        } else {
            self.set_error(message);
        }
    }

    pub fn key_in_opening(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        use crossterm::event::{KeyCode, KeyModifiers};

        self.mode.opening()?;
        self.clear_message();

        let has_choice = self
            .mode
            .opening()
            .is_some_and(|field| field.chosen().is_some());
        let Some(action) = find_surface_action(OPENING_KEYS, key, modifiers, |action| {
            action != OpeningAction::Mark || has_choice
        }) else {
            if let KeyCode::Char(character) = key
                && !modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                )
                && let Mode::Opening(field) = &mut self.mode
            {
                field.accept(character);
            }
            return None;
        };

        match action {
            OpeningAction::Commit => return self.commit_opening(),
            OpeningAction::Mark => {
                self.mark_in_opening();
            }
            OpeningAction::Leave => {
                if self.unmark_all_in_opening() {
                    return None;
                }

                self.remember_opening();
                self.mode = Mode::Browsing;
            }
            action => {
                if let Mode::Opening(field) = &mut self.mode {
                    field.navigate(action);
                }
            }
        }

        None
    }

    fn mark_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };
        field.error = None;
        let Some(entry) = field.chosen().cloned() else {
            return false;
        };

        let role = field.role(&entry);
        let markable = matches!(role, EntryRole::Media | EntryRole::Attachment);
        if let Some(path) = field.absolute(&entry) {
            match field.marked.iter().position(|marked| marked.path == path) {
                Some(at) => {
                    field.marked.remove(at);
                }
                None if markable => field.marked.push(MarkedFile {
                    path,
                    attachment: role == EntryRole::Attachment,
                }),
                None => {}
            }
        }

        field.step(true);

        true
    }

    fn unmark_all_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };
        field.error = None;

        !std::mem::take(&mut field.marked).is_empty()
    }

    fn remember_opening(&mut self) {
        let Some(field) = self.mode.opening() else {
            return;
        };

        if let Some(dir) = field
            .query()
            .rfind(std::path::is_separator)
            .map(|cut| crate::paths::absolutize(&field.query()[..=cut]))
            .filter(|dir| std::path::Path::new(dir).is_dir())
        {
            self.opened_in = Some(dir);
        }
    }

    pub fn point_in_opening(&mut self, entry: usize) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };

        field.point(entry)
    }

    pub fn step_opening(&mut self, down: bool) -> bool {
        match &mut self.mode {
            Mode::Opening(field) => {
                field.step(down);
                true
            }
            _ => false,
        }
    }

    fn commit_opening(&mut self) -> Option<Request> {
        let has_open_project = self.facts.open();
        let (has_marked, chosen_role) = match &self.mode {
            Mode::Opening(field) => (
                !field.marked.is_empty(),
                field.chosen().map(|entry| field.role(entry)),
            ),
            _ => return None,
        };

        if !has_marked {
            let Mode::Opening(field) = &mut self.mode else {
                return None;
            };
            if field.walk_if_directory() {
                return None;
            }
            if matches!(chosen_role, Some(EntryRole::Other)) {
                if field.chosen().is_some_and(|entry| field.blocked_attachment(entry)) {
                    self.set_notice("WebM does not allow attachments".to_owned());
                }
                return None;
            }
            if field.chosen_path().is_empty() {
                return None;
            }
        }

        let Mode::Opening(field) = &mut self.mode else {
            return None;
        };

        if !field.marked.is_empty() {
            let mut media = Vec::new();
            let mut attachments = Vec::new();
            for item in &field.marked {
                if item.attachment {
                    attachments.push(item.path.clone());
                } else {
                    media.push(item.path.clone());
                }
            }

            return match field.what {
                Opens::Attachments => Some(Request::AddAttachments { paths: attachments }),
                Opens::After(ref target) => (!media.is_empty()).then_some(Request::AppendFiles {
                    paths: media,
                    target: target.clone(),
                }),
                Opens::Beside => match (media.is_empty(), attachments.is_empty()) {
                    (false, false) if field.attachment_support != AttachmentSupport::Combined => {
                        field.error = Some(
                            "this core cannot open media and attachments together — open media first, then attach with Ctrl+O".to_owned(),
                        );
                        None
                    }
                    (false, _) => Some(Request::AddFiles {
                        paths: media,
                        attachments,
                    }),
                    (true, false) if has_open_project => {
                        Some(Request::AddAttachments { paths: attachments })
                    }
                    (true, false) => {
                        field.error = Some("open a media file first to attach files".to_owned());
                        None
                    }
                    (true, true) => None,
                },
            };
        }

        let path = field.chosen_path();
        if path.is_empty() {
            return None;
        }

        if crate::paths::is_configuration(&path) && matches!(field.what, Opens::Beside) {
            if !has_open_project {
                return Some(Request::OpenConfig { path });
            }

            self.remember_opening();
            let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
            self.mode = Mode::Confirming(Confirm {
                question: format!("{name} replaces everything open — continue?"),
                then: Request::OpenConfig { path },
                chosen: None,
                on_cancel: None,
            });

            return None;
        }

        match field.what {
            Opens::Beside if matches!(chosen_role, Some(EntryRole::Attachment)) => {
                if has_open_project {
                    Some(Request::AddAttachments { paths: vec![path] })
                } else {
                    field.error = Some("open a media file first to attach files".to_owned());
                    None
                }
            }
            Opens::Beside => Some(Request::AddFiles {
                paths: vec![path],
                attachments: Vec::new(),
            }),
            Opens::Attachments => Some(Request::AddAttachments { paths: vec![path] }),
            Opens::After(ref target) => Some(Request::AppendFiles {
                paths: vec![path],
                target: target.clone(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::saving::{Saving, SavingPurpose, SavingTarget, Spot, DirectoryName};
    use super::super::{Action, Effect, Focus};
    use crossterm::event::{KeyCode, KeyModifiers};
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Nav {
        Up,
        Down,
        Point(usize),
        Sideways(bool),
        Cycle(bool),
    }

    fn nav() -> impl Strategy<Value = Nav> {
        prop_oneof![
            Just(Nav::Up),
            Just(Nav::Down),
            (0usize..40).prop_map(Nav::Point),
            any::<bool>().prop_map(Nav::Sideways),
            any::<bool>().prop_map(Nav::Cycle),
        ]
    }

    fn entries(count: usize) -> Vec<crate::paths::Entry> {
        (0..count)
            .map(|at| crate::paths::Entry {
                name: format!("entry-{at}"),
                directory: at % 2 == 0,
                media: at % 2 == 1,
            })
            .collect()
    }

    fn pure_opening(matches: Vec<crate::paths::Entry>) -> Opening {
        Opening {
            query: TextField::with_value("/synthetic/"),
            matches,
            truncated: false,
            at: 0,
            row_chosen: false,
            what: Opens::Beside,
            files: OpeningFiles::Media(std::collections::HashSet::new()),
            attachment_support: AttachmentSupport::Unavailable,
            marked: Vec::new(),
            error: None,
        }
    }

    fn pure_saving(matches: Vec<crate::paths::Entry>) -> Saving {
        let mut field = Saving {
            purpose: SavingPurpose::Configuration,
            dir_field: TextField::with_value("/synthetic/"),
            name_field: TextField::with_value_at_stem("job.mtxcfg"),
            matches,
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Name,
        };
        field.spot = Spot::Button(0);
        field
    }

    proptest! {
        /// Pure cursor arithmetic over synthetic listings. Filesystem discovery
        /// has separate examples; repeating read_dir for generated sequences
        /// would make this property slow without testing another transition.
        #[test]
        fn dialog_navigation_never_points_outside_what_is_drawn(
            count in 0usize..24,
            has_parent in any::<bool>(),
            actions in proptest::collection::vec(nav(), 0..80),
        ) {
            let mut open_entries = entries(count);
            if has_parent {
                open_entries.insert(0, crate::paths::Entry {
                    name: "..".to_owned(),
                    directory: true,
                    media: false,
                });
            }
            let mut opening = pure_opening(open_entries);
            let mut saving = pure_saving(entries(count));

            for action in actions {
                match action {
                    Nav::Up => {
                        opening.step(false);
                        saving.step(false);
                    }
                    Nav::Down => {
                        opening.step(true);
                        saving.step(true);
                    }
                    Nav::Point(at) => {
                        opening.point(at);
                        saving.point(at);
                    }
                    // Open has neither; its arrows are one axis and it has no buttons to move between.
                    Nav::Sideways(right) => saving.sideways(right),
                    Nav::Cycle(forwards) => saving.cycle(forwards),
                }

                let chosen_is_visible = opening
                    .chosen()
                    .is_none_or(|chosen| opening.matches.get(opening.at) == Some(chosen));
                prop_assert!(chosen_is_visible);
                prop_assert!(!opening.row_chosen || opening.at < opening.matches.len());
                match opening.target() {
                    OpeningTarget::TypedPath => prop_assert!(opening.chosen().is_none()),
                    OpeningTarget::Parent => {
                        let chosen = opening.chosen().expect("a parent target names a row");
                        prop_assert!(chosen.directory && chosen.name == "..");
                    }
                    OpeningTarget::Directory => {
                        let chosen = opening.chosen().expect("a directory target names a row");
                        prop_assert!(chosen.directory && chosen.name != "..");
                    }
                    OpeningTarget::File => {
                        prop_assert!(!opening.chosen().expect("a file target names a row").directory);
                    }
                }

                // Every zone the selection can be in is one the box draws: a field, a row within the listing, or a button beside it.
                prop_assert_eq!(saving.save_at(), saving.matches.len() + 1);
                match saving.spot {
                    Spot::Directory | Spot::Name => {}
                    Spot::Row(row) => prop_assert!(row < saving.list_rows()),
                    Spot::Button(button) => prop_assert!(button < saving.actions()),
                }

                match saving.target() {
                    SavingTarget::Directory => prop_assert_eq!(saving.spot, Spot::Directory),
                    SavingTarget::Parent => prop_assert_eq!(saving.spot, Spot::Row(0)),
                    SavingTarget::Save => prop_assert!(
                        matches!(saving.spot, Spot::Name | Spot::Button(0))
                    ),
                    SavingTarget::DirectoryEntry(entry) => {
                        prop_assert_eq!(saving.spot, Spot::Row(entry + 1));
                        prop_assert!(saving.matches.get(entry).is_some_and(|e| e.directory));
                    }
                    SavingTarget::FileEntry(entry) => {
                        prop_assert_eq!(saving.spot, Spot::Row(entry + 1));
                        prop_assert!(saving.matches.get(entry).is_some_and(|e| !e.directory));
                    }
                    SavingTarget::NewDirectory => prop_assert_eq!(saving.spot, Spot::Button(1)),
                    SavingTarget::CreateDirectory | SavingTarget::ExtractAndAdd => {
                        prop_assert!(false, "configuration saving grew an unexpected action")
                    }
                }
            }
        }

        /// Ascending must select the directory just left in both dialogs. Open
        /// stores `..` in its listing while Save draws it as a separate row, so
        /// this property pins the easy-to-miss one-row difference.
        #[test]
        fn both_dialogs_select_the_directory_just_left(
            count in 1usize..24,
            left in 0usize..24,
        ) {
            let directories: Vec<crate::paths::Entry> = (0..count)
                .map(|at| crate::paths::Entry {
                    name: format!("dir-{at}"),
                    directory: true,
                    media: false,
                })
                .collect();
            let left = left % count;
            let name = directories[left].name.clone();

            let mut open_entries = vec![crate::paths::Entry {
                name: "..".to_owned(),
                directory: true,
                media: false,
            }];
            open_entries.extend(directories.clone());

            let mut opening = pure_opening(open_entries);
            let mut saving = pure_saving(directories);
            prop_assert!(opening.select_directory(&name));
            prop_assert!(saving.select_directory(&name));

            prop_assert_eq!(opening.chosen().map(|entry| entry.name.as_str()), Some(name.as_str()));
            prop_assert_eq!(saving.spot, Spot::Row(left + 1), "Save forgot its synthetic parent row");
            prop_assert_eq!(saving.matches[saving.list_at() - 1].name.as_str(), name.as_str());
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mtx-open-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    fn typed(app: &mut App, text: &str) {
        for character in text.chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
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

    fn control(app: &mut App, key: char) {
        app.key_in_opening(KeyCode::Char(key), KeyModifiers::CONTROL);
    }

    #[test]
    fn alt_and_super_do_not_insert_characters_in_open_or_save() {
        let root = scratch("alt_super_open");
        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", root.display())),
        );
        app.act(Action::Open);
        assert!(app.opening().is_some());
        let initial_query = app.opening().unwrap().query().to_owned();

        app.key_in_opening(KeyCode::Char('a'), KeyModifiers::ALT);
        assert_eq!(app.opening().unwrap().query(), initial_query.as_str());

        app.key_in_opening(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.opening().unwrap().query(), initial_query.as_str());

        app.key_in_opening(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_ne!(app.opening().unwrap().query(), initial_query.as_str());

        let _ = std::fs::remove_dir_all(&root);

        let root = scratch("alt_super_save");
        let mut app = saving_at(&root, "test");
        app.act(Action::Save);
        clear_save_name(&mut app);
        assert_eq!(app.saving().unwrap().name(), "");

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::ALT);
        assert_eq!(app.saving().unwrap().name(), "");

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.saving().unwrap().name(), "");

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.saving().unwrap().name(), "a");

        // New directory sub-field under destination
        let mut app = saving_at(&root, "test");
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(app.saving().and_then(Saving::creating_directory).is_some());
        assert_eq!(
            app.saving().and_then(Saving::creating_directory).map(DirectoryName::value),
            Some("")
        );

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::ALT);
        assert_eq!(
            app.saving().and_then(Saving::creating_directory).map(DirectoryName::value),
            Some("")
        );

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(
            app.saving().and_then(Saving::creating_directory).map(DirectoryName::value),
            Some("")
        );

        app.key_in_saving(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(
            app.saving().and_then(Saving::creating_directory).map(DirectoryName::value),
            Some("a")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn keyboard_navigation_in_open() {
        let directory = scratch("nav_open");
        for i in 0..25 {
            std::fs::write(directory.join(format!("file_{i:02}.mkv")), []).expect("fixture file");
        }

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/file", directory.display()));

        let field = app.opening().expect("the open field");
        assert_eq!(field.matches().len(), 26);
        assert_eq!(field.at(), 1);

        // PageDown steps by 10 rows
        app.key_in_opening(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().at(), 11);

        app.key_in_opening(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().at(), 21);

        // End jumps to last match (25)
        app.key_in_opening(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().at(), 25);

        // PageUp steps back by 10 rows
        app.key_in_opening(KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().at(), 15);

        // Home jumps to first match (0)
        app.key_in_opening(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().at(), 0);

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn space_marks_several_files_and_enter_takes_all_of_them() {
        // The Qt GUI asks whether several files are added or appended.
        let directory = scratch("marked");
        for name in ["Show.part1.mkv", "Show.part2.mkv", "Show.part3.mkv"] {
            std::fs::write(directory.join(name), []).expect("a fixture file");
        }

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/Show", directory.display()));

        assert_eq!(
            app.opening()
                .expect("the field")
                .matches()
                .iter()
                .filter(|entry| !entry.directory)
                .count(),
            3,
            "the fixture should list three files"
        );

        // Space marks and steps, so a run of files is one press each.
        for _ in 0..2 {
            app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        }
        assert_eq!(app.opening().expect("the field").marked(), 2);

        // Order is the order they were marked in, because appending is ordered -- part two before part three is the whole point of appending.
        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::AddFiles { paths, .. }) = request else {
            panic!("expected an add, got {request:?}")
        };
        assert_eq!(paths.len(), 2, "enter took something other than the marks");
        assert!(
            paths[0].ends_with("Show.part1.mkv"),
            "the first marked is not first: {paths:?}"
        );
        assert!(
            paths[1].ends_with("Show.part2.mkv"),
            "the second marked is not second: {paths:?}"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_mark_survives_retyping_and_esc_clears_before_it_closes() {
        // Marks are paths, not positions in the listing -- which is what makes them survive another keystroke, and what lets files from two directories go in together.
        let directory = scratch("marks-survive");
        std::fs::create_dir_all(directory.join("one")).expect("a subdirectory");
        std::fs::create_dir_all(directory.join("two")).expect("another");
        std::fs::write(directory.join("one/A.mkv"), []).expect("a fixture file");
        std::fs::write(directory.join("two/B.mkv"), []).expect("a fixture file");

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);

        typed(&mut app, &format!("{}/one/A", directory.display()));
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.opening().expect("the field").marked(), 1);

        // Walk to the other directory: the mark is still there.
        typed(&mut app, "");
        for _ in 0..2 {
            app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        }
        typed(&mut app, "two/B");
        assert_eq!(
            app.opening().expect("the field").marked(),
            1,
            "retyping lost the mark"
        );

        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::AddFiles { paths, .. }) = request else {
            panic!("expected an add, got {request:?}")
        };
        assert_eq!(paths.len(), 2, "two directories, two files");
        assert!(
            paths[0].ends_with("one/A.mkv") && paths[1].ends_with("two/B.mkv"),
            "{paths:?}"
        );

        // And esc clears the marks before it closes the box: shutting on the first press after eight marks is a box you stop marking in.
        app.act(Action::Open);
        typed(&mut app, &format!("{}/one/A", directory.display()));
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);

        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(
            app.opening().expect("still open").marked(),
            0,
            "esc should clear the marks first"
        );

        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.opening().is_none(), "a second esc should close it");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn ctrl_u_goes_up_one_component_at_a_time() {
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);

        typed(&mut app, "/media/films/Show.2024/Sho");

        // A half-typed name is a component like any other, so the first press finishes the thought rather than doing nothing visible.
        control(&mut app, 'u');
        assert_eq!(
            app.opening().expect("the field").query(),
            "/media/films/Show.2024/"
        );

        control(&mut app, 'u');
        assert_eq!(app.opening().expect("the field").query(), "/media/films/");

        control(&mut app, 'u');
        assert_eq!(app.opening().expect("the field").query(), "/media/");

        control(&mut app, 'u');
        assert_eq!(app.opening().expect("the field").query(), "/");

        // The root has nothing above it, and says so by not moving rather than by emptying the field -- an empty field lists the working directory, which is somewhere else entirely.
        control(&mut app, 'u');
        assert_eq!(
            app.opening().expect("the field").query(),
            "/",
            "it went above the root"
        );

        // ctrl+w is the same thing, because a path component is a word and that is what every shell binds it to.
        typed(&mut app, "etc/passwd");
        control(&mut app, 'w');
        assert_eq!(app.opening().expect("the field").query(), "/etc/");
    }

    #[test]
    fn a_control_combination_is_not_a_letter() {
        // The field takes every letter as text, and modifiers were not reaching it at all -- so ctrl+u typed a `u` into the path: a keystroke doing the one thing it certainly did not mean.
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, "/etc/");

        control(&mut app, 'x');
        assert_eq!(
            app.opening().expect("the field").query(),
            "/etc/",
            "a control key typed itself"
        );
    }

    #[test]
    fn the_second_open_starts_where_the_first_one_was_looking() {
        // One launch, two presses of `o`.
        let directory = scratch("remembered");
        std::fs::write(directory.join("A.mkv"), []).expect("a fixture file");

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/", directory.display()));

        // Cancelled, not committed: changing your mind is still where you were looking.
        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.opening().is_none(), "esc should close it");

        app.act(Action::Open);
        assert_eq!(
            app.opening().expect("the field").query(),
            format!("{}/", directory.display()),
            "the second open forgot where the first one was"
        );

        // And a name typed after the directory is not carried over -- the next open lists the directory, not the inside of a half-typed file.
        typed(&mut app, "A.mk");
        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Open);
        assert_eq!(
            app.opening().expect("the field").query(),
            format!("{}/", directory.display())
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_second_slash_starts_the_path_again() {
        // The field opens prefilled from the command-line opening, so without this an absolute path cannot be typed at all: `/var/x` after `/media/incoming/` becomes `/media/incoming//var/x`.
        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some("/media/incoming/".to_owned()),
        );
        app.act(Action::Open);

        let prefilled = app.opening().expect("the field").query().to_owned();
        assert!(
            !prefilled.is_empty(),
            "the field should start where the last file lives"
        );

        typed(&mut app, "/etc");
        assert_eq!(
            app.opening().expect("the field").query(),
            "/etc",
            "the prefill was not shaken off"
        );

        // And the same for home, which is the other way a path is written from its start.
        app.act(Action::Open);
        typed(&mut app, "~");
        assert_eq!(app.opening().expect("the field").query(), "~");
    }

    #[test]
    fn appending_is_offered_only_where_there_is_something_to_append_to() {
        // The whole of how the two acts are told apart, and the reason it is not a rule anyone has to be taught.
        let mut app = App::new(crate::preview::sample_state());

        app.look_at(Focus::Tracks);
        assert_eq!(
            app.effect_of(Action::Append),
            Effect::Nothing,
            "a track is not something to append onto"
        );
        assert_ne!(
            app.effect_of(Action::Open),
            Effect::Nothing,
            "but opening is always available"
        );

        app.look_at(Focus::Files);
        assert_ne!(app.effect_of(Action::Append), Effect::Nothing, "a file is");
    }

    #[test]
    fn the_two_acts_produce_different_requests() {
        let at = scratch("acts");
        std::fs::write(at.join("part2.mkv"), b"").expect("a file");

        let mut app = App::new(crate::preview::sample_state());
        app.look_at(Focus::Files);

        // Beside.
        app.act(Action::Open);
        typed(&mut app, &format!("{}/part2", at.display()));

        let beside = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&beside, Some(Request::AddFiles { paths, .. }) if paths[0].ends_with("part2.mkv")),
            "opening did not add: {beside:?}"
        );

        // Onto.
        let onto = app.state.files[app.files.cursor()].id.clone();
        app.act(Action::Append);
        typed(&mut app, &format!("{}/part2", at.display()));

        let appended = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&appended, Some(Request::AppendFiles { target, .. }) if *target == onto),
            "appending did not name its target: {appended:?}"
        );
    }


    #[test]
    fn a_directory_is_walked_into_rather_than_opened() {
        // One key that has to mean two things, decided by what is under the cursor rather than by a second key.
        let at = scratch("descend");
        std::fs::create_dir_all(at.join("season-1")).expect("a directory");
        std::fs::write(at.join("season-1/ep1.mkv"), b"").expect("a file");

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/sea", at.display()));

        assert_eq!(
            app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "a directory was opened as a file"
        );

        let field = app.opening().expect("the field is still open");
        assert!(
            field.query().ends_with('/'),
            "the field did not descend: {}",
            field.query()
        );
        assert!(
            field.matches().iter().any(|entry| entry.name == "ep1.mkv"),
            "it did not list what is inside"
        );
    }

    #[test]
    fn open_and_append_browsers_have_a_parent_row_that_returns_to_the_directory_left() {
        let at = scratch("open-parent");
        let child = at.join("season-1");
        std::fs::create_dir_all(&child).expect("a directory");

        for (action, key) in [
            (Action::Open, KeyCode::Enter),
            (Action::Open, KeyCode::Tab),
            (Action::Append, KeyCode::Enter),
            (Action::Append, KeyCode::Tab),
        ] {
            let mut app = App::starting_from(
                crate::preview::sample_state(),
                Some(format!("{}/", child.display())),
            );
            if action == Action::Append {
                app.look_at(Focus::Files);
            }
            app.act(action);
            let field = app.opening().expect("the open field");
            assert_eq!(
                field.matches().first().map(|entry| entry.shown()),
                Some("../".to_owned()),
                "{action:?} did not show a parent row"
            );

            // Either advertised activation on the visible parent row goes up rather than leaving a literal `/../` in the field, then leaves the directory we came from selected.
            assert_eq!(app.key_in_opening(key, KeyModifiers::NONE), None);
            let field = app.opening().expect("still opening");
            assert_eq!(field.query(), format!("{}/", at.display()));
            assert!(
                !field.query().contains("/../"),
                "{key:?} completed the parent row as a literal component"
            );
            assert_eq!(
                field.matches()[field.at()].name,
                "season-1",
                "the parent list forgot which directory was just left"
            );
        }

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn a_fresh_open_browser_can_leave_the_working_directory() {
        let working = crate::paths::current_directory();
        let (parent, left) = crate::paths::parent_directory(&working)
            .expect("the test working directory should have a parent");
        let mut app = App::new(crate::preview::sample_state());

        app.act(Action::Open);
        assert_eq!(app.opening().expect("the open field").query(), working);
        assert_eq!(
            app.opening()
                .expect("the open field")
                .chosen()
                .map(|entry| entry.shown()),
            Some("../".to_owned())
        );

        assert_eq!(app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        let field = app.opening().expect("still opening");
        assert_eq!(field.query(), parent);
        assert_eq!(
            field.chosen().map(|entry| entry.name.as_str()),
            Some(left.as_str()),
            "the parent list forgot the working directory just left"
        );
    }

    #[test]
    fn the_parent_row_remains_while_a_new_name_is_typed_but_does_not_steal_enter() {
        let at = scratch("open-typed-parent");
        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", at.display())),
        );
        app.act(Action::Open);
        typed(&mut app, "not-there.mkv");

        let field = app.opening().expect("the open field");
        assert_eq!(
            field.matches().first().map(|entry| entry.shown()),
            Some("../".to_owned()),
            "typing made the parent row disappear"
        );
        assert_eq!(field.chosen(), None, "the parent row stole the typed path");

        app.key_in_opening(KeyCode::Tab, KeyModifiers::NONE);
        assert!(
            app.opening()
                .expect("the open field")
                .query()
                .ends_with("not-there.mkv"),
            "tab completed the unselected parent row"
        );

        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&request, Some(Request::AddFiles { paths, .. }) if paths == &[at.join("not-there.mkv").to_string_lossy()]),
            "enter did not take the typed path: {request:?}"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn a_configuration_asks_before_it_replaces_everything() {
        // `merge.open` discards the configuration *and* the undo stack -- those records name objects that stop existing when it is rebuilt -- so it is the one open that cannot be taken back.
        let at = scratch("config");
        std::fs::write(at.join("job.mtxcfg"), b"{}").expect("a file");

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/job", at.display()));

        assert_eq!(
            app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE),
            None,
            "it replaced without asking"
        );
        let question = app
            .mode()
            .confirming()
            .expect("a confirmation")
            .question()
            .to_owned();
        assert!(
            question.contains("job.mtxcfg"),
            "the question does not name it: {question}"
        );

        assert!(
            app.key_in_confirm(KeyCode::Enter, KeyModifiers::NONE)
                .is_none(),
            "enter must not accept a destructive question"
        );
        assert!(
            app.mode().confirming().is_some(),
            "enter dismissed the destructive question"
        );

        assert!(
            matches!(
                app.key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE),
                Some(Request::OpenConfig { .. })
            ),
            "answering yes did not open it"
        );
    }

    #[test]
    fn closing_reaches_the_file_and_only_from_the_files_pane() {
        let mut app = App::new(crate::preview::sample_state());

        app.look_at(Focus::Tracks);
        assert!(
            !matches!(
                app.effect_of(Action::ClearCell),
                Effect::Ask(Request::RemoveFiles { .. })
            ),
            "ctrl+u in the table closed a file"
        );

        app.look_at(Focus::Files);
        let file = app.state.files[app.files.cursor()].id.clone();
        assert_eq!(
            app.effect_of(Action::ClearCell),
            Effect::Ask(Request::RemoveFiles { files: vec![file] }),
            "ctrl+u in the files pane did not close the file"
        );
    }

    #[test]
    fn closing_does_not_erase_the_initial_opening_directory() {
        let state = serde_json::from_str(
            r#"{"global":{},"files":[
                {"id":"f0","fileName":"/one/First.mkv"},
                {"id":"f1","fileName":"/two/Second.mkv"}
            ],"tracks":[]}"#,
        )
        .expect("a state");
        let mut app = App::starting_from(state, Some("/two/".to_owned()));

        // Closing a different file must not replace the initial command-line directory with the directory of the file under the cursor.
        assert!(matches!(
            app.act(Action::ClearCell),
            Some(Request::RemoveFiles { .. })
        ));

        app.act(Action::Open);
        assert_eq!(
            app.opening().expect("the open field").query(),
            "/two/",
            "closing erased the directory captured at startup"
        );
    }

    #[test]
    fn clear_on_an_override_restores_the_embedded_metadata() {
        let state = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"c0","type":"chapters","file":"f0","entries":2,
                           "copy":false,"overridden":true,"replacement":"/x/edited.txt"}]}"#,
        )
        .expect("a state");
        let mut app = App::new(state);
        app.look_at(Focus::Tracks);

        assert_eq!(app.reads_as(Action::ClearCell), ("restore embedded", true));
        assert_eq!(
            app.effect_of(Action::ClearCell),
            Effect::Ask(Request::ReplaceMetadata {
                track: "c0".to_owned(),
                path: String::new(),
            })
        );
    }

    #[test]
    fn marked_files_win_over_cursor_on_config_or_directory() {
        let directory = scratch("marked-wins");
        std::fs::create_dir_all(directory.join("sub")).expect("subdir");
        std::fs::write(directory.join("a.mkv"), b"").expect("a.mkv");
        std::fs::write(directory.join("b.mtxcfg"), b"{}").expect("b.mtxcfg");
        std::fs::write(directory.join("c.mkv"), b"").expect("c.mkv");

        // Marking `a.mkv` steps cursor onto `b.mtxcfg`; Enter must open `a.mkv`,
        // not discard the mark and confirm-open `b.mtxcfg`.
        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", directory.display())),
        );
        app.act(Action::Open);
        // Matches: [.., sub/, a.mkv, b.mtxcfg, c.mkv] -> step onto a.mkv (index 2).
        app.point_in_opening(2);
        assert_eq!(
            app.opening().unwrap().chosen().map(|e| e.name.as_str()),
            Some("a.mkv")
        );
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(
            app.opening().unwrap().chosen().map(|e| e.name.as_str()),
            Some("b.mtxcfg")
        );

        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&request, Some(Request::AddFiles { paths, .. }) if paths.len() == 1 && paths[0].ends_with("/a.mkv")),
            "expected marked a.mkv to be added, got {request:?}"
        );
        assert!(
            app.mode().confirming().is_none(),
            "unmarked cursor .mtxcfg must not hijack marked files"
        );

        // Moving cursor onto a directory while a file is marked still commits the marked file on Enter.
        app.act(Action::Open);
        app.point_in_opening(2);
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        app.point_in_opening(0); // `..`
        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&request, Some(Request::AddFiles { paths, .. }) if paths.len() == 1 && paths[0].ends_with("/a.mkv")),
            "expected marked a.mkv to be added when cursor is on .., got {request:?}"
        );

        // Space does not mark `.mtxcfg`; pressing Enter directly on `.mtxcfg` prompts to replace open configuration.
        app.act(Action::Open);
        app.point_in_opening(3); // b.mtxcfg
        assert_eq!(
            app.opening().unwrap().chosen().map(|e| e.name.as_str()),
            Some("b.mtxcfg")
        );
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().marked(), 0, ".mtxcfg must not be markable");
        app.point_in_opening(3); // b.mtxcfg
        assert_eq!(app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(
            app.mode()
                .confirming()
                .is_some_and(|c| c.question().contains("b.mtxcfg")),
            "hovered .mtxcfg should prompt to replace open configuration"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn relative_open_query_resolves_to_absolute_path() {
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);

        // Clear the prefilled directory query down to empty, then type a relative file name.
        let len = app.opening().unwrap().query().chars().count();
        for _ in 0..len {
            app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        }
        typed(&mut app, "definitely-not-a-real-file-12345.mkv");

        let request = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::AddFiles { paths, .. }) = request else {
            panic!("expected AddFiles, got {request:?}");
        };
        assert_eq!(paths.len(), 1);
        assert!(
            std::path::Path::new(&paths[0]).is_absolute(),
            "relative typed path must be absolutized before RPC dispatch: {}",
            paths[0]
        );
        assert!(paths[0].ends_with("definitely-not-a-real-file-12345.mkv"));
    }

    #[test]
    fn ctrl_u_leaves_dot_slash_and_normalizes_dot_dot_paths() {
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);

        // From `/foo/bar/../`, ctrl+u must ascend above `/foo/`, not descend back into `bar/`.
        let len = app.opening().unwrap().query().chars().count();
        for _ in 0..len {
            app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        }
        typed(&mut app, "/foo/bar/../");
        control(&mut app, 'u');
        assert_eq!(app.opening().unwrap().query(), "/");
    }

    #[test]
    fn open_classifies_marks_and_commits_media_and_narrow_attachments() {
        for ext in ["ttf", "otf", "ttc", "woff", "woff2", "jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "txt", "md", "pdf"] {
            assert!(crate::paths::is_attachable(&format!("file.{ext}")), "{ext} should be attachable");
        }
        for ext in ["nfo", "zip", "mkv", "srt", "mtxcfg"] {
            assert!(!crate::paths::is_attachable(&format!("file.{ext}")), "{ext} must not be in narrow attachables");
        }

        let directory = scratch("open-mixed-attach");
        for name in ["a.mkv", "b.srt", "font.ttf", "junk.nfo", "notes.txt", "proj.mtxcfg"] {
            std::fs::write(directory.join(name), b"x").expect("fixture file");
        }

        let media_set: std::collections::HashSet<String> = ["mkv", "srt"].into_iter().map(str::to_owned).collect();

        // Empty workspace: mixing media + attachments works in one Request::AddFiles,
        // while attachment-only closes with a helpful notice instead of hiding attachments behind welcome screen.
        let mut empty_app = App::starting_from(
            crate::model::State::default(),
            Some(format!("{}/", directory.display())),
        );
        empty_app.learn_cover_art(true);
        empty_app.learn_add_files_attachments(true);
        empty_app.knows_media(media_set.clone());
        empty_app.act(Action::Open);

        let rows: Vec<String> = empty_app.opening().unwrap().matches().iter().map(|e| e.name.clone()).collect();
        let idx = |name: &str| rows.iter().position(|n| n == name).expect(name);

        // Attachment-only on empty workspace stays open with an inline error.
        empty_app.point_in_opening(idx("notes.txt"));
        assert_eq!(empty_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(empty_app.opening().is_some());
        assert!(
            empty_app
                .opening()
                .and_then(|field| field.error())
                .is_some_and(|m| m.contains("open a media file first")),
            "expected inline error for attachment-only on empty workspace, got {:?}",
            empty_app.opening().and_then(|field| field.error())
        );

        // Re-open, mark a.mkv + font.ttf + b.srt + try marking junk.nfo and proj.mtxcfg.
        empty_app.act(Action::Open);
        empty_app.point_in_opening(idx("a.mkv"));
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        empty_app.point_in_opening(idx("font.ttf"));
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        empty_app.point_in_opening(idx("b.srt"));
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        empty_app.point_in_opening(idx("junk.nfo"));
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        empty_app.point_in_opening(idx("proj.mtxcfg"));
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);

        let field = empty_app.opening().unwrap();
        assert_eq!(field.marked_media(), 2);
        assert_eq!(field.marked_attachments(), 1);
        assert_eq!(field.media_mark_of(&field.matches()[idx("a.mkv")]), Some(1));
        assert_eq!(field.media_mark_of(&field.matches()[idx("b.srt")]), Some(2));
        assert_eq!(field.media_mark_of(&field.matches()[idx("font.ttf")]), None);
        assert!(field.is_marked_attachment(&field.matches()[idx("font.ttf")]));
        assert!(!field.is_marked(&field.matches()[idx("junk.nfo")]));
        assert!(!field.is_marked(&field.matches()[idx("proj.mtxcfg")]));
        assert!(opening_keys_row(field).contains("2 media · 1 attach"));
        assert!(opening_keys_row(field).contains("enter open & attach"));

        let req = empty_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::AddFiles { paths, attachments }) = req else {
            panic!("expected AddFiles with media + attachments, got {req:?}");
        };
        assert_eq!(paths.len(), 2);
        assert!(paths[0].ends_with("a.mkv") && paths[1].ends_with("b.srt"));
        assert_eq!(attachments.len(), 1);
        assert!(attachments[0].ends_with("font.ttf"));

        // Open Matroska workspace: single hovered attachment Enter commits AddAttachments, WebM refuses.
        let mut open_app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", directory.display())),
        );
        open_app.learn_cover_art(true);
        open_app.knows_media(media_set.clone());
        open_app.act(Action::Open);
        open_app.point_in_opening(idx("notes.txt"));
        let req2 = open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(&req2, Some(Request::AddAttachments { paths }) if paths.len() == 1 && paths[0].ends_with("notes.txt")),
            "expected AddAttachments on open workspace, got {req2:?}"
        );

        // Append mode (`a`): requires Files focus; attachments are not markable.
        open_app.act(Action::Focus(crate::app::Pane::Files));
        open_app.act(Action::Append);
        open_app.point_in_opening(idx("font.ttf"));
        assert!(!open_app.opening().unwrap().can_mark(&open_app.opening().unwrap().matches()[idx("font.ttf")]));
        assert_eq!(open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);

        // Attach mode (`Ctrl+O`): allows marking even junk.nfo without media order numbers.
        open_app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        open_app.act(Action::OpenAttachments);
        open_app.point_in_opening(idx("junk.nfo"));
        open_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        let att_field = open_app.opening().unwrap();
        assert_eq!(att_field.marked_media(), 0);
        assert_eq!(att_field.marked_attachments(), 1);
        assert_eq!(att_field.media_mark_of(&att_field.matches()[idx("junk.nfo")]), None);
        let req3 = open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(&req3, Some(Request::AddAttachments { paths }) if paths[0].ends_with("junk.nfo")));

        // WebM mode blocks attachment marking and Enter in `o`.
        let mut webm_state = crate::preview::sample_state();
        webm_state.global.effective_webm = true;
        let mut webm_app = App::starting_from(webm_state, Some(format!("{}/", directory.display())));
        webm_app.learn_cover_art(true);
        webm_app.knows_media(media_set);
        webm_app.act(Action::Open);
        webm_app.point_in_opening(idx("font.ttf"));
        assert!(opening_keys_row(webm_app.opening().unwrap()).contains("WebM: no attachments"));
        assert_eq!(webm_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(webm_app.message().is_some_and(|m| m.contains("WebM")));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn cover_art_only_core_blocks_mixed_open_while_keeping_ctrl_o_and_standalone_attach() {
        let scratch = std::env::temp_dir().join(format!("mkvtui-cover-only-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(scratch.join("a.mkv"), b"mkv").unwrap();
        std::fs::write(scratch.join("font.ttf"), b"font").unwrap();
        std::fs::write(scratch.join("extra.nfo"), b"nfo").unwrap();

        let media_set: std::collections::HashSet<String> = ["mkv"].into_iter().map(str::to_owned).collect();
        let dir_arg = format!("{}/", scratch.display());

        // Older core: coverArt = true, addFilesAttachments = false.
        let mut open_app = App::starting_from(crate::preview::sample_state(), Some(dir_arg.clone()));
        open_app.learn_cover_art(true);
        open_app.knows_media(media_set.clone());

        // Ctrl+O stays available and works normally.
        assert!(open_app.is_available(Action::OpenAttachments));
        assert_eq!(open_app.act(Action::OpenAttachments), None);
        let ctrl_rows: Vec<String> = open_app.opening().unwrap().matches().iter().map(|e| e.name.clone()).collect();
        let nfo_at = ctrl_rows.iter().position(|n| n == "extra.nfo").expect("extra.nfo");
        open_app.point_in_opening(nfo_at);
        let ctrl_req = open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(&ctrl_req, Some(Request::AddAttachments { paths }) if paths[0].ends_with("extra.nfo")));

        // Single attachable Enter in `o` also commits AddAttachments cleanly.
        open_app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        open_app.act(Action::Open);
        let rows: Vec<String> = open_app.opening().unwrap().matches().iter().map(|e| e.name.clone()).collect();
        let mkv_at = rows.iter().position(|n| n == "a.mkv").expect("a.mkv");
        let font_at = rows.iter().position(|n| n == "font.ttf").expect("font.ttf");
        assert!(!opening_keys_row(open_app.opening().unwrap()).contains("WebM: no attachments"));

        open_app.point_in_opening(font_at);
        assert!(!open_app.opening().unwrap().blocked_attachment(&open_app.opening().unwrap().matches()[font_at]));
        let single_att = open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(&single_att, Some(Request::AddAttachments { paths }) if paths[0].ends_with("font.ttf")));

        // Mixed media + attachment selection in `o` refuses upfront without calling AddFiles.
        open_app.act(Action::Open);
        open_app.point_in_opening(mkv_at);
        open_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        open_app.point_in_opening(font_at);
        open_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(open_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        let field = open_app.opening().expect("mixed open refusal keeps dialog open with marks");
        assert_eq!(field.marked_media(), 1);
        assert_eq!(field.marked_attachments(), 1);
        assert!(
            field.error().is_some_and(|e| e.contains("Ctrl+O")),
            "expected mixed open error explaining Ctrl+O, got {:?}",
            field.error()
        );

        // Empty workspace behaves identically on mixed marks.
        let mut empty_app = App::starting_from(crate::model::State::default(), Some(dir_arg));
        empty_app.learn_cover_art(true);
        empty_app.knows_media(media_set);
        empty_app.act(Action::Open);
        empty_app.point_in_opening(mkv_at);
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        empty_app.point_in_opening(font_at);
        empty_app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(empty_app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE), None);
        let empty_field = empty_app.opening().expect("empty workspace mixed refusal keeps dialog open");
        assert!(empty_field.error().is_some_and(|e| e.contains("Ctrl+O")));

        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn opening_retains_query_cursor_and_marks_across_errors_and_clears_error_on_edit() {
        let directory = scratch("open-error-retain");
        for name in ["a.mkv", "b.mkv", "example-chapters-1.xml"] {
            std::fs::write(directory.join(name), b"x").expect("fixture");
        }
        let media_set: std::collections::HashSet<String> =
            ["mkv", "xml"].into_iter().map(str::to_owned).collect();

        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", directory.display())),
        );
        app.knows_media(media_set);
        app.act(Action::Open);

        let rows: Vec<String> = app
            .opening()
            .unwrap()
            .matches()
            .iter()
            .map(|e| e.name.clone())
            .collect();
        let idx = |name: &str| rows.iter().position(|n| n == name).expect(name);

        app.point_in_opening(idx("a.mkv"));
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        app.point_in_opening(idx("b.mkv"));
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        app.point_in_opening(idx("example-chapters-1.xml"));
        let query_before = app.opening().unwrap().query().to_owned();

        // Submitting RPC keeps Mode::Opening alive until finish_opening/fail_opening arrives.
        let req = app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(req, Some(Request::AddFiles { .. })));
        assert!(app.opening().is_some());

        app.fail_opening("Only one external chapter file is allowed");
        let field = app.opening().expect("opening must stay open after error");
        assert_eq!(field.error(), Some("Only one external chapter file is allowed"));
        assert_eq!(field.marked(), 2);
        assert_eq!(field.query(), query_before);
        assert_eq!(
            field.chosen().map(|e| e.name.as_str()),
            Some("example-chapters-1.xml")
        );

        // Moving cursor clears the inline error without losing marks.
        app.key_in_opening(KeyCode::Up, KeyModifiers::NONE);
        let field = app.opening().unwrap();
        assert_eq!(field.error(), None);
        assert_eq!(field.marked(), 2);

        // Toggling a mark or typing also clears any inline error.
        app.fail_opening("bad selection");
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().error(), None);

        app.fail_opening("bad selection");
        app.key_in_opening(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().error(), None);

        app.finish_opening();
        assert!(app.opening().is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn marked_open_shows_tab_directory_hints_and_keeps_marks_across_dirs() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let directory = scratch("tab-dirs-when-marked");
        std::fs::create_dir_all(directory.join("sub")).expect("subdir");
        std::fs::write(directory.join("a.mkv"), b"").expect("a.mkv");
        std::fs::write(directory.join("sub/b.mkv"), b"").expect("sub/b.mkv");

        let mut app = App::starting_from(
            crate::preview::sample_state(),
            Some(format!("{}/", directory.display())),
        );
        app.knows_media(["mkv".to_owned()].into_iter().collect());
        app.act(Action::Open);

        let idx = |app: &App, name: &str| {
            app.opening()
                .unwrap()
                .matches()
                .iter()
                .position(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("missing entry {name}"))
        };

        // Mark `a.mkv`, then point at `sub/`: footer shows `tab open dir` alongside `enter open it`.
        app.point_in_opening(idx(&app, "a.mkv"));
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        app.point_in_opening(idx(&app, "sub"));
        let row = opening_keys_row(app.opening().unwrap());
        assert!(row.contains("tab open dir"), "got {row:?}");
        assert!(row.contains("enter open it"), "got {row:?}");
        assert!(row.contains("esc clear"), "got {row:?}");

        // Pressing Tab enters `sub/` while keeping the mark; `..` shows `tab go up`.
        app.key_in_opening(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.opening().unwrap().marked(), 1);
        app.point_in_opening(0);
        let up_row = opening_keys_row(app.opening().unwrap());
        assert!(up_row.contains("tab go up"), "got {up_row:?}");

        // Pressing Tab on `..` returns to parent with `a.mkv` still marked; on a file row `tab` stays hidden.
        app.key_in_opening(KeyCode::Tab, KeyModifiers::NONE);
        let a_index = idx(&app, "a.mkv");
        app.point_in_opening(a_index);
        let field = app.opening().unwrap();
        assert_eq!(field.marked(), 1);
        assert!(field.is_marked(&field.matches()[a_index]));
        let file_row = opening_keys_row(field);
        assert!(!file_row.contains("tab "), "got {file_row:?}");

        let _ = std::fs::remove_dir_all(&directory);
    }
}
