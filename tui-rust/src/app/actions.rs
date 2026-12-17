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


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Files,
    Tracks,
    Properties,
}

impl Pane {
    pub(super) fn focus(self) -> Focus {
        match self {
            Self::Files => Focus::Files,
            Self::Tracks => Focus::Tracks,
            Self::Properties => Focus::Properties,
        }
    }

    pub(super) fn of(focus: Focus) -> Self {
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
    /// Extract the current text subtitle track to disk, or abort a running extraction.
    Extract,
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
                | Self::Extract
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
            | Self::Extract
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
            | Self::Extract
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
            Self::Encode => "re-encode",
            Self::Extract => "extract",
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
            | Self::Extract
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
            | Self::Extract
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
            | Self::Extract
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
