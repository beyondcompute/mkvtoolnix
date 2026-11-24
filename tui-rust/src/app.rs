//! Pure state machine for keyboard navigation, cursor state, and modal surfaces.
//!
//! [`App::act`] takes an [`Action`], updates local state, and returns any
//! [`Request`] for the core or sidecar. Merge rules remain owned by the core.

use crate::command::{Request, Target};
use crate::model::State;
use unicode_segmentation::UnicodeSegmentation;

/// Which pane or control currently holds keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Files,
    Tracks,
    Properties,
    /// Output destination on the status row.
    Destination,
}

/// Vertical direction for movement and reordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    pub fn delta(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
        }
    }

    pub const BOTH: [Direction; 2] = [Direction::Up, Direction::Down];
}

/// Horizontal direction for cell or pane crossing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Resolved cursor or scroll movement within or across panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Movement {
    /// Scroll the Properties text window without moving its field cursor.
    Scroll(Direction, usize),
    /// Focus a control without a row cursor.
    Focus(Focus),
    /// Enter the Properties form at the edge adjacent to the pane being left.
    PropertiesEdge(Direction),
    /// Place a pane's cursor on `index`, optionally transferring focus.
    To {
        focus: Focus,
        index: usize,
        take_focus: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Files,
    Tracks,
    Properties,
}

impl Pane {
    fn focus(self) -> Focus {
        match self {
            Self::Files => Focus::Files,
            Self::Tracks => Focus::Tracks,
            Self::Properties => Focus::Properties,
        }
    }

    fn of(focus: Focus) -> Self {
        match focus {
            Focus::Files => Self::Files,
            Focus::Tracks => Self::Tracks,
            Focus::Properties => Self::Properties,
            Focus::Destination => unreachable!("the output field is not a pane"),
        }
    }
}

/// User-facing actions produced by the keymap or mouse pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Move the cursor, crossing into the neighbouring pane at an edge.
    MoveCursor(Direction),
    /// Reorder the focused track or file by one position within its band.
    Reorder(Direction),
    /// Step to the next or previous pane.
    CyclePane(Direction),
    /// Step horizontally across editable cells or between Tracks and Properties.
    CrossPane(Side),
    /// Jump straight to a named pane.
    Focus(Pane),
    /// Jump straight to the output destination field.
    FocusDestination,
    /// Focus `pane` and optionally place its cursor on a clicked row.
    Point(Pane, Option<usize>),
    /// Place the track cursor on a specific editable cell.
    PointCell(usize, crate::layout::Column),
    /// Select and immediately activate a specific editable cell.
    ActivateCell(usize, crate::layout::Column),
    /// Scroll a pane by one wheel notch without transferring focus.
    Wheel(Pane, Direction),
    /// Scroll the focused Properties pane by one visible page.
    ScrollPage(Direction),
    ToggleCopy,
    /// Keep or drop every tags row at once.
    ToggleAllTags,
    /// Scroll a pane's window to start at a given row (e.g. via scrollbar drag).
    ScrollTo(Pane, usize),
    Undo,
    Redo,
    /// Clear the cell or property under the cursor to its empty/default value.
    ClearCell,
    /// Open the output destination dialog.
    EditDestination,
    /// Start muxing, or abort a running mux.
    Mux,
    /// Open re-encode settings for the current audio track, or abort a running encode.
    Encode,
    /// Open a source file or `.mtxcfg` configuration.
    Open,
    OpenAttachments,
    /// Save the current configuration to a `.mtxcfg` file.
    Save,
    /// Open a file to append onto the file under the cursor.
    Append,
    /// Detach an appended file or append a top-level file onto the one above it.
    ToggleAppended,
    /// Remove the file under the cursor and its tracks.
    CloseFile,
    /// Remove the external attachment under the cursor.
    RemoveAttachment,
    Edit,
    /// Hand the current track, chapters, or tags row to `$EDITOR`.
    EditRow,
    /// Hand the current column across all applicable rows to `$EDITOR`.
    EditColumn,
    /// Toggle the message log history viewer.
    CycleLog,
    /// Extract and open the current attachment in the desktop viewer.
    View,
    CoverArt,
    /// Open the keyboard reference overlay (`?`).
    Help,
    Quit,
}

/// Priority tier deciding which hints survive when the status bar is narrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Core session lifecycle (`Quit`, `Mux`).
    Vital,
    /// Session-level configuration and undo actions.
    Standing,
    /// Contextual operations on the row under the cursor.
    Working,
    /// Standard navigation bindings that can be dropped first.
    Spellable,
}

/// Visibility category for status-bar hints when an action is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Session,
    Contextual,
}

impl Action {
    /// Whether this contextual action hands control to an external or modal surface.
    pub fn opens_a_surface(self) -> bool {
        matches!(
            self,
            Self::EditRow
                | Self::EditColumn
                | Self::View
                | Self::CoverArt
                | Self::Encode
                | Self::Append
        )
    }

    pub fn scope(self) -> Scope {
        match self {
            Self::MoveCursor(_)
            | Self::CyclePane(_)
            | Self::CrossPane(_)
            | Self::Focus(_)
            | Self::FocusDestination
            | Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::Wheel(..)
            | Self::Undo
            | Self::Redo
            | Self::EditDestination
            | Self::Mux
            | Self::Open
            | Self::Help
            | Self::Quit => Scope::Global,

            Self::ScrollTo(..)
            | Self::ScrollPage(..)
            | Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Reorder(_)
            | Self::ClearCell
            | Self::Edit
            | Self::ToggleAppended
            | Self::Encode
            | Self::EditRow
            | Self::EditColumn
            | Self::View
            | Self::CoverArt
            | Self::OpenAttachments
            | Self::CloseFile
            | Self::RemoveAttachment
            | Self::Append => Scope::Contextual,

            Self::Save | Self::CycleLog => Scope::Session,
        }
    }

    pub fn rank(self) -> Rank {
        match self {
            Self::Quit | Self::Mux | Self::Help => Rank::Vital,

            Self::EditDestination
            | Self::Open
            | Self::OpenAttachments
            | Self::Save
            | Self::Append
            | Self::CoverArt
            | Self::Undo
            | Self::Redo => Rank::Standing,

            Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Edit
            | Self::ClearCell
            | Self::Reorder(_)
            | Self::ToggleAppended
            | Self::CloseFile
            | Self::RemoveAttachment
            | Self::Encode
            | Self::EditRow
            | Self::EditColumn
            | Self::CycleLog
            | Self::View => Rank::Working,

            Self::MoveCursor(_)
            | Self::CyclePane(_)
            | Self::CrossPane(_)
            | Self::Focus(_)
            | Self::FocusDestination
            | Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::Wheel(..)
            | Self::ScrollPage(..)
            | Self::ScrollTo(..) => Rank::Spellable,
        }
    }

    /// Static default status-bar label for this action.
    pub fn label(self) -> &'static str {
        match self {
            Self::MoveCursor(_) => "move",
            Self::Reorder(_) => "reorder",
            Self::CyclePane(_) => "focus",
            Self::CrossPane(_) => "details",
            Self::Focus(_) | Self::FocusDestination => "focus",
            Self::Point(..) | Self::PointCell(..) | Self::ActivateCell(..) => "point",
            Self::Wheel(..) | Self::ScrollPage(..) | Self::ScrollTo(..) => "scroll",
            Self::ToggleCopy => "copy",
            Self::ToggleAllTags => "all tags",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::ClearCell => "clear",
            Self::EditDestination => "destination",
            Self::Mux => "mux",
            Self::Encode => "encode",
            Self::Open => "open",
            Self::OpenAttachments => "attach",
            Self::Save => "save cfg",
            Self::Append => "append",
            Self::CloseFile => "close",
            Self::RemoveAttachment => "remove",
            Self::ToggleAppended => "un-append",
            Self::Edit => "change",
            Self::EditRow => "edit track",
            Self::EditColumn => "edit column",
            Self::CycleLog => "show log",
            Self::View => "view",
            Self::CoverArt => "cover art",
            Self::Help => "help",
            Self::Quit => "quit",
        }
    }

    /// Strict inverse action bound to the opposite case of the same letter (R3).
    pub fn inverse(self) -> Option<Action> {
        match self {
            Self::Undo => Some(Self::Redo),
            Self::Redo => Some(Self::Undo),

            Self::MoveCursor(_)
            | Self::Reorder(_)
            | Self::CyclePane(_)
            | Self::CrossPane(_)
            | Self::Focus(_)
            | Self::FocusDestination
            | Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::Wheel(..)
            | Self::ScrollPage(..)
            | Self::ScrollTo(..)
            | Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::ToggleAppended
            | Self::ClearCell
            | Self::Edit
            | Self::EditDestination
            | Self::EditRow
            | Self::EditColumn
            | Self::CycleLog
            | Self::View
            | Self::CoverArt
            | Self::Mux
            | Self::Encode
            | Self::Open
            | Self::OpenAttachments
            | Self::Save
            | Self::Append
            | Self::CloseFile
            | Self::RemoveAttachment
            | Self::Help
            | Self::Quit => None,
        }
    }

    /// Base action that a `Ctrl+letter` chord varies (R4).
    pub fn varies_from(self) -> Option<Action> {
        match self {
            Self::ToggleAppended => Some(Self::Append),
            Self::EditColumn => Some(Self::EditRow),
            Self::OpenAttachments => Some(Self::Open),

            Self::CycleLog
            | Self::ClearCell
            | Self::MoveCursor(_)
            | Self::Reorder(_)
            | Self::CyclePane(_)
            | Self::CrossPane(_)
            | Self::Focus(_)
            | Self::FocusDestination
            | Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::Wheel(..)
            | Self::ScrollPage(..)
            | Self::ScrollTo(..)
            | Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Undo
            | Self::Redo
            | Self::Edit
            | Self::EditDestination
            | Self::EditRow
            | Self::View
            | Self::CoverArt
            | Self::Mux
            | Self::Encode
            | Self::Open
            | Self::Save
            | Self::Append
            | Self::CloseFile
            | Self::RemoveAttachment
            | Self::Help
            | Self::Quit => None,
        }
    }

    /// Opposite directional action sharing a single status-bar hint.
    pub fn counterpart(self) -> Option<Action> {
        let flip = |direction: Direction| match direction {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        };

        match self {
            Self::MoveCursor(d) => Some(Self::MoveCursor(flip(d))),
            Self::Reorder(d) => Some(Self::Reorder(flip(d))),
            Self::CyclePane(d) => Some(Self::CyclePane(flip(d))),
            Self::CrossPane(Side::Left) => Some(Self::CrossPane(Side::Right)),
            Self::CrossPane(Side::Right) => Some(Self::CrossPane(Side::Left)),
            Self::Focus(Pane::Files) => Some(Self::Focus(Pane::Tracks)),
            Self::Focus(Pane::Tracks) => Some(Self::Focus(Pane::Files)),
            Self::Wheel(pane, d) => Some(Self::Wheel(pane, flip(d))),
            Self::ScrollPage(d) => Some(Self::ScrollPage(flip(d))),
            Self::CycleLog
            | Self::Focus(Pane::Properties)
            | Self::FocusDestination
            | Self::Undo
            | Self::Redo
            | Self::ClearCell
            | Self::EditDestination
            | Self::Mux
            | Self::Encode
            | Self::Open
            | Self::OpenAttachments
            | Self::Save
            | Self::Append
            | Self::CloseFile
            | Self::RemoveAttachment
            | Self::ToggleAppended
            | Self::EditRow
            | Self::EditColumn
            | Self::View
            | Self::CoverArt
            | Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::ScrollTo(..)
            | Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Edit
            | Self::Help
            | Self::Quit => None,
        }
    }
}

/// Active keyboard interaction mode. Only one surface or inline editor can be active at a time.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Mode {
    #[default]
    Browsing,
    /// Inline language search box that leaves arrow navigation in the table active.
    Choosing(Typing),
    /// Free-text prompt for a track name or option value that owns the caret and arrows.
    Entering(Prompt),
    /// Binary confirmation dialog carrying its pending `Request`.
    Confirming(Confirm),
    /// Re-encode settings dialog.
    Encoding(Encode),
    CoverArt(Box<crate::cover_session::Editing>),
    /// File/configuration open or append browser.
    Opening(Opening),
    /// Configuration save or output destination browser.
    Saving(Saving),
    /// Scrollable `?` keyboard reference overlay.
    Help(Help),
}

/// Target object captured when a surface opened (R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anchor {
    /// Global or request-carrying surface that cannot drift when the cursor moves.
    Configuration,
    /// Track IDs the surface was opened for.
    Rows(Vec<String>),
}

impl Mode {
    /// Whether a modal box is drawn over the main panes.
    pub fn covers_the_panes(&self) -> bool {
        match self {
            Self::Encoding(_)
            | Self::CoverArt(_)
            | Self::Opening(_)
            | Self::Saving(_)
            | Self::Help(_) => true,
            Self::Browsing | Self::Choosing(_) | Self::Entering(_) | Self::Confirming(_) => false,
        }
    }

    /// Whether this mode intercepts all keystrokes instead of passing them to the main keymap.
    pub fn owns_the_keyboard(&self) -> bool {
        match self {
            Self::Confirming(_)
            | Self::Opening(_)
            | Self::Saving(_)
            | Self::Encoding(_)
            | Self::CoverArt(_)
            | Self::Entering(_)
            | Self::Help(_) => true,
            Self::Browsing | Self::Choosing(_) => false,
        }
    }

    pub fn anchor(&self) -> Anchor {
        match self {
            Self::Browsing
            | Self::Opening(_)
            | Self::Saving(_)
            | Self::Confirming(_)
            | Self::Help(_) => Anchor::Configuration,
            Self::Choosing(field) => Anchor::Rows(field.tracks().to_vec()),
            Self::Entering(prompt) => Anchor::Rows(prompt.tracks.clone()),
            Self::Encoding(setup) => Anchor::Rows(vec![setup.track().to_owned()]),
            Self::CoverArt(edit) => Anchor::Rows(vec![edit.anchor.clone()]),
        }
    }
}

/// Single-line grapheme-indexed text field with a caret.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    value: String,
    caret: usize,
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

    fn byte_at(&self, caret: usize) -> usize {
        self.value
            .grapheme_indices(true)
            .nth(caret)
            .map_or(self.value.len(), |(at, _)| at)
    }
}

fn graphemes_before(value: &str, byte: usize) -> usize {
    value
        .grapheme_indices(true)
        .filter(|(from, grapheme)| from + grapheme.len() <= byte)
        .count()
}

/// Whether the Open browser adds files beside existing ones or appends onto a target file.
#[derive(Debug, Clone, PartialEq)]
pub enum Opens {
    Beside,
    Attachments,
    After(String),
}

/// State of the Open / Append file browser dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    query: TextField,
    matches: Vec<crate::paths::Entry>,
    at: usize,
    /// Whether `at` names an active list row rather than a typed path with no completion.
    row_chosen: bool,
    what: Opens,
    files: OpeningFiles,
    /// Marked absolute file paths in selection order.
    marked: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum OpeningFiles {
    Media(std::collections::HashSet<String>),
    CoverImages,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpeningTarget {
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
    fn new(query: String, what: Opens, files: OpeningFiles) -> Self {
        let mut field = Self {
            query: TextField::with_value(query),
            matches: Vec::new(),
            at: 0,
            row_chosen: false,
            what,
            files,
            marked: Vec::new(),
        };
        field.relist();
        field
    }

    pub fn cover_images() -> Self {
        Self::new(
            crate::paths::current_directory(),
            Opens::Beside,
            OpeningFiles::CoverImages,
        )
    }

    pub fn query(&self) -> &str {
        self.query.as_str()
    }

    pub fn marked(&self) -> usize {
        self.marked.len()
    }

    pub fn is_marked(&self, entry: &crate::paths::Entry) -> bool {
        self.mark_of(entry).is_some()
    }

    /// 1-based position of `entry` in the marked list.
    pub fn mark_of(&self, entry: &crate::paths::Entry) -> Option<usize> {
        let path = self.absolute(entry)?;

        self.marked
            .iter()
            .position(|marked| *marked == path)
            .map(|at| at + 1)
    }

    fn absolute(&self, entry: &crate::paths::Entry) -> Option<String> {
        (!entry.directory).then(|| crate::paths::taken(self.query.as_str(), entry))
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
        entry.directory || !entry.media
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

    fn target(&self) -> OpeningTarget {
        match self.chosen() {
            None => OpeningTarget::TypedPath,
            Some(entry) if entry.directory && entry.name == ".." => OpeningTarget::Parent,
            Some(entry) if entry.directory => OpeningTarget::Directory,
            Some(_) => OpeningTarget::File,
        }
    }

    /// Appends a character to the query, restarting at `/` or `~` when typed after a directory slash.
    fn accept(&mut self, character: char) {
        let restarting = self.query.as_str().ends_with('/') || self.query.is_empty();

        match (character, restarting) {
            ('/', true) => self.query.set("/"),
            ('~', true) => self.query.set("~"),
            _ => self.query.insert(character),
        }

        self.relist();
    }

    fn backspace(&mut self) {
        self.query.backspace();
        self.relist();
    }

    fn relist(&mut self) {
        let query = self.query.as_str();
        self.matches = match &self.files {
            OpeningFiles::Media(media) => crate::paths::matching(query, 200, media),
            OpeningFiles::CoverImages => {
                crate::paths::matching_where(query, 200, &std::collections::HashSet::new(), |entry| {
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

        let browsing = query.is_empty() || query.ends_with('/');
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

    fn step(&mut self, down: bool) {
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
        if self.matches.is_empty() {
            return;
        }
        self.at = if end { self.matches.len() - 1 } else { 0 };
        self.row_chosen = true;
    }

    fn page(&mut self, down: bool) {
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

    fn point(&mut self, entry: usize) -> bool {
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
        let trimmed = current.trim_end_matches('/');
        let left = std::path::Path::new(trimmed)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(cut) = trimmed.rfind('/') else {
            return;
        };
        let above = &current[..=cut];
        if above == current {
            return;
        }
        self.query.set(above.to_owned());
        self.relist();
        if let Some(left) = left {
            self.select_directory(&left);
        }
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
        match self.chosen() {
            Some(entry) => crate::paths::taken(self.query.as_str(), entry),
            None => crate::paths::expand(self.query.as_str()),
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

/// State of the Save configuration or output destination dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Saving {
    purpose: SavingPurpose,
    directory: String,
    name: String,
    field: TextField,
    matches: Vec<crate::paths::Entry>,
    directory_error: Option<String>,
    creating: Option<DirectoryName>,
    /// Whether the filename has been edited since entering the current directory.
    typed: bool,
    spot: Spot,
}

/// Focused zone within the Save dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavingPurpose {
    Configuration,
    Destination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavingTarget {
    Parent,
    Entry(usize),
    Save,
    NewDirectory,
    CreateDirectory,
}

impl Saving {
    pub fn is_destination(&self) -> bool {
        self.purpose == SavingPurpose::Destination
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

    pub fn rows(&self) -> usize {
        self.list_rows() + self.actions()
    }

    pub fn save_at(&self) -> usize {
        self.list_rows()
    }

    pub fn new_directory_at(&self) -> Option<usize> {
        (self.is_destination() && self.creating.is_none()).then(|| self.save_at() + 1)
    }

    pub fn can_save(&self) -> bool {
        self.directory_error.is_none() && !self.name.is_empty()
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

    fn target(&self) -> SavingTarget {
        if self.creating.is_some() {
            return SavingTarget::CreateDirectory;
        }

        match self.spot {
            Spot::Field | Spot::Button(0) => SavingTarget::Save,
            Spot::Row(0) => SavingTarget::Parent,
            Spot::Row(row) => SavingTarget::Entry(row - 1),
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
        if let Some(creating) = &mut self.creating {
            if character != '/' {
                creating.field.insert(character);
                creating.error = None;
            }
            self.spot = Spot::Field;
            return;
        }

        if self.purpose == SavingPurpose::Configuration && character == '/' {
            return;
        }

        self.field.insert(character);
        self.sync_from_field();
    }

    fn backspace(&mut self) {
        if let Some(creating) = &mut self.creating {
            creating.field.backspace();
            creating.error = None;
            self.spot = Spot::Field;
            return;
        }

        self.field.backspace();
        self.sync_from_field();
    }

    fn delete(&mut self) {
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
        if let Some(creating) = &mut self.creating {
            creating.field.clear();
            creating.error = None;
            self.spot = Spot::Field;
        }
    }

    fn sync_from_field(&mut self) {
        let value = self.field.as_str().to_owned();
        match self.purpose {
            SavingPurpose::Configuration => self.name = value,
            SavingPurpose::Destination => {
                let (directory, name) = value.rfind('/').map_or_else(
                    || (String::new(), value.clone()),
                    |slash| (value[..=slash].to_owned(), value[slash + 1..].to_owned()),
                );
                self.directory = directory;
                self.name = name;
            }
        }
        self.typed = true;
        self.relist();
    }

    fn sync_to_field(&mut self) {
        let value = match self.purpose {
            SavingPurpose::Configuration => self.name.clone(),
            SavingPurpose::Destination => format!("{}{}", self.directory, self.name),
        };
        self.field.set(value);
    }

    fn walk_to(&mut self, directory: String) {
        self.directory = directory;
        self.typed = false;
        self.relist();
        self.sync_to_field();
    }

    fn sideways(&mut self, right: bool) {
        if let Spot::Button(button) = self.spot {
            let last = self.actions().saturating_sub(1);
            self.spot = Spot::Button(if right {
                (button + 1).min(last)
            } else {
                button.saturating_sub(1)
            });
            return;
        }

        self.active_field_mut().step(right);
    }

    fn jump_caret(&mut self, end: bool) {
        self.active_field_mut().jump(end);
    }

    fn listing(&self) -> &str {
        match self.directory.is_empty() {
            true => "./",
            false => &self.directory,
        }
    }

    fn relist(&mut self) {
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
            self.spot = Spot::Field;
            return;
        }

        let prefix = match self.typed {
            true => self.name.clone(),
            false => String::new(),
        };
        let purpose = self.purpose;
        self.matches = crate::paths::matching_where(
            &directory,
            200,
            &std::collections::HashSet::new(),
            |entry| {
                if entry.directory {
                    return true;
                }
                let worth_replacing = match purpose {
                    SavingPurpose::Configuration => crate::paths::is_configuration(&entry.name),
                    SavingPurpose::Destination => crate::paths::is_output_container(&entry.name),
                };
                worth_replacing && crate::paths::starts_with_prefix(&entry.name, &prefix)
            },
        );
        self.spot = Spot::Field;
    }

    fn step(&mut self, down: bool) {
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

    fn below_the_field(&self) -> Spot {
        match self.creating.is_some() {
            true => Spot::Button(0),
            false => Spot::Row(0),
        }
    }

    fn above_the_buttons(&self) -> Spot {
        match self.creating.is_some() {
            true => Spot::Field,
            false => Spot::Row(self.list_rows().saturating_sub(1)),
        }
    }

    fn cycle(&mut self, forwards: bool) {
        if self.creating.is_some() {
            self.spot = match self.spot {
                Spot::Button(_) => Spot::Field,
                Spot::Field | Spot::Row(_) => Spot::Button(0),
            };
            return;
        }

        self.spot = match (self.spot, forwards) {
            (Spot::Field, true) => Spot::Row(0),
            (Spot::Row(_), true) => Spot::Button(0),
            (Spot::Button(_), true) => Spot::Field,
            (Spot::Field, false) => Spot::Button(0),
            (Spot::Row(_), false) => Spot::Field,
            (Spot::Button(_), false) => Spot::Row(0),
        };
    }

    fn point(&mut self, row: usize) {
        let spot = self.spot_of(row.min(self.rows().saturating_sub(1)));
        if self.creating.is_some() && !matches!(spot, Spot::Button(_)) {
            return;
        }
        self.spot = spot;
    }

    fn begin_creating_directory(&mut self) -> bool {
        if self.creating.is_some() || !self.is_destination() || self.directory_error.is_some() {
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

    fn actions(&self) -> usize {
        if self.creating.is_some() {
            1
        } else if self.is_destination() {
            2
        } else {
            1
        }
    }

    fn list_rows(&self) -> usize {
        self.matches.len() + 1
    }

    fn select_directory(&mut self, name: &str) -> bool {
        let Some(at) = self
            .matches
            .iter()
            .position(|entry| entry.directory && entry.name == name)
        else {
            return false;
        };
        self.spot = Spot::Row(at + 1);
        true
    }
}

/// Availability and failure state of the audio encoder sidecar (`mtx-encode`).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Encoders {
    #[default]
    Unasked,
    Missing(Vec<String>),
    Unstartable(String),
    NoFfmpeg,
    Ready(Vec<Encoder>),
}

impl Encoders {
    pub fn ready(&self) -> Option<&[Encoder]> {
        match self {
            Self::Ready(encoders) if !encoders.is_empty() => Some(encoders),
            _ => None,
        }
    }

    /// Diagnostic message explaining why encoding is unavailable, or `None` when ready.
    pub fn why(&self) -> Option<String> {
        match self {
            Self::Ready(encoders) if !encoders.is_empty() => None,
            Self::Ready(_) => Some("ffmpeg reports no audio encoders".to_owned()),
            Self::Unasked => Some("the encoder has not been asked yet".to_owned()),
            Self::NoFfmpeg => {
                Some("no ffmpeg on this machine — install it to re-encode".to_owned())
            }
            Self::Unstartable(why) => Some(format!("the encoder sidecar would not start: {why}")),
            Self::Missing(looked) => Some(format!(
                "mtx-encode is not built — run `cargo build` at the repository root (looked in {})",
                looked.join(", ")
            )),
        }
    }
}

/// An encode that has been asked for and has not landed yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub track: String,
    pub output: String,
}

/// Current encoder sidecar progress and pacing state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Idle,
    Running {
        percent: Option<u8>,
        pace: crate::pace::Pace,
    },
}

impl Encoding {
    pub fn running(self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Running { percent, .. } => percent,
            Self::Idle => None,
        }
    }

    pub fn remaining(self) -> Option<std::time::Duration> {
        match self {
            Self::Running { pace, .. } => pace.remaining(),
            Self::Idle => None,
        }
    }

    /// Updates progress while preserving the run's start timestamp in `Pace`.
    pub fn at(self, percent: Option<u8>) -> Self {
        let mut pace = match self {
            Self::Running { pace, .. } => pace,
            Self::Idle => crate::pace::Pace::started(),
        };

        pace.observe(percent);

        Self::Running { percent, pace }
    }
}

/// One audio encoder reported by the sidecar (`name: None` represents stream copy).
#[derive(Debug, Clone, PartialEq)]
pub struct Encoder {
    pub name: Option<String>,
    pub description: String,
    pub common: bool,
    pub lossless: bool,
}

/// Channel count and bitrate of the source audio stream being re-encoded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
}

impl Source {
    pub fn channels(&self) -> u16 {
        self.channels.unwrap_or(2).max(1)
    }

    /// Bitrate ladder in kbps scaled by channel count and capped at the source bitrate.
    pub fn ladder(&self) -> Vec<u32> {
        const PER_CHANNEL: [u32; 6] = [32, 48, 64, 80, 96, 128];

        let channels = u32::from(self.channels());
        let mut values: Vec<u32> = PER_CHANNEL.iter().map(|each| each * channels).collect();

        if let Some(cap) = self.bitrate_bps.map(|bits| (bits / 1000) as u32) {
            let kept: Vec<u32> = values
                .iter()
                .copied()
                .filter(|value| *value <= cap)
                .collect();
            values = if kept.is_empty() {
                vec![values[0]]
            } else {
                kept
            };
        }

        values
    }

    /// Default ladder index (64 kbps per channel, or the highest rung allowed by the source cap).
    pub fn default_rung(&self) -> usize {
        let wanted = 64 * u32::from(self.channels());
        let ladder = self.ladder();

        ladder
            .iter()
            .position(|value| *value == wanted)
            .unwrap_or(ladder.len().saturating_sub(1))
    }
}

/// State of the re-encode settings dialog for a single audio track.
#[derive(Debug, Clone, PartialEq)]
pub struct Encode {
    track: String,
    subject: String,
    every: Vec<Encoder>,
    all: bool,
    at: usize,
    source: Source,
    bitrates: Vec<u32>,
    bitrate_at: usize,
}

impl Encode {
    pub fn track(&self) -> &str {
        &self.track
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn choices(&self) -> Vec<&Encoder> {
        self.every
            .iter()
            .filter(|choice| self.all || choice.common || choice.name.is_none())
            .collect()
    }

    pub fn has_more(&self) -> bool {
        self.every
            .iter()
            .any(|choice| !choice.common && choice.name.is_some())
    }

    pub fn showing_all(&self) -> bool {
        self.all
    }

    /// Toggles between the common shortlist and all encoders, preserving the selected codec by name.
    fn widen(&mut self) {
        if !self.all && !self.has_more() {
            return;
        }

        let was = self
            .choices()
            .get(self.at)
            .and_then(|choice| choice.name.clone());
        self.all = !self.all;

        self.at = was
            .and_then(|name| {
                self.choices()
                    .iter()
                    .position(|choice| choice.name.as_deref() == Some(name.as_str()))
            })
            .unwrap_or(0);
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn bitrate(&self) -> u32 {
        self.bitrates.get(self.bitrate_at).copied().unwrap_or(0)
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn bitrate_note(&self) -> String {
        self.note_for(self.bitrate())
    }

    pub fn note_for(&self, rung: u32) -> String {
        let channels = self.source.channels();
        let each = rung / u32::from(channels).max(1);

        match self.source.bitrate_bps {
            Some(bits) if self.capped() => format!(
                "{channels} ch, {each}k each (capped at source {}k)",
                bits / 1000
            ),
            Some(bits) => format!("{channels} ch, {each}k each (source {}k)", bits / 1000),
            None => format!("{channels} ch, {each}k each"),
        }
    }

    fn capped(&self) -> bool {
        const TOP_PER_CHANNEL: u32 = 128;
        let full = TOP_PER_CHANNEL * u32::from(self.source.channels()).max(1);
        self.bitrates.last().is_some_and(|top| *top < full)
    }

    pub fn rungs(&self) -> &[u32] {
        &self.bitrates
    }

    pub fn rung_at(&self) -> usize {
        self.bitrate_at
    }

    pub fn every(&self) -> &[Encoder] {
        &self.every
    }

    pub fn takes_bitrate(&self) -> bool {
        self.choices()
            .get(self.at)
            .is_some_and(|choice| choice.name.is_some() && !choice.lossless)
            && !self.bitrates.is_empty()
    }

    fn step(&mut self, down: bool) {
        let shown = self.choices().len();

        self.at = match down {
            true => (self.at + 1).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(1),
        };
    }

    fn jump(&mut self, end: bool) {
        let shown = self.choices().len();
        self.at = if end { shown.saturating_sub(1) } else { 0 };
    }

    fn page(&mut self, down: bool) {
        const PAGE: usize = 10;
        let shown = self.choices().len();
        self.at = match down {
            true => (self.at + PAGE).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(PAGE),
        };
    }

    pub(crate) fn step_rate(&mut self, right: bool) {
        if !self.takes_bitrate() {
            return;
        }

        self.bitrate_at = match right {
            true => (self.bitrate_at + 1).min(self.bitrates.len().saturating_sub(1)),
            false => self.bitrate_at.saturating_sub(1),
        };
    }
}

/// Key binding entry for a modal surface table.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceBinding<Action> {
    pub code: crossterm::event::KeyCode,
    pub modifiers: crossterm::event::KeyModifiers,
    pub action: Action,
    pub hint: Option<&'static str>,
}

const fn surface_key<Action>(
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    action: Action,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code,
        modifiers,
        action,
        hint: None,
    }
}

pub(crate) const fn surface_plain<Action>(
    code: crossterm::event::KeyCode,
    action: Action,
    hint: Option<&'static str>,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint,
    }
}

const fn surface_ctrl<Action>(
    character: char,
    action: Action,
    hint: Option<&'static str>,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code: crossterm::event::KeyCode::Char(character),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action,
        hint,
    }
}

pub(crate) fn find_surface_action<Action: Copy>(
    table: &[SurfaceBinding<Action>],
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    mut available: impl FnMut(Action) -> bool,
) -> Option<Action> {
    table
        .iter()
        .find(|binding| {
            crate::keys::matches_binding(binding.code, binding.modifiers, code, modifiers)
                && available(binding.action)
        })
        .map(|binding| binding.action)
}

pub(crate) fn surface_keys_row<Action: Copy>(
    table: &[SurfaceBinding<Action>],
    mut label_for: impl FnMut(Action) -> Option<&'static str>,
) -> String {
    table
        .iter()
        .filter_map(|binding| {
            let keys = binding.hint?;
            let label = label_for(binding.action)?;
            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
}

/// Actions inside the re-encode dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeAction {
    Move(bool),
    Jump(bool),
    Page(bool),
    Rate(bool),
    Widen,
    Start,
    Cancel,
}

impl EncodeAction {
    fn available(self, setup: &Encode) -> bool {
        match self {
            Self::Rate(_) => setup.takes_bitrate(),
            Self::Widen => setup.has_more(),
            _ => true,
        }
    }
}

pub type EncodeBinding = SurfaceBinding<EncodeAction>;

pub const ENCODE_KEYS: &[EncodeBinding] = &[
    surface_plain(
        crossterm::event::KeyCode::Up,
        EncodeAction::Move(false),
        Some("arrows"),
    ),
    surface_plain(crossterm::event::KeyCode::Down, EncodeAction::Move(true), None),
    surface_plain(crossterm::event::KeyCode::Left, EncodeAction::Rate(false), None),
    surface_plain(crossterm::event::KeyCode::Right, EncodeAction::Rate(true), None),
    surface_plain(crossterm::event::KeyCode::Home, EncodeAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, EncodeAction::Jump(true), None),
    surface_plain(crossterm::event::KeyCode::PageUp, EncodeAction::Page(false), None),
    surface_plain(crossterm::event::KeyCode::PageDown, EncodeAction::Page(true), None),
    surface_plain(
        crossterm::event::KeyCode::Char('a'),
        EncodeAction::Widen,
        Some("a"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Enter,
        EncodeAction::Start,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        EncodeAction::Cancel,
        Some("esc"),
    ),
];

const WIDEN_BACK: &str = "shortlist";

fn encode_label(action: EncodeAction, showing_all: bool) -> Option<&'static str> {
    Some(match action {
        EncodeAction::Move(false) => "choose",
        EncodeAction::Widen if showing_all => WIDEN_BACK,
        EncodeAction::Widen => "all codecs",
        EncodeAction::Start => "start",
        EncodeAction::Cancel => "cancel",
        EncodeAction::Move(true)
        | EncodeAction::Jump(_)
        | EncodeAction::Page(_)
        | EncodeAction::Rate(_) => return None,
    })
}

pub fn encode_keys_row(setup: &Encode) -> String {
    surface_keys_row(ENCODE_KEYS, |action| {
        action
            .available(setup)
            .then(|| encode_label(action, setup.showing_all()))
            .flatten()
    })
}

pub fn widest_encode_keys_row() -> String {
    surface_keys_row(ENCODE_KEYS, |action| {
        let normal = encode_label(action, false)?;
        let all = encode_label(action, true).unwrap_or(normal);
        Some(if all.len() > normal.len() { all } else { normal })
    })
}

/// Actions inside the confirmation dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    Yes,
    No,
    Step(bool),
    Activate,
}

const CONFIRM_KEYS: &[SurfaceBinding<ConfirmAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Left,
        ConfirmAction::Step(false),
        Some("arrows"),
    ),
    surface_plain(crossterm::event::KeyCode::Right, ConfirmAction::Step(true), None),
    surface_plain(crossterm::event::KeyCode::Tab, ConfirmAction::Step(true), None),
    surface_plain(
        crossterm::event::KeyCode::BackTab,
        ConfirmAction::Step(false),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::Enter,
        ConfirmAction::Activate,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        ConfirmAction::No,
        Some("esc"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Char('y'),
        ConfirmAction::Yes,
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Char('Y'), ConfirmAction::Yes, None),
    surface_plain(
        crossterm::event::KeyCode::Char('n'),
        ConfirmAction::No,
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Char('N'), ConfirmAction::No, None),
];

/// Actions inside the Open / Append file browser dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpeningAction {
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

const OPENING_KEYS: &[SurfaceBinding<OpeningAction>] = &[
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

fn opening_label(action: OpeningAction, field: &Opening) -> Option<&'static str> {
    let marked = field.marked();
    let cover_images = matches!(field.files, OpeningFiles::CoverImages);
    Some(match action {
        OpeningAction::Commit if cover_images => "choose image",
        OpeningAction::Commit if marked == 1 => "open it",
        OpeningAction::Commit if marked > 1 => "open them",
        OpeningAction::Commit if field.chosen().is_none() => "open what is typed",
        OpeningAction::Commit => "open",

        OpeningAction::Leave if marked > 0 => "clear",
        OpeningAction::Leave => "cancel",

        OpeningAction::Mark if cover_images => return None,
        OpeningAction::Mark if marked == 1 => "unmark",
        OpeningAction::Mark if marked > 0 => "mark",
        OpeningAction::Mark if field.chosen().is_none() => return None,
        OpeningAction::Mark => "mark",

        OpeningAction::Upwards | OpeningAction::Complete if marked > 0 => return None,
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
    match field.marked() {
        0 => keys,
        many => format!("{many} marked  {keys}"),
    }
}

/// Actions inside the Save configuration or output destination dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavingAction {
    Leave,
    Activate,
    Step(bool),
    Sideways(bool),
    Cycle(bool),
    Jump(bool),
    Upwards,
    NewDirectory,
    Clear,
    Backspace,
    Delete,
}

impl SavingAction {
    fn available(self, field: &Saving) -> bool {
        let creating = field.creating.is_some();
        match self {
            Self::NewDirectory => field.is_destination() && !creating,
            Self::Upwards => !creating,
            Self::Clear => creating,
            _ => true,
        }
    }
}

const SAVING_KEYS: &[SurfaceBinding<SavingAction>] = &[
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
    surface_plain(crossterm::event::KeyCode::Delete, SavingAction::Delete, None),
    surface_ctrl('u', SavingAction::Upwards, Some("ctrl+u")),
    surface_ctrl('w', SavingAction::Upwards, None),
    surface_key(
        crossterm::event::KeyCode::Backspace,
        crossterm::event::KeyModifiers::ALT,
        SavingAction::Upwards,
    ),
    surface_ctrl('u', SavingAction::Clear, Some("ctrl+u")),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        SavingAction::Leave,
        Some("esc"),
    ),
];

fn saving_label(action: SavingAction, field: &Saving) -> Option<&'static str> {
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

/// Command actions inside a free-text prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptAction {
    Cancel,
    Commit,
    Clear,
    Backspace,
    Delete,
    Step(bool),
    Jump(bool),
}

const PROMPT_KEYS: &[SurfaceBinding<PromptAction>] = &[
    surface_plain(crossterm::event::KeyCode::Esc, PromptAction::Cancel, None),
    surface_plain(crossterm::event::KeyCode::Enter, PromptAction::Commit, None),
    surface_ctrl('u', PromptAction::Clear, None),
    surface_plain(
        crossterm::event::KeyCode::Backspace,
        PromptAction::Backspace,
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Delete, PromptAction::Delete, None),
    surface_plain(crossterm::event::KeyCode::Left, PromptAction::Step(false), None),
    surface_plain(crossterm::event::KeyCode::Right, PromptAction::Step(true), None),
    surface_plain(crossterm::event::KeyCode::Home, PromptAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, PromptAction::Jump(true), None),
];

pub fn confirm_keys_row(chosen: bool) -> String {
    surface_keys_row(CONFIRM_KEYS, |action| match action {
        ConfirmAction::Step(false) => Some("choose"),
        ConfirmAction::Activate if chosen => Some("confirm"),
        ConfirmAction::No => Some("cancel"),
        _ => None,
    })
}

/// Actions inside the `?` keyboard reference overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpAction {
    Close,
    Scroll(Direction),
    Page(Direction),
    Jump(bool),
}

const HELP_KEYS: &[SurfaceBinding<HelpAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Up,
        HelpAction::Scroll(Direction::Up),
        Some("arrows"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Down,
        HelpAction::Scroll(Direction::Down),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::PageUp,
        HelpAction::Page(Direction::Up),
        Some("pgup/dn"),
    ),
    surface_plain(
        crossterm::event::KeyCode::PageDown,
        HelpAction::Page(Direction::Down),
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Home, HelpAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, HelpAction::Jump(true), None),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        HelpAction::Close,
        Some("esc / ?"),
    ),
    surface_plain(crossterm::event::KeyCode::Char('?'), HelpAction::Close, None),
    surface_plain(crossterm::event::KeyCode::Char('q'), HelpAction::Close, None),
];

pub fn help_keys_row(scrollable: bool) -> String {
    surface_keys_row(HELP_KEYS, |action| match action {
        HelpAction::Scroll(Direction::Up) if scrollable => Some("scroll"),
        HelpAction::Page(Direction::Up) if scrollable => Some("page"),
        HelpAction::Close => Some("close"),
        _ => None,
    })
}

/// Scroll state for the `?` keyboard reference overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Help {
    scroll: usize,
    page: usize,
    max_scroll: usize,
}

impl Help {
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    fn set_viewport(&mut self, rows: usize, max_scroll: usize) {
        self.page = rows.max(1);
        self.max_scroll = max_scroll;
        self.scroll = self.scroll.min(max_scroll);
    }

    fn step(&mut self, direction: Direction, lines: usize) {
        self.scroll = match direction {
            Direction::Up => self.scroll.saturating_sub(lines),
            Direction::Down => self.scroll.saturating_add(lines).min(self.max_scroll),
        };
    }

    fn jump(&mut self, end: bool) {
        self.scroll = if end { self.max_scroll } else { 0 };
    }
}

/// Binary confirmation dialog carrying the `Request` to run on `"yes"`.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    question: String,
    then: Request,
    /// Selected answer (`None` until an arrow/Tab key explicitly highlights a button).
    chosen: Option<bool>,
}

impl Confirm {
    pub fn question(&self) -> &str {
        &self.question
    }

    pub fn chosen(&self) -> Option<bool> {
        self.chosen
    }

    fn step(&mut self, right: bool) {
        self.chosen = Some(match (self.chosen, right) {
            (None, true) => true,
            (None, false) => false,
            (Some(_), right) => !right,
        });
    }
}

impl Mode {
    pub fn choosing(&self) -> Option<&Typing> {
        match self {
            Self::Choosing(field) => Some(field),
            _ => None,
        }
    }

    pub fn confirming(&self) -> Option<&Confirm> {
        match self {
            Self::Confirming(confirm) => Some(confirm),
            _ => None,
        }
    }

    pub fn helping(&self) -> Option<&Help> {
        match self {
            Self::Help(help) => Some(help),
            _ => None,
        }
    }

    pub fn encoding(&self) -> Option<&Encode> {
        match self {
            Self::Encoding(setup) => Some(setup),
            _ => None,
        }
    }

    pub fn opening(&self) -> Option<&Opening> {
        match self {
            Self::Opening(field) => Some(field),
            _ => None,
        }
    }

    pub fn saving(&self) -> Option<&Saving> {
        match self {
            Self::Saving(field) => Some(field),
            _ => None,
        }
    }

    pub fn entering(&self) -> Option<&Prompt> {
        match self {
            Self::Entering(prompt) => Some(prompt),
            _ => None,
        }
    }

    pub fn entering_what(&self, what: Editing) -> Option<&Prompt> {
        self.entering().filter(|prompt| prompt.what() == what)
    }
}

/// Which field a [`Prompt`] is editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Editing {
    #[default]
    Name,
    Property,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prompt {
    what: Editing,
    property: Option<String>,
    label: String,
    field: TextField,
    tracks: Vec<String>,
    was: String,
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
    fn byte_at(&self, caret: usize) -> usize {
        self.field.byte_at(caret)
    }
}

/// Inline language search box state for the Language column.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typing {
    query: String,
    matches: Vec<crate::model::Language>,
    at: usize,
    tracks: Vec<String>,
    was: String,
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

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        match key.code {
            Char('u') if open && control => Intent::Drop,

            Char(letter)
                if !control && !letter.is_uppercase() && takes_a_language_character(letter) =>
            {
                Intent::Narrow(letter)
            }

            Enter if !open => Intent::Open,
            _ if !open => Intent::Unrelated,

            Enter => Intent::Store,
            Esc => Intent::Drop,
            Backspace => Intent::Widen,

            Up | Down if shift => Intent::Unrelated,
            Up => Intent::Deeper,
            Down => Intent::Back,

            Left | Right | Home | End | PageUp | PageDown | Tab | BackTab => Intent::Leave,

            Char(_) | F(_) | Delete | Insert | Null | CapsLock | ScrollLock | NumLock
            | PrintScreen | Pause | Menu | KeypadBegin | Media(_) | Modifier(_) => {
                Intent::Unrelated
            }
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

/// List cursor and scroll window offset kept consistent by construction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Viewport {
    cursor: usize,
    offset: usize,
}

impl Viewport {
    pub fn cursor(self) -> usize {
        self.cursor
    }

    pub fn offset(self) -> usize {
        self.offset
    }

    pub fn move_to(&mut self, row: usize, len: usize, rows: usize) {
        self.cursor = row.min(len.saturating_sub(1));
        self.follow(len, rows);
    }

    /// Places the cursor without knowing the viewport height; `follow` settles the bottom bound on the next frame.
    pub fn place(&mut self, row: usize, len: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }

        self.cursor = row.min(len - 1);
        self.offset = self.offset.min(self.cursor);
    }

    pub fn clamp_into(&mut self, len: usize) {
        self.place(self.cursor, len);
    }

    /// Scrolls the window to `offset` and pulls the cursor into the visible range.
    pub fn scroll_to(&mut self, offset: usize, len: usize, rows: usize) {
        if (len == 0) || (rows == 0) {
            return;
        }

        self.offset = offset.min(len.saturating_sub(rows));
        self.cursor = self
            .cursor
            .clamp(self.offset, (self.offset + rows - 1).min(len - 1));
    }

    pub fn follow(&mut self, len: usize, rows: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }

        self.cursor = self.cursor.min(len - 1);

        if rows == 0 {
            self.offset = 0;
            return;
        }

        self.offset = self.offset.min(len.saturating_sub(rows));

        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + rows {
            self.offset = self.cursor + 1 - rows;
        }
    }
}

/// Wrapped text pane scroll state and independent form-field cursor for Properties.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Extent {
    cursor: usize,
    scroll: usize,
    rows: usize,
    lines: usize,
}

impl Extent {
    pub fn cursor(self) -> usize {
        self.cursor
    }

    pub fn scroll(self) -> usize {
        self.scroll
    }

    pub fn limit(self) -> usize {
        self.lines.saturating_sub(self.rows)
    }

    pub fn page(self) -> usize {
        self.rows.max(1)
    }

    pub fn measured(&mut self, rows: usize, lines: usize) -> bool {
        let changed = rows != self.rows || lines != self.lines;
        self.rows = rows;
        self.lines = lines;
        self.cursor = self.cursor.min(lines.saturating_sub(1));
        self.scroll = self.scroll.min(self.limit());
        changed
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let scrolled = self.scroll as isize + lines;
        self.scroll = scrolled.clamp(0, self.limit() as isize) as usize;
    }

    pub fn scroll_to(&mut self, line: usize) {
        self.scroll = line.min(self.limit());
    }

    pub fn place(&mut self, line: usize) {
        self.cursor = line.min(self.lines.saturating_sub(1));
        self.follow();
    }

    pub fn shows(self, line: usize) -> bool {
        self.rows > 0 && line >= self.scroll && line < self.scroll + self.rows
    }

    fn follow(&mut self) {
        self.scroll = self.scroll.min(self.limit());
        if self.rows == 0 {
            self.scroll = 0;
        } else if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + self.rows {
            self.scroll = self.cursor + 1 - self.rows;
        }
    }
}

/// Selected editable column in the track table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell(crate::layout::Column);

impl Cell {
    pub fn column(self) -> crate::layout::Column {
        self.0
    }
}

/// One logical row in the track table arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Stream(crate::model::TrackIndex),
    AttachmentsRule,
    Tags(crate::model::TrackIndex),
    TagsCaptions,
}

/// Whether `Row::TagsCaptions` has scrolled above `offset` and sticks in the pane header.
pub fn tags_captions_stuck(rows: &[Row], offset: usize) -> bool {
    rows.iter()
        .position(|row| *row == Row::TagsCaptions)
        .is_some_and(|at| offset > at)
}

impl Row {
    pub fn track(self) -> Option<crate::model::TrackIndex> {
        match self {
            Self::Stream(index) | Self::Tags(index) => Some(index),
            Self::AttachmentsRule | Self::TagsCaptions => None,
        }
    }

    pub fn is_selectable(self) -> bool {
        !matches!(self, Self::AttachmentsRule)
    }
}

#[derive(Debug)]
pub struct App {
    pub state: State,
    messages: Vec<Message>,
    log: Log,
    facts: Facts,
    focus: Focus,
    column: Side,
    pub tracks: Viewport,
    pub files: Viewport,
    pub properties: Extent,
    property_lines: Vec<Option<String>>,
    cell: Option<Cell>,
    mode: Mode,
    pub progress: Option<u8>,
    pub mux_pace: Option<crate::pace::Pace>,
    pub encoding: Encoding,
    preferred: Option<crate::layout::Column>,
    editable: Vec<crate::layout::Column>,
    seen_measuring: std::collections::HashMap<String, std::time::Instant>,
    showing: (usize, usize),
    measures: bool,
    pub message: Option<String>,
    pub running: bool,
    media: std::collections::HashSet<String>,
    schema: Vec<crate::wire::Property>,
    desktop: bool,
    supports_cover_art: bool,
    opened_in: Option<String>,
    encoders: Encoders,
    pending_encode: Option<Pending>,
    encoded_from: std::collections::HashMap<String, String>,
}

/// Observable effect of an [`Action`], used to derive hint availability and execution from one plan.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Nothing,
    Local,
    Ask(Request),
    Stop,
}

impl App {
    pub fn new(state: State) -> Self {
        let focus = if state.tracks.is_empty() && !state.files.is_empty() {
            Focus::Files
        } else {
            Focus::Tracks
        };

        Self {
            messages: Vec::new(),
            log: Log::default(),
            facts: Facts::of(&state),
            state,
            focus,
            column: Side::Left,
            tracks: Viewport::default(),
            files: Viewport::default(),
            properties: Extent::default(),
            property_lines: Vec::new(),
            cell: None,
            mode: Mode::default(),
            progress: None,
            mux_pace: None,
            encoding: Encoding::Idle,
            preferred: None,
            editable: Vec::new(),
            seen_measuring: std::collections::HashMap::new(),
            measures: true,
            message: None,
            running: true,
            encoders: Encoders::default(),
            pending_encode: None,
            encoded_from: std::collections::HashMap::new(),
            media: std::collections::HashSet::new(),
            schema: Vec::new(),
            desktop: false,
            supports_cover_art: false,
            opened_in: None,
            showing: (0, 0),
        }
    }

    pub fn starting_from(state: State, directory: Option<String>) -> Self {
        let mut app = Self::new(state);
        app.opened_in = directory;
        app
    }

    pub fn learn_schema(&mut self, schema: Vec<crate::wire::Property>) {
        self.schema = schema;
    }

    pub fn learn_desktop(&mut self, desktop: bool) {
        self.desktop = desktop;
    }

    pub fn schema(&self) -> &[crate::wire::Property] {
        &self.schema
    }

    pub fn facts(&self) -> &Facts {
        &self.facts
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn log(&self) -> Log {
        self.log
    }

    pub fn post(&mut self, severity: Severity, text: impl Into<String>, at: u128) {
        self.messages.push(Message {
            text: text.into(),
            severity,
            at,
        });

        if !matches!(self.log, Log::Viewer { .. }) {
            self.log = Log::Line;
        }
    }

    fn cycle_log(&mut self) {
        self.log = match self.log {
            Log::Viewer { .. } => Log::Hidden,
            Log::Hidden | Log::Line if !self.messages.is_empty() => Log::Viewer { position: None },
            _ => Log::Hidden,
        };
    }

    pub fn scroll_log(&mut self, direction: Direction, through: usize, rows: usize) {
        if let Log::Viewer { position } = &mut self.log {
            let offset = position.map_or(0, |position| position.offset);
            let offset = match direction {
                Direction::Up => offset.saturating_add(rows),
                Direction::Down => offset.saturating_sub(rows),
            };
            *position = (offset != 0).then_some(LogPosition { through, offset });
        }
    }

    pub fn rows_for_column(&self, key: &str) -> Vec<&crate::model::Track> {
        self.rows_for(key)
    }

    fn column_property(&self) -> Option<String> {
        let key = self.cell?.column().property()?;

        if key == "copy" {
            return Some(key.to_owned());
        }

        self.schema
            .iter()
            .find(|property| property.key == key)
            .map(|property| property.key.clone())
    }

    fn rows_for(&self, key: &str) -> Vec<&crate::model::Track> {
        let synthetic = crate::document::the_copy_column();
        let property = if key == synthetic.key {
            &synthetic
        } else {
            match self.schema.iter().find(|property| property.key == key) {
                Some(property) => property,
                None => return Vec::new(),
            }
        };

        self.state
            .tracks
            .iter()
            .filter(|track| !track.generated_cover() && property.applies_to(&track.kind))
            .collect()
    }

    pub fn knows_media(&mut self, media: std::collections::HashSet<String>) {
        self.media = media;
    }

    pub fn measuring(&mut self, measures: bool) {
        self.measures = measures;
    }

    pub fn measures(&self) -> bool {
        self.measures
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn cell(&self) -> Option<Cell> {
        self.cell
    }

    /// Updates editable columns for the current row and falls back to the nearest leftwards editable stop.
    pub fn set_editable_columns(&mut self, columns: Vec<crate::layout::Column>) {
        let here = self.current_track();
        let all_tags = matches!(
            self.rows().get(self.tracks.cursor()),
            Some(Row::TagsCaptions)
        );

        let shown = columns;
        self.editable = shown
            .iter()
            .copied()
            .filter(|column| match column {
                crate::layout::Column::Copy if all_tags => true,
                column => here.is_some_and(|track| column.is_editable_for(track)),
            })
            .collect();

        self.cell = match self.cell {
            _ if self
                .preferred
                .is_some_and(|column| self.editable.contains(&column)) =>
            {
                self.preferred.map(Cell)
            }
            Some(cell) if self.editable.contains(&cell.column()) => Some(cell),
            _ => self
                .preferred
                .or_else(|| self.cell.map(Cell::column))
                .and_then(|column| shown.iter().position(|seen| *seen == column))
                .and_then(|at| {
                    shown[..=at]
                        .iter()
                        .rev()
                        .find(|column| self.editable.contains(column))
                        .copied()
                })
                .or_else(|| self.editable.first().copied())
                .map(Cell),
        };
    }

    /// Adjacent editable cell in `side`, or `None` at the row edge.
    fn next_cell(&self, side: Side) -> Option<crate::layout::Column> {
        let cell = self.cell?;
        let at = self
            .editable
            .iter()
            .position(|column| *column == cell.column())?;

        let next = match side {
            Side::Right => at.checked_add(1).filter(|&next| next < self.editable.len())?,
            Side::Left => at.checked_sub(1)?,
        };
        Some(self.editable[next])
    }

    fn look_at(&mut self, focus: Focus) {
        if self.focus_has_content(focus) {
            if focus == Focus::Properties && self.focus != Focus::Properties {
                let still_a_field = self
                    .property_lines
                    .get(self.properties.cursor())
                    .is_some_and(Option::is_some);
                if !still_a_field
                    && let Some(first) = self.property_lines.iter().position(Option::is_some)
                {
                    self.properties.place(first);
                }
            }
            self.focus = focus;
            match focus {
                Focus::Tracks => self.column = Side::Left,
                Focus::Properties => self.column = Side::Right,
                Focus::Files | Focus::Destination => {}
            }
        }
    }

    fn settle_focus(&mut self) {
        let rows = self.rows();
        if let Some(row) = rows.get(self.tracks.cursor())
            && !row.is_selectable()
        {
            let cursor = self.tracks.cursor();
            let target = if cursor + 1 < rows.len() && rows[cursor + 1].is_selectable() {
                cursor + 1
            } else if cursor > 0 && rows[cursor - 1].is_selectable() {
                cursor - 1
            } else {
                rows.iter().position(|r| r.is_selectable()).unwrap_or(0)
            };
            let len = rows.len();
            self.tracks.place(target, len);
        }

        self.focus = match self.focus {
            Focus::Files if !self.facts.open() => Focus::Tracks,
            Focus::Tracks if self.rows().is_empty() && self.facts.open() => Focus::Files,
            Focus::Properties if self.current_track().is_none() => {
                if self.rows().is_empty() && self.facts.open() {
                    Focus::Files
                } else {
                    Focus::Tracks
                }
            }
            Focus::Destination if self.facts.destination().is_none() => {
                if self.rows().is_empty() {
                    Focus::Files
                } else {
                    Focus::Tracks
                }
            }
            focus => focus,
        };

        match self.focus {
            Focus::Tracks => self.column = Side::Left,
            Focus::Properties => self.column = Side::Right,
            Focus::Files | Focus::Destination => {}
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        rows_of(&self.state)
    }

    pub fn track_at_row(&self, row: usize) -> Option<&crate::model::Track> {
        self.track_at(row)
    }
}

/// Visibility state of the diagnostic message log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Log {
    #[default]
    Hidden,
    Line,
    Viewer {
        position: Option<LogPosition>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPosition {
    pub through: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Refused,
    Warning,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub severity: Severity,
    pub at: u128,
}

impl Message {
    pub fn now() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis())
    }
}

/// Pure facts derived once from [`State`] whenever it is constructed or adopted.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    open: bool,
    destination: Option<String>,
    overwrites: bool,
    copying: bool,
    projection: crate::model::Projection,
}

impl Facts {
    pub fn of(state: &State) -> Self {
        let open = !state.files.is_empty();
        Self {
            open,
            destination: open.then(|| state.global.destination.clone()),
            overwrites: open && state.global.destination_exists,
            copying: state.tracks.iter().any(|track| track.copy),
            projection: state.projection(),
        }
    }

    pub fn open(&self) -> bool {
        self.open
    }

    pub fn destination(&self) -> Option<&str> {
        self.destination.as_deref()
    }

    pub fn overwrites(&self) -> bool {
        self.overwrites
    }

    pub fn copying(&self) -> bool {
        self.copying
    }

    pub fn projection(&self) -> crate::model::Projection {
        self.projection
    }

    pub fn can_mux(&self) -> bool {
        self.copying && self.destination().is_some_and(|path| !path.is_empty())
    }
}

/// Ordered rows of the track table (streams/chapters, optional attachments divider, attachments, followed by stacked tags).
pub fn rows_of(state: &State) -> Vec<Row> {
    let is_tags = crate::model::Track::is_tags_row;
    let is_attachment = crate::model::Track::is_attachment;

    let streams_and_chapters: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| !is_tags(track) && !is_attachment(track))
        .map(|(index, _)| Row::Stream(crate::model::TrackIndex(index)))
        .collect();

    let attachments: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_attachment(track))
        .map(|(index, _)| Row::Stream(crate::model::TrackIndex(index)))
        .collect();

    let tags_rows: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_tags(track))
        .map(|(index, _)| Row::Tags(crate::model::TrackIndex(index)))
        .collect();

    let mut rows = streams_and_chapters;
    if !rows.is_empty() && !attachments.is_empty() {
        rows.push(Row::AttachmentsRule);
    }
    rows.extend(attachments);

    if !tags_rows.is_empty() {
        rows.push(Row::TagsCaptions);
        rows.extend(tags_rows);
    }
    rows
}

/// Planned state transition produced by [`App::plan`], unifying [`App::effect_of`] and [`App::act`].
#[derive(Debug, Clone, PartialEq)]
enum Transition {
    Quit,
    Ask(Request),
    Focus(Focus),
    SelectCell(crate::layout::Column),
    Move(Movement),
    PointCell(usize, crate::layout::Column),
    ActivateCell(usize, crate::layout::Column),
    ScrollTo(Pane, usize),
    Message(String),
    BeginOpening(Opens),
    BeginSaving,
    BeginDestination,
    BeginNamePrompt,
    BeginPropertyPrompt,
    ConfirmOverwrite,
    BeginHelp,
    CycleLog,
}

impl Transition {
    fn into_effect(self) -> Effect {
        match self {
            Self::Quit => Effect::Stop,
            Self::Ask(request) => Effect::Ask(request),
            Self::Focus(_)
            | Self::SelectCell(_)
            | Self::Move(_)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::ScrollTo(..)
            | Self::Message(_)
            | Self::BeginOpening(_)
            | Self::BeginSaving
            | Self::BeginDestination
            | Self::BeginNamePrompt
            | Self::BeginPropertyPrompt
            | Self::ConfirmOverwrite
            | Self::BeginHelp
            | Self::CycleLog => Effect::Local,
        }
    }
}

impl App {
    pub fn track_at(&self, row: usize) -> Option<&crate::model::Track> {
        self.state.track(self.rows().get(row)?.track()?)
    }

    pub fn current_track(&self) -> Option<&crate::model::Track> {
        self.track_at(self.tracks.cursor())
    }

    pub fn source_file(&self) -> Option<&str> {
        self.current_track()?.file.as_deref()
    }

    pub fn is_available(&self, action: Action) -> bool {
        self.effect_of(action) != Effect::Nothing
    }

    fn has_content(&self, pane: Pane) -> bool {
        match pane {
            Pane::Files => self.facts.open(),
            Pane::Tracks => !self.rows().is_empty(),
            Pane::Properties => self.current_track().is_some(),
        }
    }

    fn focus_has_content(&self, focus: Focus) -> bool {
        match focus {
            Focus::Destination => self.facts.destination().is_some(),
            _ => self.has_content(Pane::of(focus)),
        }
    }

    fn next_focus(&self, direction: Direction) -> Option<Focus> {
        let ring = [
            Focus::Files,
            Focus::Tracks,
            Focus::Properties,
            Focus::Destination,
        ];
        let here = ring.iter().position(|&focus| focus == self.focus)?;

        (1..ring.len())
            .map(|step| match direction {
                Direction::Down => ring[(here + step) % ring.len()],
                Direction::Up => ring[(here + ring.len() - step) % ring.len()],
            })
            .find(|&focus| self.focus_has_content(focus))
    }

    fn properties_limit(&self) -> usize {
        self.properties.limit()
    }

    /// Resolves vertical arrow movement within the focused pane or across pane edges.
    fn movement(&self, direction: Direction) -> Option<Movement> {
        match (self.focus, direction) {
            (Focus::Properties, Direction::Up)
                if self.property_lines.iter().any(Option::is_some) =>
            {
                self.property_lines[..self.properties.cursor()]
                    .iter()
                    .rposition(Option::is_some)
                    .map(|index| Movement::To {
                        focus: Focus::Properties,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        (self.properties.scroll() > 0).then_some(Movement::Scroll(direction, 1))
                    })
                    .or_else(|| {
                        self.facts.open().then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    })
            }
            (Focus::Properties, Direction::Down)
                if self.property_lines.iter().any(Option::is_some) =>
            {
                self.property_lines
                    .iter()
                    .enumerate()
                    .skip(self.properties.cursor() + 1)
                    .find(|(_, property)| property.is_some())
                    .map(|(index, _)| Movement::To {
                        focus: Focus::Properties,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        (self.properties.scroll() < self.properties_limit())
                            .then_some(Movement::Scroll(direction, 1))
                    })
                    .or_else(|| {
                        self.focus_has_content(Focus::Destination)
                            .then_some(Movement::Focus(Focus::Destination))
                    })
            }

            (Focus::Properties, Direction::Up) if self.properties.scroll() > 0 => {
                Some(Movement::Scroll(direction, 1))
            }
            (Focus::Properties, Direction::Up) => self.facts.open().then(|| Movement::To {
                focus: Focus::Files,
                index: self.state.files.len() - 1,
                take_focus: true,
            }),
            (Focus::Properties, Direction::Down) => (self.properties.scroll()
                < self.properties_limit())
            .then_some(Movement::Scroll(direction, 1))
            .or_else(|| {
                self.focus_has_content(Focus::Destination)
                    .then_some(Movement::Focus(Focus::Destination))
            }),

            (Focus::Tracks, Direction::Up) => {
                let rows = self.rows();
                (0..self.tracks.cursor())
                    .rev()
                    .find(|&i| rows[i].is_selectable())
                    .map(|index| Movement::To {
                        focus: Focus::Tracks,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.facts.open().then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    })
            }

            (Focus::Tracks, Direction::Down) => {
                let rows = self.rows();
                (self.tracks.cursor() + 1..rows.len())
                    .find(|&i| rows[i].is_selectable())
                    .map(|index| Movement::To {
                        focus: Focus::Tracks,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.focus_has_content(Focus::Destination)
                            .then_some(Movement::Focus(Focus::Destination))
                    })
            }

            (Focus::Files, Direction::Down)
                if self.files.cursor() + 1 >= self.state.files.len() =>
            {
                match self.column {
                    Side::Left => (!self.rows().is_empty())
                        .then_some(Movement::To {
                            focus: Focus::Tracks,
                            index: 0,
                            take_focus: true,
                        })
                        .or_else(|| {
                            self.focus_has_content(Focus::Destination)
                                .then_some(Movement::Focus(Focus::Destination))
                        }),
                    Side::Right => self
                        .current_track()
                        .is_some()
                        .then_some(Movement::PropertiesEdge(Direction::Up))
                        .or_else(|| {
                            self.focus_has_content(Focus::Destination)
                                .then_some(Movement::Focus(Focus::Destination))
                        }),
                }
            }
            (Focus::Files, Direction::Down) => Some(Movement::To {
                focus: Focus::Files,
                index: self.files.cursor() + 1,
                take_focus: true,
            }),

            (Focus::Files, Direction::Up) => (self.files.cursor() > 0).then(|| Movement::To {
                focus: Focus::Files,
                index: self.files.cursor() - 1,
                take_focus: true,
            }),

            (Focus::Destination, Direction::Up) => match self.column {
                Side::Left => (!self.rows().is_empty())
                    .then(|| Movement::To {
                        focus: Focus::Tracks,
                        index: self.rows().len() - 1,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.facts.open().then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    }),
                Side::Right => self
                    .current_track()
                    .is_some()
                    .then_some(Movement::PropertiesEdge(Direction::Down))
                    .or_else(|| {
                        self.facts.open().then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    }),
            },
            (Focus::Destination, Direction::Down) => None,
        }
    }

    const WHEEL: usize = 3;

    fn pointing(&self, pane: Pane, row: Option<usize>) -> Option<Movement> {
        if !self.has_content(pane) {
            return None;
        }

        let index = match pane {
            Pane::Files => row
                .filter(|&row| row < self.state.files.len())
                .unwrap_or(self.files.cursor()),
            Pane::Tracks => {
                if let Some(r) = row {
                    if r < self.rows().len() {
                        if !self.rows()[r].is_selectable() {
                            return None;
                        }
                        r
                    } else {
                        self.tracks.cursor()
                    }
                } else {
                    self.tracks.cursor()
                }
            }
            Pane::Properties => row
                .filter(|&row| self.property_lines.get(row).is_some_and(Option::is_some))
                .or_else(|| {
                    self.property_lines
                        .get(self.properties.cursor())
                        .is_some_and(Option::is_some)
                        .then(|| self.properties.cursor())
                })
                .or_else(|| self.property_lines.iter().position(Option::is_some))
                .unwrap_or(self.properties.scroll()),
        };

        let unmoved = self.focus == pane.focus()
            && match pane {
                Pane::Files => index == self.files.cursor(),
                Pane::Tracks => index == self.tracks.cursor(),
                Pane::Properties => index == self.properties.cursor(),
            };

        (!unmoved).then_some(Movement::To {
            focus: pane.focus(),
            index,
            take_focus: true,
        })
    }

    fn can_point_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        self.can_activate_cell(row, column)
            && (self.focus != Focus::Tracks
                || self.tracks.cursor() != row
                || self.cell.map(Cell::column) != Some(column))
    }

    fn can_activate_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        match self.rows().get(row).copied() {
            Some(Row::TagsCaptions) => column == crate::layout::Column::Copy,
            Some(Row::Stream(_) | Row::Tags(_)) => self
                .track_at_row(row)
                .is_some_and(|track| column.is_editable_for(track)),
            Some(Row::AttachmentsRule) | None => false,
        }
    }

    fn point_cell(&mut self, row: usize, column: crate::layout::Column) {
        if let Some(movement) = self.pointing(Pane::Tracks, Some(row)) {
            self.apply(movement);
        }
        self.cell = Some(Cell(column));
        self.preferred = Some(column);
    }

    fn scrolling(&self, pane: Pane, offset: usize) -> bool {
        let (track_rows, file_rows) = self.showing;

        match pane {
            Pane::Files => {
                (file_rows > 0)
                    && (offset.min(self.state.files.len().saturating_sub(file_rows))
                        != self.files.offset())
            }
            Pane::Tracks => {
                (track_rows > 0)
                    && (offset.min(self.rows().len().saturating_sub(track_rows))
                        != self.tracks.offset())
            }
            Pane::Properties => offset.min(self.properties_limit()) != self.properties.scroll(),
        }
    }

    fn wheeling(&self, pane: Pane, direction: Direction) -> Option<Movement> {
        let step = |cursor: usize, len: usize| -> Option<usize> {
            let target = match direction {
                Direction::Up => cursor.saturating_sub(Self::WHEEL),
                Direction::Down => (cursor + Self::WHEEL).min(len.saturating_sub(1)),
            };
            (target != cursor).then_some(target)
        };

        match pane {
            Pane::Files => {
                step(self.files.cursor(), self.state.files.len()).map(|index| Movement::To {
                    focus: Focus::Files,
                    index,
                    take_focus: false,
                })
            }
            Pane::Tracks => {
                step(self.tracks.cursor(), self.rows().len()).map(|index| Movement::To {
                    focus: Focus::Tracks,
                    index,
                    take_focus: false,
                })
            }
            Pane::Properties => {
                let room = match direction {
                    Direction::Up => self.properties.scroll() > 0,
                    Direction::Down => self.properties.scroll() < self.properties_limit(),
                };
                room.then_some(Movement::Scroll(direction, Self::WHEEL))
            }
        }
    }

    fn apply(&mut self, movement: Movement) {
        match movement {
            Movement::Scroll(Direction::Up, lines) => self.properties.scroll_by(-(lines as isize)),
            Movement::Scroll(Direction::Down, lines) => self.properties.scroll_by(lines as isize),
            Movement::Focus(focus) => self.look_at(focus),
            Movement::PropertiesEdge(Direction::Up) => {
                self.properties.scroll_to(0);
                let top = self
                    .property_lines
                    .iter()
                    .position(Option::is_some)
                    .unwrap_or(0);
                self.properties.place(top);
                self.look_at(Focus::Properties);
            }
            Movement::PropertiesEdge(Direction::Down) => {
                self.properties.scroll_to(self.properties_limit());
                let bottom = self
                    .property_lines
                    .iter()
                    .rposition(Option::is_some)
                    .unwrap_or_else(|| self.properties.scroll());
                self.properties.place(bottom);
                self.look_at(Focus::Properties);
            }
            Movement::To {
                focus,
                index,
                take_focus,
            } => {
                if take_focus {
                    self.look_at(focus);
                }
                if focus == Focus::Tracks && index != self.tracks.cursor() {
                    self.properties.scroll_to(0);
                    self.properties.place(0);
                    self.property_lines.clear();
                }

                match focus {
                    Focus::Tracks => self.tracks.place(index, self.rows().len()),
                    Focus::Files => self.files.place(index, self.state.files.len()),
                    Focus::Properties => self.properties.place(index),
                    Focus::Destination => unreachable!("the output has no row cursor"),
                }

                self.settle_focus();
            }
        }
    }

    /// Context-dependent delegation when a key acts on a different object in the current pane or row (R6).
    pub fn delegation_of(&self, action: Action) -> Option<Action> {
        match action {
            Action::ClearCell if self.focus == Focus::Files => Some(Action::CloseFile),

            Action::ClearCell if self.on_removable_attachment() => Some(Action::RemoveAttachment),

            Action::ToggleCopy | Action::Edit if self.on_the_tags_captions() => {
                Some(Action::ToggleAllTags)
            }

            Action::ClearCell if self.on_the_tags_captions() && self.any_tags_copied() => {
                Some(Action::ToggleAllTags)
            }

            Action::ClearCell
            | Action::ToggleCopy
            | Action::Edit
            | Action::MoveCursor(_)
            | Action::Reorder(_)
            | Action::CyclePane(_)
            | Action::CrossPane(_)
            | Action::Focus(_)
            | Action::FocusDestination
            | Action::Point(..)
            | Action::PointCell(..)
            | Action::ActivateCell(..)
            | Action::Wheel(..)
            | Action::ScrollPage(..)
            | Action::ScrollTo(..)
            | Action::ToggleAllTags
            | Action::Undo
            | Action::Redo
            | Action::EditDestination
            | Action::EditRow
            | Action::EditColumn
            | Action::CycleLog
            | Action::View
            | Action::CoverArt
            | Action::Mux
            | Action::Encode
            | Action::Open
            | Action::OpenAttachments
            | Action::Save
            | Action::Append
            | Action::ToggleAppended
            | Action::CloseFile
            | Action::RemoveAttachment
            | Action::Help
            | Action::Quit => None,
        }
    }

    fn on_removable_attachment(&self) -> bool {
        self.focus == Focus::Tracks
            && self.cell.map(Cell::column) != Some(crate::layout::Column::Name)
            && self
                .current_track()
                .is_some_and(crate::model::Track::is_external_attachment)
    }

    fn on_the_tags_captions(&self) -> bool {
        (self.focus == Focus::Tracks)
            && (self.rows().get(self.tracks.cursor()) == Some(&Row::TagsCaptions))
    }

    fn any_tags_copied(&self) -> bool {
        self.rows().iter().any(|row| match row {
            Row::Tags(at) => self.state.track(*at).is_some_and(|track| track.copy),
            _ => false,
        })
    }

    /// Contextual status-bar label and availability for `action`.
    pub fn reads_as(&self, action: Action) -> (&'static str, bool) {
        let doing = self.delegation_of(action).unwrap_or(action);

        (self.names(doing), self.is_available(action))
    }

    fn names(&self, action: Action) -> &'static str {
        match action {
            Action::ToggleAppended => {
                match self.file_under_cursor().is_some_and(|file| file.appended) {
                    true => "un-append",
                    false => "append",
                }
            }

            Action::CycleLog => match self.log {
                Log::Viewer { .. } => "hide log",
                Log::Hidden | Log::Line => "show log",
            },

            Action::EditRow => match self.current_track() {
                Some(track) if track.is_chapters() => "edit chapters",
                Some(track) if track.is_tags_row() => "edit tags",
                Some(track) if track.is_attachment() => "edit attachment",
                _ => "edit track",
            },

            Action::ClearCell
                if self.focus == Focus::Tracks
                    && self
                        .current_track()
                        .is_some_and(crate::model::Track::is_overridden) =>
            {
                "restore embedded"
            }

            _ => action.label(),
        }
    }

    /// Single source of truth planning what `action` would do in the current state.
    fn plan(&self, action: Action) -> Option<Transition> {
        if let Some(instead) = self.delegation_of(action) {
            return self.plan(instead);
        }

        match action {
            Action::Quit => Some(Transition::Quit),
            Action::Help => Some(Transition::BeginHelp),

            Action::CyclePane(direction) => self.next_focus(direction).map(Transition::Focus),

            Action::CrossPane(side) => match (self.focus, side) {
                (Focus::Tracks, _) if let Some(column) = self.next_cell(side) => {
                    Some(Transition::SelectCell(column))
                }
                (Focus::Tracks, Side::Right) if self.current_track().is_some() => {
                    Some(Transition::Focus(Focus::Properties))
                }
                (Focus::Properties, Side::Left) => Some(Transition::Focus(Focus::Tracks)),
                _ => None,
            },

            Action::Focus(pane) => {
                let target = pane.focus();
                (self.focus != target && self.focus_has_content(target))
                    .then_some(Transition::Focus(target))
            }
            Action::FocusDestination => (self.focus != Focus::Destination
                && self.focus_has_content(Focus::Destination))
            .then_some(Transition::Focus(Focus::Destination)),

            Action::MoveCursor(direction) => self.movement(direction).map(Transition::Move),
            Action::Point(pane, row) => self.pointing(pane, row).map(Transition::Move),
            Action::PointCell(row, column) => self
                .can_point_cell(row, column)
                .then_some(Transition::PointCell(row, column)),
            Action::ActivateCell(row, column) => self
                .can_activate_cell(row, column)
                .then_some(Transition::ActivateCell(row, column)),
            Action::Wheel(pane, direction) => self.wheeling(pane, direction).map(Transition::Move),

            Action::ScrollPage(direction) if self.focus == Focus::Properties => {
                let room = match direction {
                    Direction::Up => self.properties.scroll() > 0,
                    Direction::Down => self.properties.scroll() < self.properties_limit(),
                };
                room.then(|| {
                    Transition::Move(Movement::Scroll(direction, self.properties.page()))
                })
            }
            Action::ScrollPage(_) => None,

            Action::ScrollTo(pane, offset) => self
                .scrolling(pane, offset)
                .then_some(Transition::ScrollTo(pane, offset)),

            Action::Open => Some(Transition::BeginOpening(Opens::Beside)),
            Action::OpenAttachments => (self.facts.open() && self.supports_cover_art && !self.state.global.webm)
                .then_some(Transition::BeginOpening(Opens::Attachments)),
            Action::Save => self.facts.open().then_some(Transition::BeginSaving),
            Action::Append => self
                .file_under_cursor()
                .map(|file| Transition::BeginOpening(Opens::After(file.id.clone()))),

            Action::CloseFile => self.file_under_cursor().map(|file| {
                Transition::Ask(Request::RemoveFiles {
                    files: vec![file.id.clone()],
                })
            }),

            Action::RemoveAttachment => self.on_removable_attachment().then(|| {
                let track = self
                    .current_track()
                    .expect("on_removable_attachment checks current_track");
                Transition::Ask(Request::RemoveAttachments {
                    attachments: vec![track.id.clone()],
                })
            }),

            Action::ToggleAppended => match self.file_under_cursor() {
                Some(file) if file.appended => Some(Transition::Ask(Request::Detach {
                    file: file.id.clone(),
                })),
                Some(file) if !self.state.has_appended(file) => {
                    self.state.file_above(file).map(|target| {
                        Transition::Ask(Request::Reappend {
                            file: file.id.clone(),
                            target,
                        })
                    })
                }
                _ => None,
            },

            Action::Encode if self.encoding.running() => {
                Some(Transition::Ask(Request::AbortEncode))
            }

            Action::EditRow | Action::EditColumn | Action::Encode
                if self.focus() != Focus::Tracks =>
            {
                None
            }

            Action::EditRow => match self.current_track()? {
                track if track.is_chapters() => Some(Transition::Ask(Request::Externalise(
                    Target::Chapters(track.file.clone()?),
                ))),
                track if track.is_tags_row() => Some(Transition::Ask(Request::Externalise(
                    Target::Tags(track.id.clone()),
                ))),
                track
                    if (track.is_stream() || track.attachment_original_name().is_some())
                        && self
                            .schema
                            .iter()
                            .any(|property| property.applies_to(&track.kind)) =>
                {
                    Some(Transition::Ask(Request::Externalise(Target::Row(
                        track.id.clone(),
                    ))))
                }
                _ => None,
            },

            Action::EditColumn => self
                .column_property()
                .filter(|property| !self.rows_for(property).is_empty())
                .map(|property| Transition::Ask(Request::Externalise(Target::Column(property)))),

            Action::CoverArt => self
                .current_track()
                .filter(|track| {
                    self.supports_cover_art
                        && self.focus() == Focus::Tracks
                        && !self.state.global.webm
                        && track.copy
                        && track.is_cover_image()
                })
                .map(|track| {
                    Transition::Ask(Request::OpenCoverArt { track: track.id.clone() })
                }),

            Action::View => self
                .desktop
                .then(|| self.current_track())
                .flatten()
                .filter(|track| track.is_attachment())
                .map(|track| {
                    Transition::Ask(Request::View {
                        track: track.id.clone(),
                    })
                }),

            Action::Encode => {
                let track = self.encodable()?.id.clone();
                Some(match self.encoders.why() {
                    None => Transition::Ask(Request::ProbeSource { track }),
                    Some(why) => Transition::Message(why),
                })
            }

            Action::ToggleAllTags => {
                let rows: Vec<&crate::model::Track> = self
                    .rows()
                    .iter()
                    .filter_map(|row| match row {
                        Row::Tags(at) => self.state.track(*at),
                        _ => None,
                    })
                    .collect();

                (!rows.is_empty()).then(|| {
                    let copy = !rows.iter().any(|track| track.copy);
                    Transition::Ask(Request::SetCopyMany {
                        tracks: rows.iter().map(|track| track.id.clone()).collect(),
                        copy,
                    })
                })
            }

            Action::Mux if self.state.muxing => Some(Transition::Ask(Request::Abort)),
            Action::Mux => {
                if !self.facts.can_mux() {
                    return None;
                }
                Some(if self.facts.overwrites() {
                    Transition::ConfirmOverwrite
                } else {
                    Transition::Ask(Request::Mux {
                        overwrite: false,
                        allow_incomplete: false,
                    })
                })
            }

            Action::CycleLog => (!self.messages.is_empty()).then_some(Transition::CycleLog),
            Action::EditDestination => self.facts.open().then_some(Transition::BeginDestination),

            Action::ClearCell => {
                if self.focus == Focus::Tracks
                    && let Some(track) = self.current_track().filter(|track| track.is_overridden())
                {
                    return Some(Transition::Ask(Request::ReplaceMetadata {
                        track: track.id.clone(),
                        path: String::new(),
                    }));
                }

                if self.focus == Focus::Properties {
                    let property = self.property_here()?;
                    let track = self.current_track()?;
                    let current = crate::document::current(track, &property.key);

                    return match property.kind.as_str() {
                        "bool" if current == "yes" => {
                            Some(Transition::Ask(self.set_here(&property.key, false.into())))
                        }
                        "string" if !current.is_empty() => Some(Transition::Ask(
                            self.set_here(&property.key, serde_json::Value::String(String::new())),
                        )),
                        "enum" => {
                            let default = property.choices.first()?;
                            (!current.is_empty() && current != *default).then(|| {
                                Transition::Ask(self.set_here(
                                    &property.key,
                                    serde_json::Value::String(default.clone()),
                                ))
                            })
                        }
                        _ => None,
                    };
                }

                let cell = self.cell?;
                let track = self.current_track()?;
                if self.focus != Focus::Tracks || !cell.column().is_editable_for(track) {
                    return None;
                }

                use crate::layout::Column;
                let stream = track.stream();

                match cell.column() {
                    Column::Copy if track.copy => Some(Transition::Ask(Request::SetCopy {
                        track: track.id.clone(),
                        copy: false,
                    })),
                    Column::Language
                        if stream.is_some_and(|stream| stream.language() != "und") =>
                    {
                        Some(Transition::Ask(
                            self.set_here("language", serde_json::Value::String("und".to_owned())),
                        ))
                    }
                    Column::Name
                        if track
                            .attachment_original_name()
                            .is_some_and(|original| track.name_display() != original)
                            || stream.is_some_and(|stream| !stream.name().is_empty()) =>
                    {
                        Some(Transition::Ask(
                            self.set_here("name", serde_json::Value::String(String::new())),
                        ))
                    }
                    Column::Default if stream.is_some_and(|stream| stream.default()) => Some(
                        Transition::Ask(self.set_here("default", serde_json::Value::Bool(false))),
                    ),
                    Column::Forced if stream.is_some_and(|stream| stream.forced()) => Some(
                        Transition::Ask(self.set_here("forced", serde_json::Value::Bool(false))),
                    ),
                    Column::Enabled if stream.is_some_and(|stream| stream.enabled()) => Some(
                        Transition::Ask(self.set_here("enabled", serde_json::Value::Bool(false))),
                    ),
                    _ => None,
                }
            }

            Action::Undo => self.state.undo.can.then_some(Transition::Ask(Request::Undo)),
            Action::Redo => self.state.redo.can.then_some(Transition::Ask(Request::Redo)),

            Action::ToggleCopy => match (self.focus, self.current_track()) {
                (Focus::Tracks, Some(track)) if !track.generated_cover() => {
                    Some(Transition::Ask(Request::SetCopy {
                        track: track.id.clone(),
                        copy: !track.copy,
                    }))
                }
                _ => None,
            },

            Action::Edit => {
                if self.focus == Focus::Destination {
                    return (!self.saving().is_some_and(Saving::is_destination)
                        && self.facts.open())
                    .then_some(Transition::BeginDestination);
                }
                if self.focus == Focus::Properties {
                    let property = self.property_here()?;
                    let track = self.current_track()?;
                    let current = crate::document::current(track, &property.key);

                    return match property.kind.as_str() {
                        "bool" => Some(Transition::Ask(
                            self.set_here(&property.key, serde_json::Value::Bool(current != "yes")),
                        )),
                        "enum" => {
                            let next = property
                                .choices
                                .iter()
                                .position(|choice| choice == &current)
                                .map(|at| (at + 1) % property.choices.len())
                                .unwrap_or(0);
                            property.choices.get(next).map(|choice| {
                                Transition::Ask(self.set_here(
                                    &property.key,
                                    serde_json::Value::String(choice.clone()),
                                ))
                            })
                        }
                        "string" => Some(Transition::BeginPropertyPrompt),
                        _ => None,
                    };
                }

                let cell = self.cell?;
                let track = self.current_track()?;
                if self.focus != Focus::Tracks || !cell.column().is_editable_for(track) {
                    return None;
                }

                use crate::layout::Column;
                let stream = track.stream();

                match cell.column() {
                    Column::Copy => Some(Transition::Ask(Request::SetCopy {
                        track: track.id.clone(),
                        copy: !track.copy,
                    })),
                    Column::Default => stream.map(|stream| {
                        Transition::Ask(self.set_here("default", (!stream.default()).into()))
                    }),
                    Column::Forced => stream.map(|stream| {
                        Transition::Ask(self.set_here("forced", (!stream.forced()).into()))
                    }),
                    Column::Enabled => stream.map(|stream| {
                        Transition::Ask(self.set_here("enabled", (!stream.enabled()).into()))
                    }),
                    Column::Name => Some(Transition::BeginNamePrompt),
                    _ => None,
                }
            }

            Action::Reorder(direction) => match self.focus {
                Focus::Tracks => self.track_step(direction).map(|track| {
                    Transition::Ask(Request::MoveTracks {
                        tracks: vec![track],
                        up: direction == Direction::Up,
                    })
                }),
                Focus::Files => self.file_step(direction).map(|file| {
                    Transition::Ask(Request::MoveFiles {
                        files: vec![file],
                        up: direction == Direction::Up,
                    })
                }),
                Focus::Properties | Focus::Destination => None,
            },
        }
    }

    pub fn effect_of(&self, action: Action) -> Effect {
        self.plan(action)
            .map_or(Effect::Nothing, Transition::into_effect)
    }

    /// Executes `action` and returns any resulting core or sidecar [`Request`].
    pub fn act(&mut self, action: Action) -> Option<Request> {
        self.message = None;

        match self.plan(action)? {
            Transition::Quit => {
                self.running = false;
                None
            }
            Transition::Ask(request) => Some(request),
            Transition::Focus(focus) => {
                self.look_at(focus);
                None
            }
            Transition::SelectCell(column) => {
                self.cell = Some(Cell(column));
                self.preferred = Some(column);
                None
            }
            Transition::Move(movement) => {
                self.apply(movement);
                None
            }
            Transition::PointCell(row, column) => {
                self.point_cell(row, column);
                None
            }
            Transition::ActivateCell(row, column) => {
                self.point_cell(row, column);
                self.act(Action::Edit)
            }
            Transition::ScrollTo(pane, offset) => {
                let (track_rows, file_rows) = self.showing;
                match pane {
                    Pane::Files => {
                        self.files
                            .scroll_to(offset, self.state.files.len(), file_rows)
                    }
                    Pane::Tracks => self.tracks.scroll_to(offset, self.rows().len(), track_rows),
                    Pane::Properties => self.properties.scroll_to(offset),
                }
                None
            }
            Transition::Message(why) => {
                self.message = Some(why);
                None
            }
            Transition::BeginOpening(what) => {
                self.begin_opening(what);
                None
            }
            Transition::BeginSaving => {
                self.begin_saving();
                None
            }
            Transition::BeginDestination => {
                self.begin_destination();
                None
            }
            Transition::BeginNamePrompt => {
                self.begin_prompt();
                None
            }
            Transition::BeginPropertyPrompt => {
                self.begin_property_prompt();
                None
            }
            Transition::ConfirmOverwrite => {
                let global = &self.state.global;
                let path = global
                    .existing_destination
                    .as_deref()
                    .unwrap_or(&global.destination);
                let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
                let question = if global.splitting {
                    format!("{name} exists — overwrite existing split outputs?")
                } else {
                    format!("{name} exists — overwrite it?")
                };
                self.mode = Mode::Confirming(Confirm {
                    question,
                    then: Request::Mux {
                        overwrite: true,
                        allow_incomplete: false,
                    },
                    chosen: None,
                });
                None
            }
            Transition::BeginHelp => {
                self.mode = Mode::Help(Help::default());
                None
            }
            Transition::CycleLog => {
                self.cycle_log();
                None
            }
        }
    }

    fn note_scans(&mut self) {
        let now = std::time::Instant::now();

        for file in &self.state.measuring {
            self.seen_measuring.entry(file.clone()).or_insert(now);
        }
        self.seen_measuring
            .retain(|file, _| self.state.measuring.contains(file));
    }

    /// Files whose background measurement has run past the 300ms spinner grace period.
    pub fn spinning(&self) -> Vec<String> {
        const GRACE: std::time::Duration = std::time::Duration::from_millis(300);

        self.state
            .measuring
            .iter()
            .filter(|file| {
                self.seen_measuring
                    .get(*file)
                    .is_some_and(|seen| seen.elapsed() >= GRACE)
            })
            .cloned()
            .collect()
    }

    pub fn is_busy(&self) -> bool {
        !self.state.measuring.is_empty()
    }

    pub fn set_viewport(
        &mut self,
        track_rows: usize,
        file_rows: usize,
        properties_rows: usize,
        properties_lines: usize,
    ) {
        self.showing = (track_rows, file_rows);
        let properties_changed = self.properties.measured(properties_rows, properties_lines);
        if properties_changed && self.property_lines.iter().any(Option::is_some) {
            self.properties.follow();
        }
        self.follow_cursors(track_rows, file_rows);
    }

    pub fn set_property_lines(&mut self, lines: Vec<Option<String>>) {
        let was = self
            .property_lines
            .get(self.properties.cursor())
            .and_then(Clone::clone);

        self.property_lines = lines;
        let line = was
            .as_ref()
            .and_then(|key| {
                self.property_lines
                    .iter()
                    .position(|property| property.as_ref() == Some(key))
            })
            .or_else(|| {
                (was.is_some() || self.focus == Focus::Properties)
                    .then(|| self.property_lines.iter().position(Option::is_some))
                    .flatten()
            })
            .unwrap_or_else(|| self.properties.cursor());
        if line != self.properties.cursor() {
            self.properties.place(line);
        }
    }

    pub fn property_cursor(&self) -> usize {
        self.properties.cursor()
    }

    fn property_here(&self) -> Option<&crate::wire::Property> {
        if !self.properties.shows(self.properties.cursor()) {
            return None;
        }
        let key = self
            .property_lines
            .get(self.properties.cursor())?
            .as_ref()?;
        self.schema.iter().find(|property| &property.key == key)
    }

    pub fn follow_cursors(&mut self, track_rows: usize, file_rows: usize) {
        let rows = self.rows().len();
        self.tracks.follow(rows, track_rows);
        self.files.follow(self.state.files.len(), file_rows);
    }

    /// Replaces the mirrored [`State`], preserving track and file cursors by ID.
    pub fn adopt(&mut self, state: State) {
        let was_on = self.current_track().map(|track| track.id.clone());
        let file_was_on = self
            .state
            .files
            .get(self.files.cursor())
            .map(|file| file.id.clone());

        self.state = state;
        self.facts = Facts::of(&self.state);
        self.note_scans();

        if let Some(id) = was_on
            && let Some(at) = self.state.position_of(&id)
            && let Some(row) = self.rows().iter().position(|row| row.track() == Some(at))
        {
            let len = self.rows().len();
            self.tracks.place(row, len);
        }

        if let Some(id) = file_was_on
            && let Some(at) = self.state.files.iter().position(|file| file.id == id)
        {
            self.files.place(at, self.state.files.len());
        }

        self.tracks.clamp_into(self.rows().len());
        self.files.clamp_into(self.state.files.len());
        self.settle_focus();
    }

    pub fn mode(&self) -> &Mode {
        &self.mode
    }

    pub fn prompt(&self) -> Option<&Prompt> {
        self.mode.entering()
    }

    pub fn prompt_mut(&mut self) -> Option<&mut Prompt> {
        match &mut self.mode {
            Mode::Entering(prompt) => Some(prompt),
            _ => None,
        }
    }

    fn begin_prompt(&mut self) {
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

    fn begin_destination(&mut self) {
        let shown = self.state.global.destination.clone();
        let path = std::path::Path::new(&shown);
        let directory = path
            .parent()
            .map_or_else(crate::paths::current_directory, |parent| {
                let parent = parent.to_string_lossy();
                match parent.as_ref() {
                    "" | "." => crate::paths::current_directory(),
                    "/" => "/".to_owned(),
                    _ => format!("{parent}/"),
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
            directory_error: None,
            creating: None,
            typed: false,
            spot: Spot::Field,
        };
        field.relist();
        self.mode = Mode::Saving(field);
    }

    fn begin_property_prompt(&mut self) {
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

    pub fn confirm_incomplete_mux(&mut self, overwrite: bool) {
        self.mode = Mode::Confirming(Confirm {
            question: "An input may be incomplete. Recover the available data?".to_owned(),
            then: Request::Mux {
                overwrite,
                allow_incomplete: true,
            },
            chosen: None,
        });
    }

    pub fn answer(&mut self, yes: bool) -> Option<Request> {
        let Mode::Confirming(confirm) = std::mem::take(&mut self.mode) else {
            return None;
        };

        yes.then_some(confirm.then)
    }

    /// Dispatches a keystroke to whichever modal surface currently owns the keyboard.
    pub fn key_in_modal(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        match &self.mode {
            Mode::Confirming(_) => self.key_in_confirm(key, modifiers),
            Mode::Opening(_) => self.key_in_opening(key, modifiers),
            Mode::Saving(_) => self.key_in_saving(key, modifiers),
            Mode::Encoding(_) => self.key_in_encode(key, modifiers),
            Mode::CoverArt(_) => {
                let Mode::CoverArt(editor) = &mut self.mode else {
                    return None;
                };
                let (cancelled, request) = editor.key(key, modifiers);
                if cancelled {
                    self.mode = Mode::Browsing;
                }
                request
            }
            Mode::Entering(_) => self.key_in_prompt(key, modifiers),
            Mode::Help(_) => {
                self.key_in_help(key, modifiers);
                None
            }
            Mode::Browsing | Mode::Choosing(_) => None,
        }
    }

    pub fn key_in_help(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) {
        let Mode::Help(help) = &mut self.mode else {
            return;
        };
        let Some(action) = find_surface_action(HELP_KEYS, key, modifiers, |_| true) else {
            return;
        };
        match action {
            HelpAction::Close => self.mode = Mode::Browsing,
            HelpAction::Scroll(direction) => help.step(direction, 1),
            HelpAction::Page(direction) => {
                let page = help.page.max(1);
                help.step(direction, page);
            }
            HelpAction::Jump(end) => help.jump(end),
        }
    }

    pub fn set_help_viewport(&mut self, rows: usize, max_scroll: usize) {
        if let Mode::Help(help) = &mut self.mode {
            help.set_viewport(rows, max_scroll);
        }
    }

    pub fn scroll_help(&mut self, direction: Direction, lines: usize) {
        if let Mode::Help(help) = &mut self.mode {
            help.step(direction, lines);
        }
    }

    pub fn close_help(&mut self) {
        if matches!(self.mode, Mode::Help(_)) {
            self.mode = Mode::Browsing;
        }
    }

    pub fn start_cover_art(&mut self, catalog: crate::wire::CoverCatalog, track: &str) -> bool {
        if let Some(editor) = crate::cover_session::Editing::open(catalog, track) {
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

    pub fn key_in_confirm(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.confirming()?;
        let action = find_surface_action(CONFIRM_KEYS, key, modifiers, |_| true)?;

        match action {
            ConfirmAction::Yes => self.answer(true),
            ConfirmAction::No => self.answer(false),
            ConfirmAction::Step(right) => {
                if let Mode::Confirming(confirm) = &mut self.mode {
                    confirm.step(right);
                }
                None
            }
            ConfirmAction::Activate => self
                .mode
                .confirming()
                .and_then(Confirm::chosen)
                .and_then(|yes| self.answer(yes)),
        }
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
                | PromptAction::Delete
                | PromptAction::Step(_)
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

    pub fn learn_encoders(&mut self, encoders: Encoders) {
        self.encoders = encoders;
    }

    pub fn encoding(&self) -> Option<&Encode> {
        self.mode.encoding()
    }

    fn begin_opening(&mut self, what: Opens) {
        let query = self
            .opened_in
            .clone()
            .unwrap_or_else(crate::paths::current_directory);

        let media = if matches!(what, Opens::Attachments) {
            std::collections::HashSet::new()
        } else {
            self.media.clone()
        };
        self.mode = Mode::Opening(Opening::new(query, what, OpeningFiles::Media(media)));
    }

    pub fn opening(&self) -> Option<&Opening> {
        self.mode.opening()
    }

    fn begin_saving(&mut self) {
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
            directory_error: None,
            creating: None,
            typed: false,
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

        let field = self.mode.saving()?;
        self.message = None;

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
                    SavingAction::Sideways(right) => field.sideways(right),
                    SavingAction::Cycle(forwards) => field.cycle(forwards),
                    SavingAction::Jump(end) => field.jump_caret(end),
                    SavingAction::Clear => field.clear(),
                    SavingAction::Backspace => field.backspace(),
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
            self.message = Some("there is no directory here to create one in".to_owned());
        }
    }

    fn upwards_in_saving(&mut self) -> bool {
        let Mode::Saving(field) = &mut self.mode else {
            return false;
        };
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
            self.opened_in = Some(field.directory().to_owned());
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
            SavingTarget::Save => self.commit_saving(),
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
                self.commit_saving()
            }
        }
    }

    fn commit_saving(&mut self) -> Option<Request> {
        let field = self.mode.saving()?;

        if let Some(error) = field.directory_error() {
            self.message = Some(error.to_owned());
            return None;
        }
        if !field.can_save() {
            self.message = Some(match field.is_destination() {
                true => "give the output a file name".to_owned(),
                false => "give the configuration a file name".to_owned(),
            });
            return None;
        }

        let destination = field.is_destination();
        let path = std::path::Path::new(&crate::paths::expand(field.listing()))
            .join(field.name())
            .to_string_lossy()
            .into_owned();

        self.remember_saving();
        self.mode = Mode::Browsing;

        let (then, path) = match destination {
            true => {
                if path == self.state.global.destination {
                    return None;
                }
                (
                    Request::SetGlobal {
                        key: "destination".to_owned(),
                        value: path.clone(),
                    },
                    path,
                )
            }
            false => {
                let path = crate::paths::configuration_name(&path);
                (Request::SaveConfig { path: path.clone() }, path)
            }
        };

        if std::path::Path::new(&path).exists() {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            let question = match destination {
                true => format!("{name} already exists — overwrite it when muxing?"),
                false => format!("{name} already exists — replace it?"),
            };
            self.mode = Mode::Confirming(Confirm {
                question,
                then,
                chosen: None,
            });
            return None;
        }

        Some(then)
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

        if name.is_empty() || matches!(name.as_str(), "." | "..") || name.contains('/') {
            return refuse(field, "enter one directory name");
        }

        let target = std::path::Path::new(&crate::paths::expand(field.listing())).join(&name);
        match std::fs::create_dir(&target) {
            Ok(()) => {
                let into = format!("{}{name}/", field.listing());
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

    pub fn key_in_opening(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        use crossterm::event::{KeyCode, KeyModifiers};

        self.mode.opening()?;
        self.message = None;

        let Some(action) = find_surface_action(OPENING_KEYS, key, modifiers, |_| true) else {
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
        let Some(entry) = field.chosen().cloned() else {
            return false;
        };

        if let Some(path) = field.absolute(&entry) {
            match field.marked.iter().position(|marked| *marked == path) {
                Some(at) => {
                    field.marked.remove(at);
                }
                None => field.marked.push(path),
            }
        }

        field.step(true);

        true
    }

    fn unmark_all_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };

        !std::mem::take(&mut field.marked).is_empty()
    }

    fn remember_opening(&mut self) {
        let Some(field) = self.mode.opening() else {
            return;
        };

        self.opened_in = field
            .query()
            .rfind('/')
            .map(|cut| field.query()[..=cut].to_owned());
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
        let Mode::Opening(field) = &mut self.mode else {
            return None;
        };
        if field.walk_if_directory() {
            return None;
        }

        self.remember_opening();

        let Mode::Opening(field) = std::mem::take(&mut self.mode) else {
            return None;
        };

        let path = field.chosen_path();

        if path.is_empty() {
            return None;
        }

        if crate::paths::is_configuration(&path) && matches!(field.what, Opens::Beside) {
            if !self.facts.open() {
                return Some(Request::OpenConfig { path });
            }

            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            self.mode = Mode::Confirming(Confirm {
                question: format!("{name} replaces everything open — continue?"),
                then: Request::OpenConfig { path },
                chosen: None,
            });

            return None;
        }

        let paths = match field.marked.is_empty() {
            true => vec![path],
            false => field.marked.clone(),
        };

        Some(match field.what {
            Opens::Beside => Request::AddFiles { paths },
            Opens::Attachments => Request::AddAttachments { paths },
            Opens::After(target) => Request::AppendFiles { paths, target },
        })
    }

    /// Track ID to move when another ordered stream exists in `direction`.
    fn track_step(&self, direction: Direction) -> Option<String> {
        let track = self.current_track()?;
        let ordered: Vec<&crate::model::Track> = self
            .state
            .tracks
            .iter()
            .filter(|track| track.has_a_place_in_the_order())
            .collect();
        let at = ordered.iter().position(|other| other.id == track.id)?;

        match direction {
            Direction::Up if at > 0 => Some(track.id.clone()),
            Direction::Down if at + 1 < ordered.len() => Some(track.id.clone()),
            Direction::Up | Direction::Down => None,
        }
    }

    /// File ID to move when a step in `direction` stays within the file's sibling band.
    fn file_step(&self, direction: Direction) -> Option<String> {
        let file = self.state.files.get(self.files.cursor())?;

        let band: Vec<&crate::model::File> = self
            .state
            .files
            .iter()
            .filter(|other| other.appended_to == file.appended_to)
            .collect();
        let at = band.iter().position(|other| other.id == file.id)?;

        let room = match direction {
            Direction::Up => at > 0,
            Direction::Down => at + 1 < band.len(),
        };

        room.then(|| file.id.clone())
    }

    /// Index within the current file's sibling band corresponding to screen `row`.
    pub fn band_position(&self, row: usize) -> Option<usize> {
        let file = self.state.files.get(self.files.cursor())?;
        let members = self
            .state
            .files
            .iter()
            .enumerate()
            .filter(|(_, other)| other.appended_to == file.appended_to)
            .map(|(at, _)| at);

        Some(
            members
                .take_while(|at| *at <= row)
                .count()
                .saturating_sub(1),
        )
    }

    pub fn file_under_cursor(&self) -> Option<&crate::model::File> {
        match self.focus == Focus::Files {
            true => self.state.files.get(self.files.cursor()),
            false => None,
        }
    }

    /// Standalone audio track under the cursor eligible for re-encoding.
    fn encodable(&self) -> Option<&crate::model::Track> {
        match self.rows().get(self.tracks.cursor()) {
            Some(Row::Stream(at)) => self.state.track(*at).filter(|track| {
                track.kind == "audio"
                    && track.stream().is_some_and(|stream| !stream.appended())
                    && !self.state.tracks.iter().any(|other| {
                        other.stream().and_then(|stream| stream.appended_to())
                            == Some(track.id.as_str())
                    })
            }),
            _ => None,
        }
    }

    pub fn pending_encode(&self) -> Option<&Pending> {
        self.pending_encode.as_ref()
    }

    pub fn expect_encode(&mut self, track: String, output: String) {
        self.pending_encode = Some(Pending { track, output });
    }

    pub fn took_encode(&mut self) -> Option<Pending> {
        self.pending_encode.take()
    }

    pub fn encoded(&mut self, made: String, from: String) {
        self.encoded_from.insert(made.clone(), from);

        if let Some(at) = self.rows().iter().position(|row| {
            row.track()
                .and_then(|at| self.state.track(at))
                .map(|track| track.id.as_str())
                == Some(made.as_str())
        }) {
            let rows = self.rows().len();
            self.tracks.move_to(at, rows, rows);
        }
    }

    pub fn made_from(&self, track: &str) -> Option<&str> {
        self.encoded_from.get(track).map(String::as_str)
    }

    pub fn no_encoder(&self) -> Option<String> {
        self.encoders.why()
    }

    pub fn open_encode(&mut self, source: Source) {
        let Some(track) = self.encodable() else {
            return;
        };

        let language = track
            .stream()
            .map(|stream| stream.language().to_owned())
            .unwrap_or_default();
        let codec = track.codec_display();
        let subject = match (language.is_empty(), codec.is_empty()) {
            (false, false) => format!("{language} \u{b7} {codec}"),
            (false, true) => language,
            (true, false) => codec,
            (true, true) => track.id.clone(),
        };

        self.mode = Mode::Encoding(Encode {
            track: track.id.clone(),
            subject,
            every: self.encoders.ready().unwrap_or_default().to_vec(),
            all: false,
            at: 0,
            bitrates: source.ladder(),
            bitrate_at: source.default_rung(),
            source,
        });
    }

    pub fn step_encode(&mut self, down: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step(down);
                true
            }
            _ => false,
        }
    }

    pub fn key_in_encode(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.encoding()?;
        let action = find_surface_action(ENCODE_KEYS, key, modifiers, |_| true)?;

        self.message = None;

        match action {
            EncodeAction::Move(down) => {
                self.step_encode(down);
            }
            EncodeAction::Jump(end) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.jump(end);
                }
            }
            EncodeAction::Page(down) => {
                if let Mode::Encoding(setup) = &mut self.mode {
                    setup.page(down);
                }
            }
            EncodeAction::Rate(right) => {
                self.rate_encode(right);
            }
            EncodeAction::Widen => {
                self.widen_encode();
            }
            EncodeAction::Cancel => self.stop_encoding(),
            EncodeAction::Start => return self.commit_encode(),
        }

        None
    }

    pub fn rate_encode(&mut self, right: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step_rate(right);
                true
            }
            _ => false,
        }
    }

    pub fn widen_encode(&mut self) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.widen();
                true
            }
            _ => false,
        }
    }

    pub fn stop_encoding(&mut self) {
        self.mode = Mode::Browsing;
    }

    pub fn commit_encode(&mut self) -> Option<Request> {
        let Mode::Encoding(setup) = std::mem::take(&mut self.mode) else {
            return None;
        };
        let codec = setup.choices().get(setup.at)?.name.clone();
        let takes = setup.takes_bitrate();
        let bitrate = takes.then(|| format!("{}k", setup.bitrate()));

        Some(Request::Encode {
            track: setup.track,
            bitrate,
            codec,
        })
    }

    fn set_here(&self, property: &str, value: serde_json::Value) -> Request {
        Request::SetTrack {
            tracks: self.selected(),
            property: property.to_owned(),
            value,
        }
    }

    pub fn selected(&self) -> Vec<String> {
        self.current_track()
            .map(|track| vec![track.id.clone()])
            .into_iter()
            .flatten()
            .collect()
    }
}

#[cfg(test)]
mod opening {
    use super::*;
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
            at: 0,
            row_chosen: false,
            what: Opens::Beside,
            files: OpeningFiles::Media(std::collections::HashSet::new()),
            marked: Vec::new(),
        }
    }

    fn pure_saving(matches: Vec<crate::paths::Entry>) -> Saving {
        let mut field = Saving {
            purpose: SavingPurpose::Configuration,
            directory: "/synthetic/".to_owned(),
            name: "job.mtxcfg".to_owned(),
            field: TextField::with_value("job.mtxcfg"),
            matches,
            directory_error: None,
            creating: None,
            typed: false,
            spot: Spot::Field,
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

                // Every zone the selection can be in is one the box draws: a row within the listing, or a button within the set beside it.
                prop_assert_eq!(saving.save_at(), saving.matches.len() + 1);
                match saving.spot {
                    Spot::Field => {}
                    Spot::Row(row) => prop_assert!(row < saving.list_rows()),
                    Spot::Button(button) => prop_assert!(button < saving.actions()),
                }

                match saving.target() {
                    SavingTarget::Parent => prop_assert_eq!(saving.spot, Spot::Row(0)),
                    SavingTarget::Save => prop_assert!(
                        matches!(saving.spot, Spot::Field | Spot::Button(0))
                    ),
                    SavingTarget::Entry(entry) => {
                        prop_assert_eq!(saving.spot, Spot::Row(entry + 1));
                        prop_assert!(saving.matches.get(entry).is_some());
                    }
                    SavingTarget::NewDirectory | SavingTarget::CreateDirectory => {
                        prop_assert!(false, "configuration saving grew a destination action")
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
        let Some(Request::AddFiles { paths }) = request else {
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
        let Some(Request::AddFiles { paths }) = request else {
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
            matches!(&beside, Some(Request::AddFiles { paths }) if paths[0].ends_with("part2.mkv")),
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
            matches!(&request, Some(Request::AddFiles { paths }) if paths == &[at.join("not-there.mkv").to_string_lossy()]),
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
}

#[cfg(test)]
mod encoding {
    use super::*;

    fn ffmpeg() -> Encoders {
        Encoders::Ready(vec![
            Encoder {
                name: Some("libopus".to_owned()),
                description: "Opus".to_owned(),
                common: true,
                lossless: false,
            },
            Encoder {
                name: Some("flac".to_owned()),
                description: "FLAC".to_owned(),
                common: true,
                lossless: true,
            },
            Encoder {
                name: Some("aac".to_owned()),
                description: "AAC".to_owned(),
                common: true,
                lossless: false,
            },
            // Off the shortlist, as most of ffmpeg's are.
            Encoder {
                name: Some("adpcm_adx".to_owned()),
                description: "ADX".to_owned(),
                common: false,
                lossless: false,
            },
        ])
    }

    /// A six-channel source at 448k, which is where the reported fault was:
    /// one bitrate for every channel count meant 128k spread over 5.1.
    fn five_one() -> Source {
        Source {
            channels: Some(6),
            bitrate_bps: Some(448_000),
        }
    }

    /// The cursor on the sample's first audio track.
    fn at_audio(encoders: Encoders) -> App {
        let mut app = App::new(crate::preview::sample_state());
        app.learn_encoders(encoders);

        let rows = app.rows().len();
        let at = app
            .rows()
            .iter()
            .position(|row| match row {
                Row::Stream(at) => app
                    .state
                    .track(*at)
                    .is_some_and(|track| track.kind == "audio"),
                _ => false,
            })
            .expect("an audio track");

        app.tracks.move_to(at, rows, rows);
        app
    }

    #[test]
    fn the_key_is_live_only_where_it_can_do_something() {
        let mut app = at_audio(ffmpeg());
        assert_ne!(
            app.effect_of(Action::Encode),
            Effect::Nothing,
            "an audio track with an encoder"
        );

        // Every other row.
        let rows = app.rows().len();
        for at in 0..rows {
            app.tracks.move_to(at, rows, rows);
            let audio = matches!(app.rows()[at], Row::Stream(index) if app.state.track(index).is_some_and(|t| t.kind == "audio"));
            assert_eq!(
                app.effect_of(Action::Encode) == Effect::Nothing,
                !audio,
                "row {at} ({:?}) disagrees with whether it is audio",
                app.rows()[at]
            );
        }
    }

    #[test]
    fn without_an_encoder_the_key_says_so_rather_than_doing_nothing() {
        // The two ways `e` can decline look identical from the outside, and they are not the same problem.
        let mut app = at_audio(Encoders::NoFfmpeg);
        assert_ne!(
            app.effect_of(Action::Encode),
            Effect::Nothing,
            "an audio row still offers the key"
        );

        app.act(Action::Encode);
        assert!(
            app.encoding().is_none(),
            "and does not open a box with nothing in it"
        );
        assert!(
            app.message
                .as_deref()
                .is_some_and(|text| text.contains("ffmpeg")),
            "it explains: {:?}",
            app.message
        );
    }

    #[test]
    fn each_way_of_having_no_encoder_says_a_different_thing() {
        // The fault this type exists for.
        let reasons: Vec<String> = [
            Encoders::Unasked,
            Encoders::Missing(vec!["/nowhere/mtx-encode".to_owned()]),
            Encoders::Unstartable("broken pipe".to_owned()),
            Encoders::NoFfmpeg,
            Encoders::Ready(Vec::new()),
        ]
        .iter()
        .map(|encoders| encoders.why().expect("none of these can encode"))
        .collect();

        for (at, reason) in reasons.iter().enumerate() {
            assert!(
                !reasons[..at].contains(reason),
                "two outcomes give the same message: {reason}"
            );
            // The one thing that made the old message useless.
            assert!(
                !reason.contains(" or "),
                "{reason:?} is not sure what happened"
            );
        }

        assert_eq!(
            ffmpeg().why(),
            None,
            "and a working one has nothing to explain"
        );
    }

    #[test]
    fn a_row_that_is_not_audio_is_dark_with_or_without_an_encoder() {
        for encoders in [Encoders::NoFfmpeg, ffmpeg()] {
            let mut app = at_audio(encoders);
            let rows = app.rows().len();

            for at in 0..rows {
                app.tracks.move_to(at, rows, rows);
                let audio = matches!(app.rows()[at], Row::Stream(index) if app.state.track(index).is_some_and(|t| t.kind == "audio"));

                if !audio {
                    assert_eq!(app.effect_of(Action::Encode), Effect::Nothing, "row {at}");
                }
            }
        }
    }

    #[test]
    fn a_lossless_encoder_takes_no_bitrate() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        let setup = app.encoding().expect("the box");
        assert_eq!(
            setup.choices().len(),
            3,
            "the sidecar's shortlist, and nothing put in front of it -- \"copy\" \
             is what esc means, not a row at the top of every list"
        );
        assert!(
            setup.choices()[0].name.is_some(),
            "the list starts with a real encoder"
        );

        // Onto the lossless one, which has every bit it started with and so no rate to choose.
        let lossless = setup
            .choices()
            .iter()
            .position(|choice| choice.name.as_deref() == Some("flac"))
            .expect("the shortlist has a lossless encoder");

        for _ in 0..lossless {
            app.step_encode(true);
        }
        assert!(!app.encoding().expect("the box").takes_bitrate());

        let held = app.encoding().expect("the box").bitrate();
        app.rate_encode(true);
        assert_eq!(
            app.encoding().expect("the box").bitrate(),
            held,
            "there are no rungs to move along"
        );

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                codec: Some("flac".to_owned()),
                bitrate: None
            }),
            "and it sends no bitrate"
        );
    }

    #[test]
    fn the_bitrate_is_a_ladder_scaled_by_the_channels() {
        // The reported fault, and the worst kind: it did what it was told.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        // libopus leads the list -- no pass-through in front of it any more.
        let setup = app.encoding().expect("the box");
        assert!(setup.takes_bitrate(), "opus takes one");
        assert_eq!(setup.bitrate(), 384, "64k a channel over six channels");
        assert!(
            setup.bitrate_note().contains("6 ch"),
            "it says what the number is made of: {}",
            setup.bitrate_note()
        );

        // Nothing above what the source already is: re-encoding lossy audio upward spends space to keep the artefacts it came with.
        assert!(
            setup.source().ladder().iter().all(|rung| *rung <= 448),
            "the ladder offers more than the source has: {:?}",
            setup.source().ladder()
        );

        // Stereo asks for a third of what 5.1 does, from the same ladder.
        let stereo = Source {
            channels: Some(2),
            bitrate_bps: None,
        };
        assert_eq!(
            stereo.ladder()[stereo.default_rung()],
            128,
            "64k a channel over two"
        );
    }

    #[test]
    fn a_lossless_encoder_is_offered_no_bitrate() {
        // ffmpeg ignores `-b:a` for FLAC, so the field was a control that did nothing -- and the tell was that nobody had asked what the field meant, only whether there was a codec.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.step_encode(true);

        let setup = app.encoding().expect("the box");
        assert_eq!(setup.choices()[setup.at()].name.as_deref(), Some("flac"));
        assert!(!setup.takes_bitrate(), "flac was offered a bitrate");

        assert_eq!(
            app.commit_encode(),
            Some(Request::Encode {
                track: "t2".to_owned(),
                codec: Some("flac".to_owned()),
                bitrate: None
            }),
            "a bitrate was sent for a lossless encoder"
        );
    }

    #[test]
    fn the_bitrate_field_steps_through_the_ladder() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        // No travelling first: the rate belongs to whichever codec is chosen, and the keys that set it are live the moment one is.
        assert!(app.encoding().expect("the box").takes_bitrate());
        // The default is already the top rung here: 64k a channel is 384k, and a 448k source leaves no room above it.
        let was = app.encoding().unwrap().bitrate();

        // Sideways, because the ladder is drawn sideways.
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        assert!(
            app.encoding().unwrap().bitrate() < was,
            "left did not go down the ladder"
        );

        app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            was,
            "and right came back"
        );

        // The ends hold.
        for _ in 0..20 {
            app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
        }
        assert_eq!(
            app.encoding().unwrap().bitrate(),
            192,
            "the bottom rung is 32k a channel"
        );

        // Up and down belong to the codec list and never touch the rate.
        let held = app.encoding().expect("the box").bitrate();
        let on = app.encoding().expect("the box").at();
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        let setup = app.encoding().expect("the box");
        assert_ne!(setup.at(), on, "down moves through the codecs");
        assert_eq!(setup.bitrate(), held, "and does not step the ladder");
    }

    #[test]
    fn choosing_a_codec_and_then_its_rate_keeps_the_codec() {
        // The whole job of this box, and the thing it could not do.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        // libopus leads the shortlist, and it is lossy, so it has a rate.
        let wanted = app
            .encoding()
            .and_then(|setup| setup.choices().get(setup.at()).and_then(|c| c.name.clone()))
            .expect("a named encoder");
        assert_eq!(wanted, "libopus", "the fixture's first encoder");

        // And down a rung, with no journey in between: left and right set the rate of whatever the list is on.
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);

        let request = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        let Some(Request::Encode { codec, bitrate, .. }) = request else {
            panic!("enter did not start the job: {request:?}");
        };

        assert_eq!(
            codec,
            Some(wanted.clone()),
            "the codec changed while the rate was being chosen"
        );
        assert!(bitrate.is_some(), "and it carries the rate that was chosen");
    }

    #[test]
    fn the_codec_list_ends_where_it_ends() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        for _ in 0..20 {
            app.step_encode(true);
        }
        assert_eq!(
            app.encoding().expect("the box").at(),
            2,
            "the list does not wrap or run past its end"
        );

        for _ in 0..20 {
            app.step_encode(false);
        }
        assert_eq!(app.encoding().expect("the box").at(), 0, "nor past its top");
    }

    #[test]
    fn a_control_combination_in_the_box_is_not_the_bare_letter() {
        // The box was handed `key.code` and nothing else, so the half of the keystroke saying "ctrl was held" never arrived: ctrl+a widened the encoder list, exactly as ctrl+u once typed a `u` into the path field.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        let narrow = app.encoding().expect("the box is open").choices().len();
        assert!(
            app.encoding().is_some_and(|setup| setup.has_more()),
            "this fixture has nothing held back to widen to"
        );

        app.key_in_encode(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(
            app.encoding().map(|setup| setup.choices().len()),
            Some(narrow),
            "ctrl+a was taken as `a`"
        );

        // And the bare key still does its job, or the fix would be to break it.
        app.key_in_encode(KeyCode::Char('a'), KeyModifiers::NONE);
        assert!(
            app.encoding()
                .is_some_and(|setup| setup.choices().len() > narrow),
            "`a` stopped widening the list"
        );
    }

    #[test]
    fn encoding_is_about_a_row_and_stopping_is_about_the_job() {
        // `e` reads the cursor in the track table, so left ungated it stayed lit in the files pane and would have run ffmpeg on whichever track the table happened to be on -- the same defect `x` and `ctrl+x` were gated for, and the tell that the three are a group.
        let mut app = at_audio(ffmpeg());
        app.set_viewport(10, 10, 10, 10);

        assert!(
            app.is_available(Action::Encode),
            "the fixture should offer it in the table"
        );

        app.look_at(Focus::Files);
        assert!(
            !app.is_available(Action::Encode),
            "e was offered from the files pane"
        );
        app.look_at(Focus::Properties);
        assert!(
            !app.is_available(Action::Encode),
            "e was offered from the properties pane"
        );

        // But stopping one is about the *job*, not about a row, so it works from wherever you are -- and the gate above sits before the arm that answers for it, which is what made this worth a test.
        app.encoding = Encoding::Running {
            percent: Some(20),
            pace: crate::pace::Pace::began_ms_ago(1_000),
        };

        for pane in [Focus::Tracks, Focus::Files, Focus::Properties] {
            app.look_at(pane);
            assert_eq!(
                app.effect_of(Action::Encode),
                Effect::Ask(Request::AbortEncode),
                "a running encode could not be stopped from {pane:?}"
            );
        }
    }

    #[test]
    fn a_keystroke_in_the_box_clears_what_the_last_one_said() {
        // The bug: `act` clears the message on every key, and the box did not go through `act`.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.message = Some("the encoder refused: no such codec".to_owned());

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.message, None, "the stale error survived a keystroke");
    }

    #[test]
    fn a_progress_report_is_what_makes_the_decision() {
        // The wiring, which nothing checked: `Pace::observe` was correct and `Encoding::at` did not call it, so the estimate would never have appeared at all.
        let watched = Encoding::Running {
            percent: Some(4),
            pace: crate::pace::Pace::began_ms_ago(4_000),
        };

        assert_eq!(
            watched.remaining(),
            None,
            "nothing is decided until a report arrives"
        );

        let reported = watched.at(Some(5));
        assert!(
            reported.remaining().is_some(),
            "the report did not make the decision"
        );
    }

    #[test]
    fn a_run_keeps_its_pace_as_it_progresses() {
        // The estimate needs to know when the *run* started, not when the last message arrived.
        let started = Encoding::Idle.at(Some(5));
        let later = started.at(Some(50));

        let (Encoding::Running { pace: first, .. }, Encoding::Running { pace: second, .. }) =
            (started, later)
        else {
            panic!("both should be running");
        };

        assert_eq!(first, second, "the clock restarted mid-run");

        // And a finished run that starts again gets a new one, or the second encode would be estimated from the first one's start.
        let (Encoding::Running { pace: fresh, .. }, _) = (Encoding::Idle.at(Some(5)), ()) else {
            panic!("should be running");
        };
        assert_ne!(fresh.elapsed_ms(), u128::MAX, "a new run has its own clock");
    }

    #[test]
    fn a_running_encode_with_no_percentage_is_still_running() {
        // `Option<u8>` could not say "running, and nobody knows how far", so an encode whose duration ffmpeg had not reported rendered as one that was not happening: no bar at all, on a working process.
        let unknown = Encoding::Idle.at(None);
        assert!(unknown.running(), "a bar with no number is still a bar");
        assert_eq!(unknown.percent(), None);
        assert!(!Encoding::Idle.running());

        // And the key that stops one is live in both.
        for state in [Encoding::Idle.at(None), Encoding::Idle.at(Some(40))] {
            let mut app = at_audio(ffmpeg());
            app.encoding = state;
            assert_eq!(
                app.effect_of(Action::Encode),
                Effect::Ask(Request::AbortEncode),
                "{state:?}"
            );
        }
    }

    #[test]
    fn enter_starts_the_job_and_only_that() {
        // It used to advance from the codec and start only from the bitrate, because the rate was otherwise reachable only by knowing to press tab.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);

        let from_the_codec = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(from_the_codec, Some(Request::Encode { .. })),
            "enter starts the job from the codec: {from_the_codec:?}"
        );

        // And from the rate, with the same key meaning the same thing.
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);

        let from_the_rate = app.key_in_encode(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            matches!(from_the_rate, Some(Request::Encode { .. })),
            "and after setting a rate: {from_the_rate:?}"
        );
    }

    #[test]
    fn escape_sends_nothing() {
        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.stop_encoding();

        assert!(app.encoding().is_none());
        assert_eq!(
            app.commit_encode(),
            None,
            "a closed box has nothing to send"
        );
    }

    #[test]
    fn keyboard_navigation_in_encode() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let encoders: Vec<Encoder> = (0..25)
            .map(|i| Encoder {
                name: Some(format!("codec_{i:02}")),
                description: format!("Codec {i}"),
                common: true,
                lossless: false,
            })
            .collect();
        let mut app = at_audio(Encoders::Ready(encoders));
        app.open_encode(five_one());

        assert_eq!(app.encoding().unwrap().at(), 0);

        // PageDown steps by 10 rows
        app.key_in_encode(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 10);

        app.key_in_encode(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 20);

        // End jumps to last (24)
        app.key_in_encode(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 24);

        // PageUp steps back by 10 rows
        app.key_in_encode(KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 14);

        // Home jumps to first (0)
        app.key_in_encode(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.encoding().unwrap().at(), 0);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn app_with(files: usize, tracks: &[&str]) -> App {
        let files: Vec<String> = (0..files)
            .map(|i| format!(r#"{{"id":"f{i}","fileName":"/f{i}.mkv"}}"#))
            .collect();
        let tracks: Vec<String> = tracks
            .iter()
            .enumerate()
            .map(|(i, kind)| {
                format!(r#"{{"id":"t{i}","type":"{kind}","copy":true,"enabled":true,"file":"f0"}}"#)
            })
            .collect();

        let json = format!(
            r#"{{"global":{{}},"files":[{}],"tracks":[{}]}}"#,
            files.join(","),
            tracks.join(",")
        );

        App::new(serde_json::from_str(&json).expect("the fixture should parse"))
    }

    #[test]
    fn a_viewport_cannot_be_put_into_a_state_the_screen_could_not_draw() {
        // What the properties used to assert, now asserted of the type that holds it -- and there is no other way in: cursor and offset are private, and every method that moves either ends by settling both.
        let mut view = Viewport::default();

        // Past the end of the list is not reachable, however it is asked for.
        view.move_to(99, 5, 3);
        assert_eq!(view.cursor(), 4, "clamped to the last row");
        assert!(
            view.cursor() >= view.offset() && view.cursor() < view.offset() + 3,
            "and on screen"
        );

        // A list that shrinks under the cursor takes it with it.
        view.follow(2, 3);
        assert!(view.cursor() < 2);
        assert_eq!(
            view.offset(),
            0,
            "with nothing scrolled off a list that fits"
        );

        // An empty list has nowhere to point.
        view.follow(0, 3);
        assert_eq!((view.cursor(), view.offset()), (0, 0));

        // Scrolled deep, then given a taller window: no blank rows below while there is content above.
        let mut deep = Viewport::default();
        deep.move_to(40, 50, 5);
        deep.follow(50, 30);
        assert_eq!(
            deep.offset(),
            20,
            "the window sits against the end of the list"
        );
    }

    #[test]
    fn walking_a_long_list_moves_the_window_only_when_it_has_to() {
        // Reported as the scrollbar jiggling: it moved on keypresses where nothing on screen should have.
        const ROWS: usize = 6;
        let mut app = app_with(1, &["audio"; 40]);

        // One frame, as the loop draws it: the height arrives, then the window settles, then the screen is drawn from what it settled on.
        let frame = |app: &mut App| {
            app.set_viewport(ROWS, 3, 10, 10);
            (app.tracks.cursor(), app.tracks.offset())
        };

        // Down to the fold and one past it.
        for _ in 0..ROWS - 1 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            frame(&mut app),
            (ROWS - 1, 0),
            "the window moved before it had to"
        );

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            frame(&mut app),
            (ROWS, 1),
            "the window did not follow the cursor off the bottom"
        );

        // Deeper in, and then back up.
        for _ in 0..6 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        let (cursor, offset) = frame(&mut app);
        assert_eq!((cursor, offset), (12, 7));

        for step in 1..ROWS {
            app.act(Action::MoveCursor(Direction::Up));
            assert_eq!(
                frame(&mut app),
                (cursor - step, offset),
                "the window moved while the cursor was still inside it, {step} rows up"
            );
        }

        // Only when the cursor reaches the top row does the window come with it.
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            frame(&mut app),
            (offset - 1, offset - 1),
            "the window did not follow off the top"
        );
    }

    #[test]
    fn adopting_a_state_is_not_a_reason_to_scroll() {
        // Every edit adopts a state, so a window that re-derived itself on adopt moved the list under the hand of whoever was editing.
        const ROWS: usize = 6;
        let mut app = app_with(1, &["audio"; 40]);
        app.tracks.move_to(20, app.rows().len(), ROWS);
        app.set_viewport(ROWS, 3, 10, 10);

        let before = (app.tracks.cursor(), app.tracks.offset());

        let same = app.state.clone();
        app.adopt(same);
        app.set_viewport(ROWS, 3, 10, 10);

        assert_eq!(
            (app.tracks.cursor(), app.tracks.offset()),
            before,
            "the same state scrolled the list"
        );
    }

    #[test]
    fn down_walks_back_to_the_cell_and_then_out_of_it() {
        // The list is drawn above the cell, so up goes into it and down comes back.
        let mut app = app_with(1, &["audio", "audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Language]);
        app.set_viewport(6, 4, 4, 0);

        let matches: Vec<crate::model::Language> = ["fin", "fij", "fil"]
            .iter()
            .map(|tag| crate::model::Language {
                tag: (*tag).to_owned(),
                name: (*tag).to_owned(),
                common: false,
            })
            .collect();

        assert!(
            app.type_into_cell("fi".to_owned(), matches),
            "the field did not open"
        );
        assert_eq!(
            app.typing().map(|field| field.at()),
            Some(0),
            "it opens on the match beside the cell"
        );

        // Up, into the list.
        app.step_match(true);
        app.step_match(true);
        assert_eq!(app.typing().map(|field| field.at()), Some(2));

        // Down, back towards it, twice -- and the cell is still open both times.
        let at_the_start = app.tracks.cursor();
        assert_eq!(app.down_in_matches(), None, "stepping back is not a commit");
        assert_eq!(app.down_in_matches(), None);
        assert_eq!(
            app.typing().map(|field| field.at()),
            Some(0),
            "it should be back at the nearest match"
        );
        assert_eq!(
            app.tracks.cursor(),
            at_the_start,
            "walking the list moved the table"
        );

        // And once more: out of the cell, onto the next track, with the choice stored on the way.
        let leaving = app.down_in_matches();

        assert!(
            matches!(leaving, Some(Request::SetTrack { .. })),
            "leaving did not store the choice: {leaving:?}"
        );
        assert!(app.typing().is_none(), "the field is still open");
        assert_eq!(
            app.tracks.cursor(),
            at_the_start + 1,
            "it did not move to the next track"
        );
    }

    #[test]
    fn a_click_in_the_open_box_chooses_without_opening() {
        // Selecting, not opening.
        let directory =
            std::env::temp_dir().join(format!("mtx-open-choose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        for name in ["one.mkv", "two.mkv", "three.mkv"] {
            std::fs::write(directory.join(name), []).expect("a fixture file");
        }

        let state: State = serde_json::from_str(&format!(
            r#"{{"global":{{}},"files":[{{"id":"f0","fileName":"{}/one.mkv"}}],"tracks":[]}}"#,
            directory.display()
        ))
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.act(Action::Open);
        assert_eq!(app.mode().opening().expect("open").at(), 0);

        assert!(app.point_in_opening(2), "the click did not choose");
        assert_eq!(
            app.mode().opening().expect("still open").at(),
            2,
            "the box's cursor did not move"
        );
        assert!(app.mode().covers_the_panes(), "choosing closed the box");

        // Clamped rather than trusted: the geometry works the entry out, and the list can be relisted underneath it by the next keystroke.
        assert!(app.point_in_opening(99));
        let field = app.mode().opening().expect("still open");
        assert_eq!(
            field.at(),
            field.matches().len() - 1,
            "a click past the end went past the end"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn dragging_a_scrollbar_moves_the_window_and_takes_the_cursor_along() {
        // The window leads, which is the opposite of everywhere else: the cursor normally moves and the window catches up.
        let mut app = app_with(1, &["video", "audio", "subtitles", "buttons", "chapters"]);
        app.set_viewport(2, 2, 2, 0);

        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.tracks.offset(), 0);

        // Dragged down the list. The cursor was at the top and cannot stay there.
        app.act(Action::ScrollTo(Pane::Tracks, 3));

        assert_eq!(app.tracks.offset(), 3, "the window did not move");
        assert!(
            app.tracks.cursor() >= 3,
            "the cursor was left off the top of the screen"
        );
        assert!(
            app.tracks.cursor() < 3 + 2,
            "the cursor was left off the bottom"
        );

        // Dragged back to where the cursor already is: it stays put, because it is still on screen.
        let resting = app.tracks.cursor();
        app.act(Action::ScrollTo(Pane::Tracks, resting.saturating_sub(1)));
        assert_eq!(
            app.tracks.cursor(),
            resting,
            "the cursor moved when it did not have to"
        );

        // Past the end: the list stops with its last row at the bottom rather than scrolling into blank space.
        app.act(Action::ScrollTo(Pane::Tracks, 99));
        assert_eq!(
            app.tracks.offset(),
            app.rows().len() - 2,
            "it scrolled past the end"
        );

        // And a drag that would change nothing is refused, so a gesture that moves the pointer inside one cell does not report a scroll of zero.
        assert_eq!(
            app.effect_of(Action::ScrollTo(Pane::Tracks, 99)),
            Effect::Nothing
        );
        assert_eq!(
            app.effect_of(Action::ScrollTo(Pane::Tracks, 0)),
            Effect::Local
        );
    }

    #[test]
    fn each_pane_scrolls_on_its_own_bar() {
        let mut app = app_with(6, &["video", "audio"]);
        app.set_viewport(2, 2, 2, 0);

        app.act(Action::ScrollTo(Pane::Files, 3));

        assert_eq!(app.files.offset(), 3, "the files pane did not scroll");
        assert_eq!(app.tracks.offset(), 0, "the tracks pane scrolled with it");
    }

    #[test]
    fn pressing_the_stuck_captions_does_not_scroll_the_list_to_them() {
        // The point of the sticky header: the control stays put.
        let mut app = tagged_app();

        // Scrolled past them, with the cursor down among the tags rows.
        let last = app.rows().len() - 1;
        app.tracks.move_to(last, app.rows().len(), 3);
        app.set_viewport(3, 3, 3, 3);

        let offset = app.tracks.offset();
        let cursor = app.tracks.cursor();
        assert!(
            tags_captions_stuck(&app.rows(), offset),
            "the fixture does not stick the captions"
        );

        // What a click on the tick in the header produces, from `mouse::actions`.
        let effect = app.effect_of(Action::ToggleAllTags);
        assert!(
            matches!(effect, Effect::Ask(Request::SetCopyMany { .. })),
            "the tick did nothing: {effect:?}"
        );

        assert_eq!(app.tracks.offset(), offset, "asking moved the list");
        assert_eq!(app.tracks.cursor(), cursor, "asking moved the cursor");
    }

    #[test]
    fn an_extent_cannot_scroll_past_what_it_measures() {
        let mut extent = Extent::default();
        extent.measured(4, 10);
        assert_eq!(extent.limit(), 6);

        extent.scroll_by(100);
        assert_eq!(extent.scroll(), 6, "clamped to the lines that do not fit");

        extent.scroll_by(-100);
        assert_eq!(extent.scroll(), 0, "and never above the first line");

        // A wider terminal wraps less, so the same text needs fewer lines and the old scroll no longer exists.
        extent.scroll_to(6);
        extent.measured(4, 5);
        assert_eq!(extent.scroll(), 1, "re-clamped by what it now measures");

        // Nothing to scroll at all.
        extent.measured(10, 3);
        assert_eq!((extent.scroll(), extent.limit()), (0, 0));
    }

    #[test]
    fn pressing_u_and_shift_u_reaches_undo_and_redo() {
        // End to end through the keymap, because the test that existed asserted only that `Action::Redo` produces a redo request -- which was true while the key that should have produced the action did not.
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let with = |undo: bool, redo: bool| {
            let json = format!(
                r#"{{"files":[],"tracks":[],"undo":{{"can":{undo},"label":"copy"}},"redo":{{"can":{redo},"label":"copy"}}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        let keymap = crate::keys::default_keymap();
        let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| -> Option<Request> {
            let action = crate::keys::action_for(&keymap, KeyEvent::new(code, modifiers))?;
            app.is_available(action).then(|| app.act(action)).flatten()
        };

        for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
            let mut app = with(false, true);
            assert_eq!(
                press(&mut app, KeyCode::Char('U'), modifiers),
                Some(Request::Redo),
                "shift+U should redo whether or not the terminal reports the shift ({modifiers:?})"
            );
        }

        let mut app = with(true, false);
        assert_eq!(
            press(&mut app, KeyCode::Char('u'), KeyModifiers::NONE),
            Some(Request::Undo)
        );

        // And neither fires when the core says there is nothing to do, so the key is not merely quiet -- it is unavailable, which is what dims it.
        let mut app = with(false, false);
        assert_eq!(
            press(&mut app, KeyCode::Char('u'), KeyModifiers::NONE),
            None
        );
        assert_eq!(
            press(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT),
            None
        );
    }

    #[test]
    fn a_shadowed_key_is_dimmed() {
        use crate::keys;

        let keymap = keys::default_keymap();

        // Lower-case letters are letters while a cell takes text, so every hint bound to one has to stop advertising itself.
        assert!(
            keys::shadowed_by_typing(&keymap, "q"),
            "q is a letter there"
        );
        assert!(
            keys::shadowed_by_typing(&keymap, "x"),
            "and so is the row editor"
        );
        assert!(keys::shadowed_by_typing(&keymap, "u"), "and undo");

        // These are not: no letter is involved, or it is a capital.
        assert!(!keys::shadowed_by_typing(&keymap, "arrows"));
        // The pane entry survives, because the key it answers for is tab.
        assert!(!keys::shadowed_by_typing(&keymap, "f/t/p/d"));
        assert!(
            !keys::shadowed_by_typing(&keymap, "< >"),
            "reordering must survive a field"
        );
        assert!(
            !keys::shadowed_by_typing(&keymap, "U"),
            "and so must the capital ones"
        );
        // A modifier makes ctrl+u a command rather than text.
        assert!(
            !keys::shadowed_by_typing(&keymap, "ctrl+u"),
            "ctrl+u is not a u"
        );
    }

    #[test]
    fn muxing_is_offered_only_when_there_is_something_to_mux() {
        // A key that reports a refusal is a key that should have been dim.
        let with = |destination: &str, copy: bool, muxing: bool| {
            let json = format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                     "tracks":[{{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":{copy}}}],
                     "global":{{"destination":"{destination}"}},
                     "muxing":{muxing}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        assert_eq!(
            with("", true, false).effect_of(Action::Mux),
            Effect::Nothing,
            "nowhere to put it"
        );
        assert_eq!(
            with("/x/out.mkv", false, false).effect_of(Action::Mux),
            Effect::Nothing,
            "nothing to put there"
        );
        assert_eq!(
            with("/x/out.mkv", true, false).effect_of(Action::Mux),
            Effect::Ask(Request::Mux {
                overwrite: false,
                allow_incomplete: false,
            })
        );

        // While one runs, the same key stops it: it is the only thing that key could mean then, and a second mux is what the core refuses anyway.
        assert_eq!(
            with("/x/out.mkv", true, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );

        // Even with nothing to mux -- what is running is running regardless of what the configuration says now.
        assert_eq!(
            with("", false, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );
    }

    #[test]
    fn overwriting_is_asked_about_first() {
        // mkvmerge overwrites without comment, and the destination is usually derived from an input file's name -- so the file about to be replaced is often one you meant to keep.
        let with = |exists: bool| {
            let json = format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                     "tracks":[{{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true}}],
                     "global":{{"destination":"/x/out.mkv","destinationExists":{exists}}}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        // Nothing there: straight to it.
        assert_eq!(
            with(false).effect_of(Action::Mux),
            Effect::Ask(Request::Mux {
                overwrite: false,
                allow_incomplete: false,
            })
        );

        // Something there: a question, and no request until it is answered.
        let mut app = with(true);
        assert_eq!(app.effect_of(Action::Mux), Effect::Local);
        assert!(app.act(Action::Mux).is_none(), "asking must not also do it");

        let question = app
            .mode()
            .confirming()
            .expect("a question")
            .question()
            .to_owned();
        assert!(
            question.contains("out.mkv"),
            "it should name the file: {question:?}"
        );

        // No is no, and asks for nothing.
        assert!(app.answer(false).is_none());
        assert_eq!(
            app.mode(),
            &Mode::Browsing,
            "and the question is gone either way"
        );

        // Yes is the request that was being confirmed -- carried by the question rather than worked out again afterwards.
        app.act(Action::Mux);
        assert_eq!(
            app.answer(true),
            Some(Request::Mux {
                overwrite: true,
                allow_incomplete: false,
            })
        );
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn shift_tab_moves_left_in_the_confirmation_dialog() {
        use crossterm::event::{KeyCode, KeyModifiers};

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            let mut app = App::new(State::default());
            app.confirm_incomplete_mux(false);
            assert_eq!(
                app.key_in_modal(KeyCode::BackTab, modifiers),
                None
            );
            assert_eq!(
                app.mode().confirming().expect("a question").chosen(),
                Some(false),
                "BackTab with {modifiers:?} must choose left button (No)"
            );
        }
    }

    #[test]
    fn shift_tab_cycles_backwards_in_the_save_dialog() {
        use crossterm::event::{KeyCode, KeyModifiers};

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            let directory = tempfile::tempdir().expect("a temporary parent");
            let mut app = App::starting_from(
                crate::preview::sample_state(),
                Some(format!("{}/", directory.path().display())),
            );
            assert_eq!(app.act(Action::Save), None);
            assert_eq!(app.saving().expect("a save dialog").spot, Spot::Field);

            assert_eq!(
                app.key_in_modal(KeyCode::BackTab, modifiers),
                None
            );
            assert_eq!(
                app.saving().expect("a save dialog").spot,
                Spot::Button(0),
                "BackTab with {modifiers:?} must cycle backwards from Field to last button"
            );
        }
    }

    #[test]
    fn backtab_in_open_dialog_is_handled_cleanly() {
        use crossterm::event::{KeyCode, KeyModifiers};

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            let mut app = App::new(crate::preview::sample_state());
            assert_eq!(app.act(Action::Open), None);
            assert!(app.mode().opening().is_some());

            // BackTab in Open dialog should return None, leave dialog open, and not mutate text
            assert_eq!(app.key_in_modal(KeyCode::BackTab, modifiers), None);
            assert!(app.mode().opening().is_some());
        }
    }

    #[test]
    fn repeat_key_events_in_app_and_intent() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            let key = KeyEvent::new_with_kind(KeyCode::Char('d'), KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, false), Intent::Narrow('d'));

            let key = KeyEvent::new_with_kind(KeyCode::Up, KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, true), Intent::Deeper);

            let key = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, true), Intent::Back);

            for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
                let key = KeyEvent::new_with_kind(KeyCode::BackTab, modifiers, kind);
                assert_eq!(Intent::of(key, true), Intent::Leave);
            }
        }
    }

    #[test]
    fn recovery_confirmation_preserves_overwrite_consent() {
        let mut app = App::new(State::default());

        app.confirm_incomplete_mux(false);
        assert!(app.answer(false).is_none());
        assert_eq!(app.mode(), &Mode::Browsing);

        for overwrite in [false, true] {
            app.confirm_incomplete_mux(overwrite);
            assert_eq!(
                app.answer(true),
                Some(Request::Mux {
                    overwrite,
                    allow_incomplete: true,
                })
            );
        }
    }

    #[test]
    fn only_one_thing_has_the_keyboard() {
        // Three options held this: a language field, a prompt, and neither.
        use crate::model::Language;

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Surround"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        assert_eq!(app.mode(), &Mode::Browsing, "nothing has it to begin with");

        // A language field, then a prompt: the field is gone, not hidden.
        app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
        );
        assert!(app.typing().is_some());

        app.act(Action::EditDestination);
        assert!(app.typing().is_none(), "opening the box closes the field");
        assert!(
            app.saving().is_some_and(Saving::is_destination),
            "the destination box did not open"
        );

        // And the other way, including between the two kinds of prompt.
        app.act(Action::Edit);
        assert_eq!(
            app.prompt().map(Prompt::what),
            Some(Editing::Name),
            "one prompt replaces the other"
        );

        app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
        );
        assert!(
            app.prompt().is_none(),
            "opening the field closes the prompt"
        );

        // Leaving one leaves nothing open.
        app.stop_typing();
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn destination_commands_are_handled_in_the_testable_state_machine() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.act(Action::EditDestination);

        // The filename starts ready for typing while the directory remains a navigable list.
        for _ in 0.."/tmp/out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        for character in "/tmp/new.mkv".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }

        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::SetGlobal {
                key: "destination".to_owned(),
                value: "/tmp/new.mkv".to_owned(),
            })
        );
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn destination_can_create_and_enter_a_directory_without_losing_its_filename() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        // The right-hand button and F7 enter the same contained substate.
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.saving().and_then(Saving::creating_directory).is_some());

        // Escape leaves the sub-box and not the surface under it.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            app.saving().is_some(),
            "escape closed the whole destination box"
        );
        assert!(app.saving().and_then(Saving::creating_directory).is_none());
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // A second F7 must not throw away a half-typed name.
        for character in "fin".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(
            app.saving()
                .and_then(Saving::creating_directory)
                .map(DirectoryName::value),
            Some("fin"),
            "F7 restarted a sub-box that was already open"
        );
        for _ in 0..3 {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }

        for character in "finished".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);

        let field = app.saving().expect("the destination box remains open");
        assert!(field.creating_directory().is_none());
        assert_eq!(field.name(), "out.mkv");
        assert!(field.directory().ends_with("finished/"));
        assert!(root.path().join("finished").is_dir());
    }

    #[test]
    fn the_output_dialog_separates_the_typing_from_directory_navigation() {
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);

        // Always offered: there is always an output, and it is the one thing you check before pressing the key that writes a file.
        assert!(app.is_available(Action::EditDestination));
        assert!(
            app.act(Action::EditDestination).is_none(),
            "opening it asks the core for nothing"
        );

        let field = app.saving().expect("a destination box");
        assert!(field.is_destination());
        assert_eq!(field.directory(), "/tmp/");
        assert_eq!(field.name(), "out.mkv");
        assert_eq!(field.caret(), "/tmp/out.mkv".graphemes(true).count());
    }

    /// The sub-box owns the surface while it is open.
    #[test]
    fn the_new_directory_sub_box_takes_the_surface_with_it() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("inner")).expect("a directory to be tempted by");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // Neither the arrows nor a click can put the selection on the listing, so Enter cannot mean "create" while something else looks selected.
        for _ in 0..6 {
            app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
            app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        }
        app.point_in_saving(0);
        app.point_in_saving(1);

        let field = app.saving().expect("still creating");
        assert!(field.creating_directory().is_some());
        assert!(
            (0..field.save_at()).all(|row| !field.is_chosen(row)),
            "the listing under the sub-box took the selection"
        );
        assert!(
            !matches!(field.spot, Spot::Row(_)),
            "the selection is on a listing row the sub-box has taken over"
        );

        // Whatever the arrows did, Enter still acts on the sub-box and only on the sub-box -- which is the guarantee the `_` arm used to fake.
        assert_eq!(field.target(), SavingTarget::CreateDirectory);

        // And Esc returns to the surface rather than closing the box.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        let field = app.saving().expect("esc closed the destination box");
        assert!(field.creating_directory().is_none());
        assert!(!root.path().join("inner").join("inner").exists());
    }

    /// The footer names the keys the box actually answers to, in the state it is
    /// actually in.
    #[test]
    fn the_footer_names_only_keys_that_are_live() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );

        // Every hint in the row belongs to a binding that is live right now, and every live hinted binding is in the row.
        let agrees = |field: &Saving| {
            let row = saving_keys_row(field);
            for binding in SAVING_KEYS {
                let Some(keys) = binding.hint else { continue };

                // Key *and* wording: `ctrl+u` is two bindings with two meanings, and the whole point is that the footer shows the one that is live rather than merely mentioning the chord.
                let label = saving_label(binding.action, field);
                let named = label.is_some_and(|label| row.contains(&format!("{keys} {label}")));
                let live = binding.action.available(field) && label.is_some();
                assert_eq!(
                    named,
                    live,
                    "{keys:?} ({:?}) is {} the footer but {} live:\n{row}",
                    label.unwrap_or("no wording"),
                    if named { "in" } else { "missing from" },
                    if live { "is" } else { "is not" },
                );
            }
            row
        };

        app.act(Action::EditDestination);
        let row = agrees(app.saving().expect("a destination box"));
        assert!(row.contains("ctrl+u up"), "{row}");
        assert!(row.contains("ctrl+n new dir"), "{row}");
        assert!(row.contains("arrows, tab move"), "{row}");
        assert!(!row.contains("clear"), "{row}");
        assert!(row.ends_with("esc cancel"), "{row}");

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let row = agrees(app.saving().expect("the sub-box"));
        assert!(row.contains("ctrl+u clear"), "{row}");
        assert!(row.contains("enter create"), "{row}");
        assert!(row.contains("esc back"), "{row}");
        assert!(row.ends_with("esc back"), "{row}");
        assert!(
            !row.contains("ctrl+n"),
            "the sub-box offers a key it has taken over:\n{row}"
        );

        // And the configuration box, which has no second button to reach.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        let row = agrees(app.saving().expect("a save box"));
        assert!(row.ends_with("esc cancel"), "{row}");
        assert!(
            !row.contains("ctrl+n"),
            "saving a configuration offered ctrl+n:\n{row}"
        );
    }

    #[test]
    fn saving_relist_filters_before_truncating() {
        let dir = crate::paths::create_private_temp_dir("saving-relist-test").expect("temp dir");
        for i in 0..250 {
            std::fs::write(dir.join(format!("ignore_{i:03}.txt")), b"").expect("file");
        }
        std::fs::write(dir.join("final_movie.mkv"), b"").expect("movie");

        let mut field = Saving {
            purpose: SavingPurpose::Destination,
            directory: crate::paths::with_separator(&dir),
            name: String::new(),
            field: TextField::with_value(""),
            matches: Vec::new(),
            directory_error: None,
            creating: None,
            typed: false,
            spot: Spot::Field,
        };
        field.relist();

        let found = field.matches.iter().any(|e| e.name == "final_movie.mkv");
        assert!(
            found,
            "final_movie.mkv should be found even with >200 ignored files in directory"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirm_footer_shows_imperative_confirm_only_when_chosen() {
        assert_eq!(
            confirm_keys_row(true),
            "arrows choose  enter confirm  esc cancel"
        );
        assert_eq!(confirm_keys_row(false), "arrows choose  esc cancel");
    }

    /// The row fits the box it is drawn in.
    #[test]
    fn the_footer_fits_the_box_it_is_drawn_in() {
        use crossterm::event::{KeyCode, KeyModifiers};

        // The widest the box ever is: `box_width` clamps to 72 and the block takes a column of border on each side.
        const ROOM: usize = 70;

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );

        // The leading space the renderer adds is part of what has to fit.
        let measure = |field: &Saving, what: &str| {
            let row = format!(" {}", saving_keys_row(field));
            let width = crate::ui::display_width(&row);
            assert!(
                width <= ROOM,
                "the {what} footer is {width} cells and the box holds {ROOM}:\n{row}"
            );
        };

        app.act(Action::EditDestination);
        measure(app.saving().expect("a destination box"), "destination");

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        measure(app.saving().expect("the sub-box"), "new-directory");

        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        measure(app.saving().expect("a save box"), "save-configuration");
    }

    /// A question opens with neither answer chosen, so a second Enter cannot
    /// answer it -- and the arrows can still reach both.
    #[test]
    fn a_question_needs_an_arrow_before_enter_means_anything() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let scratch = tempfile::tempdir().expect("a temporary directory");
        let existing = scratch.path().join("taken.mtxcfg");
        std::fs::write(&existing, "{}").expect("a configuration to replace");

        let opened = || {
            let mut app = App::new(
                serde_json::from_str(
                    r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                        "tracks":[{"id":"t0","type":"audio","file":"f0"}],
                        "global":{"destination":"/tmp/out.mkv"}}"#,
                )
                .expect("a state"),
            );
            app.set_viewport(20, 20, 20, 20);
            app.act(Action::EditDestination);
            for _ in 0.."/tmp/out.mkv".chars().count() {
                app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
            }
            for character in existing.to_string_lossy().chars() {
                app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
            }
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
            app
        };

        // The question is up, and nothing is chosen.
        let mut app = opened();
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            None,
            "the box opened with an answer under the finger"
        );

        // A second Enter -- buffered, or leant on -- does nothing at all.
        for _ in 0..3 {
            assert_eq!(app.key_in_confirm(KeyCode::Enter, KeyModifiers::NONE), None);
            assert!(
                app.mode().confirming().is_some(),
                "a repeated Enter answered the question it raised"
            );
        }

        // Rightwards from nothing reaches the first answer, and the arrows then walk between the two and stop at each end.
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(true)
        );
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false)
        );
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false),
            "right ran off the end"
        );
        app.key_in_confirm(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(true)
        );

        // And now Enter takes the one that was reached.
        assert!(
            app.key_in_confirm(KeyCode::Enter, KeyModifiers::NONE)
                .is_some(),
            "enter did nothing after an arrow had chosen"
        );
        assert!(app.mode().confirming().is_none());

        // Leftwards from nothing reaches the other end, as a form with nothing focused does.
        let mut app = opened();
        app.key_in_confirm(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false)
        );

        // `y` and `n` go on answering outright, with or without a selection.
        let mut app = opened();
        assert!(app
            .key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE)
            .is_some());
        assert!(app.mode().confirming().is_none());
    }

    /// `alt+backspace` walks up a directory in both path boxes.
    #[test]
    fn alt_backspace_goes_up_a_directory_in_both_boxes() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let inner = root.path().join("inner");
        std::fs::create_dir(&inner).expect("a directory to start in");

        let state = || {
            serde_json::from_value::<State>(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": inner.join("out.mkv").to_string_lossy()},
            }))
            .expect("a state")
        };

        // The destination box: up a directory, and the file name is not the component that gets erased.
        let mut app = App::new(state());
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::ALT);

        let field = app.saving().expect("still open");
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "alt+backspace did not go up a directory"
        );
        assert_eq!(field.name(), "out.mkv", "it erased the file name");

        // And the open box, where it drops the last component of what is typed.
        let mut app = App::new(state());
        app.act(Action::Open);
        app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        for character in inner.to_string_lossy().chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::ALT);

        assert_eq!(
            app.opening().expect("still open").query(),
            format!("{}/", root.path().display()),
            "alt+backspace did not drop the last component"
        );

        // Plain backspace still removes one character, in both.
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            !app.opening().expect("still open").query().ends_with('/'),
            "plain backspace was taken for the modified one"
        );
    }

    /// `ctrl+u` walks up a directory here as it does in the open box, and never
    /// empties the path on the way.
    #[test]
    fn ctrl_u_goes_up_a_directory_and_keeps_the_file_name() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let inner = root.path().join("inner");
        std::fs::create_dir(&inner).expect("a directory to start in");
        let destination = inner.join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('u'), KeyModifiers::CONTROL);

        let field = app.saving().expect("still open");
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "ctrl+u did not go up a directory"
        );
        assert_eq!(field.name(), "out.mkv", "going up erased the file name");
        assert_eq!(
            field.caret(),
            field.value().graphemes(true).count(),
            "the caret was left in the middle of the new path"
        );

        // And the directory just left is the highlighted row, so the way back is one Enter.
        assert_eq!(
            field.matches().get(field.list_at().saturating_sub(1)),
            field.matches().iter().find(|entry| entry.name == "inner"),
            "the directory just left was not selected"
        );

        // Inside the sub-box the same chord clears, because there is nothing there to walk up from.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        for character in "half-typed".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Char('u'), KeyModifiers::CONTROL);

        let field = app.saving().expect("still open");
        assert_eq!(
            field.creating_directory().map(DirectoryName::value),
            Some(""),
            "ctrl+u did not clear the directory name"
        );
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "ctrl+u walked the listing out from under the sub-box"
        );
    }

    /// The open box's footer is generated too, and says the same kind of thing
    /// the save box's does.
    #[test]
    fn the_open_footer_is_built_from_its_key_table() {
        let root = tempfile::tempdir().expect("a temporary parent");
        let directory = root.path();
        std::fs::write(directory.join("one.mkv"), "a").expect("a file");
        std::fs::write(directory.join("two.mkv"), "b").expect("another");

        let mut app = App::new(serde_json::from_str(r#"{"files":[],"tracks":[]}"#).expect("state"));
        app.opened_in = Some(format!("{}/", directory.display()));
        app.act(Action::Open);

        let agrees = |field: &Opening| {
            let row = opening_keys_row(field);
            for binding in OPENING_KEYS {
                let Some(keys) = binding.hint else { continue };
                let label = opening_label(binding.action, field);
                let named = label.is_some_and(|label| row.contains(&format!("{keys} {label}")));
                assert_eq!(
                    named,
                    label.is_some(),
                    "{keys:?} disagrees with the row:\n{row}"
                );
            }
            row
        };

        // Browsing a listing: every browsing key is offered.
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(
            row,
            "enter open  space mark  ctrl+u up  tab complete  esc cancel"
        );

        // Marking changes what enter, space and esc are called, and drops the browsing keys the row no longer has room to be about.
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(row, "1 marked  enter open it  space unmark  esc clear");

        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(row, "2 marked  enter open them  space mark  esc clear");

        // And a typed path with no completion under it opens what is typed.
        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        for character in "zzz-no-such-thing".chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }
        let field = app.opening().expect("an open box");
        assert!(field.chosen().is_none(), "the fixture found a completion");
        assert_eq!(agrees(field), "enter open what is typed  esc cancel");
    }

    /// Leaving a column a row cannot hold retreats to the nearest stop on its
    /// left, not to the first column.
    #[test]
    fn a_column_a_row_cannot_hold_falls_back_to_the_one_before_it() {
        use crate::layout::Column;

        let state: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[
                    {"id":"t0","type":"subtitles","file":"f0","codec":"SubRip"},
                    {"id":"t1","type":"video","file":"f0","codec":"AVC"}
                ],
                "global":{"destination":"/tmp/out.mkv"}}"#,
        )
        .expect("a state");

        // Display order, with `forced` between `default` and `language`.
        let columns = vec![
            Column::Copy,
            Column::Default,
            Column::Forced,
            Column::Language,
            Column::Name,
        ];

        let mut app = App::new(state);
        app.set_viewport(40, 40, 40, 40);
        app.act(Action::Focus(Pane::Tracks));

        let at = |app: &mut App, row: usize| {
            app.act(Action::Point(Pane::Tracks, Some(row)));
            app.set_editable_columns(columns.clone());
        };

        // Walk to `forced` on the subtitle row, which is the only kind that has one.
        at(&mut app, 0);
        while app.cell().map(Cell::column) != Some(Column::Forced) {
            app.act(Action::CrossPane(Side::Right));
            app.set_editable_columns(columns.clone());
        }

        // Down onto video, which has no forced flag: back one column, to `default`, rather than all the way to `copy`.
        at(&mut app, 1);
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Column::Default),
            "leaving `forced` threw the cursor back to the first column"
        );

        // And back up gives the column that was asked for.
        at(&mut app, 0);
        assert_eq!(app.cell().map(Cell::column), Some(Column::Forced));
    }

    /// The facts always describe the state they sit beside.
    #[test]
    fn the_facts_never_drift_from_the_state_they_describe() {
        let states = [
            r#"{"files":[],"tracks":[],"global":{}}"#,
            r#"{"files":[],"tracks":[],"global":{"destination":"/left/over.mkv"}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[],"global":{}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":true}],
                "global":{"destination":"/out.mkv","destination_exists":true}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":false}],
                "global":{"destination":"/out.mkv"}}"#,
        ];

        // Fresh, and then adopted in every order, because a stale cache shows up as "right when built, wrong after a change".
        let mut app = App::new(serde_json::from_str(states[0]).expect("a state"));
        for text in states.iter().cycle().take(states.len() * 3) {
            let state: State = serde_json::from_str(text).expect("a state");
            app.adopt(state.clone());
            assert_eq!(
                app.facts(),
                &Facts::of(&state),
                "the facts stopped describing the state after adopting {text}"
            );
        }

        // And a fresh application agrees with an adopted one on the same state.
        for text in states {
            let state: State = serde_json::from_str(text).expect("a state");
            let fresh = App::new(state.clone());
            app.adopt(state);
            assert_eq!(fresh.facts(), app.facts(), "new and adopt disagree: {text}");
        }
    }

    /// Closing the last file leaves nothing that still refers to an output.
    #[test]
    fn closing_the_last_file_leaves_no_output_anywhere() {
        let open: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":true}],
                "global":{"destination":"/media/archive/gone.mkv"}}"#,
        )
        .expect("a state");

        let mut app = App::new(open.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(Action::FocusDestination);
        assert_eq!(app.focus(), Focus::Destination);
        assert!(app.facts().destination().is_some());

        // What the core really sends once the last file is closed: the files are gone and the derived path is not.
        let closed: State = serde_json::from_str(
            r#"{"files":[],"tracks":[],
                "global":{"destination":"/media/archive/gone.mkv"}}"#,
        )
        .expect("a state");
        assert!(
            !closed.global.destination.is_empty(),
            "this fixture only tests anything while the stale path is still there"
        );
        app.adopt(closed);

        assert!(
            app.facts().destination().is_none(),
            "a session with nothing open still claims an output"
        );
        assert_ne!(
            app.focus(),
            Focus::Destination,
            "the focus stayed on an output that is no longer there"
        );
        assert!(!app.is_available(Action::FocusDestination));
        assert!(!app.is_available(Action::EditDestination));
        assert!(
            !app.is_available(Action::Mux),
            "muxing was offered with nothing open"
        );

        // And opening something puts it back rather than leaving it off.
        app.adopt(open);
        assert!(app.facts().destination().is_some());
        assert!(app.is_available(Action::FocusDestination));
    }

    /// The caret is counted in graphemes, so typing a combining mark never puts
    /// it past the end of the text.
    #[test]
    fn a_typed_combining_mark_leaves_the_caret_inside_the_text() {
        let mut field = TextField::new();

        for character in "e\u{301}f".chars() {
            field.insert(character);
            assert!(
                field.caret() <= field.len(),
                "the caret ran past the end at {:?}: {}",
                field.as_str(),
                field.caret()
            );
        }

        assert_eq!(field.as_str(), "e\u{301}f");
        assert_eq!(field.caret(), 2, "two graphemes were typed, not three");

        // And each backspace now removes exactly one of them.
        field.backspace();
        assert_eq!((field.as_str(), field.caret()), ("e\u{301}", 1));
        field.backspace();
        assert_eq!((field.as_str(), field.caret()), ("", 0));

        // A stale caret is clamped rather than treated as byte zero.
        let mut stale = TextField {
            value: "keep".to_owned(),
            caret: 99,
        };
        stale.backspace();
        assert_eq!((stale.as_str(), stale.caret()), ("kee", 3));
    }

    /// Backspace removes one keypress' worth of text in both path boxes.
    #[test]
    fn backspace_removes_a_whole_grapheme_in_both_path_boxes() {
        // `e` + U+0301, which is one cluster and two scalars.
        const COMBINED: &str = "e\u{301}";

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );

        app.act(Action::Open);
        let before = app.opening().expect("an open box").query().to_owned();
        for character in COMBINED.chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(
            app.opening().expect("an open box").query(),
            before,
            "one backspace left half of a cluster behind"
        );

        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::EditDestination);
        let before = app.saving().expect("a destination box").value();
        for character in COMBINED.chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("a destination box").value(), before);
    }

    /// Closing a box never leaves the next one with a blank path.
    #[test]
    fn an_emptied_directory_is_not_remembered_as_where_to_start() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );

        // Cut the path back to a bare name, which leaves no directory half.
        app.act(Action::EditDestination);
        for _ in 0.."/tmp/".chars().count() {
            app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
            app.key_in_saving(KeyCode::Delete, KeyModifiers::NONE);
        }
        assert_eq!(app.saving().expect("open").directory(), "");
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        // Both boxes that resume from it come up somewhere real.
        app.act(Action::Save);
        assert!(
            !app.saving().expect("a save box").directory().is_empty(),
            "the save box resumed on a blank directory"
        );
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        app.act(Action::Open);
        assert!(
            !app.opening().expect("an open box").query().is_empty(),
            "the open box resumed on a blank path"
        );
    }

    /// Typing selects the thing being typed into, in the sub-box as on the
    /// surface below it.
    #[test]
    fn typing_in_the_sub_box_selects_the_name_being_typed() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // Onto Create, then type. Every edit brings the selection back.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("open").spot, Spot::Button(0));

        for character in "wanted".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        assert!(
            app.saving().expect("open").on_field(),
            "typing left the selection on a button"
        );

        // So Enter creates what was typed rather than cancelling it.
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            root.path().join("wanted").is_dir(),
            "enter after typing did not create the directory"
        );

        // Backspace brings it back too.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        for character in "abc".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("open").spot, Spot::Button(0));
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            app.saving().expect("open").on_field(),
            "backspace left the selection on a button"
        );
    }

    /// The buttons are one stop for the vertical arrows and two for the
    /// horizontal ones, because that is how they are drawn.
    #[test]
    fn down_does_not_walk_along_the_buttons_and_up_returns_to_the_listing() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("archive")).expect("a directory");
        std::fs::create_dir(root.path().join("backup")).expect("another");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        let spot = |app: &App| app.saving().expect("still open").spot;
        let down = |app: &mut App| app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        let up = |app: &mut App| app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);

        // Field, then every listing row, then the buttons -- and there it stops.
        assert_eq!(spot(&app), Spot::Field);
        let rows = app.saving().expect("still open").list_rows();
        for row in 0..rows {
            down(&mut app);
            assert_eq!(spot(&app), Spot::Row(row));
        }
        down(&mut app);
        assert_eq!(
            spot(&app),
            Spot::Button(0),
            "down did not reach the buttons"
        );

        // However long it is held, it never walks along them.
        for _ in 0..5 {
            down(&mut app);
            assert_eq!(
                spot(&app),
                Spot::Button(0),
                "down walked along the button row"
            );
        }

        // Right does, and left comes back.
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(1));
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(1), "right ran off the end");
        app.key_in_saving(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(0));

        // Up off the buttons returns to the listing, at the row drawn directly above them -- the last one, not the first.
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        up(&mut app);
        assert_eq!(
            spot(&app),
            Spot::Row(rows - 1),
            "up from a button did not return to the listing"
        );

        // And back out of the listing to the field, which is above it.
        for _ in 0..rows {
            up(&mut app);
        }
        assert_eq!(spot(&app), Spot::Field);
        up(&mut app);
        assert_eq!(spot(&app), Spot::Field, "up ran off the top");
    }

    /// Every refusal in this box says why. They were silent: an empty name, an
    /// unreadable directory and a dimmed button all did exactly nothing, which
    /// is what a broken key looks like.
    #[test]
    fn the_destination_box_says_why_it_will_not_act() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );

        // An emptied name: still no request, but now with a reason.
        app.act(Action::EditDestination);
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        assert_eq!(
            app.saving().map(|field| field.name().to_owned()),
            Some(String::new())
        );
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(app.saving().is_some(), "a refusal closed the box");
        assert!(
            app.message.is_some(),
            "an empty destination was refused in silence"
        );

        // A directory that does not exist: the box says so and offers no sub-box to create a directory inside a directory that is not there.
        app.act(Action::EditDestination);
        for character in "/nowhere-at-all-38f1/out.mkv".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        let field = app.saving().expect("still open");
        assert!(field.directory_error().is_some());
        assert!(!field.can_save());

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(
            app.saving().and_then(Saving::creating_directory).is_none(),
            "a new directory was offered inside a directory that does not exist"
        );
        assert!(app.message.is_some(), "F7 refused in silence");
    }

    /// Choosing an existing output asks first. It did not: the destination
    /// committed straight past the confirmation the configuration path has
    /// always used, so pointing the mux at a finished file said nothing at all.
    #[test]
    fn an_existing_destination_is_confirmed_before_it_is_taken() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::write(root.path().join("done.mkv"), "a finished mux").expect("an existing output");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let existing = root.path().join("done.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        // The listing offers outputs worth replacing, so `done.mkv` is in it.
        let field = app.saving().expect("a destination box");
        assert!(
            field.matches().iter().any(|entry| entry.name == "done.mkv"),
            "the destination list dropped an existing output"
        );

        // Enter on it asks rather than sets.
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        let at = app
            .saving()
            .expect("a destination box")
            .matches()
            .iter()
            .position(|entry| entry.name == "done.mkv")
            .expect("the existing output");
        for _ in 0..=at {
            app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        }
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(
            app.mode().confirming().is_some(),
            "an existing output was taken without asking"
        );

        // And yes still sets it, so the question costs one key and not the act.
        assert_eq!(
            app.key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE),
            Some(Request::SetGlobal {
                key: "destination".to_owned(),
                value: existing,
            })
        );
    }

    /// The listing narrows to what is typed, and only to what is typed: a
    /// directory is how you reach the place you are saving into, so filtering
    /// those by the output's file name would hide the way there.
    #[test]
    fn the_destination_list_narrows_as_the_name_is_typed() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("archive")).expect("a directory");
        std::fs::write(root.path().join("alpha.mkv"), "one").expect("a file");
        std::fs::write(root.path().join("beta.mkv"), "two").expect("another");
        std::fs::write(root.path().join("notes.txt"), "not an output").expect("a stray file");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        let names = |app: &App| -> Vec<String> {
            app.saving()
                .expect("a destination box")
                .matches()
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        };

        // Opening shows the directory: the name in the field was suggested, not typed, and filtering on it would open onto a list of nothing.
        assert_eq!(names(&app), vec!["archive", "alpha.mkv", "beta.mkv"]);

        // Typing narrows the files and never the directories.
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        for character in "al".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        assert_eq!(names(&app), vec!["archive", "alpha.mkv"]);
        assert_eq!(
            app.saving().expect("a destination box").directory(),
            format!("{}/", root.path().display()),
            "editing the name moved the directory"
        );
    }

    #[test]
    fn a_name_is_edited_on_a_line_of_its_own() {
        // Not in the cell: free text wants a caret, home and end, and more width than a column that is whatever is left over.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Surround"}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Name,
        ]);

        // Onto the name cell, then open it.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(crate::layout::Column::Name)
        );

        assert!(
            app.act(Action::Edit).is_none(),
            "opening a prompt asks the core for nothing"
        );

        // It opens with what is there: renaming is usually amending, and a blank box turns changing a word into retyping the lot.
        let prompt = app.prompt().expect("a prompt");
        assert_eq!(prompt.value(), "Surround");
        assert_eq!(prompt.caret(), 8, "the caret is at the end");

        // Editing, with the caret respected.
        let field = app.prompt_mut().expect("a prompt");
        field.jump(false);
        field.insert('4');
        field.insert('.');
        field.insert('0');
        field.insert(' ');
        assert_eq!(field.value(), "4.0 Surround");

        let Some(Request::SetTrack {
            tracks,
            property,
            value,
        }) = app.commit_prompt()
        else {
            panic!("committing should ask the core to set a name")
        };
        assert_eq!(
            (tracks.as_slice(), property.as_str(), value.as_str()),
            (["t0".to_owned()].as_slice(), "name", Some("4.0 Surround"))
        );
        assert!(app.prompt().is_none(), "and it closes");

        // Emptying it is one keystroke, and empty is a legitimate value: a release name in that column is noise more often than information.
        app.act(Action::Edit);
        app.prompt_mut().expect("a prompt").clear();
        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("clearing is an edit")
        };
        assert_eq!(value.as_str(), Some(""));

        // Committing what was already there is not.
        app.act(Action::Edit);
        assert!(
            app.commit_prompt().is_none(),
            "an unchanged name asks nothing"
        );

        // Trimmed at the ends: a leading or trailing space is a typo every time, it is invisible in the cell it came from, and nothing downstream trims it.
        app.adopt(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","name":"Old"}]}"#,
            )
            .expect("a state"),
        );
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.act(Action::Edit);

        let field = app.prompt_mut().expect("a prompt");
        field.clear();
        for character in "  Two  words  ".chars() {
            field.insert(character);
        }

        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("an edit")
        };
        assert_eq!(
            value.as_str(),
            Some("Two  words"),
            "ends trimmed, the middle left alone"
        );

        // And a name of nothing but spaces is a name of nothing.
        app.act(Action::Edit);
        let field = app.prompt_mut().expect("a prompt");
        field.clear();
        field.insert(' ');
        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("clearing is an edit")
        };
        assert_eq!(value.as_str(), Some(""));

        // And cancelling changes nothing at all.
        app.act(Action::Edit);
        app.prompt_mut().expect("a prompt").clear();
        app.cancel_prompt();
        assert!(app.prompt().is_none());
    }

    #[test]
    fn a_caret_treats_a_combining_sequence_as_one_visible_character() {
        let mut prompt = Prompt::default();
        prompt.insert('e');
        prompt.insert('\u{301}');

        assert_eq!(prompt.value(), "e\u{301}");
        assert_eq!(
            prompt.caret(),
            1,
            "the accent joins the character before it"
        );

        prompt.backspace();
        assert_eq!(
            prompt.value(),
            "",
            "backspace removes the visible character whole"
        );
        assert_eq!(prompt.caret(), 0);
    }

    /// A track on English, cursor on its language cell, and a field open on a
    /// German match -- so anything stored is a change and shows up as a request.
    fn choosing_german() -> App {
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"},
                              {"id":"t1","type":"audio","file":"f0","codec":"AC-3","language":"en"}]}"#,
            )
            .expect("a state"),
        );

        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        app.act(Action::CrossPane(Side::Right));
        assert!(
            app.cell_takes_text(),
            "the fixture is not on a language cell"
        );

        let german = vec![crate::model::Language {
            tag: "de".to_owned(),
            name: "German".to_owned(),
            common: false,
        }];
        assert!(
            app.type_into_cell("de".to_owned(), german),
            "the field did not open"
        );

        app
    }

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn pressed(key: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE)
    }

    #[test]
    fn every_surface_stores_on_the_row_it_was_opened_for() {
        // R1: a verb's object is named by the cursor when the verb *begins*, captured then, and never read again at the end.
        let with = |column: crate::layout::Column| {
            let mut app = App::new(
                serde_json::from_str(
                    r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                        "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"first"},
                                  {"id":"t1","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"second"}]}"#,
                )
                .expect("a state"),
            );
            app.set_viewport(10, 10, 10, 10);
            // `set_editable_columns` places the cell itself, so there is nothing to walk: one editable column means the cursor is already on it.
            app.set_editable_columns(vec![column]);
            app
        };

        // The rows a request must name, whichever surface produced it.
        let names_the_first = |request: &Option<Request>, surface: &str| match request {
            Some(Request::SetTrack { tracks, .. }) | Some(Request::SetCopyMany { tracks, .. }) => {
                assert_eq!(
                    tracks.as_slice(),
                    ["t0".to_owned()],
                    "{surface} stored on the row the cursor ended on"
                );
            }
            other => panic!("{surface} produced nothing to check: {other:?}"),
        };

        // The name prompt. Open it on the first row, click the second, commit.
        let mut app = with(crate::layout::Column::Name);
        app.act(Action::Edit);
        assert!(app.prompt().is_some(), "the name prompt did not open");

        if let Some(prompt) = app.prompt_mut() {
            prompt.insert('!');
        }

        app.act(Action::Point(Pane::Tracks, Some(1)));
        assert_eq!(
            app.tracks.cursor(),
            1,
            "the click did not move the cursor, so this proves nothing"
        );

        names_the_first(&app.commit_prompt(), "the name prompt");

        // And again through the settling the event loop does every turn, which is the only route the pointer ever takes.
        let mut app = with(crate::layout::Column::Name);
        app.act(Action::Edit);
        if let Some(prompt) = app.prompt_mut() {
            prompt.insert('!');
        }
        app.act(Action::Point(Pane::Tracks, Some(1)));

        names_the_first(&app.settle_the_surface(), "the name prompt, settled");
        assert!(
            app.prompt().is_none(),
            "the prompt stayed open over a row it is not about"
        );

        // The language overlay, which had this bug and was fixed.
        let mut app = with(crate::layout::Column::Language);
        assert!(
            app.cell_takes_text(),
            "the fixture is not on a language cell"
        );
        app.type_into_cell(
            "de".to_owned(),
            vec![crate::model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }],
        );

        app.act(Action::Point(Pane::Tracks, Some(1)));
        names_the_first(&app.settle_the_surface(), "the language overlay");

        // The encode box, which captures its track when it opens.
        let mut app = with(crate::layout::Column::Copy);
        app.learn_encoders(Encoders::Ready(vec![Encoder {
            name: Some("libopus".to_owned()),
            description: "Opus".to_owned(),
            common: true,
            lossless: false,
        }]));
        app.open_encode(Source {
            channels: Some(6),
            bitrate_bps: Some(448_000),
        });
        assert!(app.encoding().is_some(), "the encode box did not open");

        app.act(Action::Point(Pane::Tracks, Some(1)));

        match app.commit_encode() {
            Some(Request::Encode { track, .. }) => {
                assert_eq!(
                    track, "t0",
                    "the encode box ran on the row the cursor ended on"
                );
            }
            other => panic!("the encode box produced nothing to check: {other:?}"),
        }
    }

    #[test]
    fn a_click_elsewhere_stores_the_choice_on_the_row_it_was_made_for() {
        // A click is an `Action` dispatched straight to the table -- nothing in the pointer's path knows the field exists.
        let mut app = choosing_german();
        assert_eq!(
            app.tracks.cursor(),
            0,
            "the fixture should start on the first track"
        );

        app.act(Action::Point(Pane::Tracks, Some(1)));
        assert_eq!(
            app.tracks.cursor(),
            1,
            "the click did not move the cursor, so this tests nothing"
        );

        let stored = app
            .settle_the_surface()
            .expect("leaving the cell should store the choice");

        assert_eq!(
            stored,
            Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "language".to_owned(),
                value: serde_json::Value::String("de".to_owned()),
            },
            "the language went to the row the cursor ended on, not the one it was chosen for"
        );
        assert!(
            app.typing().is_none(),
            "the list is still open over a row it is not about"
        );
    }

    #[test]
    fn a_click_where_a_language_cannot_go_does_not_strand_the_list() {
        // The other half, and the worse one to be left in: the cursor lands somewhere `cell_takes_text` is false, so `language_key` is never called again -- no key reaches the field, and esc is not in the keymap.
        let mut app = choosing_german();

        app.act(Action::Point(Pane::Files, Some(0)));
        assert!(
            !app.cell_takes_text(),
            "the fixture is still on a language cell, so this tests nothing"
        );

        let stored = app.settle_the_surface();

        assert!(
            matches!(stored, Some(Request::SetTrack { .. })),
            "the choice was dropped: {stored:?}"
        );
        assert!(
            app.typing().is_none(),
            "the list survived with no key able to reach it"
        );
    }

    #[test]
    fn walking_the_matches_does_not_end_the_field() {
        // `settle_the_surface` runs every turn of the loop, so it has to be able to tell "the cursor left" from "the list is being read".
        let mut app = choosing_german();

        app.step_match(true);
        assert_eq!(app.settle_the_surface(), None, "reading the list ended it");
        assert!(
            app.typing().is_some(),
            "the field closed while it was being used"
        );

        // And an ordinary redraw with nothing happening at all.
        assert_eq!(app.settle_the_surface(), None);
        assert!(app.typing().is_some());
    }

    #[test]
    fn the_language_cell_only_takes_characters_a_language_search_can_use() {
        // The cell shadows letters on purpose, and that bargain is why the keys that must work everywhere avoid them.
        for letter in ['d', 'e', '2', ' ', '-', '(', ')', ','] {
            assert_eq!(
                Intent::of(pressed(letter), false),
                Intent::Narrow(letter),
                "{letter:?} appears in a language and should narrow the search"
            );
        }

        for letter in ['<', '>', '/', '=', '*', '#'] {
            assert_eq!(
                Intent::of(pressed(letter), false),
                Intent::Unrelated,
                "{letter:?} cannot narrow a language search, so the cell has no claim on it"
            );
        }

        // Which is what keeps reorder alive there, and the hint honest about it.
        let keymap = crate::keys::default_keymap();
        assert_eq!(
            crate::keys::action_for(&keymap, pressed('<')),
            Some(Action::Reorder(Direction::Up)),
            "the reorder key is not bound where this claims"
        );
        assert!(
            !crate::keys::shadowed_by_typing(&keymap, "< >"),
            "reordering was shadowed by the language cell"
        );
    }

    #[test]
    fn enter_and_space_are_the_same_gesture_on_the_tags_captions() {
        // The tick under the cursor on that row *is* the keep-or-drop-all one, so a key that toggles a tick and a key that acts on the cell mean the same thing there.
        let mut app = app_with(1, &["audio", "tags"]);
        app.set_editable_columns(vec![crate::layout::Column::Copy]);

        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::TagsCaptions))
            .expect("the fixture should have a captions row");
        app.tracks.move_to(at, 9, 9);

        for key in [Action::ToggleCopy, Action::Edit] {
            assert_eq!(
                app.delegation_of(key),
                Some(Action::ToggleAllTags),
                "{key:?} does not reach the keep-or-drop-all tick"
            );
            assert!(
                app.is_available(key),
                "{key:?} is dark on the row it works on"
            );
        }

        // ctrl+u too, but only while there is something to get rid of -- which is the rule it already follows on a cell: offered when there is a value to clear, dim when the cell is empty.
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            Some(Action::ToggleAllTags),
            "ctrl+u does not reach the tick while the tags are still copied"
        );

        // Drop them, and it stops being offered rather than putting them back.
        for track in &mut app.state.tracks {
            track.copy = false;
        }

        assert_eq!(
            app.delegation_of(Action::ClearCell),
            None,
            "ctrl+u would have ticked them all back on"
        );
        assert_eq!(
            app.delegation_of(Action::ToggleCopy),
            Some(Action::ToggleAllTags),
            "space is a toggle and should still turn them back on"
        );

        // And none of them delegates anywhere else, or every enter in the table would be toggling every tags row.
        app.tracks.move_to(0, 9, 9);
        assert_eq!(
            app.delegation_of(Action::Edit),
            None,
            "enter delegates away from the captions row"
        );
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            None,
            "ctrl+u delegates away from the captions row"
        );
    }

    #[test]
    fn a_key_that_is_not_about_the_cell_stores_nothing() {
        // The defect this pair of types exists for.
        for key in ['U', 'K', 'J', 'Q', 'M', 'X'] {
            let mut app = choosing_german();

            assert_eq!(
                Intent::of(pressed(key), true),
                Intent::Unrelated,
                "{key} was read as being about the cell"
            );
            assert_eq!(
                app.follow(Intent::of(pressed(key), true)),
                Next::PassedOn(None),
                "{key} stored a language"
            );
            assert!(
                app.typing().is_none(),
                "{key} left the list open over a row it is not about"
            );
        }

        // And the keys that are not letters at all.
        for code in [
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::F(2),
            KeyCode::Null,
        ] {
            let mut app = choosing_german();
            let key = KeyEvent::new(code, KeyModifiers::NONE);

            assert_eq!(
                app.follow(Intent::of(key, true)),
                Next::PassedOn(None),
                "{code:?} stored a language"
            );
        }
    }

    #[test]
    fn a_step_out_of_the_cell_stores_what_was_chosen() {
        // The other half of the same claim, and the reason the catch-all was there: leaving really does store, which is what makes "down, fi, right, ja" a sentence rather than four keystrokes and two confirmations.
        for code in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Tab,
            KeyCode::BackTab,
        ] {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                let mut app = choosing_german();
                let key = KeyEvent::new(code, modifiers);

                let stored = app.follow(Intent::of(key, true));

                assert!(
                    matches!(stored, Next::PassedOn(Some(Request::SetTrack { .. }))),
                    "{code:?} with {modifiers:?} did not store the choice on the way out: {stored:?}"
                );
                assert!(
                    app.typing().is_none(),
                    "{code:?} with {modifiers:?} left the field open behind it"
                );
            }
        }
    }

    #[test]
    fn reordering_takes_the_field_with_the_track() {
        // shift+up moves the row out from under the list.
        let mut app = choosing_german();
        let key = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);

        assert_eq!(
            app.follow(Intent::of(key, true)),
            Next::PassedOn(None),
            "reordering stored a language"
        );
        assert!(
            app.typing().is_none(),
            "the list is still open over a moved row"
        );
    }

    #[test]
    fn with_no_field_open_only_the_two_keys_that_open_one_mean_anything() {
        // The same key means different things depending on whether the list is up, and that is the only thing `open` changes.
        assert_eq!(
            Intent::of(pressed('d'), false),
            Intent::Narrow('d'),
            "a letter opens the field on itself"
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), false),
            Intent::Open,
            "enter opens it on the whole list"
        );

        for code in [
            KeyCode::Esc,
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Backspace,
            KeyCode::Left,
        ] {
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            assert_eq!(
                Intent::of(key, false),
                Intent::Unrelated,
                "{code:?} belongs to the keymap when no field is open"
            );
        }

        // ctrl+u empties the field while one is open, and clears the cell to `und` when none is -- two different keys as far as this is concerned.
        let kill = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(Intent::of(kill, true), Intent::Drop);
        assert_eq!(Intent::of(kill, false), Intent::Unrelated);
    }

    #[test]
    fn closing_the_field_closes_only_the_field() {
        // `Intent::Unrelated` closes it, and `Unrelated` is now every key nobody has thought about -- so this is called on keys that have nothing to do with any of this.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true}],
                    "global":{"destination":"/x/out.mkv","destinationExists":true}}"#,
            )
            .expect("a state"),
        );

        app.act(Action::Mux);
        assert!(
            app.mode().confirming().is_some(),
            "the fixture has no question up"
        );

        app.stop_typing();
        assert!(
            app.mode().confirming().is_some(),
            "a stray key dismissed the question about overwriting a file"
        );
    }

    #[test]
    fn backspacing_the_last_character_closes_the_field() {
        // Rather than sitting there matching everything, so the next keystroke is a command again.
        let german = || {
            vec![crate::model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }]
        };

        let mut app = choosing_german();
        app.type_into_cell("d".to_owned(), german());

        assert_eq!(
            app.follow(Intent::Widen),
            Next::Spent(None),
            "emptying the field is not an edit"
        );
        assert!(
            app.typing().is_none(),
            "an empty field stayed open, matching every language there is"
        );

        let mut app = choosing_german();
        app.type_into_cell("deu".to_owned(), german());

        assert_eq!(
            app.follow(Intent::Widen),
            Next::Ask("de".to_owned()),
            "one character back, and ask again"
        );
        assert!(
            app.typing().is_some(),
            "the field closed with something still in it"
        );
    }

    #[test]
    fn the_language_field_is_a_search_box_and_the_cell_holds_the_answer() {
        use crate::model::Language;

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        app.act(Action::CrossPane(Side::Right));

        assert!(app.cell_takes_text(), "the language cell takes letters");

        let german = || {
            vec![Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }]
        };

        // What is typed need not be a tag: "german" matches by name, and what is stored is the tag of the entry chosen.
        assert!(app.type_into_cell("german".to_owned(), german()));
        assert_eq!(app.typing().map(|f| f.query()), Some("german"));

        let Some(Request::SetTrack {
            tracks,
            property,
            value,
        }) = app.commit_typing()
        else {
            panic!("committing should ask the core to set a language")
        };
        assert_eq!(
            (tracks.as_slice(), property.as_str(), value.as_str()),
            (["t0".to_owned()].as_slice(), "language", Some("de"))
        );
        assert!(app.typing().is_none(), "and the field closes");

        // A keystroke that matches nothing is refused, and the field keeps what it had.
        assert!(app.type_into_cell("g".to_owned(), german()));
        assert!(
            !app.type_into_cell("gxq".to_owned(), Vec::new()),
            "nothing is named that"
        );
        assert_eq!(
            app.typing().map(|f| f.query()),
            Some("g"),
            "so the field is unchanged"
        );

        // Setting what is already set is not an edit.
        app.stop_typing();
        assert!(app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true
            }]
        ));
        assert!(
            app.commit_typing().is_none(),
            "the track is already English"
        );

        // And the cell only takes text where a language can go.
        app.set_editable_columns(vec![crate::layout::Column::Copy]);
        assert!(
            !app.cell_takes_text(),
            "the copy cell is a toggle, not a field"
        );
    }

    #[test]
    fn undo_is_offered_only_when_the_core_says_there_is_something_to_take_back() {
        // Counting our own edits would be a second copy of a fact only the core can be right about: it knows which edits changed anything, and an edit that changed nothing is not on its stack.
        let with = |undo: bool, redo: bool| {
            let json = format!(
                r#"{{"files":[],"tracks":[],"undo":{{"can":{undo},"label":"copy"}},"redo":{{"can":{redo},"label":"reorder"}}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        assert_eq!(with(false, false).effect_of(Action::Undo), Effect::Nothing);
        assert_eq!(with(false, false).effect_of(Action::Redo), Effect::Nothing);

        assert_eq!(
            with(true, false).effect_of(Action::Undo),
            Effect::Ask(Request::Undo)
        );
        assert_eq!(
            with(true, false).effect_of(Action::Redo),
            Effect::Nothing,
            "one does not imply the other"
        );

        assert_eq!(
            with(false, true).effect_of(Action::Redo),
            Effect::Ask(Request::Redo)
        );

        // And the hint follows, since availability is derived from the effect rather than computed beside it.
        assert!(!with(false, false).is_available(Action::Undo));
        assert!(with(true, false).is_available(Action::Undo));
    }

    #[test]
    fn a_row_with_one_bit_holds_the_cursor_to_it() {
        use crate::layout::Column::*;

        // A chapters row is one bit -- whether it goes into the output -- and mkvmerge has nothing else to say about it: the id joins enabledTrackIds and the option builder returns early.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Main"},
                              {"id":"c0","type":"chapters","file":"f0","entries":12}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);

        let all = vec![Copy, Default, Forced, Language, Name];

        // On the audio track: every column the layout offers.
        app.set_editable_columns(all.clone());
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Default),
            "the audio row steps across its cells"
        );
        // Down onto the chapters row: only the copy cell survives.
        app.act(Action::MoveCursor(Direction::Down));
        app.set_editable_columns(all.clone());
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Copy),
            "the chapters row holds the cursor to its one bit"
        );
        // And with one cell there is nowhere to step, so the arrow does what it does at the end of any row: leaves the table.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "one cell means the arrow crosses instead of stepping"
        );
        app.act(Action::CrossPane(Side::Left));

        // Back up, and the column you were on is returned rather than forgotten.
        app.act(Action::MoveCursor(Direction::Up));
        app.set_editable_columns(all);
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Default),
            "the column comes back with the row that can hold it"
        );
    }

    /// Two files, each with one appended child. Enough shape for the band rule:
    /// four rows, two bands, and an edge in the middle of the list.
    fn two_parents_with_children() -> App {
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/A.mkv"},
                 {"id":"f1","fileName":"/media/A.part2.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/B.mkv"},
                 {"id":"f3","fileName":"/media/B.part2.mkv","appended":true,"appendedTo":"f2"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);
        app
    }

    #[test]
    fn a_file_moves_within_its_own_band_and_no_further() {
        // The core's mover would carry an appended file off the end of its parent's list and re-parent it onto the neighbour.
        let mut app = two_parents_with_children();

        // The first top-level file: nothing above it in its own band.
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "moved above the top of its band"
        );
        // Down swaps it with the other top-level file -- its child travels with it, which is the core's business rather than ours.
        let request = app.act(Action::Reorder(Direction::Down));
        assert_eq!(
            request,
            Some(Request::MoveFiles {
                files: vec!["f0".to_owned()],
                up: false
            })
        );

        // The appended file under it: alone in its band, so neither direction is offered even though there are rows above and below it on screen.
        app.files.move_to(1, 4, 6);
        for direction in [Direction::Up, Direction::Down] {
            assert!(
                !app.is_available(Action::Reorder(direction)),
                "an only child was offered a move {direction:?}, which would re-parent it"
            );
        }

        // And the last row: the other parent's child, equally alone.
        app.files.move_to(3, 4, 6);
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "the last row was offered a move out of its band"
        );
    }

    #[test]
    fn siblings_move_past_each_other() {
        // The case the band rule must not forbid: two files appended to the same parent swap places, which changes nothing about what they belong to.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/A.mkv"},
                 {"id":"f1","fileName":"/media/A.part2.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/A.part3.mkv","appended":true,"appendedTo":"f0"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        app.files.move_to(1, 3, 6);
        assert_eq!(
            app.act(Action::Reorder(Direction::Down)),
            Some(Request::MoveFiles {
                files: vec!["f1".to_owned()],
                up: false
            }),
            "two files under one parent should swap"
        );

        app.files.move_to(2, 3, 6);
        assert_eq!(
            app.act(Action::Reorder(Direction::Up)),
            Some(Request::MoveFiles {
                files: vec!["f2".to_owned()],
                up: true
            })
        );
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "the last sibling has nowhere below to go"
        );
    }

    #[test]
    fn a_file_stands_on_its_own_only_if_it_is_appended_now() {
        // One key, both directions.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/Show.part1.mkv"},
                 {"id":"f1","fileName":"/media/Show.part2.mkv","appended":true,"appendedTo":"f0"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // On the top-level file: nothing.
        assert!(
            app.state.has_appended(&app.state.files[0]),
            "the fixture's first file has a child"
        );
        assert!(
            !app.is_available(Action::ToggleAppended),
            "offered on a file whose children it would drop"
        );

        // On the appended one: the file named by id, and nothing else.
        app.files.move_to(1, 2, 6);
        assert!(
            app.is_available(Action::ToggleAppended),
            "not offered on an appended file"
        );

        let request = app.act(Action::ToggleAppended);
        let Some(Request::Detach { file }) = request else {
            panic!("expected a detach, got {request:?}")
        };
        assert_eq!(file, "f1");

        // And not from the tracks pane, where "the file this track came from" is an inference -- the same rule `a` follows.
        app.look_at(Focus::Tracks);
        assert_eq!(
            app.focus(),
            Focus::Tracks,
            "the tracks pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::ToggleAppended),
            "reachable from a pane that names no file"
        );
    }

    #[test]
    fn a_drag_in_the_files_pane_counts_in_bands_not_rows() {
        // A file moves among its own siblings and carries what is appended to it, so a step can cross two rows.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/m/A.mkv"},
                 {"id":"f1","fileName":"/m/B.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/m/C.mkv"}],
               "tracks":[]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // Dragging the last file, whose band is the two top-level ones.
        app.files.move_to(2, 3, 6);

        assert_eq!(
            app.band_position(0),
            Some(0),
            "the first file is the first of its band"
        );
        assert_eq!(
            app.band_position(1),
            Some(0),
            "an appended row counts as the parent it sits under"
        );
        assert_eq!(
            app.band_position(2),
            Some(1),
            "and the file after it is the second"
        );

        // Which is the point: pointing at the row between them asks for the place the file above holds, not for a place of its own.
        assert_eq!(app.band_position(1), app.band_position(0));
    }

    #[test]
    fn a_file_is_appended_onto_the_one_above_it() {
        // The other direction of the same key: a top-level file joins the nearest top-level file above it.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/one.mkv"},
                 {"id":"f1","fileName":"/media/two.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/three.mkv"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // The third file, which has the second one above it -- appended, so not a target -- and the first, which is.
        app.files.move_to(2, 3, 6);

        let request = app.act(Action::ToggleAppended);
        let Some(Request::Reappend { file, target }) = request else {
            panic!("expected an append, got {request:?}")
        };

        assert_eq!(file, "f2");
        assert_eq!(
            target, "f0",
            "it should join the nearest top-level file above, not the appended one"
        );

        // Nothing above: the first file has nowhere to go.
        app.files.move_to(0, 3, 6);
        assert!(
            !app.is_available(Action::ToggleAppended),
            "the first file was offered somewhere to join"
        );
    }

    /// A schema shaped like the core's, small enough to read.
    fn a_schema() -> Vec<crate::wire::Property> {
        serde_json::from_str(
            r#"[{"key":"name","label":"Name","kind":"string","appliesTo":["audio","video","subtitles","attachment"]},
                {"key":"language","label":"Language","kind":"language","appliesTo":["audio","video","subtitles"]},
                {"key":"characterSet","label":"Character set","kind":"string","appliesTo":["subtitles","chapters"]}]"#,
        )
        .expect("the fixture schema should parse")
    }

    fn options_schema() -> Vec<crate::wire::Property> {
        serde_json::from_str(
            r#"[{"key":"delay","label":"Delay (ms)","kind":"string","appliesTo":["audio","video","subtitles"]},
                {"key":"commentary","label":"Commentary","kind":"bool","appliesTo":["audio","video","subtitles"]},
                {"key":"compression","label":"Compression","kind":"enum","choices":["default","none","zlib"],
                 "appliesTo":["audio","video","subtitles"]}]"#,
        )
        .expect("the options fixture schema should parse")
    }

    fn on_property(app: &mut App, key: &str) {
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 1);
        app.set_property_lines(vec![Some(key.to_owned())]);
        app.act(Action::Focus(Pane::Properties));
    }

    #[test]
    fn enter_changes_each_kind_of_option_in_the_properties_pane() {
        let mut flag = app_with(1, &["video"]);
        on_property(&mut flag, "commentary");
        assert_eq!(
            flag.act(Action::Edit),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "commentary".to_owned(),
                value: serde_json::Value::Bool(true),
            })
        );

        let mut choice = app_with(1, &["video"]);
        on_property(&mut choice, "compression");
        assert_eq!(
            choice.act(Action::Edit),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "compression".to_owned(),
                value: serde_json::Value::String("default".to_owned()),
            })
        );

        let mut text = app_with(1, &["video"]);
        on_property(&mut text, "delay");
        assert!(text.act(Action::Edit).is_none());
        assert_eq!(text.prompt().map(Prompt::what), Some(Editing::Property));
        text.key_in_prompt(KeyCode::Char('5'), KeyModifiers::NONE);
        let Some(Request::SetTrack {
            property, value, ..
        }) = text.commit_prompt()
        else {
            panic!("the delay prompt did not produce a track edit")
        };
        assert_eq!(property, "delay");
        assert_eq!(value, serde_json::Value::String("5".to_owned()));
    }

    #[test]
    fn alt_and_super_do_not_insert_characters_in_prompts() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        on_property(&mut app, "delay");
        assert!(app.act(Action::Edit).is_none());
        assert_eq!(app.prompt().map(Prompt::what), Some(Editing::Property));
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::ALT);
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.prompt().map(Prompt::value), Some("a"));
    }

    #[test]
    fn the_properties_cursor_skips_everything_that_is_not_a_value() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 5);
        app.set_property_lines(vec![
            None,
            Some("delay".to_owned()),
            None,
            Some("commentary".to_owned()),
            None,
        ]);

        app.act(Action::Focus(Pane::Properties));
        assert_eq!(app.property_cursor(), 1, "focus lands on the first value");
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.property_cursor(),
            3,
            "the label/reference line is skipped"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 1);
    }

    #[test]
    fn returning_from_the_track_table_restores_the_properties_field() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 5);
        app.set_property_lines(vec![
            None,
            Some("delay".to_owned()),
            None,
            Some("commentary".to_owned()),
            None,
        ]);

        app.act(Action::Focus(Pane::Properties));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 3);

        app.act(Action::CrossPane(Side::Left));
        assert_eq!(app.focus(), Focus::Tracks);
        app.act(Action::CrossPane(Side::Right));

        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            app.property_cursor(),
            3,
            "returning to the pane forgot its field"
        );
    }

    #[test]
    fn returning_to_properties_does_not_reset_its_independent_scroll() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 20);
        let mut lines = vec![None; 20];
        lines[1] = Some("delay".to_owned());
        app.set_property_lines(lines);

        app.act(Action::Focus(Pane::Properties));
        app.act(Action::ScrollPage(Direction::Down));
        assert_eq!((app.property_cursor(), app.properties.scroll()), (1, 3));

        app.act(Action::CrossPane(Side::Left));
        app.act(Action::CrossPane(Side::Right));

        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            (app.property_cursor(), app.properties.scroll()),
            (1, 3),
            "returning to the pane coupled its field cursor and text viewport"
        );
    }

    #[test]
    fn arrows_scroll_past_the_first_and_last_properties_fields() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 12);
        let mut lines = vec![None; 12];
        lines[2] = Some("delay".to_owned());
        lines[5] = Some("commentary".to_owned());
        app.set_property_lines(lines);
        app.act(Action::Focus(Pane::Properties));

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 5);
        let before = app.properties.scroll();
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 5, "the last field lost selection");
        assert_eq!(app.properties.scroll(), before + 1);

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 2);
        app.act(Action::ScrollPage(Direction::Down));
        let before = app.properties.scroll();
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 2, "the first field lost selection");
        assert_eq!(app.properties.scroll(), before - 1);
        assert_eq!(app.focus(), Focus::Properties, "an arrow escaped the pane");
    }

    #[test]
    fn paging_scrolls_reference_text_without_moving_the_field_cursor() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 20);
        let mut lines = vec![None; 20];
        lines[1] = Some("delay".to_owned());
        app.set_property_lines(lines);
        app.act(Action::Focus(Pane::Properties));

        app.act(Action::ScrollPage(Direction::Down));
        assert_eq!(app.properties.scroll(), 3);
        assert_eq!(app.property_cursor(), 1, "paging moved the field cursor");
        assert!(
            !app.is_available(Action::Edit),
            "a hidden field stayed active"
        );

        app.act(Action::ScrollPage(Direction::Up));
        assert_eq!(app.properties.scroll(), 0);
        assert!(app.is_available(Action::Edit));
    }

    #[test]
    fn ctrl_u_clears_the_value_in_the_properties_pane() {
        let mut text = app_with(1, &["video"]);
        text.state.tracks[0].settings.delay = "150".to_owned();
        on_property(&mut text, "delay");
        assert_eq!(
            text.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "delay".to_owned(),
                value: serde_json::Value::String(String::new()),
            })
        );

        let mut flag = app_with(1, &["video"]);
        flag.state.tracks[0].settings.commentary = true;
        on_property(&mut flag, "commentary");
        assert_eq!(
            flag.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "commentary".to_owned(),
                value: serde_json::Value::Bool(false),
            })
        );

        let mut choice = app_with(1, &["video"]);
        choice.state.tracks[0].settings.compression = "zlib".to_owned();
        on_property(&mut choice, "compression");
        assert_eq!(
            choice.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "compression".to_owned(),
                value: serde_json::Value::String("default".to_owned()),
            })
        );
    }

    #[test]
    fn a_row_goes_to_the_editor_only_where_there_is_something_to_edit() {
        use crate::command::Target;

        let mut app = app_with(1, &["audio", "chapters", "attachment"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        // A stream: everything the schema says it can carry.
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalise(Target::Row("t0".to_owned()))),
            "a stream row was not offered"
        );

        // A chapters row goes to the chapters, not to the three properties the schema happens to list for one.
        app.tracks.move_to(1, 3, 6);
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalise(Target::Chapters("f0".to_owned()))),
            "a chapters row did not reach its chapters"
        );

        // An older core omits originalName and offers attachment preview only.
        app.tracks.move_to(3, 4, 6);
        assert!(
            !app.is_available(Action::EditRow),
            "an attachment from an older core was offered a name editor"
        );

        // A tags row goes to its tags, by the row -- a file has one set of chapters and several sets of tags, and which row was pressed is the whole question.
        let mut app = app_with(1, &["audio", "tags"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Tags(_)))
            .expect("a tags row");
        app.tracks.move_to(at, 9, 9);

        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalise(Target::Tags("t1".to_owned()))),
            "a tags row did not reach its tags"
        );
    }

    #[test]
    fn attachment_names_are_editable_and_clear_to_the_original() {
        use crate::command::Target;
        use crate::layout::Column::{Copy, Name};

        let state = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                {"id":"t0","type":"attachment","file":"f0","name":"Poster.png","originalName":"cover.png"},
                {"id":"added","type":"attachment","name":"notes.txt","originalName":"notes.txt"},
                {"id":"small-cover-t0","type":"attachment","name":"small_Poster.png","properties":{"generatedCover":true}}
            ]}"#,
        )
        .expect("attachment state");
        let mut app = App::new(state);
        app.learn_schema(a_schema());
        app.set_viewport(6, 6, 6, 6);
        app.set_editable_columns(vec![Copy, Name]);
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.cell().map(Cell::column), Some(Name));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "name".to_owned(),
                value: "".into(),
            })
        );
        app.act(Action::Edit);
        assert_eq!(
            app.prompt().expect("an embedded name prompt").value(),
            "Poster.png"
        );
        assert!(app.commit_prompt().is_none());

        app.act(Action::MoveCursor(Direction::Down));
        assert!(!app.is_available(Action::ClearCell));
        app.act(Action::Edit);
        let prompt = app.prompt_mut().expect("an added attachment name prompt");
        assert_eq!(prompt.value(), "notes.txt");
        prompt.jump(false);
        prompt.insert('m');
        assert_eq!(
            app.commit_prompt(),
            Some(Request::SetTrack {
                tracks: vec!["added".to_owned()],
                property: "name".to_owned(),
                value: "mnotes.txt".into(),
            })
        );
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalise(Target::Row("added".to_owned())))
        );
        assert_eq!(app.rows_for("name").len(), 2);

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.current_track().map(|track| track.id.as_str()),
            Some("small-cover-t0")
        );
        assert!(!app.is_available(Action::Edit));
        assert!(!app.is_available(Action::EditRow));
    }

    #[test]
    fn ctrl_u_removes_external_attachments_without_clobbering_name_reset_or_embedded_rows() {
        use crate::layout::Column::{Copy, Name};

        let state = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                {"id":"t0","type":"attachment","file":"f0","name":"embedded.png","originalName":"embedded.png","copy":true},
                {"id":"a0","type":"attachment","name":"renamed.heic","originalName":"photo.heic","copy":true,"path":"/photos/photo.heic"}
            ]}"#,
        )
        .expect("attachment state");
        let mut app = App::new(state);
        app.learn_schema(a_schema());
        app.set_viewport(6, 6, 6, 6);
        app.set_editable_columns(vec![Copy, Name]);

        // Embedded attachment: ctrl+u on Copy unticks copy rather than removing.
        assert_eq!(app.delegation_of(Action::ClearCell), None);
        assert_eq!(app.reads_as(Action::ClearCell), ("clear", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetCopy {
                track: "t0".to_owned(),
                copy: false,
            })
        );

        // External attachment on Copy: ctrl+u delegates to RemoveAttachment and reads "remove".
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.cell().map(Cell::column), Some(Copy));
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            Some(Action::RemoveAttachment)
        );
        assert_eq!(app.reads_as(Action::ClearCell), ("remove", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::RemoveAttachments {
                attachments: vec!["a0".to_owned()],
            })
        );

        // External attachment on Name: ctrl+u still restores the original filename rather than removing.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.cell().map(Cell::column), Some(Name));
        assert_eq!(app.delegation_of(Action::ClearCell), None);
        assert_eq!(app.reads_as(Action::ClearCell), ("clear", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["a0".to_owned()],
                property: "name".to_owned(),
                value: "".into(),
            })
        );
    }

    #[test]
    fn only_an_attachment_is_offered_to_the_desktop() {
        let mut app = app_with(1, &["audio", "chapters", "attachment", "tags"]);
        app.learn_desktop(true);

        // A stream is not an attachment.
        assert!(
            !app.is_available(Action::View),
            "a stream was offered to the desktop"
        );

        app.tracks.move_to(1, 3, 6);
        assert!(
            !app.is_available(Action::View),
            "a chapters row was offered to the desktop"
        );

        app.tracks.move_to(3, 4, 6);
        assert_eq!(
            app.act(Action::View),
            Some(Request::View {
                track: "t2".to_owned()
            }),
            "an attachment was not offered"
        );

        // And a tags row is *not* offered, which it was for an hour: `x` edits those now, so a key that only shows them would be a second key for less.
        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Tags(_)))
            .expect("the fixture should have a tags row");
        app.tracks.move_to(at, 9, 9);

        assert!(
            !app.is_available(Action::View),
            "a tags row is edited with x, not viewed with v"
        );
    }

    #[test]
    fn with_no_desktop_the_view_key_is_dark_rather_than_silent() {
        // The launcher opens the file on the machine running this program, which over SSH is a screen nobody is watching: it would succeed, report success, and show nothing.
        let mut app = app_with(1, &["attachment"]);

        assert!(
            !app.is_available(Action::View),
            "the key was lit before anybody said there was a desktop"
        );

        app.learn_desktop(true);
        assert!(
            app.is_available(Action::View),
            "learning about the desktop did not light it"
        );

        app.learn_desktop(false);
        assert!(
            !app.is_available(Action::View),
            "it stayed lit with nowhere to open anything"
        );
    }

    #[test]
    fn neither_editor_key_reaches_out_of_the_track_table() {
        // Both are about a row or a column *of the table*.
        let mut app = app_with(1, &["audio"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.set_viewport(6, 6, 6, 6);

        assert!(
            app.is_available(Action::EditRow),
            "the fixture should offer them in the table"
        );
        assert!(app.is_available(Action::EditColumn));

        app.look_at(Focus::Files);
        assert_eq!(
            app.focus(),
            Focus::Files,
            "the files pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered from the files pane"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered from the files pane"
        );

        app.look_at(Focus::Properties);
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "the properties pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered from the properties pane"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered from the properties pane"
        );
    }

    #[test]
    fn without_a_schema_neither_editor_key_is_offered() {
        // The schema decides what a file may contain and what it may say.
        let mut app = app_with(1, &["audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered without a schema"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered without a schema"
        );
    }

    #[test]
    fn a_column_goes_to_the_editor_by_the_cell_the_cursor_is_in() {
        use crate::command::Target;

        let mut app = app_with(1, &["audio", "subtitles"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Name,
        ]);

        // Aimed by the cursor, so there is nothing to pick.
        assert_eq!(
            app.act(Action::EditColumn),
            Some(Request::Externalise(Target::Column("copy".to_owned()))),
            "the copy column was not offered"
        );

        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(crate::layout::Column::Name),
            "the fixture did not reach name"
        );
        assert_eq!(
            app.act(Action::EditColumn),
            Some(Request::Externalise(Target::Column("name".to_owned()))),
            "the name column was not offered"
        );
    }

    #[test]
    fn a_file_with_children_is_not_appended_anywhere() {
        // Only one level of appending exists, so a file that became appended would have nowhere to put the files appended to it.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/one.mkv"},
                 {"id":"f1","fileName":"/media/two.mkv"},
                 {"id":"f2","fileName":"/media/three.mkv","appended":true,"appendedTo":"f1"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);
        app.files.move_to(1, 3, 6);

        assert!(
            app.state.has_appended(&app.state.files[1]),
            "the fixture's middle file has a child"
        );
        assert_eq!(
            app.effect_of(Action::ToggleAppended),
            Effect::Nothing,
            "it offered to drop the child"
        );
    }

    #[test]
    fn the_output_key_waits_for_something_to_write() {
        // It was unconditional, on the reasoning that there is always an output path.
        let mut empty = app_with(0, &[]);
        assert!(
            !empty.is_available(Action::EditDestination),
            "offered with nothing open"
        );
        assert_eq!(
            empty.act(Action::EditDestination),
            None,
            "and it sends nothing"
        );
        assert!(empty.saving().is_none(), "and opens nothing");

        // And the moment there is a file, it is back.
        let mut opened = app_with(1, &["audio"]);
        assert!(
            opened.is_available(Action::EditDestination),
            "not offered with a file open"
        );
        opened.act(Action::EditDestination);
        assert!(opened.saving().is_some_and(Saving::is_destination));
    }

    #[test]
    fn open_attachments_requires_open_media_files_and_not_webm() {
        let mut empty = app_with(0, &[]);
        empty.supports_cover_art = true;
        assert!(
            !empty.is_available(Action::OpenAttachments),
            "open attachments offered with nothing open"
        );
        assert_eq!(
            empty.act(Action::OpenAttachments),
            None,
            "and it performs no transition"
        );
        assert!(empty.opening().is_none(), "and opens nothing");

        let mut opened = app_with(1, &["audio"]);
        opened.supports_cover_art = true;
        assert!(
            opened.is_available(Action::OpenAttachments),
            "open attachments not offered with a media file open"
        );
        opened.act(Action::OpenAttachments);
        assert_eq!(
            opened.opening().map(Opening::what),
            Some(&Opens::Attachments),
            "expected opening attachments picker"
        );

        // Still blocked in WebM mode.
        let mut webm_app = app_with(1, &["video"]);
        webm_app.supports_cover_art = true;
        let mut state = webm_app.state.clone();
        state.global.webm = true;
        webm_app.adopt(state);
        assert!(
            !webm_app.is_available(Action::OpenAttachments),
            "open attachments offered in webm mode"
        );
        assert_eq!(
            webm_app.act(Action::OpenAttachments),
            None,
            "and webm mode performs no transition"
        );
    }

    #[test]
    fn d_focuses_output_and_enter_edits_it() {
        let mut app = app_with(1, &["video"]);

        // Through `adopt`, because that is the only way a state arrives and therefore the only place the facts derived from it are worked out.
        let mut state = app.state.clone();
        state.global.destination = "/media/out.mkv".to_owned();
        app.adopt(state);

        app.act(Action::FocusDestination);
        assert_eq!(app.focus(), Focus::Destination);
        assert!(app.prompt().is_none(), "focusing started an edit");

        app.act(Action::Edit);
        let field = app
            .saving()
            .expect("enter did not open the destination box");
        assert!(field.is_destination());
        assert_eq!((field.directory(), field.name()), ("/media/", "out.mkv"));
    }

    #[test]
    fn the_keyboard_never_lands_in_a_pane_with_nothing_in_it() {
        // The properties pane describes whichever track the table's cursor is on, so with no tracks it has nothing to describe -- and seven places used to set focus, each with its own `if` in front.
        let mut empty = App::new(State::default());
        for pane in [Pane::Files, Pane::Tracks, Pane::Properties] {
            empty.act(Action::Focus(pane));
        }
        empty.act(Action::CrossPane(Side::Right));
        assert!(empty.current_track().is_none());

        // A file with no tracks: the files pane is reachable, the other two are not, whichever key asks.
        let mut files_only = App::new(
            serde_json::from_str(
                r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[]}"#,
            )
            .expect("the fixture should parse"),
        );
        assert_eq!(
            files_only.focus(),
            Focus::Files,
            "it opens where there is something to see"
        );

        for action in [
            Action::Focus(Pane::Tracks),
            Action::Focus(Pane::Properties),
            Action::CrossPane(Side::Right),
        ] {
            files_only.act(action);
            assert_eq!(
                files_only.focus(),
                Focus::Files,
                "{action:?} should have been refused"
            );
        }
    }

    fn columns() -> Vec<crate::layout::Column> {
        use crate::layout::Column::*;
        vec![Copy, Language, Default, Forced, Name]
    }

    #[test]
    fn the_arrows_walk_the_cells_before_they_leave_the_row() {
        use crate::layout::Column::*;

        // Subtitles, because this is about walking every editable cell and they are the row that has every one: forced is offered where it means something, so an audio row is one cell shorter.
        let mut app = app_with(1, &["subtitles", "audio"]);
        app.set_editable_columns(columns());
        app.set_viewport(6, 4, 4, 0);

        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Copy),
            "it starts on the first"
        );

        for expected in [Language, Default, Forced, Name] {
            app.act(Action::CrossPane(Side::Right));
            assert_eq!(app.cell().map(|cell| cell.column()), Some(expected));
            assert_eq!(app.focus(), Focus::Tracks, "still in the table");
        }

        // Out of cells: the next press leaves the row.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Name),
            "and the cell is where you left it"
        );

        // Back, and then leftwards through the cells.
        app.act(Action::CrossPane(Side::Left));
        assert_eq!(app.focus(), Focus::Tracks);

        for expected in [Forced, Default, Language, Copy] {
            app.act(Action::CrossPane(Side::Left));
            assert_eq!(app.cell().map(|cell| cell.column()), Some(expected));
        }

        // The left edge of the table is a dead end, not a way out.
        assert_eq!(
            app.effect_of(Action::CrossPane(Side::Left)),
            Effect::Nothing
        );
    }

    #[test]
    fn a_pointer_can_name_an_editable_cell_directly() {
        use crate::layout::Column::*;

        let mut app = app_with(1, &["subtitles", "chapters"]);
        app.set_editable_columns(columns());

        app.act(Action::PointCell(0, Name));
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.cell().map(Cell::column), Some(Name));

        // Chapters only expose their copy tick; a click in a visually adjacent table column must not create a cell that row cannot edit.
        assert_eq!(app.effect_of(Action::PointCell(1, Name)), Effect::Nothing);
        app.act(Action::PointCell(1, Copy));
        assert_eq!(app.tracks.cursor(), 1);
        assert_eq!(app.cell().map(Cell::column), Some(Copy));
    }

    #[test]
    fn a_pointer_click_uses_enters_action_on_the_exact_cell() {
        use crate::layout::Column::*;

        let columns = vec![Copy, Language, Default, Forced, Enabled, Name];
        let mut app = app_with(1, &["subtitles", "subtitles", "chapters"]);
        app.set_editable_columns(columns);

        assert_eq!(
            app.act(Action::ActivateCell(1, Copy)),
            Some(Request::SetCopy {
                track: "t1".to_owned(),
                copy: false,
            })
        );

        for (column, property, value) in [
            (Default, "default", true),
            (Forced, "forced", true),
            (Enabled, "enabled", false),
        ] {
            assert_eq!(
                app.act(Action::ActivateCell(1, column)),
                Some(Request::SetTrack {
                    tracks: vec!["t1".to_owned()],
                    property: property.to_owned(),
                    value: serde_json::Value::Bool(value),
                }),
                "{column:?} did not toggle the clicked track"
            );
        }

        assert_eq!(app.act(Action::ActivateCell(1, Name)), None);
        let prompt = app.prompt().expect("clicking Name should open its prompt");
        assert_eq!(prompt.what(), Editing::Name);
        assert_eq!(prompt.tracks, ["t1".to_owned()]);

        app.cancel_prompt();
        assert_eq!(app.act(Action::ActivateCell(0, Language)), None);
        assert!(app.cell_takes_text(), "Language should take inline typing");

        // A chapters row has no Name cell.
        assert_eq!(app.act(Action::ActivateCell(2, Name)), None);
        assert!(app.prompt().is_none());
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.cell().map(Cell::column), Some(Language));
    }

    #[test]
    fn a_narrower_terminal_does_not_strand_the_cell() {
        // Which columns are shown depends on the width, so the cell is stored as a column rather than a position: a position would mean a different column after a resize, and the cursor would appear to jump sideways because the window changed.
        use crate::layout::Column::*;

        // Subtitles: the row with every editable cell, since forced is offered only where it means something.
        let mut app = app_with(1, &["subtitles"]);
        app.set_editable_columns(columns());
        for _ in 0..4 {
            app.act(Action::CrossPane(Side::Right));
        }
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Name));

        // The name column survives every width, so the cell stays put even though its position among the shown columns changed.
        app.set_editable_columns(vec![Copy, Name]);
        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Name),
            "same column, new position"
        );

        // A width that drops the column the cursor was on: it falls back rather than pointing at something that is not drawn.
        app.set_editable_columns(vec![Copy, Language]);
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Copy));

        // And a table with no editable columns at all has no cell.
        app.set_editable_columns(vec![]);
        assert_eq!(app.cell(), None);
        assert_eq!(
            app.effect_of(Action::CrossPane(Side::Left)),
            Effect::Nothing
        );
    }

    #[test]
    fn arrows_move_within_the_track_list() {
        let mut app = app_with(1, &["video", "audio", "subtitles"]);

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 2);
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.tracks.cursor(), 1);
    }

    #[test]
    fn the_cursor_crosses_into_the_next_pane_at_an_edge() {
        // The behaviour asked for: arrows navigate freely, including out of a pane, rather than stopping dead and needing a different key.
        let mut app = app_with(2, &["video", "audio"]);
        assert_eq!(app.focus(), Focus::Tracks);

        app.act(Action::MoveCursor(Direction::Up)); // at the top of the tracks
        assert_eq!(
            app.focus(),
            Focus::Files,
            "should have crossed into the files"
        );
        assert_eq!(
            app.files.cursor(),
            1,
            "and landed on the nearest row, the last one"
        );

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.focus(), Focus::Tracks, "and back again");
        assert_eq!(
            app.tracks.cursor(),
            0,
            "landing on the nearest row, the first"
        );
    }

    #[test]
    fn properties_up_crosses_to_files_only_after_reaching_the_top() {
        let mut app = app_with(2, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        app.set_viewport(4, 4, 3, 9);
        app.properties.scroll_to(2);
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 1),
            "the pane must consume its remaining scroll first"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 0)
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Files, 1));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "the remembered right lane was lost"
        );
    }

    #[test]
    fn read_only_properties_scroll_then_cross_at_both_edges() {
        let mut app = app_with(1, &["video"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(4, 4, 3, 9);

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 1),
            "down scrolls"
        );

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 0),
            "and up scrolls back"
        );

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            app.focus(),
            Focus::Files,
            "up did not leave at the true top"
        );
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.focus(), Focus::Properties);

        app.properties.scroll_to(app.properties_limit());
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "down did not leave at the true bottom"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.focus(), Focus::Properties, "up forgot the right lane");
        assert_eq!(app.properties.scroll(), app.properties_limit());
    }

    fn tagged_app() -> App {
        App::new(
            serde_json::from_str(
                r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                     {"id":"t0","type":"video","file":"f0","trackId":0,"copy":true,"properties":{"tag_encoder":"x264"}},
                     {"id":"t1","type":"audio","file":"f0","trackId":1,"copy":true,"properties":{}},
                     {"id":"t2","type":"subtitles","file":"f0","trackId":2,"copy":true,"properties":{"tag_encoder":"ssa"}},
                     {"id":"g0","type":"global-tags","file":"f0","entries":4,"copy":true,"properties":{}},
                     {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":1,"copy":true,"properties":{}},
                     {"id":"x2","type":"tags","file":"f0","trackId":2,"entries":1,"copy":true,"properties":{}}]}"#,
            )
            .expect("the fixture should parse"),
        )
    }

    #[test]
    fn every_treatment_lists_every_track_exactly_once() {
        let app = tagged_app();
        let rows = app.rows();

        let mut seen: Vec<usize> = rows
            .iter()
            .filter_map(|row| row.track())
            .map(|at| at.0)
            .collect();
        seen.sort_unstable();

        assert_eq!(
            seen,
            (0..app.state.tracks.len()).collect::<Vec<_>>(),
            "lost or repeated a track"
        );
    }

    #[test]
    fn the_arrangements_differ_where_they_should() {
        let stacked = tagged_app();
        assert_eq!(
            stacked
                .rows()
                .iter()
                .position(|row| *row == Row::TagsCaptions),
            Some(3)
        );
    }

    #[test]
    fn the_captions_row_is_a_stop_whose_tick_is_the_one_that_drops_them_all() {
        // It is a stop because the tick it carries has to be reachable the way every other tick is: move onto it, press space.
        let mut app = tagged_app();
        app.set_viewport(20, 4, 4, 0);

        let captions = app
            .rows()
            .iter()
            .position(|row| *row == Row::TagsCaptions)
            .expect("a captions row");
        assert_eq!(captions, 3, "which is where this fixture puts it");

        for _ in 0..3 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            app.tracks.cursor(),
            captions,
            "three steps from the top lands on it"
        );
        assert!(app.current_track().is_none(), "and it is not a track");

        // Space there means what the tick under the cursor means.
        assert_eq!(
            app.effect_of(Action::ToggleCopy),
            app.effect_of(Action::ToggleAllTags)
        );
        assert!(matches!(
            app.effect_of(Action::ToggleCopy),
            Effect::Ask(Request::SetCopyMany { .. })
        ));

        // The actions that genuinely need a track still decline.
        assert_eq!(
            app.effect_of(Action::Reorder(Direction::Down)),
            Effect::Nothing
        );
    }

    #[test]
    fn the_tags_caption_has_a_control_but_no_details() {
        let mut app = tagged_app();
        let captions = app
            .rows()
            .iter()
            .position(|row| *row == Row::TagsCaptions)
            .expect("a captions row");
        app.tracks.place(captions, app.rows().len());
        app.set_editable_columns(vec![crate::layout::Column::Copy]);

        // It is a real table stop because its copy tick toggles every tags row.
        assert!(app.is_available(Action::ToggleCopy));

        // It is not a track, though, so the pane whose sole job is describing a track has nothing to focus and every route to it agrees.
        for action in [
            Action::CrossPane(Side::Right),
            Action::Focus(Pane::Properties),
            Action::Point(Pane::Properties, None),
        ] {
            assert!(
                !app.is_available(action),
                "{action:?} should not open track details from a caption"
            );
        }

        app.act(Action::CyclePane(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "Tab skips empty details but keeps the output stop"
        );

        // The tick belongs to the table, not to whichever pane happens to have focus while the table retains its cursor.
        assert_eq!(app.effect_of(Action::ToggleCopy), Effect::Nothing);
    }

    #[test]
    fn wheeling_the_table_cannot_leave_focus_in_details_for_no_track() {
        let mut app = tagged_app();
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        // In this fixture one wheel notch lands exactly on TagsCaptions.
        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.rows().get(app.tracks.cursor()),
            Some(&Row::TagsCaptions)
        );
        assert_eq!(app.focus(), Focus::Tracks);
    }

    #[test]
    fn keeping_or_dropping_all_tags_covers_every_tags_row() {
        let mut app = tagged_app();

        // Everything is copied, so the first press drops the lot -- global tags included, since they carry the same one bit.
        let Effect::Ask(Request::SetCopyMany { tracks, copy }) =
            app.effect_of(Action::ToggleAllTags)
        else {
            panic!("should ask the core to change all of them");
        };
        assert_eq!(
            tracks,
            vec!["g0".to_owned(), "x0".to_owned(), "x2".to_owned()]
        );
        assert!(!copy, "all copied, so the press drops them");

        // From a mixed state it drops rather than restores: the direction is decided by what is there rather than by a remembered toggle, and "get rid of these" is what the key is for -- a mixed state usually got that way by dropping some already.
        app.state.tracks[4].copy = false;
        let Effect::Ask(Request::SetCopyMany { tracks, copy }) =
            app.effect_of(Action::ToggleAllTags)
        else {
            panic!("still something to do");
        };
        assert!(!copy, "some still kept, so the press drops the rest");
        assert_eq!(
            tracks.len(),
            3,
            "including the ones already dropped, so one press settles it"
        );

        // Only once nothing is left does it put them all back.
        for track in app
            .state
            .tracks
            .iter_mut()
            .filter(|track| track.is_tags_row())
        {
            track.copy = false;
        }
        let Effect::Ask(Request::SetCopyMany { copy, .. }) = app.effect_of(Action::ToggleAllTags)
        else {
            panic!("there is always something to do while tags exist");
        };
        assert!(copy, "none kept, so the press restores");

        // A file with no tags has nothing to toggle, and the hint bar dims.
        let bare = app_with(1, &["video"]);
        assert_eq!(bare.effect_of(Action::ToggleAllTags), Effect::Nothing);
    }

    #[test]
    fn a_click_puts_the_cursor_where_it_landed() {
        let mut app = app_with(2, &["video", "audio", "subtitles"]);

        app.act(Action::Point(Pane::Tracks, Some(2)));
        assert_eq!((app.focus(), app.tracks.cursor()), (Focus::Tracks, 2));

        app.act(Action::Point(Pane::Files, Some(1)));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Files, 1));
        assert_eq!(
            app.tracks.cursor(),
            2,
            "the other pane keeps its own cursor"
        );

        // A pane named without a row -- its border, its header, the blank under a short list -- says "work here" and leaves the cursor alone.
        app.act(Action::Point(Pane::Tracks, None));
        assert_eq!((app.focus(), app.tracks.cursor()), (Focus::Tracks, 2));

        // And a row the list does not have is the same thing, rather than a click that drags the cursor to the end.
        app.act(Action::Point(Pane::Tracks, Some(99)));
        assert_eq!(app.tracks.cursor(), 2);

        // Clicking where the cursor already is changes nothing, so the hint bar and the click agree about it.
        assert_eq!(
            app.effect_of(Action::Point(Pane::Tracks, Some(2))),
            Effect::Nothing
        );
    }

    #[test]
    fn attachments_rule_is_inserted_only_between_streams_and_attachments() {
        // Both streams and attachments present -> divider inserted between them.
        let with_both = app_with(1, &["video", "attachment"]);
        let rows = with_both.rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], Row::Stream(_)));
        assert_eq!(rows[1], Row::AttachmentsRule);
        assert!(matches!(rows[2], Row::Stream(_)));

        // Chapters count as stream-level rows above the divider.
        let with_chapters = app_with(1, &["chapters", "attachment"]);
        let rows = with_chapters.rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], Row::Stream(_)));
        assert_eq!(rows[1], Row::AttachmentsRule);
        assert!(matches!(rows[2], Row::Stream(_)));

        // Only streams/chapters -> no attachments rule.
        let only_streams = app_with(1, &["video", "audio", "chapters"]);
        assert!(!only_streams.rows().contains(&Row::AttachmentsRule));

        // Only attachments -> no attachments rule.
        let only_attachments = app_with(1, &["attachment"]);
        assert!(!only_attachments.rows().contains(&Row::AttachmentsRule));

        // Neither -> no attachments rule.
        let empty = app_with(0, &[]);
        assert!(!empty.rows().contains(&Row::AttachmentsRule));
    }

    #[test]
    fn attachments_rule_is_skipped_by_navigation_and_ignores_clicks() {
        let mut app = app_with(1, &["video", "attachment", "tags"]);
        // Rows: 0: video, 1: AttachmentsRule, 2: attachment, 3: TagsCaptions, 4: Tags
        assert_eq!(app.rows()[1], Row::AttachmentsRule);
        assert_eq!(app.tracks.cursor(), 0);

        // Moving Down skips the hairline rule directly to the attachment.
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 2);
        assert_eq!(app.current_track().map(|t| t.kind.as_str()), Some("attachment"));

        // Moving Up skips back to the video stream.
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.current_track().map(|t| t.kind.as_str()), Some("video"));

        // Clicks on the AttachmentsRule are ignored.
        assert_eq!(app.effect_of(Action::Point(Pane::Tracks, Some(1))), Effect::Nothing);
        assert_eq!(app.act(Action::Point(Pane::Tracks, Some(1))), None);
        assert_eq!(app.tracks.cursor(), 0);

        // PointCell and ActivateCell on the AttachmentsRule return None.
        assert_eq!(app.effect_of(Action::PointCell(1, crate::layout::Column::Name)), Effect::Nothing);
        assert_eq!(app.act(Action::PointCell(1, crate::layout::Column::Name)), None);
        assert_eq!(app.act(Action::ActivateCell(1, crate::layout::Column::Name)), None);
        assert_eq!(app.tracks.cursor(), 0);

        // settle_focus never leaves cursor on AttachmentsRule.
        app.tracks.place(1, app.rows().len());
        assert_eq!(app.tracks.cursor(), 1);
        app.settle_focus();
        assert_ne!(app.tracks.cursor(), 1);
        assert!(app.rows()[app.tracks.cursor()].is_selectable());
    }

    #[test]
    fn the_wheel_scrolls_a_pane_without_leaving_it() {
        // Three rows a notch, and no crossing at the edge: a wheel that jumped panes would scroll one list and continue into another.
        let mut app = app_with(2, &["video", "audio", "subtitles", "chapters", "tags"]);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(app.tracks.cursor(), 3);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.tracks.cursor(),
            app.rows().len() - 1,
            "and it stops at the last row rather than overshooting"
        );

        app.act(Action::Wheel(Pane::Tracks, Direction::Up));
        app.act(Action::Wheel(Pane::Tracks, Direction::Up));
        assert_eq!(
            (app.focus(), app.tracks.cursor()),
            (Focus::Tracks, 0),
            "the top is where it stops"
        );
        assert_eq!(
            app.effect_of(Action::Wheel(Pane::Tracks, Direction::Up)),
            Effect::Nothing
        );

        // Over another pane it moves that pane's cursor and leaves the focus alone: turning the wheel is a statement about what you are looking at, not about where you are working.
        app.act(Action::Wheel(Pane::Files, Direction::Down));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Tracks, 1));
    }

    #[test]
    fn the_wheel_over_the_properties_pane_scrolls_its_text() {
        let mut app = app_with(1, &["video"]);
        app.set_viewport(4, 4, 3, 20);

        app.act(Action::Wheel(Pane::Properties, Direction::Down));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Tracks, 3),
            "three lines, and the focus stays put"
        );

        app.act(Action::Wheel(Pane::Properties, Direction::Up));
        assert_eq!(app.properties.scroll(), 0);

        // Clicking into it keeps what was scrolled: the pane is describing the same track, and throwing the position away would undo the reader.
        app.act(Action::Wheel(Pane::Properties, Direction::Down));
        app.act(Action::Point(Pane::Properties, None));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 3)
        );
    }

    #[test]
    fn the_outer_edges_are_dead_ends_rather_than_wrapping() {
        // The output is below the lower panes; it is the bottom edge and does not wrap back to the first file.
        let mut app = app_with(1, &["video", "audio"]);
        app.tracks.place(1, app.rows().len());

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1, "the bottom should stay put");
        assert_eq!(app.focus(), Focus::Destination);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "the bottom should stay put"
        );

        app.focus = Focus::Files;
        app.files.place(0, app.state.files.len());
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.focus(), Focus::Files, "the top should stay put");
    }

    #[test]
    fn hints_are_unavailable_exactly_when_the_action_would_do_nothing() {
        let mut app = app_with(0, &["video", "audio"]);

        // No files, so there is nowhere above the first track.
        assert!(
            !app.is_available(Action::MoveCursor(Direction::Up)),
            "up should be dimmed with no files above"
        );
        assert!(app.is_available(Action::MoveCursor(Direction::Down)));

        app.tracks.place(1, app.rows().len());
        assert!(app.is_available(Action::MoveCursor(Direction::Up)));
        assert!(
            !app.is_available(Action::MoveCursor(Direction::Down)),
            "down should be dimmed at the last track"
        );
    }

    #[test]
    fn reordering_is_offered_only_for_tracks_that_have_a_position() {
        // Chapters have no place in the track order.
        let mut app = app_with(0, &["video", "audio", "chapters"]);

        app.tracks.place(0, app.rows().len());
        assert!(!app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            app.is_available(Action::Reorder(Direction::Down)),
            "the audio track is below the video in the track order"
        );

        app.tracks.place(1, app.rows().len());
        assert!(app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "chapters below the last stream are not room to reorder into"
        );

        app.tracks.place(2, app.rows().len());
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "a chapters track cannot"
        );
        assert!(!app.is_available(Action::Reorder(Direction::Down)));
    }

    #[test]
    fn a_tags_section_is_a_hard_edge_of_the_track_order() {
        let mut app = app_with(0, &["video", "audio", "tags"]);
        let audio = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|at| app.state.track(at))
                    .is_some_and(|track| track.id == "t1")
            })
            .expect("the audio row");
        app.tracks.place(audio, app.rows().len());

        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "offered a move from the last stream into tags"
        );
        assert_eq!(app.act(Action::Reorder(Direction::Down)), None);
    }

    #[test]
    fn toggling_copy_asks_the_core_rather_than_deciding() {
        // Whether a track can be copied depends on its parent, which is a rule the core owns -- so this produces a request, not a mutation.
        let mut app = app_with(0, &["audio"]);

        let request = app.act(Action::ToggleCopy).expect("should ask the core");
        assert_eq!(
            request,
            Request::SetCopy {
                track: "t0".to_owned(),
                copy: false
            }
        );
        assert!(
            app.state.tracks[0].copy,
            "the local copy must not change until the core answers"
        );
    }

    #[test]
    fn adopting_state_keeps_the_cursor_on_the_same_track_after_a_reorder() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.tracks.place(2, app.rows().len()); // on t2

        // The core reports the same tracks in a different order.
        let reordered = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[
                 {"id":"t2","type":"subtitles","copy":true,"enabled":true},
                 {"id":"t0","type":"video","copy":true,"enabled":true},
                 {"id":"t1","type":"audio","copy":true,"enabled":true}]}"#,
        )
        .unwrap();

        app.adopt(reordered);
        assert_eq!(
            app.tracks.cursor(),
            0,
            "the cursor should follow t2 to its new row"
        );
        assert_eq!(app.current_track().unwrap().id, "t2");
    }

    #[test]
    fn adopting_a_shorter_state_pulls_the_cursor_back_into_range() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.tracks.place(2, app.rows().len());

        let fewer = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[{"id":"t9","type":"video"}]}"#,
        )
        .unwrap();
        app.adopt(fewer);

        assert_eq!(
            app.tracks.cursor(),
            0,
            "a stale index would point past the end"
        );
    }

    #[test]
    fn a_reorder_hint_stays_live_at_the_top_of_the_list() {
        // The reported bug: the first video track is perfectly reorderable -- downwards -- but the hint greyed out because availability was read from the up direction alone.
        let mut app = app_with(0, &["video", "audio", "subtitles"]);

        app.tracks.place(0, app.rows().len());
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "nothing above the first row"
        );
        assert!(
            app.is_available(Action::Reorder(Direction::Down)),
            "but it can still go down"
        );

        app.tracks.place(2, app.rows().len());
        assert!(app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "nothing below the last row"
        );

        // Only a single reorderable track has neither direction available.
        let alone = app_with(0, &["video"]);
        assert!(!alone.is_available(Action::Reorder(Direction::Up)));
        assert!(!alone.is_available(Action::Reorder(Direction::Down)));
    }

    // ---- properties ------------------------------------------------------  Navigation is a state machine over a list of rows, so the interesting claims are about *every* sequence of keys rather than the handful anyone thinks to write down.

    /// Where the cursor visibly is: the focused pane and that pane's index. The
    /// other pane's index is deliberately excluded -- crossing panes overwrites
    /// it, and it is not what the user is looking at.
    fn position(app: &App) -> (Focus, usize) {
        match app.focus {
            Focus::Tracks => (Focus::Tracks, app.tracks.cursor()),
            Focus::Files => (Focus::Files, app.files.cursor()),
            Focus::Properties if app.property_lines.iter().any(Option::is_some) => {
                (Focus::Properties, app.properties.cursor())
            }
            Focus::Properties => (Focus::Properties, app.properties.scroll()),
            Focus::Destination => (Focus::Destination, 0),
        }
    }

    /// Everything an action could observably change, minus the status message.
    fn observable(app: &App) -> (Focus, usize, usize, bool, bool) {
        // The prompt counts: enter on a name opens one, and a key whose only effect was invisible here is how the exemption below came to exist.
        (
            app.focus(),
            app.tracks.cursor(),
            app.files.cursor(),
            app.running,
            app.mode().owns_the_keyboard(),
        )
    }

    fn any_kind() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            Just("video"),
            Just("audio"),
            Just("subtitles"),
            // The types with no place in the track order, which is what makes reordering conditional.
            Just("chapters"),
            Just("tags"),
            Just("attachment"),
        ]
    }

    fn any_direction() -> impl Strategy<Value = Direction> {
        prop_oneof![Just(Direction::Up), Just(Direction::Down)]
    }

    /// Quit is left out on purpose: it ends the session, and a sequence after it
    /// says nothing interesting. It has its own example above.
    fn any_action() -> impl Strategy<Value = Action> {
        prop_oneof![
            4 => any_direction().prop_map(Action::MoveCursor),
            2 => any_direction().prop_map(Action::Reorder),
            2 => any_direction().prop_map(Action::CyclePane),
            2 => prop_oneof![
                Just(Action::Focus(Pane::Files)),
                Just(Action::Focus(Pane::Tracks)),
                Just(Action::Focus(Pane::Properties)),
                Just(Action::FocusDestination),
            ],
            2 => prop_oneof![Just(Action::CrossPane(Side::Left)), Just(Action::CrossPane(Side::Right))],
            1 => Just(Action::ToggleCopy),
            1 => Just(Action::Edit),
            // The pointer's two.
            2 => (any_pane(), proptest::option::of(0usize..8)).prop_map(|(pane, row)| Action::Point(pane, row)),
            2 => (any_pane(), any_direction()).prop_map(|(pane, direction)| Action::Wheel(pane, direction)),
        ]
    }

    fn any_pane() -> impl Strategy<Value = Pane> {
        prop_oneof![
            Just(Pane::Files),
            Just(Pane::Tracks),
            Just(Pane::Properties)
        ]
    }

    fn any_app() -> impl Strategy<Value = App> {
        (0usize..4, proptest::collection::vec(any_kind(), 0..5))
            .prop_map(|(files, kinds)| app_with(files, &kinds))
    }

    proptest! {
        /// Prompt editing is a small state machine fed arbitrary Unicode. Every
        /// operation must leave its caret on a grapheme boundary and within the
        /// value, even when an inserted scalar joins a neighbouring grapheme.
        #[test]
        fn prompt_command_sequences_keep_the_caret_valid(
            actions in proptest::collection::vec((0u8..7, any::<char>()), 0..80),
        ) {
            let mut prompt = Prompt::default();

            for (action, character) in actions {
                match action {
                    0 => prompt.insert(character),
                    1 => prompt.backspace(),
                    2 => prompt.step(false),
                    3 => prompt.step(true),
                    4 => prompt.jump(false),
                    5 => prompt.jump(true),
                    _ => prompt.clear(),
                }

                let graphemes = prompt.value().graphemes(true).count();
                prop_assert!(prompt.caret() <= graphemes, "caret {} past {graphemes} graphemes in {:?}", prompt.caret(), prompt.value());
                let boundary = prompt.value().grapheme_indices(true).nth(prompt.caret()).map_or(prompt.value().len(), |(at, _)| at);
                prop_assert_eq!(prompt.byte_at(prompt.caret()), boundary);
            }
        }

        /// However the list is arranged, it holds every track once. Arranging is
        /// a permutation with at most one row added, and anything else means a
        /// track you cannot reach or one that answers twice.
        #[test]
        fn arranging_the_rows_keeps_every_track(app in any_app()) {
            let rows = app.rows();

            let mut seen: Vec<usize> = rows.iter().filter_map(|row| row.track()).map(|at| at.0).collect();
            let listed = seen.len();
            seen.sort_unstable();
            seen.dedup();

            prop_assert_eq!(seen.len(), listed, "a track is listed twice");
            prop_assert_eq!(seen.len(), app.state.tracks.len(), "a track is not listed at all");
        }

        /// The cursor always points at a row that exists, whatever the
        /// arrangement and whatever was pressed.
        #[test]
        fn the_cursor_stays_inside_the_arrangement(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..20),
        ) {
            app.set_viewport(6, 4, 4, 0);

            for action in actions {
                app.act(action);
                app.set_viewport(6, 4, 4, 0);

                let rows = app.rows().len();
                if rows == 0 {
                    continue;
                }
                prop_assert!(app.tracks.cursor() < rows, "cursor {} past {} rows", app.tracks.cursor(), rows);
            }
        }

        /// The details pane is a projection of the current track, never a
        /// freestanding empty destination. This spans direct jumps, Tab,
        /// pointer focus and the less obvious case where a wheel changes the
        /// table cursor without normally changing focus.
        #[test]
        fn focused_details_always_describe_a_track(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..30),
        ) {
            app.set_viewport(6, 4, 4, 12);

            for action in actions {
                app.act(action);
                app.set_viewport(6, 4, 4, 12);

                prop_assert!(app.focus != Focus::Properties || app.current_track().is_some(),
                             "Properties focused on {:?} at row {}", app.rows().get(app.tracks.cursor()), app.tracks.cursor());
            }
        }

        /// The invariant everything else rests on. A cursor past the end is an
        /// index into an empty pane -- and `current_track` returning None where
        /// the screen shows a highlighted row.
        #[test]
        fn no_sequence_of_keys_puts_a_cursor_out_of_range(mut app in any_app(), actions in proptest::collection::vec(any_action(), 0..30)) {
            for action in actions {
                app.act(action);

                let rows = app.rows().len();
                prop_assert!(
                    app.tracks.cursor() < rows || rows == 0,
                    "track cursor {} against {} rows", app.tracks.cursor(), rows
                );
                prop_assert!(
                    app.files.cursor() < app.state.files.len() || app.state.files.is_empty(),
                    "file cursor {} against {} files", app.files.cursor(), app.state.files.len()
                );
            }
        }

        /// The hint bar dims on `is_available`, so a dimmed key that does
        /// something -- or a lit key that does nothing -- is the bar lying.
        #[test]
        fn a_key_does_something_exactly_when_the_hint_says_it_will(mut app in any_app(), actions in proptest::collection::vec(any_action(), 0..30)) {
            for action in actions {
                let available = app.is_available(action);
                let before = observable(&app);
                let message_before = app.message.clone();
                let request = app.act(action);

                if available {
                    let changed = observable(&app) != before || request.is_some() || app.message != message_before;
                    prop_assert!(changed, "{action:?}: the hint was lit and the key did nothing");
                } else if !available {
                    prop_assert_eq!(observable(&app), before, "{:?}: the hint was dimmed and the key acted", action);
                    prop_assert!(request.is_none(), "{action:?}: a dimmed key asked the core");
                }
            }
        }

        /// Asking what a key would do must not do it. `is_available` is called
        /// once per hint on every frame.
        #[test]
        fn asking_what_a_key_would_do_changes_nothing(app in any_app(), action in any_action()) {
            let before = observable(&app);
            let _ = app.effect_of(action);
            let _ = app.is_available(action);
            prop_assert_eq!(observable(&app), before);
        }

        /// A move that worked is undone by the opposite move. This is what makes
        /// the arrows feel like a position rather than a sequence of jumps, and
        /// it has to survive crossing a pane boundary -- the case where up and
        /// down are implemented by different branches.
        #[test]
        fn a_move_is_undone_by_the_opposite_move(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..20),
            direction in any_direction(),
            pane_lines in 0usize..20,
        ) {
            // A real extent, or the properties pane could never scroll and this would pass without ever entering it.
            app.set_viewport(4, 4, 4, pane_lines);

            for action in actions {
                app.act(action);
                app.set_viewport(4, 4, 4, pane_lines);
            }

            let before = position(&app);
            if app.is_available(Action::MoveCursor(direction)) {
                app.act(Action::MoveCursor(direction));
                app.act(Action::MoveCursor(match direction {
                    Direction::Up => Direction::Down,
                    Direction::Down => Direction::Up,
                }));
                prop_assert_eq!(position(&app), before, "moving {:?} and back did not return", direction);
            }
        }

        /// The cursor is on screen after every keypress, at every window size.
        #[test]
        fn the_cursor_is_never_scrolled_off_screen(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..30),
            rows in 1usize..6,
            pane_lines in 0usize..20,
        ) {
            for action in actions {
                app.act(action);
                app.set_viewport(rows, rows, rows, pane_lines);

                // The properties pane is wrapped text rather than rows, but the same rule holds: never scrolled past what there is to show.
                prop_assert!(
                    app.properties.scroll() <= pane_lines.saturating_sub(rows),
                    "properties scrolled to {} with {pane_lines} lines in {rows} rows",
                    app.properties.scroll()
                );

                if !app.rows().is_empty() {
                    let visible = app.tracks.offset()..app.tracks.offset() + rows;
                    prop_assert!(visible.contains(&app.tracks.cursor()),
                                 "track cursor {} outside {:?}", app.tracks.cursor(), visible);
                }

                if !app.state.files.is_empty() {
                    let visible = app.files.offset()..app.files.offset() + rows;
                    prop_assert!(visible.contains(&app.files.cursor()),
                                 "file cursor {} outside {:?}", app.files.cursor(), visible);
                }

                // And never scrolled past what there is to show: blank rows below a list that continues above reads as the list ending.
                let track_rows = app.rows().len();
                prop_assert!(app.tracks.offset() == 0 || app.tracks.offset() + rows <= track_rows,
                             "{} blank rows at the bottom of the tracks", app.tracks.offset() + rows - track_rows);
                prop_assert!(app.files.offset() == 0 || app.files.offset() + rows <= app.state.files.len(),
                             "blank rows at the bottom of the files");
            }
        }

        /// From the top, pressing down reaches every row exactly once and then
        /// stops. One property covering three rules at once: nothing wraps,
        /// nothing is skipped, and no row is unreachable -- including the ones
        /// in the pane you did not start in.
        #[test]
        fn pressing_down_from_the_top_visits_every_row_once(mut app in any_app()) {
            let rows = app.state.files.len()
                + app.rows().iter().filter(|r| r.is_selectable()).count()
                + usize::from(!app.state.files.is_empty());
            prop_assume!(rows > 0);

            let mut guard = 0;
            while app.is_available(Action::MoveCursor(Direction::Up)) {
                app.act(Action::MoveCursor(Direction::Up));
                guard += 1;
                prop_assert!(guard <= rows, "going up did not terminate");
            }

            let mut visited = vec![position(&app)];
            while app.is_available(Action::MoveCursor(Direction::Down)) {
                app.act(Action::MoveCursor(Direction::Down));
                visited.push(position(&app));
                prop_assert!(visited.len() <= rows, "going down did not terminate: {visited:?}");
            }

            let repeated = visited.iter().enumerate().any(|(index, row)| visited[..index].contains(row));
            prop_assert!(!repeated, "a row was visited twice: {visited:?}");
            prop_assert_eq!(visited.len(), rows, "not every row was reachable: {:?}", visited);
        }
    }

    #[test]
    fn scrolling_follows_the_cursor_and_stops_at_the_ends() {
        let mut app = app_with(0, &["video", "audio", "subtitles", "audio", "audio"]);

        app.follow_cursors(2, 0);
        assert_eq!(app.tracks.offset(), 0, "no reason to scroll yet");

        app.tracks.place(3, app.rows().len());
        app.follow_cursors(2, 0);
        assert_eq!(app.tracks.offset(), 2, "should show rows 2 and 3");

        app.tracks.place(0, app.rows().len());
        app.follow_cursors(2, 0);
        assert_eq!(app.tracks.offset(), 0, "back to the top");

        // At the end, the last row sits at the bottom rather than the top -- scrolling further would show blank rows below a list that continues above, which reads as the end of a shorter list.
        app.tracks.place(4, app.rows().len());
        app.follow_cursors(2, 0);
        assert_eq!(app.tracks.offset(), 3);
    }

    #[test]
    fn a_list_that_fits_never_scrolls() {
        let mut app = app_with(0, &["video", "audio"]);
        app.tracks.place(1, app.rows().len());
        app.follow_cursors(10, 0);
        assert_eq!(
            app.tracks.offset(),
            0,
            "two rows in ten cannot need scrolling"
        );
    }

    #[test]
    fn a_shrinking_window_pulls_the_view_back() {
        // The list is redrawn at whatever size the terminal now is, so an offset computed for a taller window has to be reconsidered rather than kept.
        let mut app = app_with(0, &["video", "audio", "subtitles", "audio"]);
        app.tracks.place(3, app.rows().len());
        app.follow_cursors(1, 0);
        assert_eq!(app.tracks.offset(), 3);

        app.tracks.place(0, app.rows().len());
        app.follow_cursors(4, 0);
        assert_eq!(app.tracks.offset(), 0, "everything fits again");
    }

    #[test]
    fn the_details_pane_is_reached_sideways_and_left_the_same_way() {
        let mut app = app_with(1, &["video", "audio"]);
        assert_eq!(app.focus(), Focus::Tracks);

        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        app.act(Action::CrossPane(Side::Left));
        assert_eq!(
            app.focus(),
            Focus::Tracks,
            "and back to the table, not to the files"
        );

        // Not from the file list: the pane describes a track, and stepping into it from there would describe something you were not looking at.
        app.focus = Focus::Files;
        assert!(!app.is_available(Action::CrossPane(Side::Right)));
    }

    #[test]
    fn there_is_nothing_to_detail_without_a_track() {
        let mut app = app_with(2, &[]);

        for action in [
            Action::CrossPane(Side::Right),
            Action::Focus(Pane::Properties),
        ] {
            assert!(
                !app.is_available(action),
                "{action:?} should be unavailable with no tracks"
            );
        }

        // And Tab skips it rather than landing somewhere empty.
        app.act(Action::CyclePane(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "details are skipped, but output remains a focus stop"
        );
    }

    #[test]
    fn tab_walks_all_focus_stops_in_screen_order() {
        let mut app = app_with(1, &["video"]);
        app.focus = Focus::Files;

        for expected in [
            Focus::Tracks,
            Focus::Properties,
            Focus::Destination,
            Focus::Files,
        ] {
            app.act(Action::CyclePane(Direction::Down));
            assert_eq!(app.focus(), expected);
        }
    }

    #[test]
    fn arrows_scroll_read_only_details_without_moving_between_tracks() {
        let mut app = app_with(0, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(10, 0, 4, 9); // nine lines of text in four rows

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.properties.scroll(), 1);
        assert_eq!(
            app.tracks.cursor(),
            0,
            "the track under the cursor must not change"
        );

        for _ in 0..10 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            app.properties.scroll(),
            5,
            "stops with the last line at the bottom"
        );
        assert!(!app.is_available(Action::MoveCursor(Direction::Down)));
    }

    #[test]
    fn a_growing_pane_pulls_the_details_back_into_range() {
        // The pane is remeasured every frame against the terminal's current size, so a scroll position that was valid in a short window has to be reconsidered in a tall one -- otherwise the pane shows blank space with its text scrolled off the top.
        let mut app = app_with(0, &["video"]);
        app.act(Action::CrossPane(Side::Right));

        app.set_viewport(10, 0, 3, 12);
        for _ in 0..20 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            app.properties.scroll(),
            9,
            "the last line sits at the bottom"
        );

        // The window grows: all twelve lines fit, so there is nothing to scroll.
        app.set_viewport(10, 0, 12, 12);
        assert_eq!(app.properties.scroll(), 0);

        // And a text that shrinks -- a track with fewer facts -- does the same.
        app.set_viewport(10, 0, 3, 12);
        for _ in 0..20 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        app.set_viewport(10, 0, 3, 4);
        assert_eq!(app.properties.scroll(), 1);
    }

    #[test]
    fn moving_to_another_track_starts_its_details_from_the_top() {
        // A scroll position measured against one track's text means nothing against another's.
        let mut app = app_with(0, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(10, 0, 2, 20);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.properties.scroll(), 1);

        app.act(Action::CrossPane(Side::Left));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1);
        assert_eq!(
            app.properties.scroll(),
            0,
            "the new track's details start at the top"
        );
    }

    #[test]
    fn quitting_stops_the_loop() {
        let mut app = app_with(0, &["video"]);
        assert!(app.running);
        app.act(Action::Quit);
        assert!(!app.running);
    }
}
