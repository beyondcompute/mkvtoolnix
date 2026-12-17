//! Pure state machine for keyboard navigation, cursor state, and modal surfaces.
//!
//! [`App::act`] takes an [`Action`], updates local state, and returns any
//! [`Request`] for the core or sidecar. Merge rules remain owned by the core.

use crate::command::{AfterExtract, ExtractKind, Request, Target};
use crate::model::State;

mod actions;
mod dialogs;
mod editing;
mod encoding;
mod log;
mod navigation;
mod opening;
mod saving;
mod surface;
mod text;
mod viewport;

pub use actions::{Action, Direction, Focus, Pane, Rank, Scope, Side};
pub use dialogs::{Confirm, Help, confirm_keys_row, help_keys_row};
pub use editing::{Editing, Intent, Next, Prompt, Typing, takes_a_language_character};
pub use encoding::{
    ENCODE_KEYS, Encode, EncodeAction, EncodeBinding, Encoder, Encoders, Encoding, Pending,
    Source, encode_keys_row, widest_encode_keys_row,
};
pub use log::{Log, LogPosition, Message, Severity};
pub use opening::{EntryRole, ImagePickerOutcome, Opening, Opens, opening_keys_row};
pub use saving::{DirectoryName, Saving, saving_keys_row};
pub use surface::SurfaceBinding;
pub(crate) use surface::{find_surface_action, surface_keys_row, surface_plain};
pub use text::{TextField, sanitize_pasted_line, stem_caret};
pub use viewport::{Cell, Extent, Facts, Row, Viewport, rows_of, tags_captions_stuck};

use navigation::Movement;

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
            Self::Confirming(_)
            | Self::Encoding(_)
            | Self::CoverArt(_)
            | Self::Opening(_)
            | Self::Saving(_)
            | Self::Help(_) => true,
            Self::Browsing | Self::Choosing(_) | Self::Entering(_) => false,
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
            | Self::Confirming(_)
            | Self::Help(_) => Anchor::Configuration,
            Self::Saving(field) => field
                .extract_track()
                .map_or(Anchor::Configuration, |track| Anchor::Rows(vec![track.to_owned()])),
            Self::Choosing(field) => Anchor::Rows(field.tracks().to_vec()),
            Self::Entering(prompt) => Anchor::Rows(prompt.tracks.clone()),
            Self::Encoding(setup) => Anchor::Rows(vec![setup.track().to_owned()]),
            Self::CoverArt(edit) => Anchor::Rows(vec![edit.anchor.clone()]),
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Muxing,
    Extracting,
    Encoding,
}

impl Activity {
    pub fn is_busy(self) -> bool {
        self != Self::Idle
    }
}

/// Transient single-line status banner shown above the key hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Ok(String),
    Info(String),
    Alert(String),
}

impl Notice {
    pub fn text(&self) -> &str {
        match self {
            Self::Ok(text) | Self::Info(text) | Self::Alert(text) => text,
        }
    }

    pub fn is_alert(&self) -> bool {
        matches!(self, Self::Alert(_))
    }
}

/// Progress percentage and pacing clock for an active background job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunProgress {
    pub percent: Option<u8>,
    pub pace: crate::pace::Pace,
}

impl RunProgress {
    pub fn started(percent: Option<u8>) -> Self {
        let mut pace = crate::pace::Pace::started();
        pace.observe(percent);
        Self { percent, pace }
    }

    pub fn at(mut self, percent: Option<u8>) -> Self {
        self.percent = percent;
        self.pace.observe(percent);
        self
    }

    pub fn remaining(self) -> Option<std::time::Duration> {
        self.pace.remaining()
    }
}

/// Progress and pacing state of an active `mkvmerge` mux.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Muxing {
    #[default]
    Idle,
    Running(RunProgress),
}

impl Muxing {
    pub fn running(self) -> bool {
        matches!(self, Self::Running(_))
    }

    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Running(progress) => progress.percent,
            Self::Idle => None,
        }
    }

    pub fn remaining(self) -> Option<std::time::Duration> {
        match self {
            Self::Running(progress) => progress.remaining(),
            Self::Idle => None,
        }
    }

    /// Updates progress while preserving the mux's start timestamp in `Pace`.
    pub fn at(self, percent: Option<u8>) -> Self {
        Self::Running(match self {
            Self::Running(progress) => progress.at(percent),
            Self::Idle => RunProgress::started(percent),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum ActiveExtract {
    #[default]
    Idle,
    Running {
        path: String,
        after: AfterExtract,
        progress: RunProgress,
    },
}

impl ActiveExtract {
    fn running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    fn progress(&self) -> Muxing {
        match self {
            Self::Idle => Muxing::Idle,
            Self::Running { progress, .. } => Muxing::Running(*progress),
        }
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
    muxing: Muxing,
    active_extract: ActiveExtract,
    active_encode: encoding::ActiveEncode,
    preferred: Option<crate::layout::Column>,
    editable: Vec<crate::layout::Column>,
    seen_measuring: std::collections::HashMap<String, std::time::Instant>,
    showing: (usize, usize),
    files_visible: bool,
    properties_visible: bool,
    measures: bool,
    notice: Option<Notice>,
    quit_armed: bool,
    pointer_dragging: bool,
    pub running: bool,
    media: std::collections::HashSet<String>,
    schema: Vec<crate::wire::Property>,
    desktop: bool,
    supports_cover_art: bool,
    supports_add_files_attachments: bool,
    supports_extract: bool,
    supports_extract_subtitle: bool,
    opened_in: Option<String>,
    project_path: Option<String>,
    extracted_in: std::collections::HashMap<String, String>,
    encoders: Encoders,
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
    BeginExtract {
        track: String,
        kind: ExtractKind,
    },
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
            | Self::BeginExtract { .. }
            | Self::BeginNamePrompt
            | Self::BeginPropertyPrompt
            | Self::ConfirmOverwrite
            | Self::BeginHelp
            | Self::CycleLog => Effect::Local,
        }
    }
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
            notice: state.global.webm_chapter_warning.clone().map(Notice::Info),
            state,
            focus,
            column: Side::Left,
            tracks: Viewport::default(),
            files: Viewport::default(),
            properties: Extent::default(),
            property_lines: Vec::new(),
            cell: None,
            mode: Mode::default(),
            muxing: Muxing::Idle,
            active_extract: ActiveExtract::Idle,
            active_encode: encoding::ActiveEncode::Idle,
            preferred: None,
            editable: Vec::new(),
            seen_measuring: std::collections::HashMap::new(),
            measures: true,
            quit_armed: false,
            pointer_dragging: false,
            running: true,
            encoders: Encoders::default(),
            encoded_from: std::collections::HashMap::new(),
            media: std::collections::HashSet::new(),
            schema: Vec::new(),
            desktop: false,
            supports_cover_art: false,
            supports_add_files_attachments: false,
            supports_extract: false,
            supports_extract_subtitle: false,
            opened_in: None,
            project_path: None,
            extracted_in: std::collections::HashMap::new(),
            showing: (0, 0),
            files_visible: true,
            properties_visible: true,
        }
    }

    pub fn starting_from(state: State, directory: Option<String>) -> Self {
        let mut app = Self::new(state);
        app.opened_in = directory;
        app
    }

    pub fn remember_project_path(&mut self, path: String) {
        let abs = crate::paths::absolutize(&path);
        if let Some(parent) = std::path::Path::new(&abs).parent()
            && !parent.as_os_str().is_empty()
            && parent.is_dir()
        {
            self.opened_in = Some(crate::paths::with_separator(parent));
        }
        self.project_path = Some(abs);
    }

    pub fn clear_project_path(&mut self) {
        self.project_path = None;
    }

    pub fn project_path(&self) -> Option<&str> {
        self.project_path.as_deref()
    }

    pub fn remember_extracted_in(&mut self, source_file: String, output_path: &str) {
        let abs = crate::paths::absolutize(output_path);
        if let Some(parent) = std::path::Path::new(&abs).parent()
            && !parent.as_os_str().is_empty()
            && parent.is_dir()
        {
            self.extracted_in
                .insert(source_file, crate::paths::with_separator(parent));
        }
    }

    pub fn learn_add_files_attachments(&mut self, supported: bool) {
        self.supports_add_files_attachments = supported;
    }

    pub fn learn_extract(&mut self, supported: bool) {
        self.supports_extract = supported;
    }

    pub fn supports_extract(&self) -> bool {
        self.supports_extract
    }

    pub fn learn_extract_subtitle(&mut self, supported: bool) {
        self.supports_extract_subtitle = supported;
    }

    pub fn extractable(&self) -> Option<(&crate::model::Track, ExtractKind)> {
        let track = self.current_track()?;
        if track.is_stream() && track.kind == "subtitles" {
            return (self.supports_extract || self.supports_extract_subtitle)
                .then(|| {
                    track
                        .extractable_subtitle_extension()
                        .map(|ext| (track, ExtractKind::Subtitle { extension: ext.to_owned() }))
                })
                .flatten();
        }
        if !self.supports_extract {
            return None;
        }
        if track.is_attachment() && !track.is_external_attachment() && !track.generated_cover() {
            return Some((track, ExtractKind::Attachment));
        }
        if track.is_chapters() && !track.is_external_chapters() {
            return Some((track, ExtractKind::Chapters { overridden: track.is_overridden() }));
        }
        None
    }

    pub fn extractable_subtitle(&self) -> Option<(&crate::model::Track, &str)> {
        if !(self.supports_extract || self.supports_extract_subtitle) {
            return None;
        }
        match self.rows().get(self.tracks.cursor()) {
            Some(Row::Stream(at)) => self.state.track(*at).and_then(|track| {
                track
                    .extractable_subtitle_extension()
                    .map(|ext| (track, ext))
            }),
            _ => None,
        }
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
            .filter(|track| {
                let appended = track.stream().is_some_and(|stream| stream.appended());
                !track.generated_cover()
                    && !track.is_external_chapters()
                    && property.applies_to(&track.kind)
                    && !(appended && property.skip_when_appended)
            })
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
            | Action::Extract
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

            Action::Mux if self.activity() == Activity::Muxing => "stop mux",
            Action::Encode if self.activity() == Activity::Encoding => "stop encode",
            Action::Extract if self.activity() == Activity::Extracting => "stop extract",
            Action::Extract
                if self.focus == Focus::Tracks
                    && matches!(
                        self.extractable(),
                        Some((_, ExtractKind::Chapters { overridden: true }))
                    ) =>
            {
                "extract original"
            }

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
                        .is_some_and(crate::model::Track::is_external_chapters) =>
            {
                "remove"
            }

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
                (Focus::Tracks, Side::Right) if self.has_content(Pane::Properties) => {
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
            Action::OpenAttachments => (self.facts.open() && self.supports_cover_art && !self.state.global.is_webm_output())
                .then_some(Transition::BeginOpening(Opens::Attachments)),
            Action::Save => (self.facts.open()
                && !matches!(self.activity(), Activity::Muxing | Activity::Extracting))
            .then_some(Transition::BeginSaving),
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

            Action::Encode => match self.activity() {
                Activity::Encoding => Some(Transition::Ask(Request::AbortEncode)),
                Activity::Muxing | Activity::Extracting => None,
                Activity::Idle => {
                    if self.focus() != Focus::Tracks {
                        return None;
                    }
                    let Some(track) = self.encodable() else {
                        return self
                            .encode_refusal()
                            .map(|why| Transition::Message(why.to_owned()));
                    };
                    let id = track.id.clone();
                    let needs_stream_identity = self
                        .state
                        .source_of(track)
                        .is_some_and(crate::model::File::requires_stream_identity);
                    Some(match self.encoders.why_for(needs_stream_identity) {
                        None => Transition::Ask(Request::ProbeSource { track: id }),
                        Some(why) => Transition::Message(why),
                    })
                }
            },

            Action::Extract => match self.activity() {
                Activity::Extracting => Some(Transition::Ask(Request::AbortExtract)),
                Activity::Muxing | Activity::Encoding => None,
                Activity::Idle => {
                    if self.focus() != Focus::Tracks {
                        return None;
                    }
                    let (track, kind) = self.extractable()?;
                    if self
                        .state
                        .source_of(track)
                        .is_some_and(crate::model::File::is_incomplete)
                    {
                        return Some(Transition::Message(
                            "cannot extract while the source file is incomplete — wait for the download to finish".to_owned(),
                        ));
                    }
                    Some(Transition::BeginExtract {
                        track: track.id.clone(),
                        kind,
                    })
                }
            },

            Action::EditRow | Action::EditColumn
                if matches!(self.activity(), Activity::Muxing | Activity::Extracting)
                    || self.focus() != Focus::Tracks =>
            {
                None
            }

            Action::EditRow => match self.current_track()? {
                track if track.is_chapters() => Some(Transition::Ask(Request::Externalize(
                    Target::Chapters(track.id.clone()),
                ))),
                track if track.is_tags_row() => Some(Transition::Ask(Request::Externalize(
                    Target::Tags(track.id.clone()),
                ))),
                track
                    if (track.is_stream() || track.attachment_original_name().is_some())
                        && self.schema.iter().any(|property| {
                            let appended = track.stream().is_some_and(|stream| stream.appended());
                            property.applies_to(&track.kind)
                                && !(appended && property.skip_when_appended)
                        }) =>
                {
                    Some(Transition::Ask(Request::Externalize(Target::Row(
                        track.id.clone(),
                    ))))
                }
                _ => None,
            },

            Action::EditColumn => self
                .column_property()
                .filter(|property| !self.rows_for(property).is_empty())
                .map(|property| Transition::Ask(Request::Externalize(Target::Column(property)))),

            Action::CoverArt => self
                .current_track()
                .filter(|track| {
                    self.supports_cover_art
                        && self.focus() == Focus::Tracks
                        && !self.state.global.is_webm_output()
                        && track.copy
                        && track.is_cover_image()
                })
                .map(|track| {
                    Transition::Ask(Request::OpenCoverArt { track: track.id.clone() })
                }),

            Action::View => (self.desktop && self.focus() == Focus::Tracks)
                .then(|| self.current_track())
                .flatten()
                .filter(|track| track.is_attachment())
                .map(|track| {
                    Transition::Ask(Request::View {
                        track: track.id.clone(),
                    })
                }),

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

            Action::Mux => match self.activity() {
                Activity::Muxing => Some(Transition::Ask(Request::Abort)),
                Activity::Encoding | Activity::Extracting => None,
                Activity::Idle => {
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
            },

            Action::CycleLog => (!self.messages.is_empty()).then_some(Transition::CycleLog),
            Action::EditDestination => self.facts.open().then_some(Transition::BeginDestination),

            Action::ClearCell => {
                if self.focus == Focus::Tracks
                    && let Some(track) = self
                        .current_track()
                        .filter(|track| track.is_external_chapters() || track.is_overridden())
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
                (Focus::Tracks, Some(track))
                    if !track.generated_cover() && !track.is_external_chapters() =>
                {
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

    pub fn activity(&self) -> Activity {
        if self.state.muxing {
            Activity::Muxing
        } else if self.state.extracting || self.active_extract.running() {
            Activity::Extracting
        } else if self.pending_encode().is_some() {
            Activity::Encoding
        } else {
            Activity::Idle
        }
    }

    pub fn extracting(&self) -> Muxing {
        self.active_extract.progress()
    }

    pub fn start_extract(&mut self, path: String, after: AfterExtract) {
        self.active_extract = ActiveExtract::Running {
            path,
            after,
            progress: RunProgress::started(None),
        };
    }

    pub fn note_extract_progress(&mut self, percent: Option<u8>) {
        self.active_extract = match &self.active_extract {
            ActiveExtract::Idle => ActiveExtract::Running {
                path: String::new(),
                after: AfterExtract::Nothing,
                progress: RunProgress::started(percent),
            },
            ActiveExtract::Running {
                path,
                after,
                progress,
            } => ActiveExtract::Running {
                path: path.clone(),
                after: *after,
                progress: progress.at(percent),
            },
        };
    }

    pub fn finish_extract(&mut self) -> Option<(String, AfterExtract)> {
        match std::mem::take(&mut self.active_extract) {
            ActiveExtract::Idle => None,
            ActiveExtract::Running { path, after, .. } => Some((path, after)),
        }
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn message(&self) -> Option<&str> {
        self.notice.as_ref().map(Notice::text)
    }

    pub fn muxing(&self) -> Muxing {
        self.muxing
    }

    pub fn note_mux_progress(&mut self, percent: Option<u8>) {
        self.muxing = self.muxing.at(percent);
    }

    pub fn clear_mux_progress(&mut self) {
        self.muxing = Muxing::Idle;
    }

    pub fn set_error(&mut self, text: String) {
        self.notice = Some(Notice::Alert(text));
    }

    pub fn set_ok(&mut self, text: String) {
        self.notice = Some(Notice::Ok(text));
    }

    pub fn set_notice(&mut self, text: String) {
        self.notice = Some(Notice::Info(text));
    }

    pub fn clear_message(&mut self) {
        self.notice = None;
    }

    pub fn quit_armed(&self) -> bool {
        self.quit_armed
    }

    pub fn disarm_quit(&mut self) {
        self.quit_armed = false;
    }

    pub fn set_pointer_dragging(&mut self, dragging: bool) {
        self.pointer_dragging = dragging;
    }

    /// Marks `files` as actively measuring past the spinner grace period.
    pub fn mark_measuring(&mut self, files: Vec<String>) {
        let past = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        self.state.measuring = files;
        self.seen_measuring = self
            .state
            .measuring
            .iter()
            .map(|id| (id.clone(), past))
            .collect();
    }

    #[cfg(test)]
    pub(crate) fn set_mux_progress_for_test(&mut self, progress: RunProgress) {
        self.muxing = Muxing::Running(progress);
    }

    #[cfg(test)]
    pub(crate) fn set_encode_progress_for_test(
        &mut self,
        track: String,
        output: String,
        progress: RunProgress,
    ) {
        self.active_encode = encoding::ActiveEncode::Running {
            pending: Pending {
                track,
                output,
                in_fallback_dir: false,
            },
            progress,
        };
    }

    pub fn request_quit(&mut self, via_ctrl_c: bool) {
        if self.activity().is_busy() && !self.quit_armed {
            self.quit_armed = true;
            let key = if via_ctrl_c { "Ctrl+C" } else { "q" };
            self.set_error(format!(
                "operation in progress — press {key} again to stop and quit"
            ));
        } else {
            self.running = false;
        }
    }

    /// Executes `action` and returns any resulting core or sidecar [`Request`].
    pub fn act(&mut self, action: Action) -> Option<Request> {
        if action != Action::Quit {
            self.disarm_quit();
        }
        self.clear_message();

        match self.plan(action)? {
            Transition::Quit => {
                self.request_quit(false);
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
                    Pane::Tracks => {
                        let was_on = self.current_track().map(|track| track.id.clone());
                        self.tracks.scroll_to(offset, self.rows().len(), track_rows);
                        self.settle_focus();
                        if self.current_track().map(|track| track.id.as_str()) != was_on.as_deref()
                        {
                            self.properties.scroll_to(0);
                            self.properties.place(0);
                            self.property_lines.clear();
                            self.follow_source_file();
                        }
                    }
                    Pane::Properties => self.properties.scroll_to(offset),
                }
                None
            }
            Transition::Message(why) => {
                self.set_notice(why);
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
            Transition::BeginExtract { track, kind } => {
                self.begin_extract(track, kind);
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
                    on_cancel: None,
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

    /// Replaces the mirrored [`State`], preserving track and file cursors by ID.
    pub fn adopt(&mut self, state: State) {
        let was_on = self.current_track().map(|track| track.id.clone());
        let file_was_on = self
            .state
            .files
            .get(self.files.cursor())
            .map(|file| file.id.clone());

        // Surface a newly lossy destination or replacement once. A background
        // refresh must neither repeat the notice nor erase unrelated messages.
        let previous = &self.state.global.webm_chapter_warning;
        let next = &state.global.webm_chapter_warning;
        if previous != next || self.state.global.chapters != state.global.chapters {
            if let Some(warning) = next {
                self.set_notice(warning.clone());
            } else if let (Some(warning), Some(Notice::Info(text))) = (previous, &self.notice)
                && text.contains(warning)
            {
                self.clear_message();
            }
        }

        self.state = state;
        self.facts = Facts::of(&self.state);
        self.note_scans();

        if let Some(id) = &was_on
            && let Some(at) = self.state.position_of(id)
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

        if self.current_track().map(|track| track.id.as_str()) != was_on.as_deref() {
            self.properties.scroll_to(0);
            self.properties.place(0);
            self.property_lines.clear();
            self.follow_source_file();
        }

        // Close any row-anchored mode whose anchored track no longer exists in the adopted state.
        if let Anchor::Rows(anchored) = self.mode.anchor()
            && anchored
                .iter()
                .any(|id| self.state.position_of(id).is_none())
        {
            self.mode = Mode::Browsing;
        }
    }

    pub fn mode(&self) -> &Mode {
        &self.mode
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
mod tests;
