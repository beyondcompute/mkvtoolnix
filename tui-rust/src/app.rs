//! What the keyboard does, and where the cursor is.
//!
//! Kept apart from drawing and from the terminal so that navigation is testable
//! as arithmetic: [`App::act`] takes an [`Action`] and mutates state, and nothing
//! in here knows what a key is. The keymap turns keys into actions; this decides
//! what an action means.
//!
//! No merge rules live here either. Toggling copy on a track sends
//! `merge.setCopy` and adopts whatever comes back, because whether a track *can*
//! be copied depends on its parent — a rule the core owns.

use crate::command::{Request, Target};
use crate::model::State;
use unicode_segmentation::UnicodeSegmentation;

/// Where the keyboard is pointing. Which pane has focus changes what the arrow
/// keys do, so the application owns it and passes it to the renderer as input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Files,
    Tracks,
    Properties,
    /// The output path on the status row. It has no list cursor of its own: focus
    /// makes Enter edit the value and lets vertical navigation include the row.
    Destination,
}

/// Up or down. Modelled as data rather than as two unrelated variants, because
/// almost everything here comes in a pair and the pairing is a fact about the
/// domain, not a coincidence of naming.
///
/// The version with `MoveUp` and `MoveDown` as separate variants let a hint
/// label one of them and silently ignore the other, and that is exactly what
/// happened: "reorder" greyed out on the first track because availability was
/// read from the up direction alone. With the direction inside the action there
/// is no first direction to accidentally privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    /// +1 or -1, for arithmetic on an index.
    pub fn delta(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
        }
    }

    pub const BOTH: [Direction; 2] = [Direction::Up, Direction::Down];
}

/// Left or right. Paired for the same reason `Direction` is: a hint should cover
/// both halves of a movement without a caller deciding which one to name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// What an arrow key resolves to. Distinct from `Action` because it is an
/// answer, not a request: the same key means "scroll" in one pane and "go to
/// that row" in another, and the difference is the application's to work out
/// once rather than each caller's to re-derive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Movement {
    /// Move the right pane as reference text without changing its form field.
    Scroll(Direction, usize),
    /// Focus a control that has no row cursor of its own.
    Focus(Focus),
    /// Enter the Properties form at the edge adjacent to the row being left.
    /// Direct focus preserves its field; vertical crossing is geometric.
    PropertiesEdge(Direction),
    /// Put a list's cursor on a row. `take_focus` is what separates a click or
    /// an arrow -- which mean "work here" -- from a turn of the wheel, which
    /// means "show me more of that" about a pane you may not be working in.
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

/// Everything the keyboard can ask for.
///
/// A closed list, so the keymap and the hint bar are both derived from one place
/// rather than kept in step by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Move the cursor, crossing into the neighbouring pane at an edge.
    MoveCursor(Direction),
    /// Move the *track* under the cursor.
    /// Move what the cursor is on, one position, within the list it is in.
    ///
    /// One action for both panes rather than one each: it means "move this", the
    /// pane under the cursor says what "this" is, and a key that changed name
    /// between panes would need two hints for one gesture.
    Reorder(Direction),
    /// Step to the next or previous pane.
    CyclePane(Direction),
    /// Step sideways: out of the table into the properties pane, and back.
    CrossPane(Side),
    /// Jump straight to a named pane.
    Focus(Pane),
    /// Jump straight to the output field.
    FocusDestination,
    /// Put the cursor where the pointer is: a pane, and a row of it when the
    /// pointer was on one. `None` for a click that named a pane but no row --
    /// its border, its header, the blank under a short list -- which still says
    /// "work here" and should not move a cursor that is already somewhere.
    Point(Pane, Option<usize>),
    /// Put the track cursor on a particular editable cell. A pointer click names
    /// both coordinates at once; treating it as only a row click left the cell
    /// cursor walking whichever column the keyboard had last visited.
    PointCell(usize, crate::layout::Column),
    /// Act on the exact editable cell the pointer clicked. This is atomic rather
    /// than `PointCell` followed by `Edit`: if the first action were refused, the
    /// second could otherwise act on the previously selected cell.
    ActivateCell(usize, crate::layout::Column),
    /// Turn the wheel over a pane. Not `MoveCursor`, which crosses into the
    /// neighbouring pane at an edge: a wheel that jumped panes would scroll one
    /// list and continue into another, which is not what turning it means.
    Wheel(Pane, Direction),
    /// Scroll the focused Properties pane by one visible page without moving
    /// its field cursor.
    ScrollPage(Direction),
    ToggleCopy,
    /// Keep or drop every tags row at once -- the operation mkvmerge itself has
    /// a flag for (`--no-track-tags`), and the common case: a subset is the
    /// unusual thing to want.
    ToggleAllTags,
    /// Scroll a pane's window to start at this row, as dragging its scrollbar
    /// says. Not a cursor move: the window leads, and the cursor follows only as
    /// far as staying on screen requires.
    ScrollTo(Pane, usize),
    /// Take back the last edit, or put it back. The core answers both -- it is
    /// the only one that knows which edits changed anything.
    Undo,
    Redo,
    /// Empty the cell under the cursor, whatever emptying means for it: no
    /// name, no tick, and `und` for a language -- which is Matroska's own way of
    /// saying it does not know.
    ClearCell,
    /// Edit the output path.
    EditDestination,
    /// Start the mux, or stop the one that is running. One key: while a mux is
    /// running it is the only thing that key could mean.
    Mux,
    /// Open the re-encode settings for the track under the cursor.
    Encode,
    /// Open a file: a source file joins the configuration, a `.mtxcfg` replaces
    /// it.
    Open,
    /// Save the whole configuration for opening later.
    Save,
    /// Append a file onto the one under the cursor -- concatenation, not
    /// another file beside it.
    Append,
    /// Stand the appended file under the cursor on its own.
    /// Change whether this file is appended to the one above it -- either way.
    /// `Request::Detach` and `Request::Reappend` are the two halves.
    ToggleAppended,
    /// Close the file under the cursor, and its tracks with it.
    CloseFile,
    Edit,
    /// Hand this row to `$EDITOR` -- every property it can carry, at once.
    ///
    /// What the table is worst at: sixteen fields is more than a line can hold,
    /// so eleven of them have no column and the five that do are walked to one
    /// cell at a time.
    EditRow,
    /// Hand this column to `$EDITOR` -- one property, down every row that has
    /// it. The other thing the table is worst at, and the one a text editor is
    /// unarguably better at: twenty names, changed in one pass.
    EditColumn,
    /// Puts the message log away, or brings the history back.
    CycleLog,
    /// Hand this attachment to whatever the desktop opens it with.
    ///
    /// A view rather than an edit, and the only key here that reaches outside the
    /// program without offering to bring anything back. The file written for it is
    /// read-only for exactly that reason.
    View,
    Quit,
}

/// How hard a hint fights to stay on the bar when there is not room for all of
/// them.
///
/// The bar is a budget, and something has to go. Before this, what went was
/// whatever came last -- so *position in `keys.rs`* decided which key a reader
/// could still see. Adding `v view` pushed `e encode` off a hundred-column bar,
/// not because view matters more than encode but because `v` sits earlier in the
/// file. Display order and survival order are different questions and this is the
/// second one.
///
/// Ranked by what a reader loses. Nothing is worse than being unable to get out or
/// unable to write the file; navigation is what every terminal program shares and
/// the arrows are the one control nothing can shadow, so it is the cheapest thing
/// to stop spelling out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// The way out, and the thing the program is for.
    Vital,
    /// What the session is: the file being written, the files going in, taking a
    /// step back.
    Standing,
    /// What can be done to the row under the cursor.
    Working,
    /// True but not worth a column: what every reader already knows, or what a
    /// reader who has got this far has already found.
    Spellable,
}

/// What a hint is about, which decides what the bar does when it cannot act.
///
/// Three kinds, and they earn different treatment. A global key is always part
/// of the program -- quitting, muxing, opening, moving between panes -- so it
/// stays on screen and greys: its absence would read as the program having lost
/// a capability. A contextual key is about the row you are on, and there is
/// nothing to say about it when you are somewhere else, so it leaves rather
/// than sitting there greyed.
///
/// The distinction is what stops the bar being a wall of grey: on a chapters row
/// most of the editing keys mean nothing, and eight dim entries say less than
/// three bright ones.
///
/// A session key is the third: not about a row, but about there being a
/// configuration at all. Saving one when nothing is open is not a capability
/// that has gone missing, it is an act with no subject -- so it leaves too, and
/// comes back with the first file. It keeps the globals' place in the row while
/// it is there, because it belongs with them and moving it as well as showing
/// it would be two changes to notice instead of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Session,
    Contextual,
}

impl Action {
    /// Whether this key puts another surface in front of you.
    ///
    /// `x` and `ctrl+x` open `$EDITOR`, `v` hands an attachment to the desktop,
    /// `e` opens the re-encode box and `a` the open box. Every other key about
    /// the row under the cursor changes the table you are looking at -- a tick,
    /// a cell, an order -- and you see the result where you already are. These
    /// take you somewhere, which is worth knowing before pressing rather than
    /// after.
    ///
    /// Contextual only. `o` and `s` open boxes too and do not carry this: they
    /// are on the bar whatever the cursor is on, so a reader meets them once and
    /// keeps them, while the contextual set changes underneath and is where
    /// "what does this one do to this row" is actually asked.
    pub fn opens_a_surface(self) -> bool {
        matches!(
            self,
            Self::EditRow | Self::EditColumn | Self::View | Self::Encode | Self::Append
        )
    }

    /// Whether this is a key the program always has, or one about what is under
    /// the cursor.
    pub fn scope(self) -> Scope {
        match self {
            // The program: navigation, and the things you can always do to the
            // configuration as a whole.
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
            | Self::Quit => Scope::Global,

            // The row: what can be done to whatever the cursor is on. Every one
            // of these is dark on some rows and bright on others, which is the
            // definition of the kind.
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
            | Self::CloseFile
            | Self::Append => Scope::Contextual,

            // Opening and saving belong to the whole configuration. Appending
            // does not: it needs the file under the cursor as its target, so it
            // lives with the row actions above and leaves with them elsewhere.
            Self::Open => Scope::Global,

            // Saving is the one key here whose subject can be absent. Muxing
            // looks like it too and is not: it is what the program is for, so it
            // greys rather than leaving -- see `Rank::Vital`.
            //
            // The log is the same shape: with nothing said there is nothing to
            // read, and a key for an empty list is a key that teaches nothing.
            Self::Save | Self::CycleLog => Scope::Session,
        }
    }

    /// How hard this hint fights for its columns. See `Rank`.
    pub fn rank(self) -> Rank {
        match self {
            // Getting out, and writing the file. `Quit` was the old `essential`
            // flag and `Mux` joins it: a bar that cannot say how to produce the
            // output is a bar that has dropped the point of the program.
            Self::Quit | Self::Mux => Rank::Vital,

            // What the session is rather than what the cursor is on. The
            // destination is what you check before pressing the key that writes it;
            // opening is how a session starts, saving is how it persists, and undo
            // is what makes everything else safe to try.
            Self::EditDestination
            | Self::Open
            | Self::Save
            | Self::Append
            | Self::Undo
            | Self::Redo => Rank::Standing,

            // The row under the cursor. These are the reason the table is on
            // screen, and they are already dropped when they would do nothing --
            // so one that is *shown* is one that would work here.
            Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Edit
            | Self::ClearCell
            | Self::Reorder(_)
            | Self::ToggleAppended
            | Self::CloseFile
            | Self::Encode
            | Self::EditRow
            | Self::EditColumn
            | Self::CycleLog
            | Self::View => Rank::Working,

            // Every terminal program moves with the arrows and changes pane with
            // tab. A reader who does not know that is not helped by four columns,
            // and the arrows are the one control no cell can shadow -- so this is
            // the cheapest thing to stop spelling out when the row is full.
            Self::MoveCursor(_)
            | Self::CyclePane(_)
            | Self::CrossPane(_)
            | Self::Focus(_)
            | Self::FocusDestination => Rank::Spellable,

            // Never on the bar: there is no key to name. A pointer gesture is
            // discovered by pointing.
            Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::Wheel(..)
            | Self::ScrollPage(..)
            | Self::ScrollTo(..) => Rank::Spellable,
        }
    }

    /// What the hint bar calls it. Directional actions share a label, which is
    /// what makes one hint able to cover both.
    pub fn label(self) -> &'static str {
        match self {
            Self::MoveCursor(_) => "move",
            Self::Reorder(_) => "reorder",
            Self::CyclePane(_) => "focus",
            Self::CrossPane(_) => "details",
            // One label for all four, because they share one hint: naming the
            // first of them would say "files" over a key that also goes to two
            // other places.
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
            // "save cfg", not "save": `m` writes the file this program is for,
            // and a bare "save" beside it reads as the same act rather than as
            // storing the configuration that produces it.
            Self::Save => "save cfg",
            Self::Append => "append",
            Self::CloseFile => "close",
            // "un-append": the word for undoing the thing the key beside it does.
            // The action is called `Detach` and the screen never says so -- see
            // "The words on screen" in the README, which is where that is allowed
            // to happen on purpose.
            // The default; the bar replaces it with "append" on a file that is
            // not one -- one key, both directions, and the word says which. See
            // `hint_state`.
            Self::ToggleAppended => "un-append",
            // "change", not "edit". Three keys now do something a person would
            // call editing -- this one, `x` and `ctrl+x` -- and a bar reading
            // "enter edit  x edit row  ctrl+x edit column" invites the question
            // of which one is the real edit. This one changes the cell under the
            // cursor, in place, and that is the narrower word.
            Self::Edit => "change",
            // A verb, because "row" and "column" were not one. `x row` named a
            // cell of a table and said nothing about what pressing it does -- and
            // on a chapters row it does not edit a row at all. The word for the
            // object is settled per row by `App::names`; this is the default.
            Self::EditRow => "edit track",
            Self::EditColumn => "edit column",
            // Overridden per state by `App::names`, which knows whether the key
            // is about to open the history or put it away.
            Self::CycleLog => "show log",
            Self::View => "view",
            Self::Quit => "quit",
        }
    }

    /// The action that takes this one back, if one does.
    ///
    /// Not `counterpart`, which is about *direction*: up and down are a pair and
    /// neither undoes the other. An inverse undoes. The two are separate questions
    /// and `counterpart` answers `None` for undo and redo on purpose, so that each
    /// is lit by its own availability.
    ///
    /// What it is for: **case is inversion.** An action with an inverse binds it to
    /// the capital of the same letter and to nothing else -- `u` and `U` -- so a
    /// reader who knows one knows the other. A modifier is not inversion, and a
    /// capital whose lower case is an unrelated verb is a coincidence waiting to
    /// mislead. Both are checked in `keys.rs`.
    pub fn inverse(self) -> Option<Action> {
        match self {
            Self::Undo => Some(Self::Redo),
            Self::Redo => Some(Self::Undo),

            // Named one by one, so that an action with an inverse cannot be added
            // without binding it where the rule says. `ToggleAppended` and
            // `ToggleCopy` are their own inverses -- a toggle is not a pair of
            // verbs, and giving one a capital would be two keys for one idea.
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
            | Self::Mux
            | Self::Encode
            | Self::Open
            | Self::Save
            | Self::Append
            | Self::CloseFile
            | Self::Quit => None,
        }
    }

    /// The action this one is a variation of, when a modifier is what separates
    /// them.
    ///
    /// **`ctrl`+letter is the same letter's verb, varied -- never a different
    /// verb.** `a` appends onto a file and `ctrl+a` un-appends one; `x` edits this
    /// row and `ctrl+x` this column. That is the whole legitimate family, and
    /// `keys.rs` refuses a control binding that does not name one.
    ///
    /// The rule was written the other way round first -- "ctrl is only for escaping
    /// a text cell" -- which would have made `ctrl+a` and `ctrl+x` wrong and wanted
    /// them rebound. They are not wrong; the description was. Two of the three
    /// existing control keys are variations, and the third says why it is not.
    pub fn varies_from(self) -> Option<Action> {
        match self {
            Self::ToggleAppended => Some(Self::Append),
            Self::EditColumn => Some(Self::EditRow),

            Self::CycleLog => None,

            // `ClearCell` is the written exception and the only one. `ctrl+u` is
            // readline's kill-to-start, which every shell has and nobody expects to
            // be a variation of undo. Named in `keys.rs`'s departures with that
            // reason, rather than bent into this shape.
            Self::ClearCell => None,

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
            | Self::Undo
            | Self::Redo
            | Self::Edit
            | Self::EditDestination
            | Self::EditRow
            | Self::View
            | Self::Mux
            | Self::Encode
            | Self::Open
            | Self::Save
            | Self::Append
            | Self::CloseFile
            | Self::Quit => None,
        }
    }

    /// The same action in the other direction, if it has one.
    ///
    /// This is what a hint uses to cover its pair without needing to know which
    /// actions are pairs -- the action itself says.
    pub fn counterpart(self) -> Option<Action> {
        let flip = |direction: Direction| match direction {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        };

        match self {
            Self::CycleLog => None,
            Self::MoveCursor(d) => Some(Self::MoveCursor(flip(d))),
            Self::Reorder(d) => Some(Self::Reorder(flip(d))),
            Self::CyclePane(d) => Some(Self::CyclePane(flip(d))),
            Self::CrossPane(Side::Left) => Some(Self::CrossPane(Side::Right)),
            Self::CrossPane(Side::Right) => Some(Self::CrossPane(Side::Left)),
            Self::Focus(Pane::Files) => Some(Self::Focus(Pane::Tracks)),
            Self::Focus(Pane::Tracks) => Some(Self::Focus(Pane::Files)),
            Self::Focus(Pane::Properties) => None,
            Self::FocusDestination => None,
            Self::Wheel(pane, d) => Some(Self::Wheel(pane, flip(d))),
            Self::ScrollPage(d) => Some(Self::ScrollPage(flip(d))),
            // A click has no opposite, and neither of these appears in the hint
            // bar: the pointer is its own affordance.
            // No counterpart: they are hinted separately, so pairing them here
            // would light each on the other's availability.
            Self::Undo | Self::Redo => None,
            Self::ClearCell | Self::EditDestination | Self::Mux | Self::Encode => None,
            Self::Open | Self::Save | Self::Append | Self::CloseFile | Self::ToggleAppended => None,
            Self::EditRow | Self::EditColumn | Self::View => None,
            Self::Point(..)
            | Self::PointCell(..)
            | Self::ActivateCell(..)
            | Self::ScrollTo(..)
            | Self::ToggleCopy
            | Self::ToggleAllTags
            | Self::Edit
            | Self::Quit => None,
        }
    }
}

/// What the keyboard is doing.
///
/// Three `Option` fields held these: a language field, a name prompt, and
/// nothing. Combinations existed that should not -- both open at once was
/// representable, and nothing prevented it -- and a renderer reading one of
/// them without asking which is exactly how the output path came to be typed
/// into a track's name.
///
/// One value, so opening a mode closes whatever was open, by construction
/// rather than by remembering to.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Mode {
    #[default]
    Browsing,
    /// The language cell's search box. Short enough to need no caret, so the
    /// arrows go on walking rows and cells.
    Choosing(Typing),
    /// A free-text track field which takes the arrows for a caret and so is
    /// entered and left deliberately.
    Entering(Prompt),
    /// A question with two answers, and what to do with the yes.
    Confirming(Confirm),
    /// The re-encode settings, over the panes. The only mode with more than one
    /// field, which is why it is a box rather than a line in the status bar.
    Encoding(Encode),
    /// A path being typed, with what it could become listed under it.
    Opening(Opening),
    /// A path being written: either the merge destination or a configuration.
    /// Separate from `Opening`: choosing a file here names output rather than
    /// bringing that file into the session.
    Saving(Saving),
}

/// What a surface is about, named when it opened.
///
/// The rule this type exists to enforce: **a verb's object is named by the cursor
/// when the verb begins, captured then, and never read again at the end.** A
/// surface that asks "what is selected" as it commits asks a different question
/// from the one it was opened to ask -- the cursor moves while a surface is open,
/// because a click is an `Action` dispatched straight to the table and no
/// surface's keys ever see it.
///
/// Written down as a type because it was learned twice as a bug: the language
/// overlay wrote a language to whatever row you had clicked, and the name prompt
/// did the same with a name. Both are fixed; `anchor` is exhaustive so a third
/// surface has to answer the question before it compiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anchor {
    /// Nothing row-shaped: a global, or a question that carries its own request.
    /// Such a surface cannot drift, and that is a property rather than luck.
    Configuration,
    /// The rows it was opened for.
    Rows(Vec<String>),
}

impl Mode {
    /// Whether something is drawn *over* the panes, rather than inside a row.
    ///
    /// The box modes cover the table with their own list and their own keys. A
    /// cell being edited in place is not one of them: the panes are still what
    /// is on screen, and the cursor is still in them.
    pub fn covers_the_panes(&self) -> bool {
        match self {
            Self::Encoding(_) | Self::Opening(_) | Self::Saving(_) => true,
            Self::Browsing | Self::Choosing(_) | Self::Entering(_) | Self::Confirming(_) => false,
        }
    }

    /// Whether this surface takes every key, so nothing underneath it fires.
    ///
    /// The bar reads this to know whether to draw the program's keys lit. It used
    /// to be a `matches!` in `main.rs` listing three of the four surfaces that do:
    /// `Opening` was missing, so while the open box had the keyboard the bar went
    /// on advertising `o open  a append  q quit` and recording them as clickable.
    /// The keys were swallowed, so it was a lie rather than a crash.
    ///
    /// Exhaustive, and here rather than there, because two lists answering one
    /// question is what let them disagree.
    pub fn owns_the_keyboard(&self) -> bool {
        match self {
            Self::Confirming(_)
            | Self::Opening(_)
            | Self::Saving(_)
            | Self::Encoding(_)
            | Self::Entering(_) => true,

            // The language cell shares the keyboard on purpose: the arrows go on
            // walking rows and cells while it is open, which is what makes
            // "down, fi, down, ja" one sentence rather than four keystrokes and two
            // confirmations. It is the exception the whole `Intent` type exists to
            // make safe, so it is named here rather than left to a catch-all.
            Self::Browsing | Self::Choosing(_) => false,
        }
    }

    /// What this surface is about. See `Anchor`.
    pub fn anchor(&self) -> Anchor {
        match self {
            Self::Browsing => Anchor::Configuration,

            Self::Choosing(field) => Anchor::Rows(field.tracks().to_vec()),

            Self::Entering(prompt) => Anchor::Rows(prompt.tracks.clone()),

            Self::Encoding(setup) => Anchor::Rows(vec![setup.track().to_owned()]),

            // Both carry what they will do rather than where they are: `Opening`
            // holds an `Opens`, and `Confirming` holds a whole `Request`. A
            // `Request` names ids, so a surface holding one cannot drift -- which is
            // the general form of the rule and the shape a new surface should copy.
            Self::Opening(_) | Self::Saving(_) | Self::Confirming(_) => Anchor::Configuration,
        }
    }
}

/// What opening a path is meant to do.
///
/// Two acts, and mkvmerge means different things by them. Adding puts a file
/// *beside* the others: more tracks to choose from, muxed in parallel.
/// Appending *concatenates* it onto one that is already there -- part two of a
/// film, one track continuing into another. They are not degrees of the same
/// thing and a front-end that guessed between them would eventually guess
/// wrong, so each has its own key and this says which was pressed.
#[derive(Debug, Clone, PartialEq)]
pub enum Opens {
    /// Beside whatever is already open. A `.mtxcfg` chosen here replaces the
    /// configuration instead, which is why the reply is a confirmation.
    Beside,
    /// Concatenated onto the file under the cursor, whose id this holds.
    After(String),
}

/// A path being typed, and what it could become.
///
/// The same shape as the language field, for the same reason: a field that
/// shows what it would accept needs no second key to ask. The completions come
/// from the filesystem rather than the core -- there is no merge rule in "what
/// is in this directory" -- so a keystroke costs a `read_dir` and not a round
/// trip.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    query: String,
    matches: Vec<crate::paths::Entry>,
    at: usize,
    /// Whether `at` names an active list row. A typed path with no completion
    /// still leaves `../` visible, but Enter belongs to what was typed rather
    /// than to an unrelated highlighted parent row.
    row_chosen: bool,
    what: Opens,
    /// Which extensions the core reads, carried by the field rather than passed to
    /// every listing: the field is the thing that lists, and a set threaded through
    /// four call sites is four chances to pass the wrong one.
    media: std::collections::HashSet<String>,
    /// What space has marked, as absolute paths, in the order they were marked.
    ///
    /// Paths rather than positions in the listing, and that is what makes the
    /// feature worth having: a position means nothing once another character is
    /// typed, and marks that survive retyping also survive *walking* -- so several
    /// files from several directories can be added in one go, which the Qt GUI's
    /// dialog cannot do.
    ///
    /// A list rather than a set, because appending is ordered: part two before part
    /// three is the whole point of appending, and the order they were marked in is
    /// the only order the front-end can honestly claim to know.
    marked: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpeningTarget {
    TypedPath,
    Parent,
    Directory,
    File,
}

impl Opening {
    pub fn query(&self) -> &str {
        &self.query
    }

    /// How many are marked, for the count the box shows.
    pub fn marked(&self) -> usize {
        self.marked.len()
    }

    /// Whether this entry of the listing is one of them.
    pub fn is_marked(&self, entry: &crate::paths::Entry) -> bool {
        self.mark_of(entry).is_some()
    }

    /// Where this entry sits in the marked set, counting from one.
    ///
    /// The order is the order they will be added in, which is why marking keeps
    /// a list rather than a set -- so it is worth showing, and unmarking one
    /// renumbers the rest because the list is what moved.
    pub fn mark_of(&self, entry: &crate::paths::Entry) -> Option<usize> {
        let path = self.absolute(entry)?;

        self.marked
            .iter()
            .position(|marked| *marked == path)
            .map(|at| at + 1)
    }

    /// An entry's absolute path, which is what a mark is.
    fn absolute(&self, entry: &crate::paths::Entry) -> Option<String> {
        (!entry.directory).then(|| crate::paths::taken(&self.query, entry))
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

    /// What the box calls itself, so the two acts are never the same screen.
    pub fn label(&self) -> &'static str {
        match self.what {
            Opens::Beside => "open",
            Opens::After(_) => "append to",
        }
    }

    /// Whether this entry is merely traversable/unlikely for opening.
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

    /// Takes a character, with the one rule every path field has.
    ///
    /// The field opens prefilled with the directory the last file came from,
    /// because the next one is usually beside it. That makes typing an
    /// *absolute* path impossible unless a second slash means "start again" --
    /// otherwise `/var/x` typed into `/media/incoming/` becomes
    /// `/media/incoming//var/x`, which is a path to nowhere and reads as the
    /// field ignoring what was typed.
    ///
    /// `//` restarting at the root and `~` restarting at home are what shells
    /// and GTK's file chooser both do, so this is a convention rather than an
    /// invention.
    fn accept(&mut self, character: char) {
        let restarting = self.query.ends_with('/') || self.query.is_empty();

        match (character, restarting) {
            ('/', true) => self.query = "/".to_owned(),
            ('~', true) => self.query = "~".to_owned(),
            _ => self.query.push(character),
        }

        self.relist();
    }

    /// Removes the last grapheme, not the last `char`.
    ///
    /// `String::pop` takes a scalar value, which is one keypress' worth of text
    /// only when nothing is combined: a `é` typed as `e` plus an accent, or any
    /// emoji joined with a zero-width joiner, took two presses to remove and
    /// showed a broken cluster in between. The save box counts the same way.
    fn backspace(&mut self) {
        let mut caret = self.query.graphemes(true).count();
        backspace_at(&mut self.query, &mut caret);
        self.relist();
    }

    fn relist(&mut self) {
        self.matches = crate::paths::matching(&self.query, 200, &self.media);
        let has_parent = crate::paths::parent_directory(&self.query).is_some();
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

        let browsing = self.query.is_empty() || self.query.ends_with('/');
        let first_match = usize::from(has_parent);
        if browsing && !self.matches.is_empty() {
            self.at = 0;
            self.row_chosen = true;
        } else if first_match < self.matches.len() {
            // A prefix selects its first completion while the parent remains a
            // stable row above it.
            self.at = first_match;
            self.row_chosen = true;
        } else {
            // No completion: Enter accepts the path itself. `at` remains a safe
            // viewport anchor, but no row is painted as the thing Enter controls.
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

    fn point(&mut self, entry: usize) -> bool {
        if self.matches.is_empty() {
            return false;
        }
        self.at = entry.min(self.matches.len() - 1);
        self.row_chosen = true;
        true
    }

    /// Selects a directory in a freshly replaced listing.
    ///
    /// Parent navigation uses the name of the directory just left. Keeping the
    /// row arithmetic here lets production navigation and the pure state-machine
    /// tests share the part that previously differed between Open and Save.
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
}

/// The Save surface's path and its filesystem completions.
///
/// Not an `Opens::Save`: media files are objects the Open surface can act on,
/// while Save can act only on a typed new name, a directory to enter, or an
/// existing configuration to replace. Keeping those sets in separate types
/// prevents the renderer from presenting a video as a save target again.
#[derive(Debug, Clone, PartialEq)]
pub struct Saving {
    purpose: SavingPurpose,
    directory: String,
    name: String,
    caret: usize,
    matches: Vec<crate::paths::Entry>,
    directory_error: Option<String>,
    creating: Option<DirectoryName>,
    /// Whether the name half has been edited since the listing last changed.
    ///
    /// The listing narrows to what has been typed, and both boxes open with a
    /// name already in the field -- derived from the first source file. Filtering
    /// on that would open Save onto an empty list and hide the very
    /// configurations it exists to let you replace. So the filter starts when the
    /// typing does, and a directory that is walked into shows its contents whole.
    typed: bool,
    spot: Spot,
}

/// Where the box's attention is.
///
/// This was one `usize` over a flat row count, and the flat count is what made
/// the new-directory sub-box wrong: nothing stopped the index naming a list row
/// while that sub-box was open, so the arrows walked a listing the sub-box had
/// taken over, no button drew as chosen, and Enter created the directory
/// anyway. Three zones that behave differently are three variants, and the
/// substate's invariant -- only the buttons exist -- is then something
/// `confine` can state once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// The path being typed. The caret lives here and Enter commits.
    Field,
    /// A row of the listing: 0 is the drawn `../`, n the (n-1)th match.
    Row(usize),
    /// A button under the list, indexed into the set currently drawn.
    Button(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryName {
    value: String,
    caret: usize,
    error: Option<String>,
}

impl DirectoryName {
    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn caret(&self) -> usize {
        self.caret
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
    CancelDirectory,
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
        match self.purpose {
            SavingPurpose::Configuration => self.name.clone(),
            SavingPurpose::Destination => format!("{}{}", self.directory, self.name),
        }
    }

    pub fn caret(&self) -> usize {
        self.caret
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

    /// The row count the pointer and the renderer share: the listing followed by
    /// the buttons. The field is not in it -- it is drawn above the list and has
    /// no row of its own -- which is why `point` takes an index into this and
    /// `Spot::Field` is unreachable by clicking.
    pub fn rows(&self) -> usize {
        self.list_rows() + self.actions()
    }

    pub fn save_at(&self) -> usize {
        self.list_rows()
    }

    pub fn new_directory_at(&self) -> Option<usize> {
        self.is_destination().then(|| self.save_at() + 1)
    }

    pub fn can_save(&self) -> bool {
        self.directory_error.is_none() && !self.name.is_empty()
    }

    /// Whether the caret is what is selected. The renderer draws a caret only
    /// then, so that a highlighted button and a blinking field are never both
    /// claiming to be where Enter will land.
    pub fn on_field(&self) -> bool {
        self.spot == Spot::Field
    }

    /// Which listing row the scroll window must contain. The buttons and the
    /// field leave the window where it was rather than snapping it to the top.
    pub fn list_at(&self) -> usize {
        match self.spot {
            Spot::Row(row) => row,
            Spot::Field | Spot::Button(_) => 0,
        }
    }

    pub fn is_chosen(&self, at: usize) -> bool {
        self.spot == self.spot_of(at)
    }

    /// The zone a shared row index names, for the renderer and the hit-tester,
    /// which both count rows rather than knowing about zones.
    fn spot_of(&self, at: usize) -> Spot {
        match at.checked_sub(self.list_rows()) {
            Some(button) => Spot::Button(button),
            None => Spot::Row(at),
        }
    }

    fn target(&self) -> SavingTarget {
        // The sub-box owns the surface while it is open, and `confine` keeps the
        // spot on its two buttons, so there is no row here to fall through to.
        if self.creating.is_some() {
            return match self.spot {
                Spot::Button(1) => SavingTarget::CancelDirectory,
                // The name and the Create button do the same thing, exactly as
                // the path field and Save do on the surface below.
                _ => SavingTarget::CreateDirectory,
            };
        }

        match self.spot {
            // Typing and then pressing Enter is the common way through this box,
            // so the field's own action is the one the Save button performs.
            Spot::Field | Spot::Button(0) => SavingTarget::Save,
            Spot::Row(0) => SavingTarget::Parent,
            Spot::Row(row) => SavingTarget::Entry(row - 1),
            Spot::Button(_) => SavingTarget::NewDirectory,
        }
    }

    fn accept(&mut self, character: char) {
        if let Some(field) = &mut self.creating {
            if character != '/' {
                insert_at(&mut field.value, &mut field.caret, character);
                field.error = None;
            }
            self.spot = Spot::Field;
            return;
        }

        if self.purpose == SavingPurpose::Configuration && character == '/' {
            return;
        }

        let mut value = self.value();
        insert_at(&mut value, &mut self.caret, character);
        self.adopt_value(value);
    }

    fn backspace(&mut self) {
        if let Some(field) = &mut self.creating {
            backspace_at(&mut field.value, &mut field.caret);
            field.error = None;
            self.spot = Spot::Field;
            return;
        }

        let mut value = self.value();
        backspace_at(&mut value, &mut self.caret);
        self.adopt_value(value);
    }

    fn delete(&mut self) {
        if let Some(field) = &mut self.creating {
            delete_at(&mut field.value, field.caret);
            field.error = None;
            self.spot = Spot::Field;
            return;
        }

        let mut value = self.value();
        delete_at(&mut value, self.caret);
        self.adopt_value(value);
    }

    /// Empties the directory name being typed in the sub-box.
    ///
    /// Only ever that: the path field out here is reached by a chord that means
    /// "up one directory", and there is deliberately no key that throws a whole
    /// destination away in one press.
    fn clear(&mut self) {
        if let Some(field) = &mut self.creating {
            field.value.clear();
            field.caret = 0;
            field.error = None;
            self.spot = Spot::Field;
        }
    }

    /// Takes what the field now holds and re-lists from it.
    ///
    /// Every edit re-lists, not only the ones that changed the directory: the
    /// listing narrows to what has been typed, so the name half moves it too.
    fn adopt_value(&mut self, value: String) {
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

    /// Re-lists a directory arrived at by walking rather than by typing, which
    /// shows its contents whole: the name in the field is one carried along, not
    /// a filter the person browsing has asked for.
    fn walk_to(&mut self, directory: String) {
        self.directory = directory;
        self.typed = false;
        self.relist();
        self.caret = self.value().graphemes(true).count();
    }

    /// Left and right: between the buttons when a button is selected, and the
    /// caret otherwise.
    ///
    /// The two readings never overlap, because a caret is only drawn while
    /// `Spot::Field` is the selection. Buttons sit side by side, so reaching the
    /// second one with Down alone -- the only way this box had -- was asking the
    /// arrow that means "further down the list" to mean "further right".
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

        self.move_caret(right);
    }

    fn move_caret(&mut self, right: bool) {
        if let Some(field) = &mut self.creating {
            let length = field.value.graphemes(true).count();
            field.caret = if right {
                (field.caret + 1).min(length)
            } else {
                field.caret.saturating_sub(1)
            };
        } else {
            let length = self.value().graphemes(true).count();
            self.caret = if right {
                (self.caret + 1).min(length)
            } else {
                self.caret.saturating_sub(1)
            };
        }
    }

    fn jump_caret(&mut self, end: bool) {
        if let Some(field) = &mut self.creating {
            field.caret = if end {
                field.value.graphemes(true).count()
            } else {
                0
            };
        } else {
            self.caret = if end {
                self.value().graphemes(true).count()
            } else {
                0
            };
        }
    }

    /// The directory to list, with an empty field standing for the working
    /// directory. Written out rather than left empty so that `../` and "create
    /// here" are ordinary operations on a real path instead of special cases.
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

        // The directory whole, then filtered here rather than by handing the
        // typed name to `matching` as its prefix: a directory is how you reach
        // the place you are saving into, and filtering those by the output's
        // file name would hide the one you are on your way to.
        self.matches = crate::paths::matching(&directory, 200, &std::collections::HashSet::new());
        let prefix = match self.typed {
            true => self.name.clone(),
            false => String::new(),
        };
        let purpose = self.purpose;
        self.matches.retain(|entry| {
            if entry.directory {
                return true;
            }
            let worth_replacing = match purpose {
                SavingPurpose::Configuration => crate::paths::is_configuration(&entry.name),
                SavingPurpose::Destination => crate::paths::is_output_container(&entry.name),
            };
            worth_replacing && crate::paths::starts_with_prefix(&entry.name, &prefix)
        });
        self.spot = Spot::Field;
    }

    /// Up and down, over what is actually stacked vertically.
    ///
    /// The buttons are one stop between them, however many there are: they sit
    /// side by side on a single row, so down from `Use destination` must not
    /// land on `New directory…` -- the arrow that points at the second one is
    /// the one that reaches it. Up off that row goes back to the listing, at the
    /// last entry, which is the row directly above it on screen.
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

    /// What the field sits on top of: the listing, or -- while the sub-box has
    /// taken the listing over -- its own two buttons.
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

    /// Tab: to the head of the next zone rather than the next row, which is the
    /// point of having it alongside the arrows -- a directory of two hundred
    /// entries put the buttons two hundred presses away.
    fn cycle(&mut self, forwards: bool) {
        // Two zones in the sub-box, so the direction cannot distinguish them.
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

        // A click on the listing while the sub-box is open is a click on
        // something that sub-box has taken over. Ignored rather than followed:
        // moving the selection there would leave Enter meaning "create" with the
        // highlight somewhere else entirely.
        if self.creating.is_some() && !matches!(spot, Spot::Button(_)) {
            return;
        }
        self.spot = spot;
    }

    fn begin_creating_directory(&mut self) -> bool {
        // Already open: F7 a second time must not throw away a half-typed name.
        if self.creating.is_some() || !self.is_destination() || self.directory_error.is_some() {
            return false;
        }
        self.creating = Some(DirectoryName {
            value: String::new(),
            caret: 0,
            error: None,
        });
        // On the name, which is what you opened this to type.
        self.spot = Spot::Field;
        true
    }

    /// The sub-box's invariant: while it is open, the listing below it is not
    /// live -- only the name being typed and the two buttons under it. Stated
    /// once here so that every way in leaves the spot somewhere `target` can act
    /// on.
    fn confine(&mut self) {
        if self.creating.is_some() && matches!(self.spot, Spot::Row(_)) {
            self.spot = Spot::Field;
        }
    }

    fn actions(&self) -> usize {
        if self.is_destination() {
            2
        } else {
            1
        }
    }

    fn list_rows(&self) -> usize {
        self.matches.len() + 1
    }

    /// Save has an explicit parent row before its filesystem entries, hence the
    /// offset from the matching entry to the selected screen row.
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

fn insert_at(value: &mut String, caret: &mut usize, character: char) {
    let at = value
        .grapheme_indices(true)
        .nth(*caret)
        .map_or(value.len(), |(at, _)| at);
    value.insert(at, character);

    // Counted from the text rather than incremented, because one character is
    // not always one grapheme: a combining accent joins the cluster before it
    // instead of starting its own. `*caret += 1` then put the caret one past the
    // end, where `backspace_at` read "no grapheme there" as byte zero and
    // deleted the entire field.
    let after = at + character.len_utf8();
    *caret = graphemes_before(value, after);
}

/// How many whole graphemes end at or before a byte offset -- which is the caret
/// position that offset corresponds to.
fn graphemes_before(value: &str, byte: usize) -> usize {
    value
        .grapheme_indices(true)
        .filter(|(from, grapheme)| from + grapheme.len() <= byte)
        .count()
}

fn backspace_at(value: &mut String, caret: &mut usize) {
    // Clamped rather than trusted. `map_or(0, ..)` on a caret past the end used
    // to mean "start of the string", so one stale index emptied the whole field
    // instead of removing one grapheme from it.
    *caret = (*caret).min(value.graphemes(true).count());
    if *caret == 0 {
        return;
    }
    let from = value
        .grapheme_indices(true)
        .nth(*caret - 1)
        .map_or(0, |(at, _)| at);
    let to = value
        .grapheme_indices(true)
        .nth(*caret)
        .map_or(value.len(), |(at, _)| at);
    value.replace_range(from..to, "");
    *caret -= 1;
}

/// Forward delete: the grapheme the caret sits on, which stays where it is.
fn delete_at(value: &mut String, caret: usize) {
    let Some((from, grapheme)) = value.grapheme_indices(true).nth(caret) else {
        return;
    };
    let to = from + grapheme.len();
    value.replace_range(from..to, "");
}

/// Why there is or is not an encoder, and never which of those by inference.
///
/// This was a `Vec<Encoder>`, and empty stood for every way it can go wrong:
/// not asked yet, no sidecar binary, a sidecar that would not start, and a
/// sidecar running perfectly on a machine with no ffmpeg. Four different
/// problems, three of which are ours and one of which is the user's, all
/// reading as "this track cannot be encoded".
///
/// The first of them then happened -- the sidecar was looked for at a path
/// nothing builds to -- and it was invisible, because an empty list is what a
/// working program looks like on a machine without ffmpeg.
///
/// A `Vec` cannot be wrong about this; it just has nowhere to put the answer.
/// So the answer is the type. Every reader has to match, and the message that
/// explains it is one exhaustive match rather than a sentence with an "or" in
/// it.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Encoders {
    /// Startup has not answered yet.
    #[default]
    Unasked,
    /// No sidecar binary at any of the paths tried. Ours: it was not built.
    Missing(Vec<String>),
    /// The binary is there and would not start, or would not answer.
    Unstartable(String),
    /// The sidecar is running and reports no ffmpeg on the machine. Not a
    /// fault -- a machine without ffmpeg is a supported machine.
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

    /// What to say when the key is pressed and cannot do its job.
    ///
    /// `None` when it can. Exhaustive, so a new way of failing cannot be added
    /// without deciding what it tells the user.
    pub fn why(&self) -> Option<String> {
        match self {
            Self::Ready(encoders) if !encoders.is_empty() => None,
            // Running, with ffmpeg, and ffmpeg lists no audio encoders. Barely
            // possible, and still not the same as the others.
            Self::Ready(_) => Some("ffmpeg reports no audio encoders".to_owned()),
            Self::Unasked => Some("the encoder has not been asked yet".to_owned()),
            Self::NoFfmpeg => {
                Some("no ffmpeg on this machine — install it to re-encode".to_owned())
            }
            Self::Unstartable(why) => Some(format!("the encoder sidecar would not start: {why}")),
            // With the command, because the answer is one command and a message
            // that only says what is wrong makes you go and find it.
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

/// What the encoder is doing, as the sidecar last said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Idle,
    /// Running. `None` means the length of the source is not known, so there is
    /// a bar but no fraction -- which is a thing to show, not a thing to hide.
    ///
    /// The pace rides with it rather than sitting in a field beside it: a start
    /// time that can exist while nothing is running is one that will eventually
    /// be read while nothing is running.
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

    /// How much longer, when there is something honest to say.
    pub fn remaining(self) -> Option<std::time::Duration> {
        match self {
            Self::Running { pace, .. } => pace.remaining(),
            Self::Idle => None,
        }
    }

    /// The same run, further along. Keeps the pace, which is the point: an
    /// estimate needs to know when the run started, not when this message
    /// arrived.
    pub fn at(self, percent: Option<u8>) -> Self {
        let mut pace = match self {
            Self::Running { pace, .. } => pace,
            Self::Idle => crate::pace::Pace::started(),
        };

        // Every report, because the decision is made from one of them: the
        // first at or after the deciding moment. Asked here rather than at render
        // time so it cannot depend on how often the terminal redraws.
        pace.observe(percent);

        Self::Running { percent, pace }
    }
}

/// One thing ffmpeg can encode to, as the sidecar reported it.
///
/// `None` is the pass-through -- `-c copy`, the stream taken across unchanged.
/// It is an entry in the same list rather than a checkbox beside it because it
/// is a choice of the same kind: what comes out the other end.
#[derive(Debug, Clone, PartialEq)]
pub struct Encoder {
    pub name: Option<String>,
    pub description: String,
    /// Whether the sidecar puts this on its shortlist. ffmpeg lists eighty-odd
    /// audio encoders and most of them are formats nobody chooses on purpose;
    /// which ones are worth showing first is a judgement, and it is made once,
    /// in the sidecar, so that every front-end makes it the same way.
    pub common: bool,
    /// Whether its codec is lossless, as ffmpeg's own tables say. A lossless
    /// encoder has no bitrate to set -- ffmpeg ignores `-b:a` for FLAC -- so
    /// offering the field was offering a control that does nothing.
    pub lossless: bool,
}

/// What the track being encoded actually is.
///
/// The reason this is asked at all: a sensible bitrate is a multiple of the
/// channel count. 128k is ordinary for two channels and ruinous for six -- the
/// same bits spread over three times the audio -- and a front-end that does not
/// know how many there are cannot offer a default that is not occasionally
/// terrible. It was 128k for everything, and six-channel results came out
/// sounding like a 1990s web stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
}

impl Source {
    pub fn channels(&self) -> u16 {
        self.channels.unwrap_or(2).max(1)
    }

    /// The bitrates worth offering, in kbps, smallest first.
    ///
    /// Per channel, then multiplied, so the ladder means the same thing at
    /// every channel count. Capped at what the source already is: re-encoding
    /// lossy audio to a higher bitrate than it came in at spends space to keep
    /// the artefacts it already has.
    pub fn ladder(&self) -> Vec<u32> {
        const PER_CHANNEL: [u32; 6] = [32, 48, 64, 80, 96, 128];

        let channels = u32::from(self.channels());
        let mut values: Vec<u32> = PER_CHANNEL.iter().map(|each| each * channels).collect();

        if let Some(cap) = self.bitrate_bps.map(|bits| (bits / 1000) as u32) {
            // Never all of them: a source quieter than the smallest rung still
            // has to offer something, and the smallest is the honest offer.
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

    /// Which rung to start on: 64 kbps a channel, which is transparent enough
    /// for Opus and AAC at every channel count, or the highest the source
    /// allows when it will not stretch that far.
    pub fn default_rung(&self) -> usize {
        let wanted = 64 * u32::from(self.channels());
        let ladder = self.ladder();

        ladder
            .iter()
            .position(|value| *value == wanted)
            .unwrap_or(ladder.len().saturating_sub(1))
    }
}

/// The re-encode settings for one track.
///
/// Two of them, because two is all the sidecar takes: a codec and a bitrate.
/// The list is not filtered here -- what ffmpeg can encode is ffmpeg's answer,
/// asked once and carried -- and neither is the track's suitability: the key is
/// only live on rows that can be encoded, which is decided in one place.
#[derive(Debug, Clone, PartialEq)]
pub struct Encode {
    track: String,
    /// What the box is titled with: the track, as the table shows it.
    subject: String,
    /// Every encoder, always. The list on screen is a filter over this rather
    /// than a second list, so "show me the rest" cannot disagree with it.
    every: Vec<Encoder>,
    /// Whether the uncommon ones are being shown.
    all: bool,
    at: usize,
    /// What the track is, which is what makes the bitrates below sensible.
    source: Source,
    /// The rungs on offer, in kbps. A list rather than a field: a bitrate typed
    /// free-hand is a bitrate nobody checked, and the one typed was a third of
    /// what six channels needed.
    bitrates: Vec<u32>,
    /// Which rung is chosen.
    bitrate_at: usize,
}

impl Encode {
    /// The row this box is about, captured when it opened. See `Anchor`.
    pub fn track(&self) -> &str {
        &self.track
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// What is on screen: the shortlist, or everything.
    pub fn choices(&self) -> Vec<&Encoder> {
        self.every
            .iter()
            .filter(|choice| self.all || choice.common || choice.name.is_none())
            .collect()
    }

    /// Whether the filter is holding anything back, so the box only offers the
    /// key when it would do something.
    pub fn has_more(&self) -> bool {
        self.every
            .iter()
            .any(|choice| !choice.common && choice.name.is_some())
    }

    pub fn showing_all(&self) -> bool {
        self.all
    }

    /// Widens or narrows the list, keeping the cursor on what it was on.
    ///
    /// By name, not by index: the two lists are different lengths, so an index
    /// carried across lands on a different encoder -- and the case that matters
    /// is narrowing while sitting on something the shortlist does not have,
    /// where there is no answer and the cursor goes to the top.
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

    /// The chosen rung, in kbps.
    pub fn bitrate(&self) -> u32 {
        self.bitrates.get(self.bitrate_at).copied().unwrap_or(0)
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// What the rung means, spelled out. "256k" alone does not say whether it
    /// is generous or miserly; "6 ch, 43k each" does.
    ///
    /// The source is an aside rather than a second clause -- it is context for
    /// the number in front of it, not a third fact of equal standing -- and it is
    /// named as the *cap* only where it is one, so that a ladder which visibly
    /// stops says why it stopped.
    pub fn bitrate_note(&self) -> String {
        self.note_for(self.bitrate())
    }

    /// The same, for a rung other than the chosen one.
    ///
    /// The box sizes itself so that nothing about it moves while it is open, and
    /// to do that it has to ask what the widest rung would say -- not what this
    /// one says, which changes under the arrows.
    pub fn note_for(&self, rung: u32) -> String {
        let channels = self.source.channels();
        let each = rung / u32::from(channels).max(1);

        match self.source.bitrate_bps {
            // Named as the cap when it is one. The ladder simply stops, and the
            // question that leaves is "why can I not go higher" -- which the
            // source's own rate answers only if it is said to be the reason.
            // Where nothing was removed it is context rather than a limit, and
            // calling it a cap would be claiming a ceiling that is not there.
            Some(bits) if self.capped() => format!(
                "{channels} ch, {each}k each (capped at source {}k)",
                bits / 1000
            ),
            Some(bits) => format!("{channels} ch, {each}k each (source {}k)", bits / 1000),
            None => format!("{channels} ch, {each}k each"),
        }
    }

    /// Whether the source's own rate is what the ladder stops at.
    ///
    /// Asked of the ladder rather than remembered when it was built: the top
    /// rung is `128k` a channel, so anything short of that was cut away.
    fn capped(&self) -> bool {
        const TOP_PER_CHANNEL: u32 = 128;

        let full = TOP_PER_CHANNEL * u32::from(self.source.channels()).max(1);

        self.bitrates.last().is_some_and(|top| *top < full)
    }

    /// Every rung, for the same reason `every` exists: a box that resized as the
    /// rate was stepped would be a box that moves under the hand.
    pub fn rungs(&self) -> &[u32] {
        &self.bitrates
    }

    /// Which rung is chosen, so the ladder can mark it where it is drawn.
    pub fn rung_at(&self) -> usize {
        self.bitrate_at
    }

    /// Every encoder, including the ones the shortlist is hiding.
    ///
    /// `choices` is filtered by `all`, so sizing anything from it means the frame
    /// changes width when the list is widened. This is what the box measures
    /// itself against.
    pub fn every(&self) -> &[Encoder] {
        &self.every
    }

    /// Whether the bitrate means anything yet. A pass-through has no bitrate to
    /// set -- the stream is copied, bits and all -- so the field is shown and
    /// not offered, rather than appearing and disappearing under the cursor.
    pub fn takes_bitrate(&self) -> bool {
        self.choices()
            .get(self.at)
            .is_some_and(|choice| choice.name.is_some() && !choice.lossless)
            && !self.bitrates.is_empty()
    }

    /// Moves through the codec list, which is the only list here.
    fn step(&mut self, down: bool) {
        let shown = self.choices().len();

        self.at = match down {
            true => (self.at + 1).min(shown.saturating_sub(1)),
            false => self.at.saturating_sub(1),
        };
    }

    /// Moves along the bitrate ladder.
    ///
    /// Sideways, because the ladder is drawn sideways -- every rung on one line,
    /// with the chosen one marked. It used to be walked with up and down, which
    /// moved an index through a list that was never drawn, and since the rungs
    /// run smallest-first, *up* meant fewer kilobits.
    ///
    /// Always, rather than only while some cursor is parked on the ladder. The
    /// rate is not a second place to be; it is a property of the codec that is
    /// chosen, so the keys that set it are live whenever that codec has one. Two
    /// designs were tried before this: walking `down` out of the codec list onto
    /// the rate, which drags the choice to the bottom of the list, and a `tab`
    /// that moved between the two, which is a key for a journey nobody needs to
    /// make. `up`/`down` pick the codec, `left`/`right` set its rate, and there
    /// is nothing in between.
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

/// What a key does inside the re-encode box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeAction {
    /// Move the cursor down the box, or back up it.
    Move(bool),
    /// Move along the bitrate ladder, which is drawn along a line.
    Rate(bool),
    /// Show every encoder, or go back to the sidecar's shortlist.
    Widen,
    /// Run the job. One meaning, from anywhere in the box.
    Start,
    Cancel,
}

impl EncodeAction {
    /// Whether pressing it now would do anything.
    ///
    /// The footer names only the keys that would, which is the rule the hint bar
    /// already keeps for the panes.
    fn available(self, setup: &Encode) -> bool {
        match self {
            // Live whenever the chosen codec has a rate, because that is the
            // only thing the keys depend on. There is no cursor to be parked on
            // the ladder and no place to be that is not the codec list.
            Self::Rate(_) => setup.takes_bitrate(),
            Self::Widen => setup.has_more(),
            _ => true,
        }
    }
}

/// A key inside the box, and what the footer calls it.
///
/// `hint` is `None` for a key covered by another entry's wording -- `down` by
/// `up`'s "arrows choose", `right` by `left`'s -- which is how `keys.rs` already
/// lets one entry stand for every way of changing pane.
pub struct EncodeBinding {
    pub code: crossterm::event::KeyCode,
    pub modifiers: crossterm::event::KeyModifiers,
    pub action: EncodeAction,
    pub hint: Option<(&'static str, &'static str)>,
}

/// Every key the box answers to.
///
/// One cursor, one meaning per key. What was here before: four keys (`tab`,
/// `backtab`, `left`, `right`) all toggling between two fields, `backtab` not
/// the inverse of `tab`, and `enter` meaning "advance" on one row and "start" on
/// another with a footer that reworded itself to keep up.
///
/// `tab` is deliberately absent. In this program it means "cycle pane", and a
/// box has no panes; a third synonym for a toggle that no longer exists would be
/// worse than a key that does nothing.
pub const ENCODE_KEYS: &[EncodeBinding] = &[
    encode_key(
        crossterm::event::KeyCode::Up,
        EncodeAction::Move(false),
        Some(("arrows", "choose")),
    ),
    encode_key(
        crossterm::event::KeyCode::Down,
        EncodeAction::Move(true),
        None,
    ),
    // No wording of its own. "arrows choose" covers both axes: up and down pick
    // the codec, left and right its rate, and naming the second pair separately
    // spends the footer's scarcest columns splitting one idea in two.
    encode_key(
        crossterm::event::KeyCode::Left,
        EncodeAction::Rate(false),
        None,
    ),
    encode_key(
        crossterm::event::KeyCode::Right,
        EncodeAction::Rate(true),
        None,
    ),
    // Not the first letter of "shortlist", which is the wording when the list is
    // already wide. Recorded in `keys::DEPARTURES` rather than quietly broken.
    encode_key(
        crossterm::event::KeyCode::Char('a'),
        EncodeAction::Widen,
        Some(("a", "all codecs")),
    ),
    encode_key(
        crossterm::event::KeyCode::Enter,
        EncodeAction::Start,
        Some(("enter", "start")),
    ),
    encode_key(
        crossterm::event::KeyCode::Esc,
        EncodeAction::Cancel,
        Some(("esc", "cancel")),
    ),
];

const fn encode_key(
    code: crossterm::event::KeyCode,
    action: EncodeAction,
    hint: Option<(&'static str, &'static str)>,
) -> EncodeBinding {
    EncodeBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint,
    }
}

/// What `a` is called once it has been pressed: the same key, going back.
///
/// The one wording in the box that depends on state, which is why it is named
/// here rather than sitting in the table beside a label it contradicts.
const WIDEN_BACK: &str = "shortlist";

/// The footer, built from the table above so the keys and the row naming them
/// cannot disagree.
///
/// They were two lists before: a `match` and a hard-coded string assembled a
/// hundred lines away.
pub fn encode_keys_row(setup: &Encode) -> String {
    ENCODE_KEYS
        .iter()
        .filter(|binding| binding.action.available(setup))
        .filter_map(|binding| {
            let (keys, label) = binding.hint?;

            // The one wording that depends on state: pressing `a` while the whole
            // list is shown puts it back.
            let label = match (binding.action, setup.showing_all()) {
                (EncodeAction::Widen, true) => WIDEN_BACK,
                _ => label,
            };

            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
}

/// The same row at its longest, for sizing the box against a shape it can never
/// exceed rather than the one it happens to be in.
pub fn widest_encode_keys_row() -> String {
    ENCODE_KEYS
        .iter()
        .filter_map(|binding| {
            let (keys, label) = binding.hint?;

            // Whichever wording is longer, since either can be on screen.
            // Asked rather than assumed: the pair has swapped which is longer
            // once already.
            let label = match binding.action {
                EncodeAction::Widen if WIDEN_BACK.len() > label.len() => WIDEN_BACK,
                _ => label,
            };

            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
}

/// A key on one of the small surfaces that owns the keyboard.
///
/// The action is data so the event loop, the renderer and tests do not grow
/// separate lists of what a surface accepts. Free text is not a binding; the
/// prompt handles characters after looking here for its commands.
#[derive(Debug, Clone, Copy)]
struct SurfaceBinding<Action> {
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    action: Action,
    hint: Option<&'static str>,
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

const fn surface_key_with_hint<Action>(
    code: crossterm::event::KeyCode,
    action: Action,
    hint: &'static str,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint: Some(hint),
    }
}

/// What a key does while a destructive question is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    Yes,
    No,
    /// Between the two answers. Reaching one is what makes Enter mean
    /// something; until then it means nothing at all.
    Step(bool),
    Activate,
}

/// Every command key the confirmation surface accepts.
///
/// Enter is deliberately absent. The question appears after Enter in the open
/// box, and accepting another buffered or repeated Enter would make replacing
/// the whole configuration one habitual double press.
const CONFIRM_KEYS: &[SurfaceBinding<ConfirmAction>] = &[
    surface_key_with_hint(
        crossterm::event::KeyCode::Char('y'),
        ConfirmAction::Yes,
        "y",
    ),
    surface_key(
        crossterm::event::KeyCode::Char('Y'),
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Yes,
    ),
    surface_key(
        crossterm::event::KeyCode::Char('Y'),
        crossterm::event::KeyModifiers::SHIFT,
        ConfirmAction::Yes,
    ),
    surface_key_with_hint(crossterm::event::KeyCode::Char('n'), ConfirmAction::No, "n"),
    surface_key(
        crossterm::event::KeyCode::Char('N'),
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::No,
    ),
    surface_key(
        crossterm::event::KeyCode::Char('N'),
        crossterm::event::KeyModifiers::SHIFT,
        ConfirmAction::No,
    ),
    surface_key(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::No,
    ),
    // The arrows reach the answers, and Enter takes the one they reached.
    //
    // Enter is bound now and was deliberately not before, which is the same
    // decision rather than a reversal of it: a question appears *after* an
    // Enter, so a second one must not answer it. Nothing is chosen until an
    // arrow chooses, so the dangerous keystroke -- Enter arriving on its own --
    // still does nothing, and the safe one only works once you have said which
    // answer you mean.
    surface_key(
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Step(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Step(true),
    ),
    surface_key(
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Step(true),
    ),
    surface_key(
        crossterm::event::KeyCode::BackTab,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Step(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
        ConfirmAction::Activate,
    ),
];

/// What a key does while the open box is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpeningAction {
    /// Escape: drops the marks if there are any, closes the box otherwise.
    Leave,
    Commit,
    Mark,
    /// Tab: fills the field from the highlighted row rather than opening it.
    Complete,
    Step(bool),
    Upwards,
    Backspace,
}

/// Every key the open box answers to.
///
/// Deliberately every key, including the ones the footer does not name: the row
/// is built from this table, and a key that is missing from the table is a key
/// the row cannot mention even by accident.
const OPENING_KEYS: &[OpeningBinding] = &[
    opening_key(
        crossterm::event::KeyCode::Enter,
        OpeningAction::Commit,
        Some("enter"),
    ),
    opening_key(
        crossterm::event::KeyCode::Char(' '),
        OpeningAction::Mark,
        Some("space"),
    ),
    OpeningBinding {
        code: crossterm::event::KeyCode::Char('u'),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action: OpeningAction::Upwards,
        hint: Some("ctrl+u"),
    },
    // A path component is a word, and that is what every shell binds this to.
    OpeningBinding {
        code: crossterm::event::KeyCode::Char('w'),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action: OpeningAction::Upwards,
        hint: None,
    },
    // And `alt+backspace`, which is what a readline field binds to "rub out the
    // word behind the caret" -- and a path component is a word. It is the one of
    // the three a reader is likely to try without being told, since it is the
    // same key they already use to erase, held with the same modifier they
    // already use to mean "more of that".
    OpeningBinding {
        code: crossterm::event::KeyCode::Backspace,
        modifiers: crossterm::event::KeyModifiers::ALT,
        action: OpeningAction::Upwards,
        hint: None,
    },
    opening_key(
        crossterm::event::KeyCode::Tab,
        OpeningAction::Complete,
        Some("tab"),
    ),
    opening_key(
        crossterm::event::KeyCode::Esc,
        OpeningAction::Leave,
        Some("esc"),
    ),
    opening_key(
        crossterm::event::KeyCode::Up,
        OpeningAction::Step(false),
        None,
    ),
    opening_key(
        crossterm::event::KeyCode::Down,
        OpeningAction::Step(true),
        None,
    ),
    opening_key(
        crossterm::event::KeyCode::Backspace,
        OpeningAction::Backspace,
        None,
    ),
];

struct OpeningBinding {
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    action: OpeningAction,
    hint: Option<&'static str>,
}

const fn opening_key(
    code: crossterm::event::KeyCode,
    action: OpeningAction,
    hint: Option<&'static str>,
) -> OpeningBinding {
    OpeningBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint,
    }
}

/// What each key is called in the footer, in the state the box is in.
///
/// `None` drops the key from the row without unbinding it, which is how the
/// marked states stay about the marks: `ctrl+u` and `tab` go on working there,
/// but a row that has just said "3 marked" has more useful things to spend its
/// columns on than browsing keys.
fn opening_label(action: OpeningAction, field: &Opening) -> Option<&'static str> {
    // Imperative, like the main key bar, the encode box and the save box. This
    // row was the one place in the program that spoke in the third person --
    // "enter opens", "esc cancels" -- against `Action`'s own "open" and "save".
    let marked = field.marked();
    Some(match action {
        // Enter takes the marks when there are any and what is under the cursor
        // otherwise, and says which -- that difference is the whole reason
        // marking is worth having.
        OpeningAction::Commit if marked == 1 => "open it",
        OpeningAction::Commit if marked > 1 => "open them",
        OpeningAction::Commit if field.chosen().is_none() => "open what is typed",
        OpeningAction::Commit => "open",

        // Escape empties the marks before it closes anything.
        OpeningAction::Leave if marked > 0 => "clear",
        OpeningAction::Leave => "cancel",

        OpeningAction::Mark if marked == 1 => "unmark",
        OpeningAction::Mark if marked > 0 => "mark",
        // Nothing under the cursor to mark, and nothing typed that marking
        // would apply to.
        OpeningAction::Mark if field.chosen().is_none() => return None,
        OpeningAction::Mark => "mark",

        OpeningAction::Upwards | OpeningAction::Complete if marked > 0 => return None,
        OpeningAction::Upwards if field.chosen().is_none() => return None,
        OpeningAction::Upwards => "up",
        OpeningAction::Complete if field.chosen().is_none() => return None,
        OpeningAction::Complete => "complete",

        OpeningAction::Step(_) | OpeningAction::Backspace => return None,
    })
}

/// The footer, built from the table above so the keys and the row naming them
/// cannot disagree.
pub fn opening_keys_row(field: &Opening) -> String {
    let keys = OPENING_KEYS
        .iter()
        .filter_map(|binding| {
            let keys = binding.hint?;
            let label = opening_label(binding.action, field)?;
            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ");

    // The count is not a key, so it is not in the table -- but it is the first
    // thing the row has to say once there is one.
    match field.marked() {
        0 => keys,
        many => format!("{many} marked  {keys}"),
    }
}

/// What a key does while a save or destination box is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavingAction {
    /// Escape: out of the new-directory sub-box if it is open, out of the box
    /// otherwise. One key, two depths, which is what makes it safe to press.
    Leave,
    Activate,
    Step(bool),
    /// Between the buttons, or the caret. See `Saving::sideways`.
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
    /// Whether this key does anything in the state the box is currently in, so
    /// that the footer offers only what would work.
    fn available(self, field: &Saving) -> bool {
        let creating = field.creating.is_some();
        match self {
            Self::NewDirectory => field.is_destination() && !creating,
            // Acts on the listing, which the sub-box has taken over.
            Self::Upwards => !creating,
            // Only in the sub-box. Out here the same chord walks up a directory,
            // and a path field that empties itself on a chord meant for
            // navigating is a field you have to retype.
            Self::Clear => creating,
            _ => true,
        }
    }
}

/// Every key the save and destination boxes answer to.
///
/// A table rather than a `match`, for the reason the encode box already found:
/// the footer is built from this list, so a key that moves and a footer that
/// names it cannot drift apart. They had: the destination's footer advertised
/// `F7` and `esc` and said nothing about the arrows, while the configuration's
/// promised `←/→ edit` -- and neither was checked against the handler.
const SAVING_KEYS: &[SavingBinding] = &[
    saving_key(
        crossterm::event::KeyCode::Enter,
        SavingAction::Activate,
        Some("enter"),
    ),
    // Second, not last. The row is elided to fit the box, so its order decides
    // what survives in a narrow terminal: the way in and the way out first, then
    // movement, and the conveniences where they can be dropped without stranding
    // anybody -- F7 has a button saying the same thing directly above it.
    saving_key(
        crossterm::event::KeyCode::Esc,
        SavingAction::Leave,
        Some("esc"),
    ),
    // One wording for every key that only moves the selection. Which of the two
    // things a horizontal arrow does is decided by where the selection already
    // is, and tab is the same idea at a coarser step -- spelling those out cost
    // the row more columns than it had, and the row is what has to fit.
    saving_key(
        crossterm::event::KeyCode::Up,
        SavingAction::Step(false),
        Some("arrows, tab"),
    ),
    saving_key(
        crossterm::event::KeyCode::Down,
        SavingAction::Step(true),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::Left,
        SavingAction::Sideways(false),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::Right,
        SavingAction::Sideways(true),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::Tab,
        SavingAction::Cycle(true),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::BackTab,
        SavingAction::Cycle(false),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::Home,
        SavingAction::Jump(false),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::End,
        SavingAction::Jump(true),
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::F(7),
        SavingAction::NewDirectory,
        Some("F7"),
    ),
    saving_key(
        crossterm::event::KeyCode::Backspace,
        SavingAction::Backspace,
        None,
    ),
    saving_key(
        crossterm::event::KeyCode::Delete,
        SavingAction::Delete,
        None,
    ),
    // Up one directory, spelled the way the open box spells it -- these are two
    // views of the same filesystem and a key that walks it in one must walk it in
    // the other. `ctrl+w` as well, because a path component is a word and that is
    // what every shell binds it to; unhinted, because one wording for one act is
    // enough and the footer has a box to fit inside.
    SavingBinding {
        code: crossterm::event::KeyCode::Char('u'),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action: SavingAction::Upwards,
        hint: Some("ctrl+u"),
    },
    SavingBinding {
        code: crossterm::event::KeyCode::Char('w'),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action: SavingAction::Upwards,
        hint: None,
    },
    // And `alt+backspace`, which is what a readline field binds to "rub out the
    // word behind the caret" -- and a path component is a word. It is the one of
    // the three a reader is likely to try without being told, since it is the
    // same key they already use to erase, held with the same modifier they
    // already use to mean "more of that".
    SavingBinding {
        code: crossterm::event::KeyCode::Backspace,
        modifiers: crossterm::event::KeyModifiers::ALT,
        action: SavingAction::Upwards,
        hint: None,
    },
    // The same chord inside the sub-box, where there is no listing to walk and
    // so nothing for "up" to mean. It empties the name being typed, which is the
    // only text there is in there.
    SavingBinding {
        code: crossterm::event::KeyCode::Char('u'),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action: SavingAction::Clear,
        hint: Some("ctrl+u"),
    },
];

struct SavingBinding {
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    action: SavingAction,
    hint: Option<&'static str>,
}

const fn saving_key(
    code: crossterm::event::KeyCode,
    action: SavingAction,
    hint: Option<&'static str>,
) -> SavingBinding {
    SavingBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint,
    }
}

/// What each key is called in the footer, in the state the box is in.
///
/// The wording is here and the keys are in the table, joined by the action, so
/// that adding a key without a word for it shows up as a footer that stops
/// mentioning it rather than as a footer that quietly lies.
fn saving_label(action: SavingAction, field: &Saving) -> Option<&'static str> {
    let creating = field.creating.is_some();
    // Imperative, as the main key bar and the encode box both are -- `Action`'s
    // own labels are "mux", "open", "save", "undo". Every row in this program
    // names what a key does, and they should all name it the same way.
    Some(match action {
        SavingAction::Leave if creating => "back",
        SavingAction::Leave => "cancel",
        SavingAction::Activate if creating => "create",
        SavingAction::Activate => "activate",
        // Covers the arrows and tab alike -- see the table.
        SavingAction::Step(_) => "move",
        SavingAction::NewDirectory => "new dir",
        SavingAction::Clear => "clear",
        SavingAction::Upwards => "up",
        _ => return None,
    })
}

/// The footer, built from the table above.
pub fn saving_keys_row(field: &Saving) -> String {
    SAVING_KEYS
        .iter()
        .filter(|binding| binding.action.available(field))
        .filter_map(|binding| {
            let keys = binding.hint?;
            let label = saving_label(binding.action, field)?;
            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
}

/// What a command key does while a free-text prompt is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptAction {
    Cancel,
    Commit,
    Clear,
    Backspace,
    Step(bool),
    Jump(bool),
}

/// Every command key the prompt accepts. Printable characters are inserted
/// after this table has had the first say.
const PROMPT_KEYS: &[SurfaceBinding<PromptAction>] = &[
    surface_key(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Cancel,
    ),
    surface_key(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Commit,
    ),
    surface_key(
        crossterm::event::KeyCode::Char('u'),
        crossterm::event::KeyModifiers::CONTROL,
        PromptAction::Clear,
    ),
    surface_key(
        crossterm::event::KeyCode::Backspace,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Backspace,
    ),
    surface_key(
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Step(false),
    ),
    surface_key(
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Step(true),
    ),
    surface_key(
        crossterm::event::KeyCode::Home,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Jump(false),
    ),
    surface_key(
        crossterm::event::KeyCode::End,
        crossterm::event::KeyModifiers::NONE,
        PromptAction::Jump(true),
    ),
];

pub fn confirm_keys_row() -> String {
    CONFIRM_KEYS
        .iter()
        .filter_map(|binding| binding.hint)
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Something worth asking before doing.
///
/// One of these rather than a flag per question: what is being confirmed is the
/// request itself, so the answer has nowhere to be misfiled.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    question: String,
    then: Request,
    /// Which answer the arrows have landed on, and `None` until they have
    /// landed anywhere.
    ///
    /// A question arrives *after* an Enter -- it is what pressing Enter in a
    /// box produced -- so a second, buffered or repeated one must not answer
    /// it. Nothing being chosen is what makes that safe while still letting the
    /// arrows reach both answers: Enter does nothing at all until a deliberate
    /// move has picked one, and there is no default sitting under the finger.
    chosen: Option<bool>,
}

impl Confirm {
    pub fn question(&self) -> &str {
        &self.question
    }

    /// Which answer is selected, if the arrows have chosen one.
    pub fn chosen(&self) -> Option<bool> {
        self.chosen
    }

    /// Moves between the two answers, entering from whichever end the arrow
    /// points from: the first thing rightwards is `yes`, the first thing
    /// leftwards is `no`, which is where a form with nothing focused puts you.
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

    /// The prompt, if it is the one the caller draws.
    ///
    /// There is more than one thing a prompt can be editing, and a renderer that
    /// forgets to ask draws someone else's keystrokes.
    pub fn entering_what(&self, what: Editing) -> Option<&Prompt> {
        self.entering().filter(|prompt| prompt.what() == what)
    }
}

/// Editing a name, on a line of its own.
///
/// Not in the cell. A name is free text: it wants a caret, `home` and `end`, and
/// more width than a column that is whatever is left over -- and taking the
/// arrows for a caret is exactly what the language cell avoids by being two
/// characters long. So this is a deliberate mode, opened with a key and left
/// with one, which is the honest way to take the arrows.
/// What a prompt is editing, so committing knows where to send it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Editing {
    #[default]
    Name,
    /// A free-text field in the right-hand Options section.
    Property,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prompt {
    what: Editing,
    /// The `merge.setTrack` key. Present only for `Editing::Property`; a name
    /// keeps its dedicated identity above.
    property: Option<String>,
    label: String,
    value: String,
    /// In graphemes, not bytes or scalar values: the caret steps over what the
    /// user sees as one character, including a base plus combining marks.
    caret: usize,
    /// The tracks this prompt is about, and what they showed when it opened.
    ///
    /// The same two fields `Typing` carries, for the same reason and after the
    /// same bug: committing used to ask what was selected *at the moment it
    /// committed*, which is a different question once anything has moved the
    /// cursor -- and a click moves it without any surface's keys seeing it. Empty
    /// for a destination, which is a global and has no row.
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
        &self.value
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn property(&self) -> Option<&str> {
        self.property.as_deref()
    }

    pub fn insert(&mut self, character: char) {
        let at = self.byte_at(self.caret);
        self.value.insert(at, character);
        let after = at + character.len_utf8();
        self.caret = self.value[..after].graphemes(true).count();
    }

    pub fn backspace(&mut self) {
        if self.caret == 0 {
            return;
        }

        let from = self.byte_at(self.caret - 1);
        let to = self.byte_at(self.caret);
        self.value.replace_range(from..to, "");
        self.caret -= 1;
    }

    /// Kill to start, as readline has it.
    pub fn clear(&mut self) {
        self.value.clear();
        self.caret = 0;
    }

    pub fn step(&mut self, right: bool) {
        self.caret = if right {
            (self.caret + 1).min(self.value.graphemes(true).count())
        } else {
            self.caret.saturating_sub(1)
        };
    }

    pub fn jump(&mut self, end: bool) {
        self.caret = if end {
            self.value.graphemes(true).count()
        } else {
            0
        };
    }

    fn byte_at(&self, caret: usize) -> usize {
        self.value
            .grapheme_indices(true)
            .nth(caret)
            .map_or(self.value.len(), |(at, _)| at)
    }
}

/// Typing into the language cell.
///
/// Only that cell: it is the one field short enough to need no caret, so the
/// arrows keep walking cells and rows while it is open. A free-text field would
/// want them for itself, which is why the name is not edited here.
///
/// The query is not always a tag. "german" matches by name, and what gets stored
/// is the tag of whichever entry is highlighted -- the field is a search box and
/// the cell holds the answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typing {
    query: String,
    matches: Vec<crate::model::Language>,
    at: usize,
    /// The tracks this field was opened for, and the language they showed then.
    ///
    /// Held rather than read again at the end. `commit_typing` used to ask what
    /// was selected *at the moment it committed*, which is a different question
    /// whenever anything has moved the cursor in between -- and a click does,
    /// without the field's own keys ever seeing it. Choosing German on one row and
    /// clicking another wrote German to the row you clicked.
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

    /// The entry `enter` would take, or that leaving the cell would commit.
    pub fn chosen(&self) -> Option<&crate::model::Language> {
        self.matches.get(self.at)
    }

    /// The rows this field is about. See `Anchor`.
    pub fn tracks(&self) -> &[String] {
        &self.tracks
    }

    /// Accepts a keystroke, given what the core says still matches.
    ///
    /// The caller asks the core first: an empty answer means the field would
    /// contain something no language could be, so the keystroke is refused
    /// rather than shown and rejected later. That is the whole of "you cannot
    /// type foo" -- there is no rule here about which letters may follow which,
    /// only that whatever is typed still names something.
    pub fn accept(&mut self, query: String, matches: Vec<crate::model::Language>) -> bool {
        if matches.is_empty() {
            return false;
        }

        self.query = query;
        self.matches = matches;
        self.at = 0;

        true
    }

    /// Moves through the matches. Saturating rather than wrapping: a list you
    /// can fall off the end of is one you have to count.
    pub fn step(&mut self, down: bool) {
        self.at = if down {
            (self.at + 1).min(self.matches.len().saturating_sub(1))
        } else {
            self.at.saturating_sub(1)
        };
    }
}

/// What one keystroke means to the language cell.
///
/// Every key is one of these, and the match deciding which is exhaustive over
/// `KeyCode` -- no catch-all, so a key nobody thought about is a compile error
/// rather than a guess. The handler used to guess: `_ =>` stored the highlighted
/// match, reading "anything I do not recognise means leaving the cell", so `U`
/// set a language *and* redid the last change.
///
/// Here rather than in the handler for the reason `down_in_matches` is: the
/// handler is in the binary, where no test reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// Show the whole list, nothing typed yet.
    Open,
    /// Narrow the search by one character, opening the field if it is closed.
    Narrow(char),
    /// One character back, and the field closes when nothing is left.
    Widen,
    /// Further into the list -- up the screen, since it is drawn above the cell
    /// it answers.
    Deeper,
    /// Back towards the cell, and out of it at the bottom entry.
    Back,
    /// Store the highlighted match. The key is spent doing it.
    Store,
    /// A step out of the cell: store the match, and the key still moves the
    /// cursor. This is what makes "down, fi, right, ja" a sentence rather than
    /// four keystrokes and two confirmations.
    Leave,
    /// Close the field, storing nothing. The key is spent doing it.
    Drop,
    /// Nothing to do with this cell. The field closes without storing and the key
    /// goes on to do its own job.
    Unrelated,
}

/// Whether this character could narrow a language search.
///
/// Everything a tag or an English name is made of. The core matches against both
/// (`languages.cpp`), and it trims the query, so a character outside this set can
/// only ever leave the box matching what it already matched -- there is nothing for
/// the field to gain by taking it, and a key to lose.
pub fn takes_a_language_character(letter: char) -> bool {
    letter.is_alphanumeric() || " -(),.'".contains(letter)
}

impl Intent {
    /// `open` is whether a field is already up: it changes what several keys
    /// mean, and nothing else does.
    pub fn of(key: crossterm::event::KeyEvent, open: bool) -> Intent {
        use crossterm::event::KeyCode::*;
        use crossterm::event::KeyModifiers;

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        match key.code {
            // Kill-to-start, so it empties what was typed rather than the cell.
            // On a cell with no field open the same key clears the value itself;
            // here there is something more immediate to clear.
            Char('u') if open && control => Intent::Drop,

            // A character narrows the search, and opens the field if it is shut.
            //
            // Lower case only: matching is case-insensitive, so nothing is lost by
            // letting the capitals through -- `U` is redo.
            //
            // And only characters a language search could use. Everything a tag or
            // an English name contains: letters, digits, the space in "Old English",
            // and the punctuation in "Greek (ancient, -1453)". Nothing else can
            // narrow anything, so the field has no claim on it.
            //
            // Found by moving reorder to `<` and `>`. `'<'.is_uppercase()` is false,
            // so the field swallowed it and reordering stopped working on a language
            // cell -- which is the very property the old `shift+K/J` binding was
            // chosen for, and which the test asserting it is why this is not a
            // silent regression. Better stated this way round regardless: which
            // characters the field wants is a fact about language names, not about
            // which keys happen to be bound elsewhere.
            Char(letter)
                if !control && !letter.is_uppercase() && takes_a_language_character(letter) =>
            {
                Intent::Narrow(letter)
            }

            Enter if !open => Intent::Open,

            // Nothing open: no value to store and no list to walk, so no other
            // key is about this cell. Guarded, which means the arms below still
            // have to name every remaining key -- this shortens the statement, it
            // does not weaken it.
            _ if !open => Intent::Unrelated,

            Enter => Intent::Store,
            Esc => Intent::Drop,
            Backspace => Intent::Widen,

            // Reordering takes the track out from under the field. What was typed
            // was about the row, not the position, so the field goes: a list left
            // open over a track that has just jumped is pointing at another one.
            Up | Down if shift => Intent::Unrelated,

            Up => Intent::Deeper,
            Down => Intent::Back,

            // Walking to another cell, another row, or another pane: all of them
            // leave, and leaving is what stores the choice.
            Left | Right | Home | End | PageUp | PageDown | Tab | BackTab => Intent::Leave,

            // Named one by one rather than swept up by `_`, so that this list is
            // the claim being made: none of these is a step out of the cell, and
            // none of them may store anything. The capitals and the ctrl
            // combinations arrive as `Char` and land here.
            Char(_) | F(_) | Delete | Insert | Null | CapsLock | ScrollLock | NumLock
            | PrintScreen | Pause | Menu | KeypadBegin | Media(_) | Modifier(_) => {
                Intent::Unrelated
            }
        }
    }
}

/// What is left of a keystroke once the state has done everything it can with it.
///
/// "What to store" and "is the key used up" are answered together, by one match,
/// for every intent. They used to be spread over nine arms in the binary, which is
/// where they disagreed.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// The core has to say what matches this before the field can change -- the
    /// one thing the state cannot work out for itself. The key is spent either
    /// way. Empty means the whole list.
    Ask(String),
    /// Done here, and the key is used up. Any request is what to send the core.
    Spent(Option<Request>),
    /// Done here, and the key still goes on to do its own job.
    PassedOn(Option<Request>),
}

/// A list's cursor and the window shown of it, kept consistent by construction.
///
/// The two were separate `usize`s with properties asserting they agreed --
/// which is the tell that a type could have held the invariant instead. Nothing
/// outside this type writes either number, so "the cursor is off screen" and
/// "the offset points past the end" are not states you can reach; they are
/// states you would have to add a method to reach.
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

    /// Puts the cursor on a row and brings the window with it.
    pub fn move_to(&mut self, row: usize, len: usize, rows: usize) {
        self.cursor = row.min(len.saturating_sub(1));
        self.follow(len, rows);
    }

    /// Puts the cursor on a row without moving the window, for the callers that
    /// do not know how tall the pane is.
    ///
    /// The action layer is deliberately size-unaware and the height arrives once
    /// per frame from the renderer, where `follow` settles both. It used to pass
    /// `usize::MAX` to mean "I do not know", and that was not inert: `follow`
    /// reads a height larger than the list as "everything fits", so
    /// `offset.min(len - rows)` came out zero and every cursor move threw the
    /// window away. The next frame then rebuilt the *smallest* window containing
    /// the cursor -- which pinned the cursor to the bottom row, so walking up a
    /// scrolled list dragged the whole list down one row per keypress and the
    /// scrollbar moved when nothing should have.
    ///
    /// What can be settled without a height is settled: the window never starts
    /// below the cursor, and never past the end of the list. The other half --
    /// the cursor having fallen off the bottom of the window -- needs the height,
    /// and waits one frame for it.
    pub fn place(&mut self, row: usize, len: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }

        self.cursor = row.min(len - 1);
        self.offset = self.offset.min(self.cursor);
    }

    /// Re-clamps into a list that changed size, leaving the window where it is.
    /// The same bargain as [`Self::place`]: no height, so only half of it.
    pub fn clamp_into(&mut self, len: usize) {
        self.place(self.cursor, len);
    }

    /// Re-settles the window: after the list changed under it, or the terminal
    /// resized. The one place either number moves on its own.
    ///
    /// `rows` is the pane's own row count and nothing else. A stand-in for
    /// "unknown" is read here as a pane tall enough for the whole list, which is
    /// a statement about the screen -- see [`Self::place`] for what that cost.
    /// Scrolls the window, and brings the cursor along only as far as it must.
    ///
    /// The mirror of `follow`, which is the one every other caller wants: there
    /// the cursor leads and the window catches up. Dragging a scrollbar is the
    /// other direction -- the window is what you are moving -- and the cursor
    /// comes with it because a cursor off screen is a cursor the next keystroke
    /// teleports to. It stays where it is whenever the new window still contains
    /// it, so dragging past your row and back leaves the row where it was.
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

        // Never leave blank rows at the bottom while there is content scrolled
        // off the top -- that reads as the end of the list.
        self.offset = self.offset.min(len.saturating_sub(rows));

        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + rows {
            self.offset = self.cursor + 1 - rows;
        }
    }
}

/// A pane of wrapped text and how far it is scrolled.
///
/// The right pane's field cursor and text window are independent, while its
/// measured extent keeps either from pointing beyond the rendered lines.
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

    /// How far it can scroll: the lines that do not fit.
    pub fn limit(self) -> usize {
        self.lines.saturating_sub(self.rows)
    }

    pub fn page(self) -> usize {
        self.rows.max(1)
    }

    /// What the pane measures now. Re-clamps, because a wider terminal wraps
    /// less and a shorter one shows fewer rows.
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

/// Which cell of a row the cursor is on, among the ones that can be edited.
///
/// The column's *identity*, not its position: which columns are shown depends on
/// the terminal's width, so a position would mean something different after a
/// resize -- and the cursor would appear to jump sideways because the window
/// changed. Identity survives that; a column that stops being shown is handled
/// once, when the shown set changes, rather than at every read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell(crate::layout::Column);

impl Cell {
    pub fn column(self) -> crate::layout::Column {
        self.0
    }
}

/// One line of the track pane, as the application counts them.
///
/// The cursor and the scroll are indexes into *this*, not into `state.tracks`.
/// They used to be the same list; they stopped being the same list the moment
/// the tags treatment could reorder it or add a row of its own, and the symptom
/// was a scroll one row out and a captions row nothing could select. The screen
/// and the cursor now read from one list, so they cannot disagree about what is
/// where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// A stream: video, audio, subtitles, buttons, chapters, attachments -- a
    /// row of the track table proper.
    Stream(crate::model::TrackIndex),
    /// A tags row: one bit and a count, drawn with columns of its own.
    ///
    /// Separate from `Stream` because the two are drawn differently and mean
    /// different things, and a single variant made "which is this?" a question
    /// every reader had to re-answer from the track's kind. The arrangement
    /// already knows; saying so in the type means the renderer cannot draw a
    /// tags row as a track with nine empty columns, which it did.
    Tags(crate::model::TrackIndex),
    /// The tags section's captions, which carry the keep-or-drop-all tick.
    TagsCaptions,
}

/// Whether the tags captions have scrolled off the top, so the pane's header is
/// standing in for them.
///
/// One answer for the renderer and the hit test. The renderer decides what to
/// draw in the header from it; the pointer decides whether a click on the header
/// is a click on that row's control. Two copies of "has it scrolled past" is a
/// control that looks pressable and is not, which is what it was.
pub fn tags_captions_stuck(rows: &[Row], offset: usize) -> bool {
    rows.iter()
        .position(|row| *row == Row::TagsCaptions)
        .is_some_and(|at| offset > at)
}

impl Row {
    /// The track this row is about, if it is about one.
    pub fn track(self) -> Option<crate::model::TrackIndex> {
        match self {
            Self::Stream(index) | Self::Tags(index) => Some(index),
            Self::TagsCaptions => None,
        }
    }
}

#[derive(Debug)]
pub struct App {
    pub state: State,
    /// Everything worth saying, oldest first. The bar shows the newest and then
    /// loses it; this is where the rest are.
    messages: Vec<Message>,
    log: Log,
    /// What that state means. Recomputed wherever `state` is written, which is
    /// `new` and `adopt` and nowhere else -- so it cannot drift from the state
    /// it describes. See `Facts`.
    facts: Facts,
    /// Which pane the keyboard is in. Private, because it is the one field with
    /// a precondition -- a pane with nothing in it cannot hold a cursor -- and
    /// seven places used to write it, each with its own `if` in front. Now
    /// `look_at` is the only writer and the precondition is checked there.
    focus: Focus,
    /// Which lower column vertical navigation last deliberately occupied.
    /// Files and the output span both columns, so they preserve this geometric
    /// coordinate and use it when Down or Up has two equally local answers.
    column: Side,
    /// Where the cursor is in each list, and how far each is scrolled.
    ///
    /// One value each, not two: the cursor and the offset were separate numbers
    /// with properties asserting they agreed. `tracks` indexes [`App::rows`] --
    /// which is why it is not called `track`, a position in `state.tracks`
    /// being a different thing that a `TrackIndex` names.
    pub tracks: Viewport,
    pub files: Viewport,
    /// The properties pane: how far it is scrolled, and what it last measured.
    pub properties: Extent,
    /// The editable property, if any, carried by each wrapped line in the right
    /// pane. The renderer decides wrapping, so it reports this map alongside its
    /// measurement instead of the application trying to reproduce layout.
    property_lines: Vec<Option<String>>,
    /// Which cell of the cursor's row is selected, and which cells there are to
    /// select. Both come from the layout -- the shown columns depend on the
    /// terminal's width -- so they arrive through `set_viewport` like every
    /// other fact about the size of things.
    cell: Option<Cell>,
    mode: Mode,
    /// How far a running mux has got, as the core last said. Not whether one is
    /// running -- the state answers that, so a lost notification is a stale
    /// number rather than a bar that never goes away.
    pub progress: Option<u8>,
    /// When the running mux started, for its estimate. `None` when none is.
    pub mux_pace: Option<crate::pace::Pace>,
    /// What the encoder is doing.
    ///
    /// Three states, not two. This was `Option<u8>`, which cannot say "running,
    /// and nobody knows how far" -- so an encode whose duration ffmpeg had not
    /// reported rendered as *not running at all*: no bar, no sign of life, on a
    /// process that was working. The type made the true state unrepresentable
    /// and the screen said the nearest representable falsehood.
    pub encoding: Encoding,
    /// The column the cursor was last put on deliberately.
    ///
    /// Kept because a row can take the cursor's column away: stepping onto a
    /// chapters row leaves only the copy cell, and without this, stepping off
    /// again left you in the copy column rather than where you had been. A
    /// narrower terminal dropping a column does the same thing.
    preferred: Option<crate::layout::Column>,
    editable: Vec<crate::layout::Column>,
    /// Files a scan is running on, and when each started. The time is kept
    /// because a spinner should not flash: a small file is measured in
    /// milliseconds, and something that appears and vanishes reads as a glitch
    /// rather than as work.
    /// How the tags rows are arranged. Application state rather than layout:
    /// it decides what the list *contains*, which the cursor has to agree with,
    /// where the layout only decides how wide things are drawn.
    pub tags: crate::layout::TagsTreatment,
    /// When each scan was first *seen*, for the spinner's grace period. Not
    /// which scans are running -- that is `state.measuring`, which the core
    /// answers -- only how long we have known about each, which is a fact about
    /// this screen and belongs to it.
    seen_measuring: std::collections::HashMap<String, std::time::Instant>,
    /// How many rows the tracks pane and the files pane last showed.
    ///
    /// A fact about the screen rather than about the configuration, kept for the
    /// one action that needs it away from a frame: see `set_viewport`.
    showing: (usize, usize),
    /// Whether scans may be asked for at all -- `--no-measure`.
    ///
    /// Here rather than threaded through every caller, because it stopped being
    /// a startup decision the moment files could arrive later: the flag says "do
    /// not read my files", and a session that honoured it for one second and
    /// then scanned the first file opened would not be honouring it.
    measures: bool,
    pub message: Option<String>,
    pub running: bool,
    /// What came of looking for an encoder, asked once at startup.
    /// Which extensions this core reads, asked once at startup.
    ///
    /// Empty when it could not be asked, which the dialog reads as "say nothing
    /// about any of them" -- see `paths::matching`.
    media: std::collections::HashSet<String>,
    /// What a track may carry, from `merge.trackSchema`, asked once at startup.
    ///
    /// The core's answer rather than a table here: which properties apply to
    /// which kind of row is a rule the core owns, and a copy of it is wrong the
    /// first time one changes. Empty when the core could not be asked, and then
    /// the editor keys are dark.
    schema: Vec<crate::wire::Property>,
    /// Whether there is a desktop on this machine to open a file on, learned once
    /// at startup.
    ///
    /// Held here rather than asked where it is needed, so that `effect_of` stays a
    /// pure function of the state: what the environment says is a fact about the
    /// session, and a key's availability is decided in one place from what the
    /// application knows. False by default, which is the honest answer before
    /// anybody has said -- and makes the key dark rather than lit and useless.
    desktop: bool,
    /// Where the open field last pointed, so a second `o` starts where the first
    /// one left off.
    ///
    /// Session-lived and deliberately not persisted: it is about the run you are
    /// in rather than about you, and a path remembered across launches is a path
    /// that has probably moved. Kept whether the box was committed or cancelled --
    /// looking somewhere and changing your mind is still where you were looking.
    opened_in: Option<String>,
    encoders: Encoders,
    /// The encode that was asked for and has not finished, so that the file it
    /// produces can be put where it belongs.
    ///
    /// Remembered here rather than read back off `encode.finished`, which says
    /// how it went and not what it was: the sidecar was asked to encode one
    /// track to one path and there is no reason for it to say so again.
    pending_encode: Option<Pending>,
    /// Which track each produced one was made from, for this session only.
    ///
    /// Not in the configuration, and not able to be: mkvmerge has no notion of
    /// one track being derived from another, and inventing a field for it would
    /// be inventing a merge concept. Dropped whenever the configuration is
    /// rebuilt, since `merge.open` and `merge.new` mint new ids and a remembered
    /// pairing would then point at strangers.
    encoded_from: std::collections::HashMap<String, String>,
}

/// What an action would do, worked out without doing it.
///
/// This exists so that "is this key available" and "what does this key do" are
/// the *same computation*. They used to be two functions that could disagree,
/// and they did: a hint dimmed while the key it described worked fine. Anything
/// derived from `Effect::Nothing` is now correct by construction rather than by
/// two implementations agreeing.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// The action would change nothing. The hint bar dims on exactly this.
    Nothing,
    /// Purely local: move the cursor, change focus.
    Local,
    /// The core has to be told, and its answer adopted.
    Ask(Request),
    /// Stop.
    Stop,
}

impl App {
    pub fn new(state: State) -> Self {
        // Tracks, not files: it is the pane you work in, and starting there
        // saves a keypress on every session -- but only if it has rows. Opening
        // with the cursor in an empty pane strands it: there is nothing to move
        // between, and stepping out of it is a move that cannot be stepped back.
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
            tags: crate::layout::TagsTreatment::Stacked,
            seen_measuring: std::collections::HashMap::new(),
            // On unless told otherwise, which is what every test and preview
            // wants: the flag is the exception.
            measures: true,
            message: None,
            running: true,
            encoders: Encoders::default(),
            pending_encode: None,
            encoded_from: std::collections::HashMap::new(),
            media: std::collections::HashSet::new(),
            schema: Vec::new(),
            // Nobody has said yet, and "no" is the answer that makes the key dark
            // rather than lit and silent.
            desktop: false,
            opened_in: None,
            showing: (0, 0),
        }
    }

    /// Builds the application from the files named on the command line.
    ///
    /// `merge.new` makes those files the session's non-undoable starting point.
    /// Their directory is therefore captured with that opening, before later
    /// close/open edits can change the configuration they came from.
    pub fn starting_from(state: State, directory: Option<String>) -> Self {
        let mut app = Self::new(state);
        app.opened_in = directory;
        app
    }

    /// Tells the application what a track may carry, once, at startup.
    ///
    /// Empty when the core cannot be asked. Then both editor keys are dark,
    /// which is the honest answer: without the schema there is no way to know
    /// which lines a file should offer, and guessing would produce a file whose
    /// lines the core declines one by one.
    pub fn learn_schema(&mut self, schema: Vec<crate::wire::Property>) {
        self.schema = schema;
    }

    /// Tells the application whether there is a desktop to hand a file to, once,
    /// at startup. See `viewer::desktop`.
    pub fn learn_desktop(&mut self, desktop: bool) {
        self.desktop = desktop;
    }

    /// What a track may carry, for whoever builds the file the editor sees.
    pub fn schema(&self) -> &[crate::wire::Property] {
        &self.schema
    }

    /// What the current state means. Handed to the renderer so that it reads the
    /// same answers the keys were decided from -- see `Facts`.
    pub fn facts(&self) -> &Facts {
        &self.facts
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn log(&self) -> Log {
        self.log
    }

    /// Records a diagnostic for the lifetime of the session.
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

    /// Scrolls relative to the last rendered page, even if more lines have arrived.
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

    /// The rows a column applies to, for the same reason. Public where
    /// `rows_for` is not: the event loop builds the document, and it needs the
    /// same list the availability check used.
    pub fn rows_for_column(&self, key: &str) -> Vec<&crate::model::Track> {
        self.rows_for(key)
    }

    /// The property of the column the cursor is in, when it has one.
    fn column_property(&self) -> Option<String> {
        let key = self.cell?.column().property()?;

        // `copy` is not in the schema and cannot be -- it is `merge.setCopy`, a
        // different call with rules of its own. It is still a column, and the most
        // useful one to edit in bulk. See `document::the_copy_column`.
        if key == "copy" {
            return Some(key.to_owned());
        }

        // Everything else only if the core says it exists. The column names it;
        // the schema is what says it can be written.
        self.schema
            .iter()
            .find(|property| property.key == key)
            .map(|property| property.key.clone())
    }

    /// The rows a column applies to, in the order the table shows them.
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
            .filter(|track| property.applies_to(&track.kind))
            .collect()
    }

    /// Tells the application what the core reads, once, at startup.
    pub fn knows_media(&mut self, media: std::collections::HashSet<String>) {
        self.media = media;
    }

    /// Tells the application whether it may read files to size their tracks.
    pub fn measuring(&mut self, measures: bool) {
        self.measures = measures;
    }

    /// Whether a scan may be asked for. See `session::measure`.
    pub fn measures(&self) -> bool {
        self.measures
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    /// Which cell the cursor is on, if the table has any it can stop on.
    pub fn cell(&self) -> Option<Cell> {
        self.cell
    }

    /// The editable columns currently on screen, told to us by the layout.
    ///
    /// Settling the cell here rather than at every read: a narrower terminal
    /// drops columns, and the cell can be one of the dropped ones exactly once
    /// -- at the moment the set changes -- instead of on every frame that asks
    /// where the cursor is.
    pub fn set_editable_columns(&mut self, columns: Vec<crate::layout::Column>) {
        // Narrowed to what this row actually has. A chapters or tags row is one
        // bit -- whether it goes into the output -- and nothing else: no
        // language, no name, no flags. Left unfiltered, the cursor walked to a
        // language cell on a chapters row and offered to edit a field mkvmerge
        // would never read.
        let here = self.current_track();

        // The tags table's captions row carries the tick that keeps or drops
        // every tags row at once. It belongs to no track, so there is nothing to
        // ask -- but it is a control, and the cursor has to be able to stand on
        // it like any other.
        let all_tags = matches!(
            self.rows().get(self.tracks.cursor()),
            Some(Row::TagsCaptions)
        );

        // Kept before filtering: the fallback below needs the display order of
        // every column on screen, not just the ones this row can stop on.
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
            // Where you asked to be, if this row can hold it. Checked before
            // "still shown", so a row that took the column away gives it back.
            _ if self
                .preferred
                .is_some_and(|column| self.editable.contains(&column)) =>
            {
                self.preferred.map(Cell)
            }
            // Still shown: stay where you were.
            Some(cell) if self.editable.contains(&cell.column()) => Some(cell),
            // The column the cursor was on is not on this row. The nearest stop
            // to its left is where the eye already is -- going back to the first
            // column instead threw away the whole horizontal position, so
            // stepping down a table from `forced` restarted at `copy` on every
            // row that has no forced flag.
            //
            // Leftwards rather than nearest-either-way: the columns to the left
            // are the ones already passed over to get here, so falling back onto
            // one is retreating along the path taken rather than jumping ahead
            // to a cell that was never asked for.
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

    /// Moves the cursor one cell in `side`, or reports that there is none --
    /// which is what makes the arrow cross into the next pane instead.
    fn step_cell(&mut self, side: Side) -> bool {
        let Some(cell) = self.cell else { return false };
        let Some(at) = self
            .editable
            .iter()
            .position(|column| *column == cell.column())
        else {
            return false;
        };

        let next = match side {
            Side::Right => at.checked_add(1).filter(|next| *next < self.editable.len()),
            Side::Left => at.checked_sub(1),
        };

        match next {
            Some(next) => {
                self.cell = Some(Cell(self.editable[next]));
                self.preferred = Some(self.editable[next]);
                true
            }
            None => false,
        }
    }

    /// Whether an arrow would move within the row rather than leave it.
    fn can_step_cell(&self, side: Side) -> bool {
        let Some(cell) = self.cell else { return false };
        let Some(at) = self
            .editable
            .iter()
            .position(|column| *column == cell.column())
        else {
            return false;
        };

        match side {
            Side::Right => at + 1 < self.editable.len(),
            Side::Left => at > 0,
        }
    }

    /// Moves the keyboard to a pane, if that pane has anything to hold a cursor.
    ///
    /// Every focus change goes through here. It used to be seven assignments,
    /// each guarded by an `if` that had to be got right again each time -- and
    /// the guard for the properties pane, which describes whichever track the
    /// table's cursor is on and so has nothing to describe when there are no
    /// tracks, was the one most often left off.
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

    /// Restores the focus invariant after something other than a focus action
    /// changes the row it depends on: a wheel over the tracks, or a refreshed
    /// state. The properties pane is only a view of the current track; the
    /// synthetic tags-captions row deliberately has no track and therefore no
    /// details pane to focus.
    fn settle_focus(&mut self) {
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

        // The lane is part of focus state, not an independent preference.
        // `look_at` maintains this when a key changes focus deliberately; this
        // path maintains it when a wheel or refreshed row forces focus out of
        // Properties. Leaving Right behind on Tracks made Up enter Files and
        // the inverse Down follow the stale right lane to Destination.
        match self.focus {
            Focus::Tracks => self.column = Side::Left,
            Focus::Properties => self.column = Side::Right,
            Focus::Files | Focus::Destination => {}
        }
    }

    /// The rows of the track pane, in the order they are drawn.
    ///
    /// The one place that order is decided. The renderer draws this list and the
    /// pointer maps clicks onto it, so "what is the third row" has one answer.
    pub fn rows(&self) -> Vec<Row> {
        rows_of(&self.state, self.tags)
    }

    /// Which track a row of the pane is, if it is one.
    pub fn track_at_row(&self, row: usize) -> Option<&crate::model::Track> {
        self.track_at(row)
    }
}

/// How much of the message log is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Log {
    #[default]
    Hidden,
    Line,
    /// Without a position, the pane follows the newest message.
    Viewer {
        position: Option<LogPosition>,
    },
}

/// A page held in place while newer diagnostics arrive.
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
    /// Unix milliseconds.
    pub at: u128,
}

impl Message {
    pub fn now() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis())
    }
}

/// What the state means, worked out once when it arrives.
///
/// The tier between the core's wire `State` and anything drawn from it. Every
/// fact here needs the state and nothing else -- no cursor, no focus, no
/// terminal width -- so each has exactly one answer, and every reader gets that
/// one instead of working out its own.
///
/// It exists because "is there an output" had four answers and two of them were
/// wrong. A wire type says what was *sent*, not what it means:
/// `global.destination` is a `String` whose empty value has to stand in for
/// "there is none", and the core never writes that value back -- it derives a
/// path when files are added and never unsets it. So each reader invented its
/// own test for a case the type could not carry, the focus ring and the edit key
/// asked the file list, the status bar asked the string, and closing the last
/// file left the bar pointing at an output that was shown, wrong, and
/// unreachable to correct.
///
/// Only what the state alone decides. A question that also needs the cursor, the
/// focus or the width is a question about the screen, and belongs where the
/// screen is: keeping that line is what makes this a pure function of `State`
/// and therefore incapable of being stale.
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
            // Nothing open is nothing to write, whatever the core last derived.
            destination: open.then(|| state.global.destination.clone()),
            overwrites: open && state.global.destination_exists,
            copying: state.tracks.iter().any(|track| track.copy),
            projection: state.projection(),
        }
    }

    /// Whether this session has anything in it. Files rather than tracks: a
    /// track without a file is a state no core sends.
    pub fn open(&self) -> bool {
        self.open
    }

    /// The output about to be written, when there is one to speak of.
    ///
    /// The inner string may still be empty: that is a session with files whose
    /// destination the core has not derived yet, which the bar labels rather
    /// than hides. `None` is the different case -- nothing to write at all.
    pub fn destination(&self) -> Option<&str> {
        self.destination.as_deref()
    }

    /// Whether muxing would write over something already there.
    pub fn overwrites(&self) -> bool {
        self.overwrites
    }

    /// Whether any stream is set to be copied, without which a mux writes an
    /// empty file.
    pub fn copying(&self) -> bool {
        self.copying
    }

    pub fn projection(&self) -> crate::model::Projection {
        self.projection
    }

    /// Whether a mux would produce something: streams to copy, and somewhere to
    /// put them.
    pub fn can_mux(&self) -> bool {
        self.copying && self.destination().is_some_and(|path| !path.is_empty())
    }
}

/// The rows of the track pane, in the order they are drawn.
///
/// Free-standing because the renderer needs the same answer as the cursor, and
/// two implementations of "what is the third row" is exactly the disagreement
/// this exists to end.
pub fn rows_of(state: &State, tags: crate::layout::TagsTreatment) -> Vec<Row> {
    use crate::layout::TagsTreatment;

    let is_tags = crate::model::Track::is_tags_row;

    match tags {
        // As mkvmerge reports them: every track in its own order.
        TagsTreatment::Rows => state
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| {
                let at = crate::model::TrackIndex(index);
                if track.is_tags_row() {
                    Row::Tags(at)
                } else {
                    Row::Stream(at)
                }
            })
            .collect(),

        // Each tags row under the track it belongs to.
        TagsTreatment::Sub => {
            let mut rows = Vec::new();
            for (index, track) in state.tracks.iter().enumerate() {
                // Only the rows that get re-attached below are skipped here.
                // Global tags belong to no track, so skipping them dropped them
                // from the list entirely.
                if track.kind == "tags" && state.tagged_track(track).is_some() {
                    continue;
                }
                let at = crate::model::TrackIndex(index);
                rows.push(if track.is_tags_row() {
                    Row::Tags(at)
                } else {
                    Row::Stream(at)
                });

                if let Some(tags) = state.tags_row_for(track)
                    && let Some(at) = state.position_of(&tags.id)
                {
                    rows.push(Row::Tags(at));
                }
            }
            rows
        }

        // All of them in a section of their own, behind their captions.
        TagsTreatment::Stacked => {
            let mut rows: Vec<Row> = state
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| !is_tags(track))
                .map(|(index, _)| Row::Stream(crate::model::TrackIndex(index)))
                .collect();

            let tags_rows: Vec<Row> = state
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| is_tags(track))
                .map(|(index, _)| Row::Tags(crate::model::TrackIndex(index)))
                .collect();

            if !tags_rows.is_empty() {
                rows.push(Row::TagsCaptions);
                rows.extend(tags_rows);
            }
            rows
        }
    }
}

impl App {
    /// Which track a row of the pane is, if it is one.
    pub fn track_at(&self, row: usize) -> Option<&crate::model::Track> {
        self.state.track(self.rows().get(row)?.track()?)
    }

    /// The track the cursor is on, if any.
    pub fn current_track(&self) -> Option<&crate::model::Track> {
        self.track_at(self.tracks.cursor())
    }

    /// Which file the row under the cursor came from, when the core says.
    ///
    /// The files pane marks it. A tags row is the case that wanted it -- it says
    /// which *track* it is for, and a file's name only as much of it as its
    /// column holds -- but it is one rule for every row, and a stream row needs
    /// it more: nothing on a track's row says where it came from, and the
    /// properties pane says so only when there is more than one file.
    ///
    /// Nothing on the tags captions row, which is about every tags row rather
    /// than one of them, and nothing on a row the core sent no file for.
    pub fn source_file(&self) -> Option<&str> {
        self.current_track()?.file.as_deref()
    }

    /// Whether an action would do anything right now.
    ///
    /// Derived from [`Self::effect_of`] rather than computed separately, which is
    /// the point: a hint cannot claim something the key will not do.
    pub fn is_available(&self, action: Action) -> bool {
        self.effect_of(action) != Effect::Nothing
    }

    /// Whether a pane has anything to show. The properties pane describes the
    /// track under the cursor, so a synthetic captions row does not give it
    /// content merely because other tracks exist elsewhere in the table.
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

    /// The next pane Tab would reach, skipping empty ones, or nothing when there
    /// is no other pane worth landing in.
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

    /// How far the properties pane can scroll, given what it last measured.
    fn properties_limit(&self) -> usize {
        self.properties.limit()
    }

    /// What an arrow key would do from wherever the cursor is.
    ///
    /// One function rather than a rule for the table and a separate rule for the
    /// properties pane: those were two matches on the same focus in two places.
    /// `None` is a dead end -- the edge of the screen, or a neighbour with
    /// nothing in it.
    fn movement(&self, direction: Direction) -> Option<Movement> {
        match (self.focus, direction) {
            // Form focus stops only on values. Labels, facts and tags are
            // reference text; the wheel and scrollbar move those independently.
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

            // Rows with no options (tags and attachments, for example) remain
            // read-only text panes and retain arrow scrolling.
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

            // Up from the first track crosses into the files, landing on the
            // nearest row -- the last one.
            (Focus::Tracks, Direction::Up) if self.tracks.cursor() == 0 => {
                self.facts.open().then(|| Movement::To {
                    focus: Focus::Files,
                    index: self.state.files.len() - 1,
                    take_focus: true,
                })
            }
            (Focus::Tracks, Direction::Up) => Some(Movement::To {
                focus: Focus::Tracks,
                index: self.tracks.cursor() - 1,
                take_focus: true,
            }),

            (Focus::Tracks, Direction::Down) => (self.tracks.cursor() + 1 < self.rows().len())
                .then(|| Movement::To {
                    focus: Focus::Tracks,
                    index: self.tracks.cursor() + 1,
                    take_focus: true,
                })
                .or_else(|| {
                    self.focus_has_content(Focus::Destination)
                        .then_some(Movement::Focus(Focus::Destination))
                }),

            // Vertical arrows follow the left-hand stack: files to tracks.
            // Properties is beside the track table and is entered or left
            // horizontally, never through a hidden remembered side.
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

    /// Rows the wheel moves in one notch. Three is the convention nearly every
    /// terminal application uses, and one is unusably slow on a long list.
    const WHEEL: usize = 3;

    /// What a click resolves to, or nothing when it would change nothing.
    ///
    /// A row the list does not have -- the blank under a short list, the header,
    /// a border -- keeps the cursor where it is and only changes pane. That is
    /// why the row is an Option rather than a number to clamp: "no row" and "row
    /// nine of a five-row list" are the same intention, and neither should drag
    /// the cursor to the end of the list.
    fn pointing(&self, pane: Pane, row: Option<usize>) -> Option<Movement> {
        if !self.has_content(pane) {
            return None;
        }

        let index = match pane {
            Pane::Files => row
                .filter(|&row| row < self.state.files.len())
                .unwrap_or(self.files.cursor()),
            Pane::Tracks => row
                .filter(|&row| row < self.rows().len())
                .unwrap_or(self.tracks.cursor()),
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

    /// Whether a table click can place the cursor in this exact cell and would
    /// visibly change where it is. The row decides editability: tags and
    /// chapters only have their copy tick, while stream rows expose the columns
    /// the layout shows for them.
    fn can_point_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        self.can_activate_cell(row, column)
            && (self.focus != Focus::Tracks
                || self.tracks.cursor() != row
                || self.cell.map(Cell::column) != Some(column))
    }

    /// Whether this row really owns this editable cell. Unlike `can_point_cell`,
    /// this remains true when the cell is already selected: a second click is an
    /// activation, just as a second press of Enter is.
    fn can_activate_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        match self.rows().get(row).copied() {
            Some(Row::TagsCaptions) => column == crate::layout::Column::Copy,
            Some(Row::Stream(_) | Row::Tags(_)) => self
                .track_at_row(row)
                .is_some_and(|track| column.is_editable_for(track)),
            None => false,
        }
    }

    /// Places both coordinates named by a table click. `can_point_cell` has
    /// already checked the row/column pairing; keeping the preferred column in
    /// step also makes vertical keyboard navigation return to this cell when a
    /// row temporarily does not carry it.
    fn point_cell(&mut self, row: usize, column: crate::layout::Column) {
        if let Some(movement) = self.pointing(Pane::Tracks, Some(row)) {
            self.apply(movement);
        }
        self.cell = Some(Cell(column));
        self.preferred = Some(column);
    }

    /// What a notch of the wheel over `pane` resolves to.
    ///
    /// It does not change focus. Turning the wheel over a pane is a statement
    /// about that pane's contents, not about where you are working -- and each
    /// pane keeps its own cursor, so scrolling one does not disturb the other.
    /// Whether scrolling that pane to that row would change anything.
    ///
    /// Asked of the same numbers the drag will use, so a hint of a movement that
    /// does nothing is refused rather than carried out and found to be a no-op.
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

    /// Carries out a movement. The one place a cursor or a scroll position
    /// changes, so an arrow, a click and the wheel cannot drift apart.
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
                // A different track means different text in the pane, and a
                // scroll position measured against the old one is meaningless
                // against the new. Only a different track, though: clicking into
                // a pane you have scrolled, or moving about the file list, does
                // not change what the pane is describing, and throwing the
                // scroll away there would undo the reader's own scrolling.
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

    /// What `action` would do. Pure.
    /// What this key means *here*, when that is not what it usually means.
    ///
    /// One verb, one key: where the object differs by pane or by row kind, the key
    /// delegates rather than the keymap branching. `ctrl+u` means "get rid of what
    /// is here", and in a pane of files what is here is a file; `space` toggles the
    /// tick under the cursor, and on the tags captions row that tick *is* the
    /// keep-or-drop-all one.
    ///
    /// Its own method because two callers need the answer and only one of them used
    /// to get it. `effect_of` delegated inside its own guards, so the bar -- which
    /// asks `Action::label` -- said "ctrl+u clear" over a key that closes a file,
    /// and "space copy" over one that keeps or drops every tags row. The key did
    /// the right thing and the bar described a different key.
    ///
    /// Exhaustive, so a new action has to say whether it means something else
    /// anywhere. `None` is the answer for almost all of them, and saying it is the
    /// point: a delegation added later cannot forget to bring its label.
    pub fn delegation_of(&self, action: Action) -> Option<Action> {
        match action {
            Action::ClearCell if self.focus == Focus::Files => Some(Action::CloseFile),

            // Both keys, because on that row both mean the same thing. The tick
            // under the cursor *is* the keep-or-drop-all one, so `space`, which
            // toggles a tick, and `enter`, which acts on the cell, are the same
            // gesture there -- and `enter` did nothing, which is a control on screen
            // that the obvious key does not work on.
            Action::ToggleCopy | Action::Edit if self.on_the_tags_captions() => {
                Some(Action::ToggleAllTags)
            }

            // And ctrl+u, which means "get rid of what is here" -- but only while
            // there is something to get rid of. That is the rule it already follows
            // on a cell: offered when there is a value to clear and dim when the cell
            // is already empty. Here it delegates to the toggle only while some tags
            // row is still being copied, so it drops them and cannot put them back.
            // A clear that toggles is not a clear.
            Action::ClearCell if self.on_the_tags_captions() && self.any_tags_copied() => {
                Some(Action::ToggleAllTags)
            }

            // Named rather than swept up by `_`, so that adding an action is a
            // question about this too. The two above appear again unguarded,
            // because a guard does not count towards exhaustiveness.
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
            | Action::Mux
            | Action::Encode
            | Action::Open
            | Action::Save
            | Action::Append
            | Action::ToggleAppended
            | Action::CloseFile
            | Action::Quit => None,
        }
    }

    /// Whether the cursor is on the tags section's captions, whose tick is the
    /// keep-or-drop-all one.
    fn on_the_tags_captions(&self) -> bool {
        (self.focus == Focus::Tracks)
            && (self.rows().get(self.tracks.cursor()) == Some(&Row::TagsCaptions))
    }

    /// Whether any row the tags section shows is still going into the output.
    ///
    /// Asked of the arrangement rather than of the state, for the reason
    /// `ToggleAllTags` gives: two reads of "which rows are tags" is how the
    /// global-tags row came to be in one list and not the other.
    fn any_tags_copied(&self) -> bool {
        self.rows().iter().any(|row| match row {
            Row::Tags(at) => self.state.track(*at).is_some_and(|track| track.copy),
            _ => false,
        })
    }

    /// What the bar should call this key here, and whether it would do anything.
    ///
    /// The label follows the delegation: a key that means something else here is
    /// described by what it would actually do.
    pub fn reads_as(&self, action: Action) -> (&'static str, bool) {
        let doing = self.delegation_of(action).unwrap_or(action);

        (self.names(doing), self.is_available(action))
    }

    /// What the bar calls an action here, where the row decides the word.
    ///
    /// `Action::label` is static: it names the action, which is right for almost
    /// all of them. These three are about whatever is under the cursor, and a
    /// static word would be wrong on half the rows -- `x` opens a track's
    /// properties on one row and a file's chapters on another, and "row" said
    /// neither.
    ///
    /// The fall-through to `label` is a default rather than a guess, which is why
    /// this one is not exhaustive: an action added later gets its own static name,
    /// which is correct if unspecific. Contrast `delegation_of`, where the
    /// fall-through would be a decision and so has to be written out.
    fn names(&self, action: Action) -> &'static str {
        match action {
            // One key, both directions, so the word says which one it is about to
            // do to the file under the cursor.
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

            // What `x` hands to the editor depends on the row it is on. Tags will
            // join these when they are editable.
            Action::EditRow => match self.current_track() {
                Some(track) if track.is_chapters() => "edit chapters",
                Some(track) if track.is_tags_row() => "edit tags",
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

    pub fn effect_of(&self, action: Action) -> Effect {
        // Where this key means something else, ask about that instead. One place,
        // because the bar has to ask the same question to label the key -- see
        // `delegation_of`.
        if let Some(instead) = self.delegation_of(action) {
            return self.effect_of(instead);
        }

        match action {
            Action::Quit => Effect::Stop,

            // Cycling into an empty pane is a dead end: nothing to point at, and
            // no way back if the pane you left is empty too.
            Action::CyclePane(direction) => match self.next_focus(direction) {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            // Right steps out of the table into the details, left comes back.
            // Only from the tracks pane: the properties describe a track, so
            // stepping into them from the file list would be stepping into a
            // description of something you were not looking at.
            // Within the row first, then out of it. The table's cells are what
            // the arrows are for while you are in the table; the pane is what
            // they reach when there is no cell left in that direction -- and
            // `p` still gets there in one press from anywhere.
            Action::CrossPane(side) => match (self.focus, side) {
                (Focus::Tracks, _) if self.can_step_cell(side) => Effect::Local,
                (Focus::Tracks, Side::Right) if self.current_track().is_some() => Effect::Local,
                (Focus::Properties, Side::Left) => Effect::Local,
                _ => Effect::Nothing,
            },

            // Nothing if the pane is empty, and nothing if it is already the
            // focused one -- a lit hint for a key that leaves the screen exactly
            // as it was is the hint bar lying.
            Action::Focus(Pane::Files) => {
                if !self.has_content(Pane::Files) || self.focus == Focus::Files {
                    Effect::Nothing
                } else {
                    Effect::Local
                }
            }
            Action::Focus(Pane::Tracks) => {
                if !self.has_content(Pane::Tracks) || self.focus == Focus::Tracks {
                    Effect::Nothing
                } else {
                    Effect::Local
                }
            }
            Action::Focus(Pane::Properties) => {
                if !self.has_content(Pane::Properties) || self.focus == Focus::Properties {
                    Effect::Nothing
                } else {
                    Effect::Local
                }
            }
            Action::FocusDestination => {
                if !self.focus_has_content(Focus::Destination) || self.focus == Focus::Destination {
                    Effect::Nothing
                } else {
                    Effect::Local
                }
            }

            Action::MoveCursor(direction) => match self.movement(direction) {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            // The pointer's two, worked out by the same functions that carry
            // them out -- so a click the hint bar would call unavailable is a
            // click that does nothing, by construction.
            Action::Point(pane, row) => match self.pointing(pane, row) {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            Action::PointCell(row, column) => match self.can_point_cell(row, column) {
                true => Effect::Local,
                false => Effect::Nothing,
            },

            Action::ActivateCell(row, column) => match self.can_activate_cell(row, column) {
                true => Effect::Local,
                false => Effect::Nothing,
            },

            Action::Wheel(pane, direction) => match self.wheeling(pane, direction) {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            Action::ScrollPage(direction) if self.focus == Focus::Properties => {
                let room = match direction {
                    Direction::Up => self.properties.scroll() > 0,
                    Direction::Down => self.properties.scroll() < self.properties_limit(),
                };
                if room {
                    Effect::Local
                } else {
                    Effect::Nothing
                }
            }
            Action::ScrollPage(_) => Effect::Nothing,

            // Where the thumb was dragged to. Refused when it would leave the
            // window where it is -- a drag that crosses no row is not a scroll --
            // so a gesture that moves the pointer within one cell does nothing
            // rather than reporting a move of zero.
            Action::ScrollTo(pane, offset) => match self.scrolling(pane, offset) {
                true => Effect::Local,
                false => Effect::Nothing,
            },

            // Every tags row. If any are still going into the output the press
            // drops them all, and only when none are left does it restore: the
            // key means "get rid of these", and a mixed state usually got that
            // way by dropping some already.
            // Only where it can do something: an audio row, and only when the
            // sidecar reported an ffmpeg to do it with. Both are asked in
            // `encodable`, so the hint dims on exactly the rows the key does
            // nothing on.
            // While one is running the key can only mean one thing, which is the
            // bargain `m` already strikes with the mux -- and the progress bar
            // says "e stops" on the strength of it.
            // Always available: there is always somewhere to open a file into,
            // even when nothing is open yet.
            Action::Open => Effect::Local,

            // A configuration with no source files has nothing this front-end
            // could usefully hand to another one. Keep the global hint visible
            // but dim until there is a session to save.
            Action::Save => match self.facts.open() {
                false => Effect::Nothing,
                true => Effect::Local,
            },

            // Only on a file, and that is the whole of the appending UX.
            //
            // Appending needs a target -- it concatenates *onto* something --
            // and "the file under the cursor" is a rule you have to be told
            // unless the key is dark everywhere a file is not under the cursor.
            // So the key is live exactly where the target exists, and the box
            // it opens names that target rather than leaving it implied. The
            // same bargain `e` strikes with audio rows.
            Action::Append => match self.file_under_cursor() {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            Action::CloseFile => match self.file_under_cursor() {
                Some(file) => Effect::Ask(Request::RemoveFiles {
                    files: vec![file.id.clone()],
                }),
                None => Effect::Nothing,
            },

            // On an appended file, out on its own again.
            Action::ToggleAppended => match self.file_under_cursor() {
                Some(file) if file.appended => Effect::Ask(Request::Detach {
                    file: file.id.clone(),
                }),

                // The other way: onto the nearest top-level file above it. Dark
                // on the first file, which has nothing above to join, and dark on
                // a file with appended files of its own -- only one level of
                // appending exists, so its children would have nowhere to go. The
                // core refuses that too; the key being dark is this front-end not
                // offering what it knows would be refused. `has_appended` is the
                // fact that gates it, asked of the parent ids the core reports
                // rather than guessed from the order of the list.
                Some(file) if !self.state.has_appended(file) => match self.state.file_above(file) {
                    Some(target) => Effect::Ask(Request::Reappend {
                        file: file.id.clone(),
                        target,
                    }),
                    None => Effect::Nothing,
                },

                _ => Effect::Nothing,
            },

            // What "edit" means on this row, which is not the same thing on every
            // row.
            //
            // On a stream: every property it can carry. On a chapters row: the
            // chapters -- not the three properties the schema happens to list for
            // one, which is what an earlier version offered and which opened three
            // empty fields and read as broken. A tags row would be the same idea
            // An attachment has neither content nor properties, so `x` is dark on
            // one -- see the arms below.
            //
            // All three are about a row or a column *of the track table*: the files
            // pane has neither, and the properties pane is a view of the row the
            // table's cursor is on rather than a place with its own. Left ungated
            // they answered from wherever the cursor happened to be, which is a key
            // doing something to a table you are not looking at.
            //
            // `Encode` joined them late, and was the tell that this belongs to a
            // group rather than to two keys: it reads the same cursor, so `e` stayed
            // lit in the files pane and would have run ffmpeg on whichever track the
            // table was on. `Mux` is deliberately not here -- it is about the
            // configuration, not about a row.
            // Before the gate below, and this is not a detail: stopping a running
            // encode is about the *job*, not about a row, so it has to work from
            // wherever you are. Gating it first made `e` unable to stop what it had
            // started the moment you stepped into another pane -- and "I cannot stop
            // it" is the same class of thing as "I cannot get out".
            Action::Encode if self.encoding.running() => Effect::Ask(Request::AbortEncode),

            Action::EditRow | Action::EditColumn | Action::Encode
                if self.focus() != Focus::Tracks =>
            {
                Effect::Nothing
            }

            Action::EditRow => match self.current_track() {
                Some(track) if track.is_chapters() => match track.file.clone() {
                    // Chapters carried by a file, which is the only kind there
                    // are: the core reads them out of it.
                    Some(file) => Effect::Ask(Request::Externalise(Target::Chapters(file))),
                    None => Effect::Nothing,
                },

                // Tags, as XML. Not a pleasant document, and that was the reason
                // for leaving it out -- but reading one showed it is legible enough,
                // and the alternative was a row you can look at and not change.
                //
                // By the row, not the file: a file has one set of chapters and
                // several sets of tags, its own and one per track, and which row is
                // the whole question.
                Some(track) if track.is_tags_row() => {
                    Effect::Ask(Request::Externalise(Target::Tags(track.id.clone())))
                }

                Some(track)
                    if track.is_stream()
                        && self
                            .schema
                            .iter()
                            .any(|property| property.applies_to(&track.kind)) =>
                {
                    Effect::Ask(Request::Externalise(Target::Row(track.id.clone())))
                }
                _ => Effect::Nothing,
            },

            // One property, down every row that can carry it. Aimed by the cell
            // the cursor is in, so there is nothing to pick and nothing to get
            // wrong -- and dark on the copy column, which is a tick rather than
            // a value and a different call besides.
            Action::EditColumn => match self.column_property() {
                Some(property) if !self.rows_for(&property).is_empty() => {
                    Effect::Ask(Request::Externalise(Target::Column(property)))
                }
                _ => Effect::Nothing,
            },

            // Only where there is a desktop to hand a file to. Dark over SSH rather
            // than lit and silent: the launcher would open the file on the machine
            // running this, report success, and show the person watching nothing.
            //
            // Whether the *kind* of file can be opened is not asked here. The core
            // decides that from the bytes, and it is the only thing that has them --
            // guessing from the declared type would be believing the one thing about
            // an attachment that cannot be believed.
            Action::View if !self.desktop => Effect::Nothing,
            // An attachment, and only an attachment. A tags row had it for an hour
            // and lost it: once `x` can *edit* the tags, a key that only shows them
            // is a second key for strictly less. The one-way handover is for content
            // no editor here can take back -- which is bytes, not text.
            Action::View => match self.current_track() {
                Some(track) if track.is_attachment() => Effect::Ask(Request::View {
                    track: track.id.clone(),
                }),
                _ => Effect::Nothing,
            },

            // Lit on any audio row, including when there is no encoder -- because
            // then the key has something to say. A dark key and a missing
            // sidecar look identical from the outside, and they are not the same
            // problem: one is "not here", the other is "not installed". The
            // first cost of not distinguishing them was a wrong path in
            // `spawn_encoder` that read as "this track cannot be encoded".
            Action::Encode => match (
                self.encodable().map(|track| track.id.clone()),
                self.encoders.why(),
            ) {
                // The box cannot be opened from here: what the source is
                // decides what bitrates are sensible, and only the sidecar
                // knows. So the key asks, and the answer opens it.
                (Some(track), None) => Effect::Ask(Request::ProbeSource { track }),
                (Some(_), Some(_)) => Effect::Local,
                (None, _) => Effect::Nothing,
            },

            Action::ToggleAllTags => {
                // Asked of the arrangement rather than of the state, so the key
                // acts on exactly the rows the screen is showing as tags. Two
                // reads of "which rows are tags" is how the global-tags row came
                // to be in one list and not the other.
                let rows: Vec<&crate::model::Track> = self
                    .rows()
                    .iter()
                    .filter_map(|row| match row {
                        Row::Tags(at) => self.state.track(*at),
                        _ => None,
                    })
                    .collect();

                if rows.is_empty() {
                    return Effect::Nothing;
                }

                let copy = !rows.iter().any(|track| track.copy);
                Effect::Ask(Request::SetCopyMany {
                    tracks: rows.iter().map(|track| track.id.clone()).collect(),
                    copy,
                })
            }

            // Running, or stopping the one that is. Offered only when there is
            // something to mux and somewhere to put it -- the core would refuse
            // otherwise, and a key that reports a refusal is a key that should
            // have been dim.
            Action::Mux if self.state.muxing => Effect::Ask(Request::Abort),
            Action::Mux => {
                if !self.facts.can_mux() {
                    return Effect::Nothing;
                }

                // Asked first when something is already there. mkvmerge
                // overwrites without comment, and the destination is usually
                // derived from an input file's name -- so the file about to be
                // replaced is often one you meant to keep.
                if self.facts.overwrites() {
                    Effect::Local
                } else {
                    Effect::Ask(Request::Mux {
                        overwrite: false,
                        allow_incomplete: false,
                    })
                }
            }

            // Only with something to write. "There is always an output path" was
            // the reason this was unconditional, and it is not true of an empty
            // configuration: the core derives a destination from the files, so
            // with none there is nothing to derive it from and nothing the path
            // would name. The key offered a prompt that could only set a
            // destination for a mux that cannot run.
            // Nothing said, nothing to read. The hint leaves with it, so the
            // key never sits there offering an empty list.
            Action::CycleLog if self.messages.is_empty() => Effect::Nothing,
            Action::CycleLog => Effect::Local,

            Action::EditDestination if !self.facts.open() => Effect::Nothing,
            Action::EditDestination => Effect::Local,

            // One key, one meaning -- "there is nothing here" -- said in whatever
            // way the cell says it. Offered only when there is something to
            // clear, so the hint dims on a cell that is already empty rather
            // than spending a round trip to set what is already set.
            Action::ClearCell => {
                // An overridden metadata row is one value despite being stored
                // as a path plus an excluded embedded row. Ctrl+U clears that
                // value through the same atomic operation that installed it.
                if self.focus == Focus::Tracks
                    && let Some(track) = self.current_track().filter(|track| track.is_overridden())
                {
                    return Effect::Ask(Request::ReplaceMetadata {
                        track: track.id.clone(),
                        path: String::new(),
                    });
                }

                if self.focus == Focus::Properties {
                    let Some(property) = self.property_here() else {
                        return Effect::Nothing;
                    };
                    let Some(track) = self.current_track() else {
                        return Effect::Nothing;
                    };
                    let current = crate::document::current(track, &property.key);

                    return match property.kind.as_str() {
                        "bool" if current == "yes" => {
                            Effect::Ask(self.set_here(&property.key, false.into()))
                        }
                        "string" if !current.is_empty() => Effect::Ask(
                            self.set_here(&property.key, serde_json::Value::String(String::new())),
                        ),
                        "enum" => property.choices.first().map_or(Effect::Nothing, |default| {
                            if current.is_empty() || current == *default {
                                Effect::Nothing
                            } else {
                                Effect::Ask(self.set_here(
                                    &property.key,
                                    serde_json::Value::String(default.clone()),
                                ))
                            }
                        }),
                        _ => Effect::Nothing,
                    };
                }

                let Some(cell) = self.cell else {
                    return Effect::Nothing;
                };
                let Some(track) = self.current_track() else {
                    return Effect::Nothing;
                };

                if self.focus != Focus::Tracks || !cell.column().is_editable_for(track) {
                    return Effect::Nothing;
                }

                use crate::layout::Column;
                let stream = track.stream();

                match cell.column() {
                    Column::Copy if track.copy => Effect::Ask(Request::SetCopy {
                        track: track.id.clone(),
                        copy: false,
                    }),

                    Column::Language if stream.is_some_and(|stream| stream.language() != "und") => {
                        Effect::Ask(
                            self.set_here("language", serde_json::Value::String("und".to_owned())),
                        )
                    }

                    Column::Name if stream.is_some_and(|stream| !stream.name().is_empty()) => {
                        Effect::Ask(self.set_here("name", serde_json::Value::String(String::new())))
                    }

                    Column::Default if stream.is_some_and(|stream| stream.default()) => {
                        Effect::Ask(self.set_here("default", serde_json::Value::Bool(false)))
                    }
                    Column::Forced if stream.is_some_and(|stream| stream.forced()) => {
                        Effect::Ask(self.set_here("forced", serde_json::Value::Bool(false)))
                    }
                    Column::Enabled if stream.is_some_and(|stream| stream.enabled()) => {
                        Effect::Ask(self.set_here("enabled", serde_json::Value::Bool(false)))
                    }

                    _ => Effect::Nothing,
                }
            }

            // Offered only when the core says there is something to take back.
            // It is the only one that knows: an edit that changed nothing is not
            // on its stack, and a hint that lit up for those would promise a key
            // that does nothing.
            Action::Undo if self.state.undo.can => Effect::Ask(Request::Undo),
            Action::Redo if self.state.redo.can => Effect::Ask(Request::Redo),
            Action::Undo | Action::Redo => Effect::Nothing,

            Action::ToggleCopy => match (self.focus, self.current_track()) {
                (Focus::Tracks, Some(track)) => Effect::Ask(Request::SetCopy {
                    track: track.id.clone(),
                    copy: !track.copy,
                }),
                _ => Effect::Nothing,
            },

            // Enter acts on the cell under the cursor. For a flag, acting is
            // toggling -- no field, no confirmation, one keystroke.
            //
            // The language cell never reaches here: main opens its field, which
            // needs the core for the list of matches and so cannot be decided
            // by a pure function of the state.
            Action::Edit => {
                if self.focus == Focus::Destination {
                    if self.saving().is_some_and(Saving::is_destination) {
                        return Effect::Nothing;
                    }
                    return if self.facts.open() {
                        Effect::Local
                    } else {
                        Effect::Nothing
                    };
                }
                if self.focus == Focus::Properties {
                    let Some(property) = self.property_here() else {
                        return Effect::Nothing;
                    };
                    let Some(track) = self.current_track() else {
                        return Effect::Nothing;
                    };
                    let current = crate::document::current(track, &property.key);

                    return match property.kind.as_str() {
                        "bool" => Effect::Ask(
                            self.set_here(&property.key, serde_json::Value::Bool(current != "yes")),
                        ),
                        "enum" => {
                            let next = property
                                .choices
                                .iter()
                                .position(|choice| choice == &current)
                                .map(|at| (at + 1) % property.choices.len())
                                .unwrap_or(0);
                            property
                                .choices
                                .get(next)
                                .map_or(Effect::Nothing, |choice| {
                                    Effect::Ask(self.set_here(
                                        &property.key,
                                        serde_json::Value::String(choice.clone()),
                                    ))
                                })
                        }
                        "string" => Effect::Local,
                        _ => Effect::Nothing,
                    };
                }

                let Some(cell) = self.cell else {
                    return Effect::Nothing;
                };
                let Some(track) = self.current_track() else {
                    return Effect::Nothing;
                };

                if self.focus != Focus::Tracks || !cell.column().is_editable_for(track) {
                    return Effect::Nothing;
                }

                use crate::layout::Column;
                let stream = track.stream();

                match cell.column() {
                    Column::Copy => Effect::Ask(Request::SetCopy {
                        track: track.id.clone(),
                        copy: !track.copy,
                    }),

                    Column::Default => match stream {
                        Some(stream) => {
                            Effect::Ask(self.set_here("default", (!stream.default()).into()))
                        }
                        None => Effect::Nothing,
                    },
                    Column::Forced => match stream {
                        Some(stream) => {
                            Effect::Ask(self.set_here("forced", (!stream.forced()).into()))
                        }
                        None => Effect::Nothing,
                    },
                    Column::Enabled => match stream {
                        Some(stream) => {
                            Effect::Ask(self.set_here("enabled", (!stream.enabled()).into()))
                        }
                        None => Effect::Nothing,
                    },

                    // A line of its own, opened by `act`. Free text needs a
                    // caret, and a caret needs the arrows.
                    Column::Name => Effect::Local,

                    _ => Effect::Nothing,
                }
            }

            Action::Reorder(direction) => match self.focus {
                Focus::Tracks => match self.track_step(direction) {
                    Some(track) => Effect::Ask(Request::MoveTracks {
                        tracks: vec![track],
                        up: direction == Direction::Up,
                    }),
                    None => Effect::Nothing,
                },

                Focus::Files => match self.file_step(direction) {
                    Some(file) => Effect::Ask(Request::MoveFiles {
                        files: vec![file],
                        up: direction == Direction::Up,
                    }),
                    None => Effect::Nothing,
                },

                Focus::Properties => Effect::Nothing,
                Focus::Destination => Effect::Nothing,
            },
        }
    }

    /// Applies an action. Returns a request when the core has to be told.
    pub fn act(&mut self, action: Action) -> Option<Request> {
        self.message = None;

        match self.effect_of(action) {
            Effect::Nothing => None,

            Effect::Stop => {
                self.running = false;
                None
            }

            Effect::Ask(request) => Some(request),

            Effect::Local => {
                match action {
                    Action::MoveCursor(direction) => {
                        if let Some(movement) = self.movement(direction) {
                            self.apply(movement);
                        }
                    }

                    Action::Point(pane, row) => {
                        if let Some(movement) = self.pointing(pane, row) {
                            self.apply(movement);
                        }
                    }

                    Action::PointCell(row, column) => self.point_cell(row, column),

                    Action::ActivateCell(row, column) => {
                        self.point_cell(row, column);
                        return self.act(Action::Edit);
                    }

                    // Only reached when there is nothing to encode with: the
                    // other case is a request, because the box needs the
                    // sidecar's answer about the source before it can offer a
                    // bitrate that makes sense.
                    Action::Encode => self.message = self.encoders.why(),

                    Action::Open => self.begin_opening(Opens::Beside),
                    Action::Save => self.begin_saving(),
                    Action::Append => {
                        if let Some(file) = self.file_under_cursor().map(|file| file.id.clone()) {
                            self.begin_opening(Opens::After(file));
                        }
                    }

                    Action::Wheel(pane, direction) => {
                        if let Some(movement) = self.wheeling(pane, direction) {
                            self.apply(movement);
                        }
                    }

                    Action::ScrollPage(direction) => {
                        let lines = self.properties.page() as isize;
                        self.properties.scroll_by(match direction {
                            Direction::Up => -lines,
                            Direction::Down => lines,
                        });
                    }

                    // The window leads and the cursor comes as far as it must, so
                    // dragging a bar past your row and back leaves the row where
                    // it was. The heights are the ones the last frame measured --
                    // this arrives between frames, and clamping without them
                    // would either refuse a legal offset or accept one that shows
                    // blank rows under the end of the list.
                    Action::ScrollTo(pane, offset) => {
                        let (track_rows, file_rows) = self.showing;

                        match pane {
                            Pane::Files => {
                                self.files
                                    .scroll_to(offset, self.state.files.len(), file_rows)
                            }
                            Pane::Tracks => {
                                self.tracks.scroll_to(offset, self.rows().len(), track_rows)
                            }
                            Pane::Properties => self.properties.scroll_to(offset),
                        }
                    }

                    Action::CyclePane(direction) => {
                        if let Some(focus) = self.next_focus(direction) {
                            self.look_at(focus);
                        }
                    }

                    Action::CrossPane(side) => {
                        if self.focus != Focus::Tracks || !self.step_cell(side) {
                            match side {
                                Side::Right => self.look_at(Focus::Properties),
                                Side::Left => self.look_at(Focus::Tracks),
                            }
                        }
                    }

                    Action::Focus(Pane::Files) => self.look_at(Focus::Files),
                    Action::Focus(Pane::Tracks) => self.look_at(Focus::Tracks),
                    Action::Focus(Pane::Properties) => self.look_at(Focus::Properties),
                    Action::CycleLog => self.cycle_log(),

                    Action::FocusDestination => self.look_at(Focus::Destination),

                    // Free text reaches here; flags and choices resolve to Ask
                    // above and never get this far.
                    Action::Edit => match self.focus {
                        Focus::Properties => self.begin_property_prompt(),
                        Focus::Destination => self.begin_destination(),
                        _ => self.begin_prompt(),
                    },
                    Action::EditDestination => self.begin_destination(),

                    Action::Mux => {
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
                    }

                    // Local means nothing to do here: ToggleCopy on the captions
                    // row resolves to Ask, which act returns before reaching
                    // this match.
                    _ => {}
                }

                None
            }
        }
    }

    /// Notes when each running scan was first seen, and forgets the ones that
    /// have stopped. Called after every state, since the state is what says
    /// which are running.
    fn note_scans(&mut self) {
        let now = std::time::Instant::now();

        for file in &self.state.measuring {
            self.seen_measuring.entry(file.clone()).or_insert(now);
        }
        self.seen_measuring
            .retain(|file, _| self.state.measuring.contains(file));
    }

    /// The files worth showing a spinner against.
    ///
    /// Not simply the ones being scanned: a scan that finishes in a tenth of a
    /// second would put a spinner on screen and take it off again, which reads
    /// as a glitch rather than as work. Nothing is shown until a scan has been
    /// running long enough to be worth mentioning.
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

    /// Whether anything is animating, and so whether the screen has to be
    /// redrawn without waiting for a keystroke.
    pub fn is_busy(&self) -> bool {
        !self.state.measuring.is_empty()
    }

    /// Tells the application how big each pane currently is.
    ///
    /// Called once per frame, before the keyboard is read. The properties pane's
    /// extent has to be *stored* rather than worked out on demand because it
    /// depends on the terminal's width and on where the text wraps -- and
    /// whether the down arrow can scroll further is a question `effect_of` has
    /// to answer without a renderer.
    pub fn set_viewport(
        &mut self,
        track_rows: usize,
        file_rows: usize,
        properties_rows: usize,
        properties_lines: usize,
    ) {
        // Kept, because one action needs a height and arrives between frames:
        // dragging a scrollbar says where the window should start, and clamping
        // that -- and pulling the cursor into it -- cannot be done without
        // knowing how tall the pane is. The properties pane already remembers
        // its own, in `Extent`.
        self.showing = (track_rows, file_rows);
        let properties_changed = self.properties.measured(properties_rows, properties_lines);
        if properties_changed && self.property_lines.iter().any(Option::is_some) {
            self.properties.follow();
        }
        self.follow_cursors(track_rows, file_rows);
    }

    /// Associates the right pane's rendered lines with the schema properties
    /// they edit. Wrapping is a rendering decision; accepting the renderer's map
    /// here keeps Enter aimed at the same line the cursor visibly occupies.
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

    /// Scrolls each list so its cursor is on screen, given how many rows each
    /// can currently show. Called once per frame, before drawing.
    pub fn follow_cursors(&mut self, track_rows: usize, file_rows: usize) {
        let rows = self.rows().len();
        self.tracks.follow(rows, track_rows);
        self.files.follow(self.state.files.len(), file_rows);
    }

    /// Replaces the mirrored state, keeping the cursor pointing at the same
    /// track where possible.
    ///
    /// Replaced rather than patched: every mutating call returns the new state,
    /// and patching locally would mean knowing rules the core owns.
    pub fn adopt(&mut self, state: State) {
        // Follow the id, not the index -- a reorder moves rows around, and an
        // index would leave the cursor on whatever slid into that slot.
        let was_on = self.current_track().map(|track| track.id.clone());

        // The same for the files pane, which did not have it. A file moves by
        // *band* position and carries whatever is appended to it, so one step can
        // cross two rows -- and the cursor stayed on the row number, which is now
        // some other file. Dragging then reordered that one instead: press on the
        // third file, move up, and the next motion event picks up a different
        // file entirely.
        let file_was_on = self
            .state
            .files
            .get(self.files.cursor())
            .map(|file| file.id.clone());

        self.state = state;
        // Beside the assignment, not somewhere downstream of it: these two are
        // one write, and the whole value of working the facts out once is lost
        // if a state can be adopted without them.
        self.facts = Facts::of(&self.state);
        self.note_scans();

        // Back to the *row* the track is on, not to its index in state.tracks.
        // Those differ the moment the arrangement adds a row or reorders one,
        // and setting a track index into a row cursor moved the highlight on
        // every refetch -- which is every toggle -- while the properties pane
        // went on describing whatever row the index really pointed at.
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

        // Both lists may have shrunk under their cursors, which is what this puts
        // right. Only that: where the window sits is settled once per frame, by
        // the caller that knows how tall the pane is, and an adopted state is no
        // reason to scroll -- every edit adopts one.
        self.tracks.clamp_into(self.rows().len());
        self.files.clamp_into(self.state.files.len());

        // A focused pane can empty out underneath us -- including Properties
        // when the current row becomes the synthetic tags caption. The same
        // invariant is repaired after wheel movement above.
        self.settle_focus();
    }

    /// The name prompt, while one is open.
    /// What the keyboard is doing. Renderers read the mode rather than a pair
    /// of options, so "both open at once" is not a state they can be handed.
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

    /// Opens it on the track under the cursor, with its current name to edit.
    ///
    /// Not an empty box: renaming is usually amending, and starting from blank
    /// makes the commonest edit -- a word changed -- into retyping the lot.
    fn begin_prompt(&mut self) {
        let Some(name) = self
            .current_track()
            .and_then(|track| track.stream())
            .map(|stream| stream.name().to_owned())
        else {
            return;
        };

        let caret = name.graphemes(true).count();
        let tracks = self.selected();

        self.mode = Mode::Entering(Prompt {
            what: Editing::Name,
            property: None,
            label: "name".to_owned(),
            was: name.clone(),
            value: name,
            caret,
            tracks,
        });
    }

    /// Opens it on the output path.
    ///
    /// The whole path, not the file name: moving the output is the same edit as
    /// renaming it, and a field that only renames makes you leave the program to
    /// do the other half.
    fn begin_destination(&mut self) {
        // Split as written, not as expanded: a destination stored as `~/out.mkv`
        // is shown that way, because rewriting somebody's path into its absolute
        // form the moment they look at it is an edit they did not make. `relist`
        // and the commit expand it; only the display keeps the tilde.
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
        let caret = format!("{directory}{name}").graphemes(true).count();
        let mut field = Saving {
            purpose: SavingPurpose::Destination,
            directory,
            name,
            caret,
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
        let caret = value.graphemes(true).count();
        let tracks = self.selected();

        self.mode = Mode::Entering(Prompt {
            what: Editing::Property,
            property: Some(property.key),
            label: property.label.to_lowercase(),
            was: value.clone(),
            value,
            caret,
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

    /// Answers the question, and reports what was agreed to.
    pub fn answer(&mut self, yes: bool) -> Option<Request> {
        let Mode::Confirming(confirm) = std::mem::take(&mut self.mode) else {
            return None;
        };

        yes.then_some(confirm.then)
    }

    /// A keystroke while a destructive question is on screen.
    ///
    /// Kept with the question rather than in the binary's event loop so a test
    /// can prove both what accepts the change and what must not.
    pub fn key_in_confirm(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.confirming()?;

        let action = CONFIRM_KEYS
            .iter()
            .find(|binding| binding.code == key && binding.modifiers == modifiers)?
            .action;

        match action {
            ConfirmAction::Yes => self.answer(true),
            ConfirmAction::No => self.answer(false),

            ConfirmAction::Step(right) => {
                if let Mode::Confirming(confirm) = &mut self.mode {
                    confirm.step(right);
                }
                None
            }

            // Only once an arrow has picked one. A question raised by Enter
            // must not be answerable by the Enter that raised it.
            ConfirmAction::Activate => match self.mode.confirming().and_then(Confirm::chosen) {
                Some(yes) => self.answer(yes),
                None => None,
            },
        }
    }

    pub fn cancel_prompt(&mut self) {
        self.mode = Mode::Browsing;
    }

    /// A keystroke while a free-text prompt is open.
    ///
    /// Printable text is the one open-ended input; every command is in
    /// `PROMPT_KEYS` rather than the binary-only handler that used to swallow
    /// anything it did not recognize.
    pub fn key_in_prompt(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        use crossterm::event::{KeyCode, KeyModifiers};

        self.mode.entering()?;

        if let Some(action) = PROMPT_KEYS
            .iter()
            .find(|binding| binding.code == key && binding.modifiers == modifiers)
            .map(|binding| binding.action)
        {
            match action {
                PromptAction::Cancel => self.cancel_prompt(),
                PromptAction::Commit => return self.commit_prompt(),
                PromptAction::Clear => {
                    if let Some(prompt) = self.prompt_mut() {
                        prompt.clear();
                    }
                }
                PromptAction::Backspace => {
                    if let Some(prompt) = self.prompt_mut() {
                        prompt.backspace();
                    }
                }
                PromptAction::Step(right) => {
                    if let Some(prompt) = self.prompt_mut() {
                        prompt.step(right);
                    }
                }
                PromptAction::Jump(end) => {
                    if let Some(prompt) = self.prompt_mut() {
                        prompt.jump(end);
                    }
                }
            }

            return None;
        }

        if let KeyCode::Char(character) = key
            && !modifiers.contains(KeyModifiers::CONTROL)
            && let Some(prompt) = self.prompt_mut()
        {
            prompt.insert(character);
        }

        None
    }

    /// Ends it and reports what to store, if anything changed.
    pub fn commit_prompt(&mut self) -> Option<Request> {
        let Mode::Entering(prompt) = std::mem::take(&mut self.mode) else {
            return None;
        };

        // Trimmed at the ends. A name with a leading or trailing space is a
        // typo every time -- it sorts oddly, it is invisible in the cell it came
        // from, and nothing downstream trims it. Runs *inside* the name are left
        // alone: "Director's commentary  2" is someone's spacing, not ours to
        // correct.
        let value = prompt.value.trim().to_owned();

        // Both read off the prompt rather than off the cursor: they are what it was
        // opened to ask, and the cursor may have moved since.
        if (value == prompt.was) || prompt.tracks.is_empty() {
            return None;
        }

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

    /// The language field, while one is open.
    pub fn typing(&self) -> Option<&Typing> {
        self.mode.choosing()
    }

    /// Whether a keystroke should be read as text rather than as a command.
    ///
    /// True only on the language cell. Everywhere else `i`, `t` and `p` are the
    /// keys they always were; there, they are letters -- which is the bargain a
    /// cell you can type into makes, and why the hint bar says so while the
    /// cursor is on one.
    pub fn cell_takes_text(&self) -> bool {
        self.focus == Focus::Tracks
            && self.cell.map(Cell::column) == Some(crate::layout::Column::Language)
            && self
                .current_track()
                .is_some_and(|track| crate::layout::Column::Language.is_editable_for(track))
    }

    /// Starts or continues the field. The caller has already asked the core what
    /// the candidate matches; an empty answer refuses the keystroke.
    pub fn type_into_cell(&mut self, query: String, matches: Vec<crate::model::Language>) -> bool {
        // Whatever was open closes: one mode, so a language field cannot be
        // open beside a prompt.
        //
        // A fresh field notes what it is about -- the tracks under the cursor and
        // the language they show now -- because that is the question being asked,
        // and it is asked here and answered later. Reading it again at the end
        // reads it after whatever happened in between.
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

    /// Walks the match list. `deeper` is away from the cell -- up the screen,
    /// since the list is drawn above what it is answering.
    pub fn step_match(&mut self, deeper: bool) -> bool {
        match &mut self.mode {
            Mode::Choosing(field) => {
                field.step(deeper);
                true
            }
            _ => false,
        }
    }

    /// Whether the highlighted match is the one next to the cell.
    fn at_the_nearest_match(&self) -> bool {
        self.typing().is_none_or(|field| field.at() == 0)
    }

    /// What down does while the language list is open.
    ///
    /// The list is drawn above the cell with the best match against it, so down
    /// comes back towards the cell -- and steps out of it at the bottom, because
    /// the entry beside the cell is the last thing there is to step to and the
    /// next thing down is the next track's language.
    ///
    /// Leaving stores what was chosen, which is what makes "down, fi, down, ja" a
    /// sentence rather than four keystrokes and two confirmations.
    ///
    /// Here rather than in the key handler so that it can be tested: the handler
    /// is in the binary because opening the field needs the core, and everything
    /// that does not need the core should not be in there with it.
    pub fn down_in_matches(&mut self) -> Option<Request> {
        if !self.at_the_nearest_match() {
            self.step_match(false);
            return None;
        }

        let stored = self.commit_typing();
        self.act(Action::MoveCursor(Direction::Down));

        stored
    }

    /// Carries out an intent as far as it can be carried out here.
    ///
    /// Everything except asking the core what still matches, which is why the
    /// `Ask` arms hand a query back rather than doing it: this is a pure function
    /// of the state, and the list of languages is not in the state.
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

                // Emptied: the field closes rather than sitting there matching
                // everything, so the next keystroke is a command again.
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

            // Nothing is stored, and that is the whole of the defect these two
            // types exist to make unsayable: this key was never about the cell, so
            // the field goes and the key gets on with its own job.
            Intent::Unrelated => {
                self.stop_typing();
                Next::PassedOn(None)
            }
        }
    }

    /// Abandons the field, changing nothing.
    ///
    /// Only a field: it is called on keys that were never about the cell, and one
    /// of those arriving while a question is on screen must not answer it by
    /// dismissing it.
    pub fn stop_typing(&mut self) {
        if matches!(self.mode, Mode::Choosing(_)) {
            self.mode = Mode::Browsing;
        }
    }

    /// Ends the field and reports what to store, if anything.
    ///
    /// Nothing when the value is what the track already had: an edit that
    /// changes nothing is not one, and the core would drop the undo step anyway.
    pub fn commit_typing(&mut self) -> Option<Request> {
        let Mode::Choosing(field) = std::mem::take(&mut self.mode) else {
            return None;
        };
        let tag = field.chosen()?.tag.clone();

        // Both read off the field rather than off the cursor: they are what the
        // question was about, and the cursor may have moved since it was asked.
        if (field.was == tag) || field.tracks.is_empty() {
            return None;
        }

        Some(Request::SetTrack {
            tracks: field.tracks,
            property: "language".to_owned(),
            value: serde_json::Value::String(tag),
        })
    }

    /// Ends whichever surface is open once the cursor has left the rows it is
    /// about, storing what it holds on the way out.
    ///
    /// The keyboard cannot reach that state: every key in the language cell goes
    /// through `Intent::of`, and the ones that walk out are `Leave`, which stores
    /// first. The pointer never goes near any of it -- a click is an `Action`
    /// dispatched straight to the table -- so a surface sat open over a row it was
    /// not about, and there was no key left to close it if the cursor had landed
    /// somewhere its cell cannot exist.
    ///
    /// Asked once a turn after the actions have run, so it answers for every way
    /// the cursor can move rather than for the ones somebody thought of: a click, a
    /// drag, a wheel, a hint button, an arrangement changing underneath. Storing
    /// rather than discarding, because leaving is what stores the choice and which
    /// device did the leaving is not a difference the user made.
    ///
    /// Driven by `Mode::anchor`, so a surface added later is covered by having
    /// answered what it is about -- rather than by somebody remembering this.
    pub fn settle_the_surface(&mut self) -> Option<Request> {
        let Anchor::Rows(anchored) = self.mode.anchor() else {
            return None;
        };

        // Nothing has moved. Checked as a comparison and not as a "has the cursor
        // moved" flag, because walking a list of matches must not end the surface
        // that is walking it.
        let moved = self.selected() != anchored;

        // A language field also goes when its *cell* does: `cell_takes_text` gates
        // the whole handler, so a cursor on a cell where no language can go leaves
        // the list with no key able to reach it.
        let stranded = matches!(self.mode, Mode::Choosing(_)) && !self.cell_takes_text();

        if !moved && !stranded {
            return None;
        }

        match &self.mode {
            Mode::Choosing(_) => self.commit_typing(),
            Mode::Entering(_) => self.commit_prompt(),

            // Both cover the panes, so a click cannot reach the table underneath
            // and the cursor cannot move while they are open. Named rather than
            // swept up, so that a box which stops covering the panes has to come
            // back here and say what it wants.
            Mode::Encoding(_) | Mode::Opening(_) | Mode::Saving(_) => None,

            // Neither has rows, so `anchor` answered `Configuration` and the
            // `let else` above already returned.
            Mode::Browsing | Mode::Confirming(_) => None,
        }
    }

    /// What the sidecar answered, once, at startup.
    ///
    /// Reported verbatim. A "copy -- no re-encoding" choice used to be put in
    /// front of the list, and it was a non-choice: this box is opened *to*
    /// re-encode something, and "do not" is what `esc` already means. It cost a
    /// row at the top of every list and, being first, it was where the cursor
    /// started -- so every use of the box began with a keystroke to get off it.
    pub fn learn_encoders(&mut self, encoders: Encoders) {
        self.encoders = encoders;
    }

    /// The re-encode box, while one is open.
    pub fn encoding(&self) -> Option<&Encode> {
        self.mode.encoding()
    }

    /// Opens the path field, for whichever act was asked for.
    fn begin_opening(&mut self, what: Opens) {
        // The command-line opening or the last time this dialog was used names
        // where to start. A close does not: removing a file is not browsing to a
        // new place. With neither, the browser owns an explicit current-directory
        // path so its parent row works like every other parent row.
        let query = self
            .opened_in
            .clone()
            .unwrap_or_else(crate::paths::current_directory);

        let mut field = Opening {
            query,
            matches: Vec::new(),
            at: 0,
            row_chosen: false,
            what,
            media: self.media.clone(),
            marked: Vec::new(),
        };
        field.relist();

        self.mode = Mode::Opening(field);
    }

    /// The path field, while one is open.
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
            caret: name.graphemes(true).count(),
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

        // Availability is part of the match, not a filter after it: `ctrl+u` is
        // two bindings -- up a directory out here, clear the name inside the
        // sub-box that has no directories to walk -- and picking the first by key
        // alone would find the wrong one and then discard it.
        let Some(action) = SAVING_KEYS
            .iter()
            .find(|binding| {
                binding.code == key
                    && binding.modifiers == modifiers
                    && binding.action.available(field)
            })
            .map(|binding| binding.action)
        else {
            // Printable characters, once the table has had the first say. A
            // control chord that named nothing above is not one of them.
            if let KeyCode::Char(character) = key
                && !modifiers.contains(KeyModifiers::CONTROL)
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

    /// Opens the new-directory sub-box, saying why when it will not open.
    ///
    /// A refusal used to be a discarded `bool`: pressing F7 in a directory that
    /// cannot be read did nothing at all, which reads as a broken key rather
    /// than as an answer.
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
        // Never the empty string. A destination typed as a bare name leaves the
        // directory half empty -- the listing reads that as the working
        // directory, but `opened_in` is consumed with `unwrap_or_else`, which
        // does not fire for a `Some("")`. The next Open and Save then started
        // with a blank path field, which is the one thing owning an explicit
        // current directory was for.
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
            SavingTarget::CancelDirectory => {
                if let Mode::Saving(field) = &mut self.mode {
                    field.creating = None;
                    field.spot = Spot::Field;
                }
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
                field.caret = field.value().graphemes(true).count();
                field.spot = Spot::Field;
                self.commit_saving()
            }
        }
    }

    fn commit_saving(&mut self) -> Option<Request> {
        let field = self.mode.saving()?;

        // Refusing silently leaves a box that looks broken. It says why and
        // stays open, because the thing to correct is in it.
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

        // The listing directory, so that a bare name commits into the directory
        // whose contents are on screen rather than into wherever the program was
        // started. Those were the same path until the field learned to hold a
        // whole path, and are not once the directory half can be emptied.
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

        // Both kinds ask before writing over something. The destination did not:
        // choosing a file from the list -- which is a list of things worth
        // replacing -- pointed the mux at it with nothing said, and the warning
        // then came from mkvmerge at the end of a long job or not at all.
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
        let name = creating.value.trim().to_owned();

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
                // Written out from the listing directory rather than appended to
                // `directory`, which is empty whenever the field holds a bare
                // name -- and appending to that produced a relative path the
                // listing above it had never been showing.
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

    /// Every key the path field takes, in one place -- the same arrangement the
    /// re-encode box uses, and for the reason that one found out: keys handled
    /// in the event loop are keys no test can press.
    pub fn key_in_opening(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        use crossterm::event::{KeyCode, KeyModifiers};

        self.mode.opening()?;
        self.message = None;

        let Some(action) = OPENING_KEYS
            .iter()
            .find(|binding| binding.code == key && binding.modifiers == modifiers)
            .map(|binding| binding.action)
        else {
            // Printable characters, once the table has had the first say --
            // which is what keeps `space` a mark rather than a space.
            //
            // Modifiers reach the field now. They did not, and the field takes
            // every letter as text, so `ctrl+u` typed a `u` into the path: a
            // keystroke doing the one thing it certainly did not mean. A control
            // combination this field has no meaning for does nothing instead.
            if let KeyCode::Char(character) = key
                && !modifiers.contains(KeyModifiers::CONTROL)
                && let Mode::Opening(field) = &mut self.mode
            {
                field.accept(character);
            }
            return None;
        };

        match action {
            OpeningAction::Commit => return self.commit_opening(),
            OpeningAction::Step(down) => {
                self.step_opening(down);
            }
            OpeningAction::Mark => {
                self.mark_in_opening();
            }
            // Completes rather than commits: taking the entry under the cursor
            // fills the field with it, and a directory gains its slash so the
            // next listing is its contents. Enter would have opened it.
            OpeningAction::Complete => {
                self.take_completion();
            }
            // Up one directory: drop the last component of what is typed,
            // whatever it is. A partial name goes first and then the
            // directories, so holding it walks up rather than stalling on the
            // half-typed thing at the end.
            OpeningAction::Upwards => {
                self.upwards_in_opening();
            }
            // Clears the marks first, and closes when there are none. Two stages
            // rather than a key of its own: esc already means "undo the state I
            // am in", marking is a state, and a box that shut on the first press
            // after eight marks would be a box you stop marking in.
            OpeningAction::Leave => {
                if self.unmark_all_in_opening() {
                    return None;
                }

                self.remember_opening();
                self.mode = Mode::Browsing;
            }
            OpeningAction::Backspace => {
                let Mode::Opening(field) = &mut self.mode else {
                    return None;
                };
                field.backspace();
            }
        }

        None
    }

    /// Marks or unmarks the entry under the cursor, and steps past it.
    ///
    /// Stepping is what makes marking a run of files one press each. A directory
    /// cannot be marked -- it is walked into, and "add this directory" is not
    /// something the core would take -- so space on one steps without marking,
    /// which is still the useful half.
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

    /// Drops every mark, and says whether there were any.
    fn unmark_all_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };

        !std::mem::take(&mut field.marked).is_empty()
    }

    /// Keeps the directory the field is pointing at, for the next time it opens.
    ///
    /// The directory rather than the whole query: what follows the last separator
    /// is a name or a fragment of one, and starting the next open inside a
    /// half-typed name would list nothing at all.
    fn remember_opening(&mut self) {
        let Some(field) = self.mode.opening() else {
            return;
        };

        self.opened_in = field
            .query()
            .rfind('/')
            .map(|cut| field.query()[..=cut].to_owned());
    }

    /// Drops the last component of the typed path, and lists what that leaves.
    ///
    /// `/media/films/Show.2024/` becomes `/media/films/`, and `/media/films/Sho`
    /// becomes `/media/films/` as well -- a half-typed name is a component like any
    /// other, so the first press finishes the thought and the next one goes up.
    /// The root has nothing above it and says so by not moving.
    fn upwards_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };

        let trimmed = field.query.trim_end_matches('/');
        let left = std::path::Path::new(trimmed)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(cut) = trimmed.rfind('/') else {
            // No separator left: whatever was typed was one bare component, so
            // there is nothing above it that this field can name.
            return false;
        };

        let above = field.query[..=cut].to_owned();
        if above == field.query {
            return false;
        }

        field.query = above;
        field.relist();
        if let Some(left) = left {
            field.select_directory(&left);
        }

        true
    }

    /// Activates the visible `../` row. Unlike ctrl+u, this is about the
    /// directory being listed rather than removing a partly typed component.
    fn parent_in_opening(&mut self) -> bool {
        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };
        let Some((parent, left)) = crate::paths::parent_directory(&field.query) else {
            return false;
        };

        field.query = parent;
        field.relist();
        field.select_directory(&left);
        true
    }

    /// Puts the box's cursor on the entry that was clicked.
    ///
    /// Selecting, not opening: enter is what opens, and the footer says so. A
    /// single click that took a `.mtxcfg` -- which replaces the configuration --
    /// would be a stray press away from discarding the session, and there is no
    /// double click to distinguish with: terminal mouse reporting has no such
    /// event, only two presses and a clock.
    ///
    /// Clamped rather than trusted. The caller works the entry out from the
    /// box's geometry, and the two could disagree by a row while the list is
    /// being retyped underneath.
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

    fn take_completion(&mut self) -> bool {
        let upwards = self
            .mode
            .opening()
            .is_some_and(|field| field.target() == OpeningTarget::Parent);
        if upwards {
            return self.parent_in_opening();
        }

        let Mode::Opening(field) = &mut self.mode else {
            return false;
        };
        let Some(entry) = field.chosen().cloned() else {
            return false;
        };

        field.query = crate::paths::taken(&field.query, &entry);
        field.relist();
        true
    }

    /// Ends the field and reports what to do with what was chosen.
    ///
    /// A directory is descended into rather than opened, because there is
    /// nothing to open: this is the one key that has to mean two things, and
    /// which it means is decided by what is under the cursor rather than by a
    /// second key.
    fn commit_opening(&mut self) -> Option<Request> {
        let target = self.mode.opening()?.target();
        let upwards = target == OpeningTarget::Parent;
        if upwards {
            self.parent_in_opening();
            return None;
        }

        if target == OpeningTarget::Directory {
            self.take_completion();
            return None;
        }

        self.remember_opening();

        let Mode::Opening(field) = std::mem::take(&mut self.mode) else {
            return None;
        };

        let path = match field.chosen() {
            Some(entry) => crate::paths::taken(&field.query, entry),
            None => crate::paths::expand(&field.query),
        };

        if path.is_empty() {
            return None;
        }

        // A saved configuration replaces what is open rather than joining it,
        // and the undo stack cannot take that back: its records name objects
        // that stop existing. So it is asked about, and appending a
        // configuration is not a thing that could be meant.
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

        // The marks when there are any, and what is under the cursor otherwise.
        // One rule rather than a combination: marking eight files and pressing
        // enter on a ninth should not quietly add nine, and a mark is a deliberate
        // act where the cursor is only where you happen to be.
        //
        // The act is not asked about. mkvtoolnix's dialog asks whether several
        // files are added or appended; here the question was answered before the
        // box opened -- `o` adds beside, `a` appends onto the file the cursor was
        // on -- and the box says which in its own title. Both methods take a list,
        // so several paths is the same request with more of them.
        let paths = match field.marked.is_empty() {
            true => vec![path],
            false => field.marked.clone(),
        };

        Some(match field.what {
            Opens::Beside => Request::AddFiles { paths },
            Opens::After(target) => Request::AppendFiles { paths, target },
        })
    }

    /// The track to move, when another ordered track exists in that direction.
    ///
    /// The rendered table contains chapters, attachments, tags and (in the
    /// stacked treatment) a synthetic tags caption. None has a position in the
    /// track order. Counting table rows therefore made the last stream claim it
    /// could move down into the tags section, and the core quite correctly did
    /// nothing. Availability, the key and drag feedback all use this one answer.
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

    /// The file to move, when a step in that direction would only reorder it.
    ///
    /// The band rule, and it is a *product* decision rather than something the core
    /// refuses: `moveFilesUpOrDown` will happily carry an appended file off the end
    /// of its parent's list and re-parent it onto the neighbouring file. That is a
    /// change of relationship, and a reorder should not make one by accident -- so
    /// the step past the edge is not offered. When that gesture is wanted it should
    /// be its own gesture, a drop onto a parent rather than one step too many.
    ///
    /// Siblings are found by parent id rather than by adjacency in the list. The
    /// order does group them, and reading it that way would be an inference where
    /// the core is offering a fact.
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

    /// Which position in the dragged file's band a screen row stands for.
    ///
    /// A file moves within its own band -- top-level files among top-level files
    /// -- and it carries whatever is appended to it, so one step can cross two
    /// rows or five. Counting a drag in rows therefore overshoots: the file lands
    /// past the pointer, and a hand resting between two rows sends it back and
    /// forth over the gap. Counted in band positions, the arithmetic is in the
    /// same units as the movement and a drag settles where it is pointing.
    ///
    /// A row that is not in the band -- an appended file belonging to one of its
    /// members -- counts as its parent, which is the position it sits under.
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

    /// The file the cursor is on, when it is on one.
    ///
    /// The files pane only. A track row belongs to a file too, but "append onto
    /// the file this track came from" is an inference, and an operation that
    /// concatenates one file onto another should not be reached by inference.
    pub fn file_under_cursor(&self) -> Option<&crate::model::File> {
        match self.focus == Focus::Files {
            true => self.state.files.get(self.files.cursor()),
            false => None,
        }
    }

    /// Whether the track under the cursor is one this can act on.
    ///
    /// The encoder operates on one audio stream and the core installs it in
    /// place of one standalone track. Appended audio would need all its parts
    /// encoded together.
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

    /// Takes the pending job, whatever became of it. Taken rather than read, so
    /// a finish cannot be handled twice and a failure cannot leave one behind
    /// for the next encode to trip over.
    pub fn took_encode(&mut self) -> Option<Pending> {
        self.pending_encode.take()
    }

    /// Records that one track was made from another, and puts the cursor on the
    /// new one -- it is what just happened, and it is what you check.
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

    /// The track this one was encoded from, if it was.
    pub fn made_from(&self, track: &str) -> Option<&str> {
        self.encoded_from.get(track).map(String::as_str)
    }

    /// Why the encoder cannot be used, if it cannot.
    pub fn no_encoder(&self) -> Option<String> {
        self.encoders.why()
    }

    /// Opens the box on the track under the cursor, with what the source is.
    ///
    /// The facts arrive from the sidecar rather than being guessed, which is
    /// why opening the box is a request and not a local action: how many
    /// channels a track has decides what a sensible bitrate is, and nothing on
    /// this side knows it.
    pub fn open_encode(&mut self, source: Source) {
        let Some(track) = self.encodable() else {
            return;
        };

        // Named the way the table names it, because that is what the eye just
        // read: the language, then the codec it is now.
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

    /// Moves inside the box. `None` when no box is open, so the caller can let
    /// the key mean what it usually means.
    pub fn step_encode(&mut self, down: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step(down);
                true
            }
            _ => false,
        }
    }

    /// Every key the re-encode box takes, in one place.
    ///
    /// Here rather than in the event loop, for the reason the loop found out:
    /// `act` clears the message on every keypress and the box did not go
    /// through `act`, so an error from a refused encode sat on the status row
    /// through the next attempt -- and the message row outranks the progress
    /// row, so it also hid the bar for the encode that then ran. Two symptoms,
    /// one missing line, in code no test could reach because it lived in
    /// `main`.
    ///
    /// One entry, one clear, and a box that can be driven from a test.
    /// What a key does inside the re-encode box.
    ///
    /// Its own enum rather than `Action`, because none of these mean anything
    /// outside the box and the main keymap must not have to know about them.
    /// A table rather than a `match`, for the reason `keys.rs` opens with: a
    /// binding that exists only inside a `match` cannot be listed, dimmed or
    /// changed -- and this box drew its footer from a hard-coded string kept in
    /// step with those arms by hand.
    pub fn key_in_encode(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.encoding()?;

        // Matched on the whole keystroke, modifiers included, so `ctrl+a` is not
        // the letter `a`. The same defect the path field had when `ctrl+u` typed
        // a `u`: taking the code alone throws away the half of the keystroke
        // that says it was not the letter.
        let action = ENCODE_KEYS
            .iter()
            .find(|binding| binding.code == key && binding.modifiers == modifiers)?
            .action;

        self.message = None;

        match action {
            EncodeAction::Move(down) => {
                self.step_encode(down);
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

    /// Moves along the bitrate ladder, when the cursor is on it.
    pub fn rate_encode(&mut self, right: bool) -> bool {
        match &mut self.mode {
            Mode::Encoding(setup) => {
                setup.step_rate(right);
                true
            }
            _ => false,
        }
    }

    /// Shows or hides the encoders the sidecar left off its shortlist.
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

    /// Closes the box and reports the job.
    pub fn commit_encode(&mut self) -> Option<Request> {
        let Mode::Encoding(setup) = std::mem::take(&mut self.mode) else {
            return None;
        };
        let codec = setup.choices().get(setup.at)?.name.clone();
        let takes = setup.takes_bitrate();
        let bitrate = takes.then(|| format!("{}k", setup.bitrate()));

        Some(Request::Encode {
            track: setup.track,
            // Only where it means something. A bitrate on a copied stream or a
            // lossless encoder is one ffmpeg ignores and a reader does not.
            bitrate,
            codec,
        })
    }

    /// One property, on whatever the edit applies to.
    fn set_here(&self, property: &str, value: serde_json::Value) -> Request {
        Request::SetTrack {
            tracks: self.selected(),
            property: property.to_owned(),
            value,
        }
    }

    /// The ids an edit applies to. One track for now; multi-select is not built.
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
        /// Save's own two, which Open has no equivalent of.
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
            query: "/synthetic/".to_owned(),
            matches,
            at: 0,
            row_chosen: false,
            what: Opens::Beside,
            media: std::collections::HashSet::new(),
            marked: Vec::new(),
        }
    }

    fn pure_saving(matches: Vec<crate::paths::Entry>) -> Saving {
        let mut field = Saving {
            purpose: SavingPurpose::Configuration,
            directory: "/synthetic/".to_owned(),
            name: "job.mtxcfg".to_owned(),
            caret: "job.mtxcfg".graphemes(true).count(),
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
                    // Open has neither; its arrows are one axis and it has no
                    // buttons to move between.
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

                // Every zone the selection can be in is one the box draws: a row
                // within the listing, or a button within the set beside it.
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
                    SavingTarget::NewDirectory
                    | SavingTarget::CreateDirectory
                    | SavingTarget::CancelDirectory => {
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
    fn space_marks_several_files_and_enter_takes_all_of_them() {
        // The Qt GUI asks whether several files are added or appended. Here the
        // question was answered by the key that opened the box, so marking only
        // multiplies the paths -- and both methods take a list already.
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

        // Order is the order they were marked in, because appending is ordered --
        // part two before part three is the whole point of appending.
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
        // Marks are paths, not positions in the listing -- which is what makes them
        // survive another keystroke, and what lets files from two directories go in
        // together. A position would mean nothing after the next character.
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

        // And esc clears the marks before it closes the box: shutting on the first
        // press after eight marks is a box you stop marking in.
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

        // A half-typed name is a component like any other, so the first press
        // finishes the thought rather than doing nothing visible.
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

        // The root has nothing above it, and says so by not moving rather than by
        // emptying the field -- an empty field lists the working directory, which
        // is somewhere else entirely.
        control(&mut app, 'u');
        assert_eq!(
            app.opening().expect("the field").query(),
            "/",
            "it went above the root"
        );

        // ctrl+w is the same thing, because a path component is a word and that is
        // what every shell binds it to.
        typed(&mut app, "etc/passwd");
        control(&mut app, 'w');
        assert_eq!(app.opening().expect("the field").query(), "/etc/");
    }

    #[test]
    fn a_control_combination_is_not_a_letter() {
        // The field takes every letter as text, and modifiers were not reaching it
        // at all -- so ctrl+u typed a `u` into the path: a keystroke doing the one
        // thing it certainly did not mean.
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
        // One launch, two presses of `o`. Without this the field goes back to the
        // directory of the last file added, which is where you were before you
        // went looking -- so browsing away and coming back means walking there
        // again.
        let directory = scratch("remembered");
        std::fs::write(directory.join("A.mkv"), []).expect("a fixture file");

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Open);
        typed(&mut app, &format!("{}/", directory.display()));

        // Cancelled, not committed: changing your mind is still where you were
        // looking.
        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.opening().is_none(), "esc should close it");

        app.act(Action::Open);
        assert_eq!(
            app.opening().expect("the field").query(),
            format!("{}/", directory.display()),
            "the second open forgot where the first one was"
        );

        // And a name typed after the directory is not carried over -- the next
        // open lists the directory, not the inside of a half-typed file.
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
        // The field opens prefilled from the command-line opening, so without
        // this an absolute path cannot be typed at all: `/var/x` after
        // `/media/incoming/` becomes `/media/incoming//var/x`. The tests found
        // it before anyone had to.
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

        // And the same for home, which is the other way a path is written from
        // its start.
        app.act(Action::Open);
        typed(&mut app, "~");
        assert_eq!(app.opening().expect("the field").query(), "~");
    }

    #[test]
    fn appending_is_offered_only_where_there_is_something_to_append_to() {
        // The whole of how the two acts are told apart, and the reason it is
        // not a rule anyone has to be taught. Adding puts a file beside the
        // others; appending concatenates it onto one, so it needs a target --
        // and a key that is dark wherever a target does not exist cannot be
        // aimed at nothing.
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

        // Save does not depend on where the list happens to start: the first,
        // explicit row is the act and Enter on it saves in the shown directory.
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::SaveConfig {
                path: at.join("movie.mtxcfg").to_string_lossy().into_owned(),
            }),
            "save here did not save in the current directory"
        );

        // The browser starts at `..`; the directory follows it. Every control
        // has the same interaction: arrows select and Enter activates. The field
        // is the first stop, so the listing begins one row down from it.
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

        // An existing configuration is an action too: activating it names the
        // target and follows the same replacement confirmation as typing it.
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
        // One key that has to mean two things, decided by what is under the
        // cursor rather than by a second key. Opening a directory is not a
        // thing that could be meant.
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

            // Either advertised activation on the visible parent row goes up
            // rather than leaving a literal `/../` in the field, then leaves
            // the directory we came from selected.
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
        // `merge.open` discards the configuration *and* the undo stack -- those
        // records name objects that stop existing when it is rebuilt -- so it
        // is the one open that cannot be taken back.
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

        // Closing a different file must not replace the initial command-line
        // directory with the directory of the file under the cursor.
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

        // Every other row. Video, subtitles, chapters, tags: the sidecar reports
        // ffmpeg's *audio* encoders and builds `-c:a` arguments, so a box opened
        // on a video track would offer it codecs it cannot use.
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
        // The two ways `e` can decline look identical from the outside, and they
        // are not the same problem. "This row is not audio" is a fact about the
        // track; "there is no encoder" is a fact about the machine, and silence
        // reads as the first when it is the second -- which is exactly how a
        // sidecar path pointing at a file nothing builds came to look like a key
        // that would not work on DTS-HD.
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
        // The fault this type exists for. Every one of these used to be an empty
        // Vec, so "we never built the sidecar" and "you have no ffmpeg" were the
        // same fact -- and the first went unnoticed for exactly that reason.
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

        // Onto the lossless one, which has every bit it started with and so no
        // rate to choose. The row stays on screen, greyed, and the keys that set
        // a rate go quiet.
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
        // The reported fault, and the worst kind: it did what it was told. One
        // default of 128k for every source meant 128k spread over 5.1 -- a
        // third of what six channels need -- and the field was free text, so
        // nothing anywhere could say the number was bad.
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

        // Nothing above what the source already is: re-encoding lossy audio
        // upward spends space to keep the artefacts it came with.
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
        // ffmpeg ignores `-b:a` for FLAC, so the field was a control that did
        // nothing -- and the tell was that nobody had asked what the field
        // meant, only whether there was a codec.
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
        // No travelling first: the rate belongs to whichever codec is chosen,
        // and the keys that set it are live the moment one is.
        assert!(app.encoding().expect("the box").takes_bitrate());
        // The default is already the top rung here: 64k a channel is 384k, and
        // a 448k source leaves no room above it. That is the cap doing its job,
        // so the movement to check is downwards.
        let was = app.encoding().unwrap().bitrate();

        // Sideways, because the ladder is drawn sideways. Up and down move the
        // cursor out of the row entirely.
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
        // The whole job of this box, and the thing it could not do. The bitrate
        // used to be reached by pressing down past the last codec -- and in a
        // list where the cursor *is* the answer, that walks the answer to the
        // bottom. Asking for libopus and stepping the rate started libmp3lame.
        //
        // Written against what someone wants rather than against the mechanics:
        // the tests that let this through checked that down reached the row, and
        // committed without ever asking which codec came back.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());

        // libopus leads the shortlist, and it is lossy, so it has a rate.
        let wanted = app
            .encoding()
            .and_then(|setup| setup.choices().get(setup.at()).and_then(|c| c.name.clone()))
            .expect("a named encoder");
        assert_eq!(wanted, "libopus", "the fixture's first encoder");

        // And down a rung, with no journey in between: left and right set the
        // rate of whatever the list is on.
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
        // The box was handed `key.code` and nothing else, so the half of the
        // keystroke saying "ctrl was held" never arrived: ctrl+a widened the
        // encoder list, exactly as ctrl+u once typed a `u` into the path field.
        // Found by auditing for the shape rather than by hitting it.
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
        // `e` reads the cursor in the track table, so left ungated it stayed lit in
        // the files pane and would have run ffmpeg on whichever track the table
        // happened to be on -- the same defect `x` and `ctrl+x` were gated for, and
        // the tell that the three are a group.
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

        // But stopping one is about the *job*, not about a row, so it works from
        // wherever you are -- and the gate above sits before the arm that answers
        // for it, which is what made this worth a test. "I cannot stop it" is the
        // same class of thing as "I cannot get out".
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
        // The bug: `act` clears the message on every key, and the box did not
        // go through `act`. So an error from a refused encode stayed on the
        // status row -- and because the message row outranks the progress row,
        // it also hid the bar for the encode that ran next. One missing line,
        // two symptoms, and no test could reach it while the box's keys lived
        // in `main`.
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = at_audio(ffmpeg());
        app.open_encode(five_one());
        app.message = Some("the encoder refused: no such codec".to_owned());

        app.key_in_encode(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.message, None, "the stale error survived a keystroke");
    }

    #[test]
    fn a_progress_report_is_what_makes_the_decision() {
        // The wiring, which nothing checked: `Pace::observe` was correct and
        // `Encoding::at` did not call it, so the estimate would never have
        // appeared at all. Deleting the call left every test passing.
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
        // The estimate needs to know when the *run* started, not when the last
        // message arrived. Restarting the clock on every progress report would
        // make every estimate the same wrong number: the time between two
        // reports, divided by the whole remainder.
        let started = Encoding::Idle.at(Some(5));
        let later = started.at(Some(50));

        let (Encoding::Running { pace: first, .. }, Encoding::Running { pace: second, .. }) =
            (started, later)
        else {
            panic!("both should be running");
        };

        assert_eq!(first, second, "the clock restarted mid-run");

        // And a finished run that starts again gets a new one, or the second
        // encode would be estimated from the first one's start.
        let (Encoding::Running { pace: fresh, .. }, _) = (Encoding::Idle.at(Some(5)), ()) else {
            panic!("should be running");
        };
        assert_ne!(fresh.elapsed_ms(), u128::MAX, "a new run has its own clock");
    }

    #[test]
    fn a_running_encode_with_no_percentage_is_still_running() {
        // `Option<u8>` could not say "running, and nobody knows how far", so an
        // encode whose duration ffmpeg had not reported rendered as one that
        // was not happening: no bar at all, on a working process.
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
        // It used to advance from the codec and start only from the bitrate,
        // because the rate was otherwise reachable only by knowing to press tab.
        // With one cursor the rate is a row on screen from the moment the box
        // opens, with its value shown, so there is no second question to walk
        // anyone to -- and "advance to the next thing" is what down already
        // means. Two keys for one job is how enter came to have two meanings.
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
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::model::TrackIndex;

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

        let mut app = App::new(serde_json::from_str(&json).expect("the fixture should parse"));
        // The plain arrangement, because these are tests about moving around a
        // list rather than about how tags are arranged. The properties cover all
        // three treatments explicitly.
        app.tags = crate::layout::TagsTreatment::Rows;
        app
    }

    #[test]
    fn a_viewport_cannot_be_put_into_a_state_the_screen_could_not_draw() {
        // What the properties used to assert, now asserted of the type that
        // holds it -- and there is no other way in: cursor and offset are
        // private, and every method that moves either ends by settling both.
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

        // Scrolled deep, then given a taller window: no blank rows below while
        // there is content above.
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
        // Reported as the scrollbar jiggling: it moved on keypresses where
        // nothing on screen should have. Every cursor move threw the window away
        // -- the action layer, which does not know how tall the pane is, passed a
        // stand-in height that `follow` read as "the whole list fits", so the
        // offset came out zero -- and the next frame rebuilt the smallest window
        // containing the cursor. Going *up* that pins the cursor to the bottom
        // row, so the list slid down one row per press with the highlight
        // standing still.
        const ROWS: usize = 6;
        let mut app = app_with(1, &["audio"; 40]);

        // One frame, as the loop draws it: the height arrives, then the window
        // settles, then the screen is drawn from what it settled on.
        let frame = |app: &mut App| {
            app.set_viewport(ROWS, 3, 10, 10);
            (app.tracks.cursor(), app.tracks.offset())
        };

        // Down to the fold and one past it. Nothing scrolls until the cursor
        // reaches the last visible row, and then it scrolls by one.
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

        // Deeper in, and then back up. The window holds while the cursor crosses
        // it -- this is the assertion the bug failed.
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
        // Every edit adopts a state, so a window that re-derived itself on adopt
        // moved the list under the hand of whoever was editing.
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
        // The list is drawn above the cell, so up goes into it and down comes
        // back. At the bottom -- the match against the cell -- there is nothing
        // nearer to step to, so down leaves for the next track's language, storing
        // what was chosen on the way out.
        //
        // Up used to do nothing at all: it walked *back* through a list that opens
        // on its first entry.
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

        // And once more: out of the cell, onto the next track, with the choice
        // stored on the way.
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
        // Selecting, not opening. Enter is what opens -- the footer says so -- and
        // a single click that took a `.mtxcfg` would be one stray press from
        // discarding the session. There is no double click to tell them apart
        // with: terminal mouse reporting has no such event, only two presses and a
        // clock.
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

        // Clamped rather than trusted: the geometry works the entry out, and the
        // list can be relisted underneath it by the next keystroke.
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
        // The window leads, which is the opposite of everywhere else: the cursor
        // normally moves and the window catches up. Both directions have to keep
        // the same invariant -- the cursor is on screen -- or the next keystroke
        // teleports the list back to wherever the cursor was left.
        let mut app = app_with(1, &["video", "audio", "subtitles", "buttons", "chapters"]);
        app.tags = crate::layout::TagsTreatment::Rows;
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

        // Dragged back to where the cursor already is: it stays put, because it
        // is still on screen. A cursor that follows the window everywhere is a
        // cursor you lose your place with.
        let resting = app.tracks.cursor();
        app.act(Action::ScrollTo(Pane::Tracks, resting.saturating_sub(1)));
        assert_eq!(
            app.tracks.cursor(),
            resting,
            "the cursor moved when it did not have to"
        );

        // Past the end: the list stops with its last row at the bottom rather
        // than scrolling into blank space.
        app.act(Action::ScrollTo(Pane::Tracks, 99));
        assert_eq!(
            app.tracks.offset(),
            app.rows().len() - 2,
            "it scrolled past the end"
        );

        // And a drag that would change nothing is refused, so a gesture that
        // moves the pointer inside one cell does not report a scroll of zero.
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
        // The point of the sticky header: the control stays put. Toggling every
        // tags row from it must not move the cursor to the row it stands for --
        // that row is off the top, so the list would scroll up to show a control
        // already on screen, and the tick would leave from under the pointer.
        let mut app = tagged_app(crate::layout::TagsTreatment::Stacked);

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

        // A wider terminal wraps less, so the same text needs fewer lines and
        // the old scroll no longer exists.
        extent.scroll_to(6);
        extent.measured(4, 5);
        assert_eq!(extent.scroll(), 1, "re-clamped by what it now measures");

        // Nothing to scroll at all.
        extent.measured(10, 3);
        assert_eq!((extent.scroll(), extent.limit()), (0, 0));
    }

    #[test]
    fn pressing_u_and_shift_u_reaches_undo_and_redo() {
        // End to end through the keymap, because the test that existed asserted
        // only that `Action::Redo` produces a redo request -- which was true
        // while the key that should have produced the action did not.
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

        // And neither fires when the core says there is nothing to do, so the
        // key is not merely quiet -- it is unavailable, which is what dims it.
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

        // Lower-case letters are letters while a cell takes text, so every hint
        // bound to one has to stop advertising itself. Wrong is worse than
        // missing: a bar that offers "i" at the moment "i" types an i teaches
        // that the key is broken.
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
        // The pane entry survives, because the key it answers for is tab. The
        // four letters it also names do not all work there, which is the compromise
        // recorded beside the binding -- one entry for one idea, answering for the
        // key that always works.
        assert!(!keys::shadowed_by_typing(&keymap, "f/t/p/d"));
        assert!(
            !keys::shadowed_by_typing(&keymap, "< >"),
            "reordering must survive a field"
        );
        assert!(
            !keys::shadowed_by_typing(&keymap, "U"),
            "and so must the capital ones"
        );
        // A modifier makes ctrl+u a command rather than text. Reading the
        // character off the binding and ignoring the modifiers dimmed it on the
        // one cell where it is used.
        assert!(
            !keys::shadowed_by_typing(&keymap, "ctrl+u"),
            "ctrl+u is not a u"
        );
    }

    #[test]
    fn muxing_is_offered_only_when_there_is_something_to_mux() {
        // A key that reports a refusal is a key that should have been dim. The
        // core would refuse both of these, and hearing about it afterwards is
        // worse than not being offered.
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

        // While one runs, the same key stops it: it is the only thing that key
        // could mean then, and a second mux is what the core refuses anyway.
        assert_eq!(
            with("/x/out.mkv", true, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );

        // Even with nothing to mux -- what is running is running regardless of
        // what the configuration says now.
        assert_eq!(
            with("", false, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );
    }

    #[test]
    fn overwriting_is_asked_about_first() {
        // mkvmerge overwrites without comment, and the destination is usually
        // derived from an input file's name -- so the file about to be replaced
        // is often one you meant to keep.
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

        // Yes is the request that was being confirmed -- carried by the
        // question rather than worked out again afterwards.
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
        // Three options held this: a language field, a prompt, and neither. Both
        // open at once was representable and nothing prevented it -- and a
        // renderer reading one of them without asking which is how the output
        // path came to be typed into a track's name.
        //
        // One value, so opening a mode closes whatever was open by construction
        // rather than by remembering to.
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

        // The filename starts ready for typing while the directory remains a
        // navigable list. Home and Delete-like backspacing are handled here,
        // not in the terminal loop.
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

        // The right-hand button and F7 enter the same contained substate. Tab
        // reaches the buttons in one press whatever the directory holds, and
        // right moves along them -- the pair sit side by side, so the arrow that
        // points at the second one is the one that selects it.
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
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);

        // A second F7 must not throw away a half-typed name.
        for character in "fin".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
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

        // Always offered: there is always an output, and it is the one thing you
        // check before pressing the key that writes a file.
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
    ///
    /// It did not: the listing stayed live under it, so the arrows and the
    /// pointer moved a highlight onto a file row while neither button drew as
    /// chosen -- and Enter, which fell through a `_` arm, created the directory
    /// regardless of where the selection had gone.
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
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);

        // Neither the arrows nor a click can put the selection on the listing,
        // so Enter cannot mean "create" while something else looks selected.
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

        // Whatever the arrows did, Enter still acts on the sub-box and only on
        // the sub-box -- which is the guarantee the `_` arm used to fake.
        assert!(matches!(
            field.target(),
            SavingTarget::CreateDirectory | SavingTarget::CancelDirectory
        ));

        // And its Cancel returns to the surface rather than closing the box.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        let field = app.saving().expect("cancel closed the destination box");
        assert!(field.creating_directory().is_none());
        assert!(!root.path().join("inner").join("inner").exists());
    }

    /// The footer names the keys the box actually answers to, in the state it is
    /// actually in.
    ///
    /// It was a hand-written string a hundred lines from the handler: the
    /// destination advertised `F7` and `esc` and said nothing about the arrows,
    /// while the configuration promised `←/→ edit`. Both are generated from the
    /// key table now, and this checks the join rather than the wording.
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

        // Every hint in the row belongs to a binding that is live right now, and
        // every live hinted binding is in the row. That is the property; the
        // wording is free to change under it.
        let agrees = |field: &Saving| {
            let row = saving_keys_row(field);
            for binding in SAVING_KEYS {
                let Some(keys) = binding.hint else { continue };

                // Key *and* wording: `ctrl+u` is two bindings with two meanings,
                // and the whole point is that the footer shows the one that is
                // live rather than merely mentioning the chord.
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
        assert!(row.contains("F7 new dir"), "{row}");
        assert!(row.contains("arrows, tab move"), "{row}");
        assert!(!row.contains("clear"), "{row}");

        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
        let row = agrees(app.saving().expect("the sub-box"));
        assert!(row.contains("ctrl+u clear"), "{row}");
        assert!(row.contains("enter create"), "{row}");
        assert!(row.contains("esc back"), "{row}");
        assert!(
            !row.contains("F7"),
            "the sub-box offers a key it has taken over:\n{row}"
        );

        // And the configuration box, which has no second button to reach.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        let row = agrees(app.saving().expect("a save box"));
        assert!(
            !row.contains("F7"),
            "saving a configuration offered F7:\n{row}"
        );
    }

    /// The row fits the box it is drawn in.
    ///
    /// The footer is elided to the width it is given, so a row that outgrows the
    /// box does not overflow -- it quietly loses its tail, and the keys at the
    /// end stop being mentioned at all. That is invisible unless something
    /// measures it, so this does.
    #[test]
    fn the_footer_fits_the_box_it_is_drawn_in() {
        use crossterm::event::{KeyCode, KeyModifiers};

        // The widest the box ever is: `box_width` clamps to 72 and the block
        // takes a column of border on each side.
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

        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
        measure(app.saving().expect("the sub-box"), "new-directory");

        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        measure(app.saving().expect("a save box"), "save-configuration");
    }

    /// A question opens with neither answer chosen, so a second Enter cannot
    /// answer it -- and the arrows can still reach both.
    ///
    /// The question is what pressing Enter produced. Binding Enter to a default
    /// would make replacing a whole configuration one habitual double press, so
    /// there is no default: an arrow has to say which answer is meant first.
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

        // Rightwards from nothing reaches the first answer, and the arrows then
        // walk between the two and stop at each end.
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

        // Leftwards from nothing reaches the other end, as a form with nothing
        // focused does.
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
    ///
    /// A readline field binds it to "rub out the word behind the caret", and a
    /// path component is a word -- so it is the one of these three keys a reader
    /// is likely to try without being told. It does exactly what `ctrl+u` does,
    /// through the same action, so the two cannot come to differ.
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

        // The destination box: up a directory, and the file name is not the
        // component that gets erased.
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
    ///
    /// These are two views of one filesystem, so a chord that walks it in one
    /// must walk it in the other. Inside the new-directory sub-box there is no
    /// listing to walk, and the same chord empties the name being typed -- the
    /// only text in there.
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

        // And the directory just left is the highlighted row, so the way back is
        // one Enter.
        assert_eq!(
            field.matches().get(field.list_at().saturating_sub(1)),
            field.matches().iter().find(|entry| entry.name == "inner"),
            "the directory just left was not selected"
        );

        // Inside the sub-box the same chord clears, because there is nothing
        // there to walk up from.
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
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
    ///
    /// It was a hand-written `match` on the mark count -- the same arrangement
    /// the save box had, and the same way for a row and a handler to drift
    /// apart. The wordings below are the ones it always used; what is new is
    /// that they now come from the table the keys come from.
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

        // Marking changes what enter, space and esc are called, and drops the
        // browsing keys the row no longer has room to be about. The first press
        // lands on `..`, which is walked into rather than marked, so it steps.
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
    ///
    /// Stepping down a table from `forced` -- which only subtitle rows offer --
    /// used to restart at `copy` on every row without one, throwing away the
    /// horizontal position rather than keeping as much of it as the row allows.
    /// Leftwards because those columns are the ones already walked past to get
    /// here; the nearest stop either way would jump to a cell never asked for.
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

        // Walk to `forced` on the subtitle row, which is the only kind that has
        // one.
        at(&mut app, 0);
        while app.cell().map(Cell::column) != Some(Column::Forced) {
            app.act(Action::CrossPane(Side::Right));
            app.set_editable_columns(columns.clone());
        }

        // Down onto video, which has no forced flag: back one column, to
        // `default`, rather than all the way to `copy`.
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
    ///
    /// They are worked out once, where the state is written, so this is really a
    /// check that no other write was added: a second assignment to `state`
    /// somewhere else is the one way this tier can be wrong, and it would be
    /// wrong silently and everywhere at once.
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

        // Fresh, and then adopted in every order, because a stale cache shows up
        // as "right when built, wrong after a change".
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
    ///
    /// One answer, asked by everything: the bar, the focus ring, the key that
    /// edits it and the key that muxes. They disagreed, and the disagreement was
    /// invisible because the core never unsets `global.destination` -- it only
    /// ever writes a path there. So a state with no files and a destination is
    /// one the core really sends, and only the readers that asked the file list
    /// got it right.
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

        // What the core really sends once the last file is closed: the files are
        // gone and the derived path is not.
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

    /// The caret is counted in graphemes, so typing one can never put it past
    /// the end of the text it indexes.
    ///
    /// `insert_at` incremented it once per character. A combining accent joins
    /// the cluster before it rather than starting its own, so two keypresses
    /// made one grapheme and left the caret one beyond the last -- where
    /// `backspace_at` read "no grapheme at that index" as byte zero and removed
    /// the entire field.
    #[test]
    fn a_typed_combining_mark_leaves_the_caret_inside_the_text() {
        let mut value = String::new();
        let mut caret = 0;

        for character in "e\u{301}f".chars() {
            insert_at(&mut value, &mut caret, character);
            assert!(
                caret <= value.graphemes(true).count(),
                "the caret ran past the end at {value:?}: {caret}"
            );
        }

        assert_eq!(value, "e\u{301}f");
        assert_eq!(caret, 2, "two graphemes were typed, not three");

        // And each backspace now removes exactly one of them.
        backspace_at(&mut value, &mut caret);
        assert_eq!((value.as_str(), caret), ("e\u{301}", 1));
        backspace_at(&mut value, &mut caret);
        assert_eq!((value.as_str(), caret), ("", 0));

        // A stale caret is clamped rather than treated as byte zero.
        let mut value = "keep".to_owned();
        let mut caret = 99;
        backspace_at(&mut value, &mut caret);
        assert_eq!((value.as_str(), caret), ("kee", 3));
    }

    /// Backspace removes one keypress' worth of text in both path boxes.
    ///
    /// The open box used `String::pop`, which takes a scalar value: an `é`
    /// typed as `e` plus a combining accent needed two presses and showed a
    /// broken cluster in between. The save box already counted graphemes.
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
    ///
    /// A destination typed as a bare name empties the directory half, which the
    /// listing reads as the working directory. `opened_in` was then remembered
    /// as `Some("")` -- and it is consumed with `unwrap_or_else`, which does not
    /// fire for a present-but-empty string. The next Open and the next Save both
    /// came up on an empty field, one dialog away from the cause.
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
    ///
    /// It did not: the sub-box's text edits left the selection wherever it was,
    /// so typing with `Cancel` highlighted filled a field that drew no caret --
    /// and Enter, still meaning Cancel, threw the name away. The same shape as
    /// the `_` arm this box started with, one level down.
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
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);

        // Onto Cancel, then type. Every edit brings the selection back.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("open").spot, Spot::Button(1));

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
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
        for character in "abc".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            app.saving().expect("open").on_field(),
            "backspace left the selection on a button"
        );
    }

    /// The buttons are one stop for the vertical arrows and two for the
    /// horizontal ones, because that is how they are drawn.
    ///
    /// Walking down from `Use destination` onto `New directory…` treated a row
    /// of side-by-side buttons as if it were a list: down moved right, and the
    /// row below the buttons -- there is none -- was the second one along.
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

        // Up off the buttons returns to the listing, at the row drawn directly
        // above them -- the last one, not the first.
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

        // A directory that does not exist: the box says so and offers no
        // sub-box to create a directory inside a directory that is not there.
        app.act(Action::EditDestination);
        for character in "/nowhere-at-all-38f1/out.mkv".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        let field = app.saving().expect("still open");
        assert!(field.directory_error().is_some());
        assert!(!field.can_save());

        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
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

        // Opening shows the directory: the name in the field was suggested, not
        // typed, and filtering on it would open onto a list of nothing.
        assert_eq!(names(&app), vec!["archive", "alpha.mkv", "beta.mkv"]);

        // Typing narrows the files and never the directories. The caret opens at
        // the end of the path, so backspacing takes the name and leaves the
        // directory whose contents are on screen.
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
        // Not in the cell: free text wants a caret, home and end, and more width
        // than a column that is whatever is left over. Taking the arrows for a
        // caret is exactly what the language cell escapes by being two
        // characters long.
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

        // It opens with what is there: renaming is usually amending, and a blank
        // box turns changing a word into retyping the lot.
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

        // Emptying it is one keystroke, and empty is a legitimate value: a
        // release name in that column is noise more often than information.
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

        // Trimmed at the ends: a leading or trailing space is a typo every time,
        // it is invisible in the cell it came from, and nothing downstream trims
        // it. Runs inside are someone's spacing, not ours to correct.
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
        // R1: a verb's object is named by the cursor when the verb *begins*,
        // captured then, and never read again at the end. The cursor can move
        // while a surface is open -- a click is an `Action` dispatched straight to
        // the table, and no surface's keys ever see it -- so anything that asks
        // "what is selected" at commit time asks a different question from the one
        // it was opened to ask.
        //
        // One test over every surface rather than one per surface, because this is
        // one rule. It was found as a bug in the language overlay, fixed there, and
        // the name prompt had it too: that is what a rule with no test costs.
        // One editable column per case, so a single step lands on the cell that
        // case is about and the test says nothing about how cells are walked.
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
            // `set_editable_columns` places the cell itself, so there is nothing
            // to walk: one editable column means the cursor is already on it.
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

        // And again through the settling the event loop does every turn, which is
        // the only route the pointer ever takes.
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

        // The language overlay, which had this bug and was fixed. Here so the
        // fix cannot be undone quietly, and so the two live in one place.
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

        // The encode box, which captures its track when it opens. What this catches
        // is `commit_encode` re-reading the cursor; what it does *not* prove is
        // `Mode::anchor`'s `Encoding` arm, which is unobservable while the box
        // covers the panes -- a click cannot reach the table underneath, so its
        // track has nothing to drift with. The arm is there so that a box which
        // stops being modal has to come back and decide, not because a test watches
        // it. Said plainly because a test that cannot fail is worse than none, and
        // the first version of this case was one.
        //
        // `Opening` and `Confirming` are not here at all: they hold an `Opens` and a
        // whole `Request`, and a `Request` names ids. That is the general form of
        // the rule and the shape a new surface should copy.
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
        // A click is an `Action` dispatched straight to the table -- nothing in the
        // pointer's path knows the field exists. So the list stayed open over a row
        // it was not about, and committing asked what was selected *then*: choose
        // German on the first track, click the third, and German went to the third.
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
        // The other half, and the worse one to be left in: the cursor lands
        // somewhere `cell_takes_text` is false, so `language_key` is never called
        // again -- no key reaches the field, and esc is not in the keymap. The list
        // could not be closed at all.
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
        // `settle_the_surface` runs every turn of the loop, so it has to be able to
        // tell "the cursor left" from "the list is being read". Getting this wrong
        // closes the field on the keystroke that opens it.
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
        // The cell shadows letters on purpose, and that bargain is why the keys
        // that must work everywhere avoid them. But it was shadowing *every*
        // non-capital, so moving reorder to `<` and `>` handed those to the search
        // box -- and reordering stopped working on a language cell, which is the
        // property `shift+K/J` had been chosen for.
        //
        // The line is drawn by what a search can use rather than by what happens to
        // be bound: letters and digits, the space in "Old English", the punctuation
        // in "Greek (ancient, -1453)".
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
        // The tick under the cursor on that row *is* the keep-or-drop-all one, so a
        // key that toggles a tick and a key that acts on the cell mean the same
        // thing there. `space` did and `enter` did nothing -- a control on screen
        // that the obvious key does not work on.
        let mut app = app_with(1, &["audio", "tags"]);
        // The captions row exists only where the tags rows are a table of their own.
        app.tags = crate::layout::TagsTreatment::Stacked;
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

        // ctrl+u too, but only while there is something to get rid of -- which is the
        // rule it already follows on a cell: offered when there is a value to clear,
        // dim when the cell is empty. A clear that toggles the tags back on would not
        // be a clear.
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

        // And none of them delegates anywhere else, or every enter in the table would
        // be toggling every tags row.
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
        // The defect this pair of types exists for. The handler ended in `_ =>`
        // committing, which read "any key I do not recognise means the cursor is
        // leaving the cell". It does not. `U` is redo: on an untouched list it
        // wrote the highlighted language to the track *and* redid the last change
        // -- one keystroke, two edits, and the one the user asked for was second.
        //
        // Capitals arrive as `Char`, so no amount of care in the arms above the
        // catch-all would have caught them; only naming every key does.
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
        // The other half of the same claim, and the reason the catch-all was there:
        // leaving really does store, which is what makes "down, fi, right, ja" a
        // sentence rather than four keystrokes and two confirmations. Both answers
        // have to come from the same place or they drift, which is what happened.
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
            let mut app = choosing_german();
            let key = KeyEvent::new(code, KeyModifiers::NONE);

            let stored = app.follow(Intent::of(key, true));

            assert!(
                matches!(stored, Next::PassedOn(Some(Request::SetTrack { .. }))),
                "{code:?} did not store the choice on the way out: {stored:?}"
            );
            assert!(
                app.typing().is_none(),
                "{code:?} left the field open behind it"
            );
        }
    }

    #[test]
    fn reordering_takes_the_field_with_the_track() {
        // shift+up moves the row out from under the list. What was typed was about
        // the row, not the position -- and a list left open over a track that has
        // just jumped is answering for a different one.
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
        // The same key means different things depending on whether the list is up,
        // and that is the only thing `open` changes. Esc closes a field; with none
        // open it is the keymap's. Down walks the list; with none open it walks the
        // table.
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

        // ctrl+u empties the field while one is open, and clears the cell to `und`
        // when none is -- two different keys as far as this is concerned.
        let kill = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(Intent::of(kill, true), Intent::Drop);
        assert_eq!(Intent::of(kill, false), Intent::Unrelated);
    }

    #[test]
    fn closing_the_field_closes_only_the_field() {
        // `Intent::Unrelated` closes it, and `Unrelated` is now every key nobody
        // has thought about -- so this is called on keys that have nothing to do
        // with any of this. One of them arriving while a question is on screen must
        // not answer the question by dismissing it. Nothing routes such a key here
        // today; the guard is what keeps that true after the next mode is added.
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
        // Rather than sitting there matching everything, so the next keystroke is a
        // command again. The rule is here rather than in the handler because the
        // handler cannot be tested.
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

        // What is typed need not be a tag: "german" matches by name, and what is
        // stored is the tag of the entry chosen.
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

        // A keystroke that matches nothing is refused, and the field keeps what
        // it had. That is the whole of "you cannot type foo".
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
        // Counting our own edits would be a second copy of a fact only the core
        // can be right about: it knows which edits changed anything, and an edit
        // that changed nothing is not on its stack. A hint that lit up for those
        // would promise a key that does nothing.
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

        // And the hint follows, since availability is derived from the effect
        // rather than computed beside it.
        assert!(!with(false, false).is_available(Action::Undo));
        assert!(with(true, false).is_available(Action::Undo));
    }

    #[test]
    fn a_row_with_one_bit_holds_the_cursor_to_it() {
        use crate::layout::Column::*;

        // A chapters row is one bit -- whether it goes into the output -- and
        // mkvmerge has nothing else to say about it: the id joins
        // enabledTrackIds and the option builder returns early. So a cursor
        // stopping on its language cell is offering to edit a field that does
        // not exist.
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
        // And with one cell there is nowhere to step, so the arrow does what it
        // does at the end of any row: leaves the table.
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
        // The core's mover would carry an appended file off the end of its parent's
        // list and re-parent it onto the neighbour. That is a change of
        // relationship, and a reorder should not make one by accident -- so the step
        // past the edge is not offered, and the hint greys there.
        let mut app = two_parents_with_children();

        // The first top-level file: nothing above it in its own band.
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "moved above the top of its band"
        );
        // Down swaps it with the other top-level file -- its child travels with it,
        // which is the core's business rather than ours.
        let request = app.act(Action::Reorder(Direction::Down));
        assert_eq!(
            request,
            Some(Request::MoveFiles {
                files: vec!["f0".to_owned()],
                up: false
            })
        );

        // The appended file under it: alone in its band, so neither direction is
        // offered even though there are rows above and below it on screen.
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
        // The case the band rule must not forbid: two files appended to the same
        // parent swap places, which changes nothing about what they belong to.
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
        // One key, both directions. An appended file is closed and opened again on
        // its own; a top-level one is closed and opened again onto the file above.
        //
        // Dark on a file with appended files of its own, whichever way it would
        // go: closing a file takes everything appended to it, and this is a close
        // and an open.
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

        // On the top-level file: nothing. It is the parent of the other, so
        // closing it would take that one with it -- and it is the first file, so
        // there is nothing above to join either.
        assert!(
            app.state.has_appended(&app.state.files[0]),
            "the fixture's first file has a child"
        );
        assert!(
            !app.is_available(Action::ToggleAppended),
            "offered on a file whose children it would drop"
        );

        // On the appended one: the file named by id, and nothing else. The path
        // used to travel with it, because the file was closed and that path was
        // what opened it again; the file moves now, so the core already has it.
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

        // And not from the tracks pane, where "the file this track came from" is an
        // inference -- the same rule `a` follows. The fixture carries a track so
        // that pane can hold the cursor at all: an empty one refuses it.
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
        // A file moves among its own siblings and carries what is appended to it,
        // so a step can cross two rows. Counted in rows, a drag overshoots -- and
        // a hand resting between two rows sends the file back and forth over the
        // gap, because the pointer's row is one the file can never sit on.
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

        // Which is the point: pointing at the row between them asks for the place
        // the file above holds, not for a place of its own.
        assert_eq!(app.band_position(1), app.band_position(0));
    }

    #[test]
    fn a_file_is_appended_onto_the_one_above_it() {
        // The other direction of the same key: a top-level file joins the nearest
        // top-level file above it. Above, because a list has an above and picking
        // a target would be a second gesture for a question with one sensible
        // answer.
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

        // The third file, which has the second one above it -- appended, so not a
        // target -- and the first, which is.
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
            r#"[{"key":"name","label":"Track name","kind":"string","appliesTo":["audio","video","subtitles"]},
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

        // A chapters row goes to the chapters, not to the three properties the
        // schema happens to list for one. An earlier version offered those, and
        // pressing `x` opened three empty fields -- what somebody means by
        // editing a chapters row is the chapters, and it is the file that has
        // them.
        app.tracks.move_to(1, 3, 6);
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalise(Target::Chapters("f0".to_owned()))),
            "a chapters row did not reach its chapters"
        );

        // An attachment has neither, and is dark for the simpler reason.
        app.tracks.move_to(2, 3, 6);
        assert!(
            !app.is_available(Action::EditRow),
            "an attachment was offered properties it cannot have"
        );

        // A tags row goes to its tags, by the row -- a file has one set of chapters
        // and several sets of tags, and which row was pressed is the whole question.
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
    fn only_an_attachment_is_offered_to_the_desktop() {
        let mut app = app_with(1, &["audio", "chapters", "attachment", "tags"]);
        app.learn_desktop(true);

        // A stream is not an attachment. `v` on one is dark rather than sending a
        // request the core would refuse -- and the core does refuse it, by name,
        // so this is the bar telling the truth rather than the only defence.
        assert!(
            !app.is_available(Action::View),
            "a stream was offered to the desktop"
        );

        app.tracks.move_to(1, 3, 6);
        assert!(
            !app.is_available(Action::View),
            "a chapters row was offered to the desktop"
        );

        app.tracks.move_to(2, 3, 6);
        assert_eq!(
            app.act(Action::View),
            Some(Request::View {
                track: "t2".to_owned()
            }),
            "an attachment was not offered"
        );

        // And a tags row is *not* offered, which it was for an hour: `x` edits those
        // now, so a key that only shows them would be a second key for less.
        //
        // Found rather than counted: the tags arrangement puts those rows in a table
        // of their own with a captions row above them, so the row index is not the
        // track index.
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
        // The launcher opens the file on the machine running this program, which
        // over SSH is a screen nobody is watching: it would succeed, report
        // success, and show nothing. Dark says so; lit would be a key that appears
        // broken.
        //
        // False is also the default, so a surface that never asks -- `--once`,
        // `--inspect` -- does not advertise it either.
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
        // Both are about a row or a column *of the table*. The files pane has
        // neither; the properties pane shows the row the table's cursor is on
        // rather than having one of its own. Ungated they answered from wherever
        // the cursor was, which is a key acting on a table you are not looking at.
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
        // The schema decides what a file may contain and what it may say. An
        // older core that cannot be asked leaves the keys dark rather than
        // producing a file whose lines nothing would accept -- the same answer
        // `knows_media` gives when it cannot be asked.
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

        // Aimed by the cursor, so there is nothing to pick. `copy` is a column
        // like any other here even though it is not a setTrack property: it is
        // the one every kind of row has, and dropping every tags row is what a
        // pass down a file is for.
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
        // Only one level of appending exists, so a file that became appended
        // would have nowhere to put the files appended to it. The core refuses
        // it; the key does not offer it, which is the same answer arriving
        // before the round trip rather than after.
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
        // It was unconditional, on the reasoning that there is always an output
        // path. With nothing open there is not: the core derives a destination
        // from the files, so an empty configuration has none, and the key offered
        // a prompt for a path that would name a mux that cannot run.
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
    fn d_focuses_output_and_enter_edits_it() {
        let mut app = app_with(1, &["video"]);

        // Through `adopt`, because that is the only way a state arrives and
        // therefore the only place the facts derived from it are worked out.
        // Assigning into `state` behind its back is how a cache goes stale.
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
        // The properties pane describes whichever track the table's cursor is
        // on, so with no tracks it has nothing to describe -- and seven places
        // used to set focus, each with its own `if` in front. One writer now.
        let mut empty = App::new(State::default());
        for pane in [Pane::Files, Pane::Tracks, Pane::Properties] {
            empty.act(Action::Focus(pane));
        }
        empty.act(Action::CrossPane(Side::Right));
        assert!(empty.current_track().is_none());

        // A file with no tracks: the files pane is reachable, the other two are
        // not, whichever key asks.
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

        // Subtitles, because this is about walking every editable cell and they
        // are the row that has every one: forced is offered where it means
        // something, so an audio row is one cell shorter.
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

        // Chapters only expose their copy tick; a click in a visually adjacent
        // table column must not create a cell that row cannot edit.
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

        // A chapters row has no Name cell. Refusing that exact click must not
        // fall through to Edit and reopen Name on the previously selected row.
        assert_eq!(app.act(Action::ActivateCell(2, Name)), None);
        assert!(app.prompt().is_none());
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.cell().map(Cell::column), Some(Language));
    }

    #[test]
    fn a_narrower_terminal_does_not_strand_the_cell() {
        // Which columns are shown depends on the width, so the cell is stored as
        // a column rather than a position: a position would mean a different
        // column after a resize, and the cursor would appear to jump sideways
        // because the window changed.
        use crate::layout::Column::*;

        // Subtitles: the row with every editable cell, since forced is offered
        // only where it means something.
        let mut app = app_with(1, &["subtitles"]);
        app.set_editable_columns(columns());
        for _ in 0..4 {
            app.act(Action::CrossPane(Side::Right));
        }
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Name));

        // The name column survives every width, so the cell stays put even
        // though its position among the shown columns changed.
        app.set_editable_columns(vec![Copy, Name]);
        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Name),
            "same column, new position"
        );

        // A width that drops the column the cursor was on: it falls back rather
        // than pointing at something that is not drawn.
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
        // The behaviour asked for: arrows navigate freely, including out of a
        // pane, rather than stopping dead and needing a different key.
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

    fn tagged_app(treatment: crate::layout::TagsTreatment) -> App {
        // Two tracks with tags, one without, and a global-tags row: enough shape
        // for every treatment to arrange differently.
        let mut app = App::new(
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
        );
        app.tags = treatment;
        app
    }

    #[test]
    fn every_treatment_lists_every_track_exactly_once() {
        // The invariant behind all of them: rearranging the list must not lose a
        // track or show one twice. Both were live bugs -- the first version of
        // the sub treatment dropped tags rows that had no owner, and the first
        // stacked one left global tags among the streams.
        use crate::layout::TagsTreatment::*;

        for treatment in [Rows, Sub, Stacked] {
            let app = tagged_app(treatment);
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
                "{treatment:?} lost or repeated a track"
            );
        }
    }

    #[test]
    fn the_arrangements_differ_where_they_should() {
        use crate::layout::TagsTreatment::*;

        // As reported: state order, nothing added.
        assert_eq!(tagged_app(Rows).rows().len(), 6);
        assert!(!tagged_app(Rows).rows().contains(&Row::TagsCaptions));

        // Each tags row follows the track it is about, so the row after the
        // video is the video's tags.
        let sub = tagged_app(Sub);
        assert_eq!(sub.rows()[0], Row::Stream(TrackIndex(0)), "the video");
        assert_eq!(sub.rows()[1], Row::Tags(TrackIndex(4)), "then its tags");
        assert_eq!(
            sub.rows()[2],
            Row::Stream(TrackIndex(1)),
            "then the audio, which has none"
        );

        // A section, behind captions that exist only because tags do.
        let stacked = tagged_app(Stacked);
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
        // It is a stop because the tick it carries has to be reachable the way
        // every other tick is: move onto it, press space. Skipping it was tried
        // and left no way to do that but a key you have to know.
        let mut app = tagged_app(crate::layout::TagsTreatment::Stacked);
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
        let mut app = tagged_app(crate::layout::TagsTreatment::Stacked);
        let captions = app
            .rows()
            .iter()
            .position(|row| *row == Row::TagsCaptions)
            .expect("a captions row");
        app.tracks.place(captions, app.rows().len());
        app.set_editable_columns(vec![crate::layout::Column::Copy]);

        // It is a real table stop because its copy tick toggles every tags row.
        assert!(app.is_available(Action::ToggleCopy));

        // It is not a track, though, so the pane whose sole job is describing a
        // track has nothing to focus and every route to it agrees.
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

        // The tick belongs to the table, not to whichever pane happens to have
        // focus while the table retains its cursor.
        assert_eq!(app.effect_of(Action::ToggleCopy), Effect::Nothing);
    }

    #[test]
    fn wheeling_the_table_cannot_leave_focus_in_details_for_no_track() {
        let mut app = tagged_app(crate::layout::TagsTreatment::Stacked);
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        // In this fixture one wheel notch lands exactly on TagsCaptions. A
        // wheel normally leaves focus alone, except that Properties would then
        // be an empty focused pane describing no track at all.
        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.rows().get(app.tracks.cursor()),
            Some(&Row::TagsCaptions)
        );
        assert_eq!(app.focus(), Focus::Tracks);
    }

    #[test]
    fn keeping_or_dropping_all_tags_covers_every_tags_row() {
        let mut app = tagged_app(crate::layout::TagsTreatment::Stacked);

        // Everything is copied, so the first press drops the lot -- global tags
        // included, since they carry the same one bit.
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

        // From a mixed state it drops rather than restores: the direction is
        // decided by what is there rather than by a remembered toggle, and "get
        // rid of these" is what the key is for -- a mixed state usually got that
        // way by dropping some already.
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

        // A pane named without a row -- its border, its header, the blank under
        // a short list -- says "work here" and leaves the cursor alone.
        app.act(Action::Point(Pane::Tracks, None));
        assert_eq!((app.focus(), app.tracks.cursor()), (Focus::Tracks, 2));

        // And a row the list does not have is the same thing, rather than a
        // click that drags the cursor to the end.
        app.act(Action::Point(Pane::Tracks, Some(99)));
        assert_eq!(app.tracks.cursor(), 2);

        // Clicking where the cursor already is changes nothing, so the hint bar
        // and the click agree about it.
        assert_eq!(
            app.effect_of(Action::Point(Pane::Tracks, Some(2))),
            Effect::Nothing
        );
    }

    #[test]
    fn the_wheel_scrolls_a_pane_without_leaving_it() {
        // Three rows a notch, and no crossing at the edge: a wheel that jumped
        // panes would scroll one list and continue into another.
        let mut app = app_with(2, &["video", "audio", "subtitles", "chapters", "tags"]);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(app.tracks.cursor(), 3);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.tracks.cursor(),
            4,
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

        // Over another pane it moves that pane's cursor and leaves the focus
        // alone: turning the wheel is a statement about what you are looking at,
        // not about where you are working.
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

        // Clicking into it keeps what was scrolled: the pane is describing the
        // same track, and throwing the position away would undo the reader.
        app.act(Action::Wheel(Pane::Properties, Direction::Down));
        app.act(Action::Point(Pane::Properties, None));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 3)
        );
    }

    #[test]
    fn the_outer_edges_are_dead_ends_rather_than_wrapping() {
        // The output is below the lower panes; it is the bottom edge and does
        // not wrap back to the first file.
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
        // Chapters have no place in the track order. They are neither movable
        // nor room for a stream to move into: the legal neighbours are counted
        // in the core's track order, not in rows the table happens to draw.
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
        use crate::layout::TagsTreatment::{Rows, Stacked, Sub};

        for treatment in [Rows, Sub, Stacked] {
            let mut app = app_with(0, &["video", "audio", "tags"]);
            app.tags = treatment;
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
                "{treatment:?} offered a move from the last stream into tags"
            );
            assert_eq!(app.act(Action::Reorder(Direction::Down)), None);
        }
    }

    #[test]
    fn toggling_copy_asks_the_core_rather_than_deciding() {
        // Whether a track can be copied depends on its parent, which is a rule
        // the core owns -- so this produces a request, not a mutation.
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
        // The reported bug: the first video track is perfectly reorderable --
        // downwards -- but the hint greyed out because availability was read
        // from the up direction alone.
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

    // ---- properties ------------------------------------------------------
    //
    // Navigation is a state machine over a list of rows, so the interesting
    // claims are about *every* sequence of keys rather than the handful anyone
    // thinks to write down. The examples above pin specific behaviours; these
    // pin the rules those behaviours have to obey.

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
    ///
    /// The message is excluded because `act` clears it on *every* keypress,
    /// available or not -- any key dismisses a notice, which is right and is not
    /// the action having an effect.
    fn observable(app: &App) -> (Focus, usize, usize, bool, bool) {
        // The prompt counts: enter on a name opens one, and a key whose only
        // effect was invisible here is how the exemption below came to exist.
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
            // The types with no place in the track order, which is what makes
            // reordering conditional.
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
            // The pointer's two. Included here rather than given properties of
            // their own so that every invariant already stated -- the cursor is
            // never past the end, an unavailable action changes nothing, a move
            // is undone by its opposite -- covers a click and a wheel too. A row
            // beyond any list the generator builds is deliberate: that is what a
            // click on the blank under a short list looks like.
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

    fn any_treatment() -> impl Strategy<Value = crate::layout::TagsTreatment> {
        use crate::layout::TagsTreatment::*;
        prop_oneof![Just(Rows), Just(Sub), Just(Stacked)]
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
        fn arranging_the_rows_keeps_every_track(mut app in any_app(), treatment in any_treatment()) {
            app.tags = treatment;
            let rows = app.rows();

            let mut seen: Vec<usize> = rows.iter().filter_map(|row| row.track()).map(|at| at.0).collect();
            let listed = seen.len();
            seen.sort_unstable();
            seen.dedup();

            prop_assert_eq!(seen.len(), listed, "a track is listed twice");
            prop_assert_eq!(seen.len(), app.state.tracks.len(), "a track is not listed at all");
        }

        /// The cursor always points at a row that exists, whatever the
        /// arrangement and whatever was pressed. The arrangement can be shorter
        /// than `state.tracks` -- `sub` folds tags rows under their owners --
        /// so a cursor kept against the wrong length is one that indexes past
        /// the end of the screen.
        #[test]
        fn the_cursor_stays_inside_the_arrangement(
            mut app in any_app(),
            treatment in any_treatment(),
            actions in proptest::collection::vec(any_action(), 0..20),
        ) {
            app.tags = treatment;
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
            treatment in any_treatment(),
            actions in proptest::collection::vec(any_action(), 0..30),
        ) {
            app.tags = treatment;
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

                prop_assert!(
                    app.tracks.cursor() < app.state.tracks.len() || app.state.tracks.is_empty(),
                    "track cursor {} against {} tracks", app.tracks.cursor(), app.state.tracks.len()
                );
                prop_assert!(
                    app.files.cursor() < app.state.files.len() || app.state.files.is_empty(),
                    "file cursor {} against {} files", app.files.cursor(), app.state.files.len()
                );
            }
        }

        /// The hint bar dims on `is_available`, so a dimmed key that does
        /// something -- or a lit key that does nothing -- is the bar lying.
        ///
        /// Both directions matter, and they are asserted separately because the
        /// status message counts for one and not the other: a refused key still
        /// clears a notice, while `Edit` currently does nothing *but* set one.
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
            treatment in any_treatment(),
            actions in proptest::collection::vec(any_action(), 0..20),
            direction in any_direction(),
            pane_lines in 0usize..20,
        ) {
            app.tags = treatment;
            // A real extent, or the properties pane could never scroll and this
            // would pass without ever entering it.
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
        ///
        /// The failure this prevents is a cursor that has moved somewhere the
        /// list is not showing: the keys work, the highlight is invisible, and
        /// the application looks frozen.
        #[test]
        fn the_cursor_is_never_scrolled_off_screen(
            mut app in any_app(),
            treatment in any_treatment(),
            actions in proptest::collection::vec(any_action(), 0..30),
            rows in 1usize..6,
            pane_lines in 0usize..20,
        ) {
            app.tags = treatment;
            for action in actions {
                app.act(action);
                app.set_viewport(rows, rows, rows, pane_lines);

                // The properties pane is wrapped text rather than rows, but the
                // same rule holds: never scrolled past what there is to show.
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

                // And never scrolled past what there is to show: blank rows
                // below a list that continues above reads as the list ending.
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
        fn pressing_down_from_the_top_visits_every_row_once(mut app in any_app(), treatment in any_treatment()) {
            app.tags = treatment;
            let rows = app.state.files.len()
                + app.rows().len()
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

        // At the end, the last row sits at the bottom rather than the top --
        // scrolling further would show blank rows below a list that continues
        // above, which reads as the end of a shorter list.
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
        // The list is redrawn at whatever size the terminal now is, so an offset
        // computed for a taller window has to be reconsidered rather than kept.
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

        // Not from the file list: the pane describes a track, and stepping into
        // it from there would describe something you were not looking at.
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
        // The pane is remeasured every frame against the terminal's current
        // size, so a scroll position that was valid in a short window has to be
        // reconsidered in a tall one -- otherwise the pane shows blank space
        // with its text scrolled off the top.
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
        // A scroll position measured against one track's text means nothing
        // against another's.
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
