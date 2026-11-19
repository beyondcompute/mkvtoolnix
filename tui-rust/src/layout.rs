//! Where things go, and how big they are.
//!
//! Built before any pane, deliberately. A pane written against hardcoded
//! geometry has to be unpicked before it can be made adjustable, so the knobs
//! come first and every pane is written against them from the start.
//!
//! Two functions here are pure, and that is what makes the design iterable:
//!
//! * [`Layout::resolve`] turns a config file plus a preset name into a settled
//!   set of numbers, and
//! * [`Layout::split`] turns those numbers plus a terminal size into rectangles.
//!
//! Neither touches a terminal, so a test can pin an exact layout by building a
//! [`Layout`] directly, and `--preview` can render any preset at any size to
//! stdout without a terminal at all. Looking at a design should not require
//! running an interactive program.

use serde::Deserialize;
use unicode_width::UnicodeWidthStr;

use ratatui::layout::{Constraint, Direction, Layout as RatatuiLayout, Rect};

/// How many terminal cells a string occupies.
///
/// Layout and drawing must measure in the same unit: bytes locate text,
/// graphemes keep it intact, and display cells lay it out. A CJK character is
/// one Rust `char` but two terminal cells.
pub(crate) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Where the properties editor sits relative to the track table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EditorPosition {
    Right,
    Bottom,
    Hidden,
}

/// How a table's header is set apart from its rows.
///
/// A knob rather than a decision, because the trade is real in both directions
/// and only looks settled until you see it: an underline costs no row but takes
/// the colour of the text it sits under, so a multi-coloured header gives a
/// multi-coloured line; a rule is uniform but costs a row per pane, which on a
/// laptop screen is two or three tracks.
impl HeaderStyle {
    /// Rows the header occupies. A rule is its own line; an underline is not.
    /// Needed to work out how many rows are left for content, which is what
    /// decides when a list has to scroll.
    pub fn height(self) -> u16 {
        match self {
            Self::Rule => 2,
            Self::Bare | Self::Underline => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaderStyle {
    /// Underlined caption. One row.
    Underline,
    /// A separate line of box-drawing characters. Two rows, uniform.
    Rule,
    /// Bold caption, nothing under it. One row, least furniture.
    Bare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BorderStyle {
    Plain,
    Rounded,
    None,
}

/// One settled set of numbers. Every field is something worth trying a different
/// value for; anything not worth adjusting does not belong here.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Rows for the file list. 0 hides it — useful when every track comes from
    /// one file and the pane is just a header.
    pub files_height: u16,
    pub editor_position: EditorPosition,
    /// Columns for the editor when it is on the right.
    pub editor_width: u16,
    /// Rows for the editor when it is at the bottom.
    pub editor_height: u16,
    /// Rows for the message log. 0 hides it.
    pub log_height: u16,
    pub borders: BorderStyle,
    /// The track table's header. Deliberately not the same as the others: it is
    /// the surface you work in, it has the most columns, and a rule under it
    /// reads as a table rather than as a list with a label. The inconsistency
    /// is the point -- the panes are not peers.
    pub tracks_header: HeaderStyle,
    /// Every other pane's header. Lighter, because they are secondary.
    pub header: HeaderStyle,
    /// A blank row between panes.
    pub gutter: u16,
    /// Rows of context kept above and below the cursor when scrolling.
    pub scroll_off: u16,
    /// Track table column widths. 0 means "take what is left".
    pub columns: Columns,
    /// How a track's tags are shown. A knob rather than a decision, while the
    /// design is being chosen: `--gallery` renders a real file under every
    /// value, which is the only way to judge a treatment that only misbehaves
    /// at scale -- 25 tags rows in a 53-row list, not the three-row sample.
    pub tags: TagsTreatment,
}

/// What to do with the tags rows identification reports.
///
/// A tags row is one bit belonging to a track (mkvmerge offers `--track-tags`
/// and `--no-track-tags`, nothing finer), so the question is only where that bit
/// is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum TagsTreatment {
    /// As mkvmerge reports them: one row per tags entry, peers of the tracks.
    /// What the Qt GUI does, and what this front-end started with.
    Rows,
    /// As a sub-row under the track they belong to, indented, with columns of
    /// their own: a tag is not a track, and one set of columns cannot mean both.
    ///
    /// Beneath its own track rather than in a section at the bottom, because the
    /// bit belongs to that track -- a section made you scroll away from the
    /// thing you were deciding about.
    Sub,
    /// All of them together, as a second table under the track list inside the
    /// same pane: its own columns, its own captions, one shared scroll. Where
    /// `Sub` puts each bit beside its track, this puts them where they can be
    /// compared with each other -- and gives the toggle-all somewhere to live.
    Stacked,
}

impl TagsTreatment {
    /// Whether the table lists tags rows as peers of the tracks.
    ///
    /// Worth keeping as an option whatever the default becomes: it is what
    /// mkvtoolnix does, and someone arriving from the GUI will look for it.
    pub fn as_rows(self) -> bool {
        self == Self::Rows
    }

    /// Whether a track carries a tags cell of its own.
    pub fn in_a_cell(self) -> bool {
        matches!(self, Self::Sub | Self::Stacked)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Columns {
    /// The gutter marking rows that can be reordered. 0 hides it.
    ///
    /// One wide, so the gap to the copy tick is the single column that separates
    /// every other pair of columns. Two put the grip a space away from its own
    /// row and made the pair read as further apart than the rest of the table.
    pub grip: u16,
    pub copy: u16,
    /// The type glyph. One column, never dropped: it is the cheapest way to
    /// tell track types apart and works without colour.
    ///
    /// Its own column rather than sharing the type cell. Sharing was tried and
    /// reverted: the type column is read-only, so the grey patched over its
    /// cells took the glyph with it, and keeping the hue meant splitting the
    /// cell into two spans anyway. A column that is styled separately is the
    /// honest way to say it is styled separately.
    pub glyph: u16,
    pub kind: u16,
    pub codec: u16,
    pub language: u16,
    /// The flag columns: a tick with a blank each side, the last of which the bar
    /// takes.
    ///
    /// Three. Four was tried -- an extra content column before the bar, to give the
    /// lit cursor cell air on the side the eye travels -- and taken back out: the
    /// captions are three characters over three columns, and a fourth column puts
    /// "def" adrift from the tick it names rather than giving it room.
    ///
    /// Separate fields rather than one shared width because "def" and "force" are not
    /// the same length. `enabled` is hidden at every width today and is kept in step
    /// for the day it is not.
    pub default_flag: u16,
    pub forced_flag: u16,
    pub enabled_flag: u16,
    pub detail: u16,
    /// The tags cell: three digits, which is every count anybody has. Used only
    /// when the treatment is `Cell`; the treatment decides whether the column exists
    /// at all, so this is never consulted on its own.
    ///
    /// Three and not two, because two elided a three-digit count -- and an elided
    /// number is not a short number, it is a different one. `517` came out as `5…`.
    /// Four digits still will not fit, and that is answered by not eliding at all:
    /// see `Column::Tags` in `ui/tracks.rs`, which draws the tags glyph instead.
    pub tags: u16,
    /// Track size, when the file's statistics tags say.
    pub size: u16,
    /// 0 = flexible, taking the remaining width.
    pub name: u16,
}

impl Default for Columns {
    fn default() -> Self {
        // Sized for what the values actually are: "subtitles" is the longest
        // track type and language tags are 2-8 characters. Chosen after looking
        // at a rendering -- the first guesses were wide enough to starve the
        // name column to nothing at 100 columns, which no test noticed and one
        // glance did.
        //
        // Each flag gets its own column rather than sharing one. They are edited
        // in place, and a cell you can put the cursor on has to be a cell. Each
        // is as narrow as its caption, since the value below is a single tick.
        Self {
            // Language is 4 -- the width of its own caption. Tags are almost
            // always 2 or 3 characters; a BCP 47 tag like "zh-Hant" would elide,
            // which is the cost of not sizing this column to its rare worst case.
            // The toggles are three wide for a one-character value: the cursor
            // stops on them and the cell lights up, and a highlight one column
            // across reads as a stray grey mark rather than as a control. The
            // padding is the control's, so it is the column's.
            //
            // Three, not five: they used to be as wide as their own captions,
            // which spent the width of the word "force" on a single letter. The
            // captions no longer set the width -- they are laid out separately
            // and lean into whatever room the column after them is not using.
            // See `captions` in ui/tracks.rs.
            grip: 1,
            copy: 3,
            glyph: 1,
            kind: 8,
            codec: 14,
            language: 4,
            default_flag: 3,
            forced_flag: 3,
            enabled_flag: 3,
            detail: 16,
            tags: 3,
            size: 8,
            name: 0,
        }
    }
}

/// Which columns to drop first when the table is too narrow for all of them.
///
/// Dropping beats squeezing: a name squeezed to nothing loses the only thing
/// distinguishing two tracks. The four that identify a track are kept at any
/// width; the rest go in this order, first listed first to go.
///
/// Detail goes before codec because AC-3 against DTS is the distinction you are
/// usually scanning for -- an earlier version dropped codec first and left a
/// 100-column table without it, which looked wrong the moment it was rendered.
///
/// "Enabled" leads because it is almost always on and the editor shows it
/// anyway; losing the ability to tell 5.1 from stereo costs more than losing a
/// rare flag. Copy, default and forced are not droppable at all -- they are
/// edited in place, and dropping a column would remove a cell the cursor stops
/// on.
pub const COLUMN_DROP_ORDER: [Column; 4] =
    [Column::Size, Column::Detail, Column::Tags, Column::Codec];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The reorder gutter. Not a cell: nothing to edit, it only marks.
    Grip,
    Copy,
    /// The type glyph, beside the type name.
    Glyph,
    Kind,
    Codec,
    Language,
    Default,
    Forced,
    Enabled,
    Detail,
    /// How many tags the track carries, and whether they are being copied.
    Tags,
    Size,
    Name,
}

impl Column {
    /// Whether this column's cell is edited in place. The cursor only stops on
    /// cells that are, so a horizontal move never lands somewhere inert.
    /// What the header calls it, and what it can be shortened to when the
    /// column after it has no room to be pushed along.
    pub fn caption(self) -> (&'static str, &'static str) {
        match self {
            Self::Grip | Self::Glyph => ("", ""),
            Self::Copy => ("cp", "c"),
            Self::Kind => ("type", "typ"),
            Self::Codec => ("codec", "cdc"),
            Self::Language => ("lang", "lg"),
            Self::Default => ("def", "d"),
            // "frc", not "force". The cell is three columns wide -- one mark,
            // with a blank each side -- and a five-letter caption over it either
            // hangs off the end or shoves the caption after it off its own
            // column. Three letters sit exactly over three columns, and the
            // header lines up with the table under it.
            Self::Forced => ("frc", "f"),
            Self::Enabled => ("enabled", "en"),
            Self::Detail => ("detail", "det"),
            // "tag", not "tags". Three characters over three columns, so the
            // caption is the width of the thing it names -- and with the spacer on
            // its left gone, a fourth character had nowhere to go but over the last
            // column of a size.
            Self::Tags => ("tag", "tag"),
            Self::Size => ("size", "sz"),
            Self::Name => ("name", "nm"),
        }
    }

    /// How far left this caption sits from its own column, when there is room
    /// for it. Negative moves it right.
    ///
    /// Set by eye, one column at a time, which is the honest way to record it:
    /// there is no rule here that survives contact with a real header. What is
    /// general is only that a caption may lean into slack the column before it
    /// is not using, and that leaning is clamped -- a caption never leaves the
    /// column it names, and never pushes the one before it.
    ///
    /// `name` stays flush: it is the widest column and the last, so there is
    /// nothing to gain and its caption would sit over the column before it.
    pub fn caption_lean(self) -> i32 {
        match self {
            // The first of the flags: its caption is three cells over a
            // one-cell tick, and leaning by one puts the tick under the middle of
            // the word -- measured at caption 55, tick 56. "def" then reads as far
            // from its tick as "frc" does from its own, and the pair only looks
            // like a pair when both are read the same way.
            //
            // Relative to its own column, not to what precedes it. An earlier note
            // here said it leaned into the slack the *codec* caption left, which
            // stopped being true when the description columns moved ahead of the
            // flags -- and the lean did not need changing, because it is clamped:
            // `tags` now sits before it with a caption wider than its column, so
            // there is no slack to lean into and the value makes no difference here.
            // Which is why the alignment is a test rather than a number set by eye.
            //
            // The whole run from the tag count rightwards leans one, together.
            //
            // Not one caption biting into another's slack -- that is what kept moving
            // the header, because whichever caption bit left it stole the room the
            // next one needed and the collision came out the far end as `name` two
            // columns right of the names. Leaning all five by the same one column
            // moves the run without changing the spacing inside it.
            Self::Tags | Self::Default | Self::Forced | Self::Language | Self::Name => 1,
            _ => 0,
        }
    }

    /// Whether the value sits in the middle of its cell rather than at the left
    /// of it.
    ///
    /// The toggles do: their cell is wider than their value so that the cursor
    /// has something to light up, and a mark pushed to one edge of that
    /// highlight looks like it belongs to the column next door.
    pub fn is_centred(self) -> bool {
        // The ticks, and the tag count. A count is one to three digits in a
        // three-cell column, so left-aligned it sat against the detail beside it and
        // read as part of it. `centred` puts an odd leftover on the right, so a single
        // digit is exactly centred and two lean left -- which is what the eye wants
        // when the column is this narrow.
        //
        // The tags *section* right-aligns its own count instead: there it is up to six
        // digits under a "qty" caption, and lining the units up is worth more than
        // sitting in the middle.
        matches!(
            self,
            Self::Copy | Self::Default | Self::Forced | Self::Enabled | Self::Tags
        )
    }

    /// Whether this column's value cannot fill its cell, so the cell has blank at
    /// both ends whatever is in it.
    ///
    /// The ticks: one character in three cells. Not the tag count, which is centred
    /// but can be three digits wide in a three-cell column -- and a gap dropped in
    /// front of *that* runs it into the column before.
    pub fn carries_its_own_margins(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::Default | Self::Forced | Self::Enabled | Self::Tags
        )
    }

    pub fn is_editable(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::Language | Self::Default | Self::Forced | Self::Enabled | Self::Name
        )
    }

    /// Which property this column shows, when it shows one.
    ///
    /// `copy` is not a `merge.setTrack` property -- keeping or dropping a row is
    /// `merge.setCopy`, a different call with rules of its own -- but it is a
    /// column, and the most useful one to edit in bulk: dropping every tags row is
    /// one pass down a file rather than a dozen keystrokes. See
    /// `document::the_copy_column` for how it is described without lying about
    /// the schema.
    pub fn property(self) -> Option<&'static str> {
        match self {
            Self::Copy => Some("copy"),
            Self::Language => Some("language"),
            Self::Name => Some("name"),
            Self::Default => Some("default"),
            Self::Forced => Some("forced"),
            Self::Enabled => Some("enabled"),
            _ => None,
        }
    }

    /// Whether this kind of row can be edited in this column.
    ///
    /// The column owns this presentation rule so the protocol model does not
    /// need to know that the TUI has columns. Both navigation and drawing ask
    /// this one function, keeping reachability and the editable lane aligned.
    pub fn is_editable_for(self, track: &crate::model::Track) -> bool {
        if !self.is_editable() {
            return false;
        }

        if !track.is_stream() {
            return self == Self::Copy;
        }

        // Forced display, only where it says something. mkvmerge takes it on
        // audio and video too and this front-end does not offer it there: the
        // flag means "play this whatever the preferences say", which is a
        // subtitle idea -- the foreign-language sign in an otherwise English
        // film. Offered on every row it is a column of cells nobody should
        // touch, and a cursor stop on each of them.
        //
        // Unless the file already says so, and then it stays editable wherever
        // it is set. A flag you can see and cannot clear is worse than a flag
        // you can set by mistake, and it is also the only way the front-end
        // stays honest about a file it did not write.
        //
        // Presentation, not a merge rule: the core still accepts it on any
        // stream, `merge.trackSchema` still says so, and nothing here decides
        // what mkvmerge would do. See the divergence note in the README.
        if self == Self::Forced {
            return (track.kind == "subtitles")
                || track.stream().is_some_and(|stream| stream.forced());
        }

        true
    }
}

/// The columns that fit in `width`, in display order.
///
/// `Name` is always last and always present: it takes whatever is left, and a
/// table with no name column is a list of near-identical rows.
impl Layout {
    /// The columns of the track table at this width, for this tags treatment.
    ///
    /// The treatment decides whether the tags column exists; its width only says
    /// how wide it is when it does. Deciding that here rather than at each call
    /// site is what stops the two disagreeing -- a column drawn but not
    /// hit-tested, or hit-tested but not drawn.
    /// The same layout with its narrow columns sized to the file in hand.
    ///
    /// A language is a BCP 47 tag, not three letters: `eng` is typical, `pt-BR`
    /// and `zh-Hans-CN` are legal, and mkvtoolnix writes whichever the file
    /// says. Sizing for the worst case spends columns on every file to be ready
    /// for one; sizing for the common case truncates the file that has one. So
    /// neither: the column is as wide as the widest value actually present, and
    /// most files pay three.
    ///
    /// The same reasoning covers the tag count and the type word.
    pub fn fitted(&self, state: &crate::model::State) -> Self {
        let widest = |measure: fn(&crate::model::Track) -> usize| {
            state
                .tracks
                .iter()
                .map(measure)
                .max()
                .unwrap_or(0)
                .min(u16::MAX as usize) as u16
        };

        let mut columns = self.columns.clone();

        // The tag's own room, plus the cell the seam takes. Added before the clamp,
        // or a five-character tag lands in a five-wide column and the bar eats its
        // last letter -- which is what `pt-BR` did.
        columns.language = (widest(|track| {
            track
                .stream()
                .map_or(0, |stream| display_width(stream.language()))
        }) + BAR)
            .clamp(MINIMUM_LANGUAGE, MAXIMUM_LANGUAGE);
        // Only the rows this table draws. Under the stacked treatment the tags
        // rows are a second table with columns of its own, so sizing this one
        // for "global-tags" would spend four columns of every row on a word that
        // never appears in it.
        // Only the rows this table draws, and of those only the ones with a
        // codec beside them. A chapters row's codec cell is empty, so its longer
        // word spills into it rather than setting the width for every row --
        // see `row_for`, which does the spilling.
        let in_the_table =
            |track: &crate::model::Track| !(self.tags.in_a_cell() && track.is_tags_row());
        columns.kind = state
            .tracks
            .iter()
            .filter(|track| in_the_table(track) && track.is_stream())
            .map(|track| display_width(&track.kind_cell()).min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0)
            .clamp(3, self.columns.kind);
        // Only what this column can draw: the count of a *track's* tags row. It was
        // measured over every row's `entries`, which counts a chapters row's too --
        // so a file with chapters and no tags sized this column for a number it never
        // shows.
        //
        // Three at the least, so a single digit sits centred in a stable column
        // instead of the width shifting between files. Nothing at all when no track
        // carries tags: a column of blanks with a caption over it is four cells
        // saying there is nothing to say, and zero hides it the way the grip's zero
        // does.
        let counted = state
            .tracks
            .iter()
            .filter(|track| track.is_tags_row())
            .filter_map(|track| track.entries())
            .map(|entries| entries.to_string().len().min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0);

        columns.tags = match counted {
            0 => 0,
            counted => counted.max(MINIMUM_TAGS).min(self.columns.tags),
        };

        // And the detail column, which is the widest of the narrow ones and so
        // the one with the most to give back. A file of stereo audio needs
        // "stereo 44.1k"; the sixteen columns reserved for it were sized for a
        // resolution with a bit depth after it, which most files do not have.
        // Only the rows this table draws, which `kind` was already careful about and
        // this was not. Under the stacked and sub treatments a tags row is a second
        // table with columns of its own -- its count appears there under `qty` -- so
        // measuring it here sized this column for a string that never appears in it.
        // A file with a short audio detail and a tags row of 123456 entries got a
        // fourteen-column detail cell to draw the word "stereo" in.
        columns.detail = state
            .tracks
            .iter()
            .filter(|track| in_the_table(track))
            .map(|track| display_width(&state.detail_of(track)).min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0)
            .min(self.columns.detail);

        Self {
            columns,
            ..self.clone()
        }
    }

    pub fn columns_for(&self, width: u16) -> Vec<(Column, u16)> {
        let mut columns = self.columns.clone();
        if !self.tags.in_a_cell() {
            columns.tags = 0;
        }
        columns_for_width(&columns, width)
    }
}

/// Four, so the everyday three-letter tags have a blank each side: `eng` hard
/// against the flag before it read as part of them.
const MINIMUM_LANGUAGE: u16 = 4 + BAR;

/// The least the tag count is drawn in, so a single digit sits centred in a column
/// that does not change width from one file to the next.
const MINIMUM_TAGS: u16 = 3;
/// And five at most. `en-NZ` fits; `zh-Hans-CN` elides to `zh-H…`, which is
/// still recognisable as a language and does not spend a whole table on one
/// row's curiosity. The padding is what goes first: a column carrying a long
/// tag has no room to spare for air.
const MAXIMUM_LANGUAGE: u16 = LONGEST_TAG + BAR;

/// The most of a tag that is ever drawn. `zh-Hans-CN` is legal and elides to `zh-H…`.
const LONGEST_TAG: u16 = 5;

/// The column a seam takes out of the cell it sits in.
///
/// The language column carries one -- it is the last cell of the editable run, and
/// `name` follows it -- so its width is a content width *plus* this. Without it the
/// bar took the last character of a tag that filled the column: `pt-BR` read as
/// `pt-B`.
const BAR: u16 = 1;

/// The blank column between two cells, which belongs to neither.
///
/// One, except where a toggle meets text.
///
/// A toggle is three columns wide for a one-character value -- the cursor stops
/// on it and lights the cell up, and a highlight one column across reads as a
/// stray mark rather than as a control. So it arrives with a blank of its own on
/// the left, and inserting another is a second blank doing the first one's job.
///
/// Only on its left, and only where what precedes it is read-only. On the
/// right the gap stays: `⋮ ✓ ▣` closes up where `✓ ▣` would run the tick into
/// the glyph. That asymmetry is not a principle, it is what looked right --
/// like `caption_lean`, and recorded as such.
///
/// Two cells the cursor can stop on always keep a blank between them -- `def`
/// and `force`, `force` and `lang` -- because the cursor lights a whole cell,
/// and two lit cells with nothing between them read as one control rather than
/// as two stops.
///
/// The one place this answer lives: the renderer, the captions and the
/// hit-testing all ask here.
pub fn gap_between(before: Column, after: Column) -> u16 {
    // No blank between the flags and the language. The bar that separates them
    // lives in the last column of the cell before it, on that cell's own grey.
    if barred_after(before, after) {
        return 0;
    }

    // Nor between the copy tick and the type glyph. The tick's column is centred
    // and three wide, so it already ends in a blank; a gap on top of that put two
    // spaces there and left the glyph looking adrift from the row it belongs to.
    if matches!((before, after), (Column::Copy, Column::Glyph)) {
        return 0;
    }

    // A gap before the first flag, whatever precedes it. This is the boundary the
    // column order is built around -- what the stream *is* on the left, what has
    // been *decided* about it on the right -- and it earns a column.
    //
    // It also makes the flag captions stable. Captions are centred over runs of
    // columns with no gap between them, so without this the flags shared a run with
    // whatever sat to their left, and "def" moved off its own tick whenever that
    // neighbour changed width. It moved three times in one afternoon: once when the
    // description columns came forward, once when tags and size swapped, and once
    // when the tag count widened to three.
    if matches!(after, Column::Default) {
        return 1;
    }

    // A cell that carries its own margins needs no gap in front of it. Asked of
    // that rather than of `is_centred`, which is about where the *value* sits: the
    // two were one predicate, and centring the tag count then closed the gap before
    // it -- shifting every column after it one place and taking the flag captions off
    // their ticks. A tick is one character in three cells and so has margins built
    // in; a three-digit count in three cells has none.
    if after.carries_its_own_margins() && !before.is_editable() {
        0
    } else {
        1
    }
}

/// Whether `before` carries the bar in its last column.
pub fn barred_after(before: Column, after: Column) -> bool {
    // Only where both sides carry the editable lane. The bar reads as the seam
    // between two grey cells; against a plain column it is a mark standing on
    // its own, which says nothing.
    //
    // A pairing between *columns*: whether either is editable on the row being
    // drawn is asked separately, by the renderer, of both of them.
    matches!(
        (before, after),
        (Column::Default, Column::Forced)
            | (Column::Forced, Column::Language)
            | (Column::Language, Column::Name)
    )
}

/// Where each shown column starts, relative to the left of the table.
///
/// The one place this arithmetic lives. It was in four -- the renderer, the
/// captions, the hit-testing and the tests that check the first two agree with
/// the third -- and a gap that is not always one would have had to be taught to
/// all of them separately.
pub fn starts_of(shown: &[(Column, u16)]) -> Vec<u16> {
    let mut starts = Vec::with_capacity(shown.len());
    let mut at = 0;

    for (index, (column, width)) in shown.iter().enumerate() {
        if let Some((before, _)) = index.checked_sub(1).map(|previous| shown[previous]) {
            at += gap_between(before, *column);
        }

        starts.push(at);
        at += width;
    }

    starts
}

/// How wide a column is asked to be. One mapping, so a column added to the
/// layout cannot be sized in one place and costed in another.
fn width_of(columns: &Columns, column: Column) -> u16 {
    match column {
        Column::Grip => columns.grip,
        Column::Copy => columns.copy,
        Column::Glyph => columns.glyph,
        Column::Kind => columns.kind,
        Column::Codec => columns.codec,
        Column::Language => columns.language,
        Column::Default => columns.default_flag,
        Column::Forced => columns.forced_flag,
        Column::Enabled => columns.enabled_flag,
        Column::Detail => columns.detail,
        Column::Tags => columns.tags,
        Column::Size => columns.size,
        Column::Name => columns.name,
    }
}

pub fn columns_for_width(columns: &Columns, width: u16) -> Vec<(Column, u16)> {
    const GAP: u16 = 1;
    const NAME_MINIMUM: u16 = 6;

    // Enabled is not here and not in the drop order: hidden for now. It is a
    // flag written into the output file rather than a decision about the merge,
    // it is on for essentially every track, and the properties pane still shows
    // it for the track under the cursor.
    let mut shown = vec![
        Column::Grip,
        Column::Copy,
        Column::Glyph,
        Column::Kind,
        Column::Language,
        Column::Default,
        Column::Forced,
    ];
    // Measured rather than added up by hand, because the gap between two
    // toggles is not the gap between anything else and a total that assumed one
    // width for every gap would reserve a column the renderer never draws.
    let with_widths: Vec<(Column, u16)> = shown
        .iter()
        .map(|column| (*column, width_of(columns, *column)))
        .collect();
    let mut used: u16 = starts_of(&with_widths).last().copied().unwrap_or(0)
        + with_widths.last().map_or(0, |(_, width)| *width)
        + GAP
        + NAME_MINIMUM;

    // Added in reverse drop order, so the first to go is the last to arrive.
    for candidate in COLUMN_DROP_ORDER.iter().rev() {
        let cost = width_of(columns, *candidate) + GAP;

        // A column of no width is not a column. The tags column is zero unless
        // its treatment asks for it, and adding it anyway would spend a gap on
        // nothing.
        if cost == GAP {
            continue;
        }

        // Stop at the first that does not fit, rather than skipping it and
        // taking something narrower from further down. Skipping made a small
        // low-priority column beat a wider high-priority one -- the size column
        // was dropped while "enabled", which is deliberately the first thing
        // that should go, survived by being three columns narrower.
        if used + cost > width {
            break;
        }

        shown.push(*candidate);
        used += cost;
    }

    // Display order, not the order they were added.
    let order = [
        Column::Grip,
        Column::Copy,
        Column::Glyph,
        Column::Kind,
        Column::Codec,
        // What the stream *is*, all together and next to the codec: AC-3, then
        // "5.1 48k", then how big it is, then whether it carries tags. Four facts of
        // one kind, read left to right, none of them editable.
        //
        // They used to sit after the flags and the language, which split the reading
        // in two -- codec, then a detour through three ticks and a tag, then back to
        // what the codec was about.
        //
        // Tags after the size and not before it. Before was tried: it saves a column,
        // because the tag cell is two wide and takes the slack the size caption
        // leaves, and it reads worse -- a count of tags between a channel layout and
        // a number of megabytes breaks a run of three things that belong together.
        //
        Column::Detail,
        Column::Size,
        Column::Tags,
        // And then what has been *decided* about it. The flags are what you scan a
        // list for -- which audio track is the default, which subtitles are forced --
        // and they are cells the cursor stops on, so they sit with the language, which
        // is the other thing you set. Description first, decisions after.
        Column::Default,
        Column::Forced,
        Column::Language,
    ];
    let mut result: Vec<(Column, u16)> = order
        .iter()
        .filter(|column| shown.contains(column))
        .map(|column| (*column, width_of(columns, *column)))
        .collect();

    // Measured, not one gap per column: some gaps are zero, and charging for
    // them left the name column short by exactly the number of gaps that were
    // not there -- which showed up as unused columns against the pane's right
    // border.
    let fixed_total: u16 = starts_of(&result).last().copied().unwrap_or(0)
        + result.last().map_or(0, |(_, width)| *width)
        + result
            .last()
            .map_or(0, |(column, _)| gap_between(*column, Column::Name));
    let name_width = if columns.name > 0 {
        columns.name
    } else {
        width.saturating_sub(fixed_total).max(NAME_MINIMUM)
    };
    result.push((Column::Name, name_width));

    result
}

impl Default for Layout {
    /// The values a first run gets. Chosen to be legible in an 80x24 terminal,
    /// which is the smallest size worth supporting.
    fn default() -> Self {
        Self {
            // Four rows of files plus the caption row and two borders.
            files_height: 5,
            editor_position: EditorPosition::Right,
            editor_width: 31,
            editor_height: 9,
            log_height: 0,
            borders: BorderStyle::Plain,
            tracks_header: HeaderStyle::Rule,
            header: HeaderStyle::Underline,
            gutter: 0,
            scroll_off: 2,
            columns: Columns::default(),
            tags: TagsTreatment::Stacked,
        }
    }
}

/// The rectangles a frame is drawn into. Named rather than positional so adding
/// a pane does not silently shift the meaning of an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panes {
    pub files: Option<Rect>,
    pub tracks: Rect,
    pub editor: Option<Rect>,
    pub log: Option<Rect>,
    pub status: Rect,
}

impl Layout {
    /// Divides a terminal-sized rectangle into panes.
    ///
    /// The rules that make this survive a small terminal, in order of priority:
    /// the status bar always gets its row, the track table is never squeezed
    /// below [`MINIMUM_TRACKS_HEIGHT`], and anything that cannot fit is dropped
    /// entirely rather than rendered one row tall. A pane too small to read is
    /// worse than no pane, because it costs the space that would have made
    /// something else readable.
    pub fn split(&self, area: Rect) -> Panes {
        const MINIMUM_TRACKS_HEIGHT: u16 = 3;
        // Two rows where there is room for two. One could not hold the hints --
        // they were dropped off the right, silently, so which keys existed
        // depended on how wide the terminal was, and a bar that hides the key
        // you are hunting for is worse than a row of screen.
        //
        // One row on a short terminal, because at that size the row costs a row
        // of the list, and a list with nothing in it discovers nothing either.
        let status_height = if area.height >= 12 { 2 } else { 1 };

        // The status bar comes off the bottom first and unconditionally: without
        // it there is no way to discover any key.
        let (body, status) = if area.height > status_height {
            let rows = RatatuiLayout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(0), Constraint::Length(status_height)])
                .split(area);
            (rows[0], rows[1])
        } else {
            (Rect { height: 0, ..area }, area)
        };

        let mut remaining = body;

        // Give the open log room for at least one line inside its borders.
        const MINIMUM_LOG_HEIGHT: u16 = 3;
        let keep =
            MINIMUM_TRACKS_HEIGHT + self.with_gutter(self.log_height.min(MINIMUM_LOG_HEIGHT));
        let files = self.take_from_top(&mut remaining, self.files_height, keep);
        let log_height = self.log_height.min(
            remaining
                .height
                .saturating_sub(MINIMUM_TRACKS_HEIGHT + self.gutter),
        );
        let log = if log_height >= MINIMUM_LOG_HEIGHT {
            self.take_from_bottom(&mut remaining, log_height, MINIMUM_TRACKS_HEIGHT)
        } else {
            None
        };

        let (tracks, editor) = match self.editor_position {
            EditorPosition::Hidden => (remaining, None),

            EditorPosition::Right => {
                // Splitting sideways only helps if both halves stay usable.
                let minimum_tracks_width = self.minimum_tracks_width();
                if remaining.width >= self.editor_width + minimum_tracks_width {
                    let columns = RatatuiLayout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Min(0), Constraint::Length(self.editor_width)])
                        .split(remaining);
                    (columns[0], Some(columns[1]))
                } else {
                    // Too narrow: fall back to the bottom rather than shrinking
                    // the editor into uselessness.
                    let stacked = self.stacked_editor_height(remaining.height);
                    let editor =
                        self.take_from_bottom(&mut remaining, stacked, MINIMUM_TRACKS_HEIGHT);
                    (remaining, editor)
                }
            }

            EditorPosition::Bottom => {
                let stacked = self.stacked_editor_height(remaining.height);
                let editor = self.take_from_bottom(&mut remaining, stacked, MINIMUM_TRACKS_HEIGHT);
                (remaining, editor)
            }
        };

        Panes {
            files,
            tracks,
            editor,
            log,
            status,
        }
    }

    /// How many rows the editor may take when it sits *below* the table rather
    /// than beside it.
    ///
    /// Side by side they do not compete, so `editor_height` is taken as asked.
    /// Stacked they do, and the table is the surface you work in -- it holds
    /// every track, while the editor holds one track's fields. So the editor
    /// never takes more than half of what the two share. Without this rule a
    /// 60x20 terminal gave the editor nine rows and the table three, which
    /// showed three of eight tracks.
    fn stacked_editor_height(&self, shared: u16) -> u16 {
        self.editor_height.min(shared / 2)
    }

    /// The narrowest the track table is still worth having beside an editor.
    ///
    /// Deliberately generous: it includes the codec, because a table narrow
    /// enough to drop that has stopped being the thing you scan. Below this the
    /// editor moves underneath and the table gets the full width instead.
    fn minimum_tracks_width(&self) -> u16 {
        let c = &self.columns;
        c.grip
            + c.copy
            + c.glyph
            + c.kind
            + c.codec
            + c.language
            + c.default_flag
            + c.forced_flag
            + 6
            + 9
    }

    fn take_from_top(&self, remaining: &mut Rect, height: u16, keep: u16) -> Option<Rect> {
        let height = self.with_gutter(height);
        if height == 0 || remaining.height < height + keep {
            return None;
        }

        let taken = Rect {
            height,
            ..*remaining
        };
        remaining.y += height;
        remaining.height -= height;
        Some(Rect {
            height: height - self.gutter,
            ..taken
        })
    }

    fn take_from_bottom(&self, remaining: &mut Rect, height: u16, keep: u16) -> Option<Rect> {
        let height = self.with_gutter(height);
        if height == 0 || remaining.height < height + keep {
            return None;
        }

        remaining.height -= height;
        Some(Rect {
            y: remaining.y + remaining.height + self.gutter,
            height: height - self.gutter,
            ..*remaining
        })
    }

    fn with_gutter(&self, height: u16) -> u16 {
        if height == 0 {
            0
        } else {
            height + self.gutter
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_detail_column_is_sized_by_what_this_table_draws() {
        // Under the stacked and sub treatments a tags row is a second table with
        // columns of its own, and its count appears there under `qty`. Measuring it
        // here sized this column for a string that never appears in it: a file with a
        // short audio detail and a tags row of 123456 entries got a fourteen-column
        // detail cell to draw the word "stereo" in.
        let state: crate::model::State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","properties":{"audio_channels":2}},
                          {"id":"t1","type":"tags","file":"f0","trackId":0,"entries":123456}]}"#,
        )
        .expect("a state");

        // The fixture has to be one where the two answers differ, or this passes
        // whatever the code does.
        assert_eq!(state.detail_of(&state.tracks[0]), "stereo");
        assert_eq!(state.detail_of(&state.tracks[1]), "123456 entries");

        let stacked = Layout {
            tags: TagsTreatment::Stacked,
            ..Layout::default()
        }
        .fitted(&state);
        assert_eq!(
            stacked.columns.detail, 6,
            "sized for a row drawn in another table"
        );

        // And under `rows`, where a tags row really is a peer in this table, its
        // detail is this table's business again.
        let rows = Layout {
            tags: TagsTreatment::Rows,
            ..Layout::default()
        }
        .fitted(&state);
        assert_eq!(
            rows.columns.detail, 14,
            "a row this table draws was not measured"
        );
    }

    #[test]
    fn a_tag_count_is_never_elided() {
        // Three digits fit, which is every count anybody has. A fourth does not, and
        // the answer is the tags glyph rather than a cut number: `fit` turned 517 into
        // `5…` and 4096 into `40…`, and an elided number is not a short value, it is a
        // wrong one -- `5…` reads as five.
        //
        // The exact count is one row below, in the tags section, where there is room.
        for (count, expected) in [
            (3u64, "3"),
            (42, "42"),
            (517, "517"),
            (4096, "\u{2317}"),
            (123456, "\u{2317}"),
        ] {
            let state: crate::model::State = serde_json::from_str(&format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                    "tracks":[{{"id":"t0","type":"audio","file":"f0","trackId":0,"codec":"AC-3",
                                "properties":{{"audio_channels":2}}}},
                              {{"id":"t1","type":"tags","file":"f0","trackId":0,"entries":{count}}}]}}"#
            ))
            .expect("a state");

            let layout = Layout {
                tags: TagsTreatment::Stacked,
                ..Layout::default()
            };
            let text = crate::preview::render_to_text(&state, &layout.fitted(&state), 100, 14);
            let row = text
                .lines()
                .find(|line| line.contains("audio") && line.contains('\u{22ee}'))
                .expect("the audio row");

            assert!(
                row.contains(expected),
                "a count of {count} should read {expected:?}:\n{row}"
            );
            assert!(
                !row.contains('\u{2026}'),
                "a count of {count} was elided:\n{row}"
            );

            // Centred in its three cells, with an odd leftover on the right: a single
            // digit sits in the middle and two lean left. Left-aligned it sat against
            // the detail column and read as part of it.
            if expected.chars().count() < 3 {
                let padded = format!(" {expected} ");
                let leaning = format!(" {expected}");

                assert!(
                    row.contains(&padded) || row.contains(&leaning),
                    "a count of {count} is not centred in its column:\n{row}"
                );
            }
        }
    }

    #[test]
    fn a_flag_caption_sits_over_the_tick_it_names() {
        // The flags are cells the cursor stops on and a pair the eye reads together,
        // so "def" has to sit over its own tick and "frc" over its own -- otherwise
        // the two read as belonging to different columns.
        //
        // Captions are laid out in groups of adjacent columns and centred over the
        // run, so which column *precedes* a flag changes where its caption lands.
        // That is why this is a test and not an eyeballed constant: moving the
        // description columns ahead of the flags shifted "def" two cells off its
        // tick, and nothing would have said so.
        for width in [80u16, 100, 120, 140, 180] {
            let text = crate::preview::render_to_text(
                &crate::preview::sample_state(),
                &Layout::default(),
                width,
                24,
            );
            let lines: Vec<&str> = text.lines().collect();

            let Some(header) = lines.iter().find(|line| line.contains("def")) else {
                continue;
            };
            let row = lines
                .iter()
                .find(|line| line.contains("5.1 48k"))
                .expect("the audio row");

            let at = |text: &str, needle: &str| {
                text.chars()
                    .collect::<Vec<_>>()
                    .windows(needle.chars().count())
                    .position(|window| window.iter().collect::<String>() == needle)
            };

            let caption = at(header, "def").expect("a def caption");
            let tick = at(row, "D").expect("a default tick");

            // The tick belongs *under the word*, which is the property that makes the
            // caption name its own column. Not under the middle of it: the flag
            // captions lean one column left along with the rest of the run from the
            // tag count rightwards, and the tick is right-aligned against the seam,
            // so it lands on the word's last letter rather than its middle. Asserting
            // the middle pinned a lean rather than the thing the lean is for -- and it
            // is why every change to a neighbouring column turned into a hunt for a
            // new constant.
            assert!(
                (caption..caption + "def".len()).contains(&tick),
                "at {width} columns the default tick is not under its caption\n{header}\n{row}"
            );
        }
    }

    /// One track, as the core describes it.
    fn track(kind: &str, forced: bool) -> crate::model::Track {
        serde_json::from_str(&format!(
            r#"{{"id":"t0","type":"{kind}","copy":true,"enabled":true,"forced":{forced},"properties":{{}}}}"#
        ))
        .expect("the fixture should parse")
    }

    #[test]
    fn forced_is_offered_where_it_says_something() {
        // mkvmerge takes the flag on audio and video too, and this front-end does
        // not offer it there. It means "play this whatever the preferences say",
        // which is a subtitle idea -- the foreign-language sign in an otherwise
        // English film -- and a column of cells nobody should touch is a cursor
        // stop on every row for the sake of the rare one.
        assert!(
            Column::Forced.is_editable_for(&track("subtitles", false)),
            "subtitles are what it is for"
        );
        assert!(!Column::Forced.is_editable_for(&track("audio", false)));
        assert!(!Column::Forced.is_editable_for(&track("video", false)));

        // Unless the file already says so. A flag you can see and cannot clear is
        // worse than one you can set by mistake, and this is also the only way the
        // front-end stays honest about a file it did not write.
        assert!(
            Column::Forced.is_editable_for(&track("audio", true)),
            "a set flag must be clearable"
        );
        assert!(Column::Forced.is_editable_for(&track("video", true)));

        // Per row, deliberately, and not per session: one file carrying a forced
        // audio track does not unlock the flag on every other track on screen.
        // That rule would make a cell's behaviour depend on a file elsewhere in
        // the list, and closing that file would take the cell away again.
        assert!(
            !Column::Forced.is_editable_for(&track("audio", false)),
            "a neighbour's flag is not this row's"
        );

        // Nothing else moved. This is one column's presentation rule, not a new
        // idea about which rows can be edited.
        for column in [
            Column::Copy,
            Column::Language,
            Column::Default,
            Column::Name,
        ] {
            assert!(
                column.is_editable_for(&track("audio", false)),
                "{column:?} stopped being editable"
            );
        }

        // And a row that is not a stream still offers only its one bit, which is
        // the rule this sits inside.
        assert!(Column::Copy.is_editable_for(&track("chapters", false)));
        assert!(!Column::Default.is_editable_for(&track("chapters", false)));
        assert!(
            !Column::Forced.is_editable_for(&track("chapters", true)),
            "a chapters row has no flags to clear"
        );
    }

    fn area(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn editable_columns_are_a_property_of_the_tui_row() {
        let stream: crate::model::Track =
            serde_json::from_str(r#"{"id":"t0","type":"audio"}"#).expect("a stream");
        let chapters: crate::model::Track =
            serde_json::from_str(r#"{"id":"t1","type":"chapters"}"#).expect("chapters");

        assert!(Column::Copy.is_editable_for(&stream));
        assert!(
            Column::Copy.is_editable_for(&chapters),
            "every row has the copy bit"
        );
        assert!(Column::Name.is_editable_for(&stream));
        assert!(
            !Column::Name.is_editable_for(&chapters),
            "chapters have no name to edit"
        );
        assert!(
            !Column::Kind.is_editable_for(&stream),
            "display columns remain inert"
        );
    }

    #[test]
    fn the_status_bar_always_gets_its_row() {
        // Without it nothing is discoverable, so it is the one pane that is
        // never dropped -- and it takes a second row only where there is one to
        // spare, since on a short terminal that row comes out of the list.
        for height in 2..40 {
            let panes = Layout::default().split(area(80, height));
            let wanted = if height >= 12 { 2 } else { 1 };

            assert_eq!(panes.status.height, wanted, "at height {height}");
        }
    }

    #[test]
    fn panes_do_not_overlap_and_stay_inside_the_area() {
        let full = area(120, 40);
        let panes = Layout::default().split(full);

        let mut rows = vec![];
        for pane in [panes.files, panes.editor, panes.log].into_iter().flatten() {
            rows.push(pane);
        }
        rows.push(panes.tracks);
        rows.push(panes.status);

        for pane in &rows {
            assert!(
                pane.y >= full.y && pane.bottom() <= full.bottom(),
                "{pane:?} escapes {full:?}"
            );
            assert!(
                pane.x >= full.x && pane.right() <= full.right(),
                "{pane:?} escapes {full:?}"
            );
        }

        // The editor sits beside the tracks by default, so compare only the
        // panes that stack vertically.
        let mut stacked: Vec<Rect> = rows
            .iter()
            .filter(|r| r.x == full.x && r.width == full.width)
            .copied()
            .collect();
        stacked.sort_by_key(|r| r.y);
        for pair in stacked.windows(2) {
            assert!(
                pair[0].bottom() <= pair[1].y,
                "{:?} overlaps {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn a_narrow_terminal_moves_the_editor_below_instead_of_squashing_it() {
        let layout = Layout {
            editor_width: 40,
            ..Layout::default()
        };

        let wide = layout.split(area(120, 30));
        let editor = wide
            .editor
            .expect("the editor should fit beside the tracks");
        assert_eq!(editor.width, 40, "a wide terminal keeps it on the right");
        assert!(editor.x > wide.tracks.x, "and to the right of the tracks");

        // At 50 columns, 40 for the editor would leave 10 for the table.
        let narrow = layout.split(area(50, 30));
        let editor = narrow.editor.expect("the editor should still appear");
        assert_eq!(
            editor.width, narrow.tracks.width,
            "below, it takes the full width"
        );
        assert!(editor.y > narrow.tracks.y, "and sits under the tracks");
    }

    #[test]
    fn panes_are_dropped_rather_than_rendered_too_small_to_read() {
        // A one-row file list costs the row that would have made the track table
        // readable, and shows nothing useful in exchange.
        let panes = Layout::default().split(area(80, 8));
        assert!(
            panes.tracks.height >= 3,
            "the tracks pane must stay usable: {:?}",
            panes.tracks
        );

        let tiny = Layout::default().split(area(80, 5));
        assert!(
            tiny.files.is_none(),
            "the file list should be dropped at 5 rows, got {:?}",
            tiny.files
        );
    }

    #[test]
    fn a_stacked_editor_never_takes_more_than_half() {
        // The table holds every track; the editor holds one track's fields. When
        // they share vertical space the table has the stronger claim.
        let layout = Layout {
            editor_position: EditorPosition::Bottom,
            ..Layout::default()
        };

        for height in [14, 20, 30, 50] {
            let panes = layout.split(area(80, height));
            let editor = panes
                .editor
                .expect("the editor should appear at height {height}");

            assert!(
                panes.tracks.height >= editor.height,
                "at {height} rows the table got {} and the editor {}",
                panes.tracks.height,
                editor.height
            );
        }
    }

    #[test]
    fn a_side_by_side_editor_takes_the_width_it_asked_for() {
        // Beside the table they do not compete for the same dimension, so the
        // halving rule must not apply here.
        let panes = Layout {
            editor_width: 30,
            ..Layout::default()
        }
        .split(area(140, 30));
        assert_eq!(panes.editor.expect("should fit").width, 30);
    }

    #[test]
    fn zero_height_hides_a_pane() {
        let layout = Layout {
            files_height: 0,
            log_height: 0,
            ..Layout::default()
        };
        let panes = layout.split(area(80, 24));
        assert!(panes.files.is_none());
        assert!(panes.log.is_none());
    }

    #[test]
    fn hiding_the_editor_gives_its_space_to_the_tracks() {
        let with = Layout::default().split(area(100, 30));
        let without = Layout {
            editor_position: EditorPosition::Hidden,
            ..Layout::default()
        }
        .split(area(100, 30));

        assert!(without.editor.is_none());
        assert!(
            without.tracks.width > with.tracks.width,
            "the table should widen"
        );
    }

    #[test]
    fn a_gutter_costs_a_row_per_pane_but_does_not_move_the_status_bar() {
        let tight = Layout {
            gutter: 0,
            ..Layout::default()
        }
        .split(area(80, 24));
        let airy = Layout {
            gutter: 1,
            ..Layout::default()
        }
        .split(area(80, 24));

        assert_eq!(tight.status, airy.status, "the status bar is unaffected");
        assert!(
            airy.tracks.height < tight.tracks.height,
            "the gutter has to come from somewhere: {} vs {}",
            airy.tracks.height,
            tight.tracks.height
        );
    }

    #[test]
    fn the_name_column_survives_every_width() {
        // The bug a rendering caught and the tests had not: fixed columns adding
        // up to more than the pane leaves nothing for the name, and two tracks
        // called "Surround" and "Stereo" become indistinguishable.
        let columns = Columns::default();

        for width in [30, 40, 50, 64, 80, 100, 200] {
            let shown = columns_for_width(&columns, width);
            let (last, name_width) = *shown.last().unwrap();

            assert_eq!(
                last,
                Column::Name,
                "the name column must come last at width {width}"
            );
            assert!(
                name_width >= 6,
                "the name column starved to {name_width} at width {width}"
            );
        }
    }

    #[test]
    fn the_identifying_columns_are_never_dropped() {
        // At any width you can still see whether a track is copied, what kind it
        // is, and its language -- which is the whole job when tagging.
        for width in [20, 30, 45, 100] {
            let shown: Vec<Column> = columns_for_width(&Columns::default(), width)
                .into_iter()
                .map(|(c, _)| c)
                .collect();

            for essential in [
                Column::Copy,
                Column::Kind,
                Column::Language,
                Column::Default,
                Column::Name,
            ] {
                assert!(
                    shown.contains(&essential),
                    "{essential:?} dropped at width {width}"
                );
            }
        }
    }

    #[test]
    fn a_narrow_column_never_jumps_the_queue() {
        // Priority is strict: if the next column in order does not fit, nothing
        // behind it gets in either. Otherwise a three-column flag beats an
        // eight-column size purely by being small, which inverts the order the
        // drop list exists to express.
        let columns = Columns::default();

        for width in 40..140 {
            let shown: Vec<Column> = columns_for_width(&columns, width)
                .into_iter()
                .map(|(c, _)| c)
                .collect();
            let optional: Vec<Column> = COLUMN_DROP_ORDER
                .iter()
                .rev()
                .copied()
                .filter(|column| shown.contains(column))
                .collect();

            let expected: Vec<Column> = COLUMN_DROP_ORDER
                .iter()
                .rev()
                .copied()
                .take(optional.len())
                .collect();
            assert_eq!(
                optional, expected,
                "at width {width} the optional columns skipped one"
            );
        }
    }

    #[test]
    fn the_language_column_follows_the_value() {
        // It is refitted from the state on every frame, so editing a language
        // from "en" to "en-NZ" widens the column on the next one. That is the
        // point of fitting rather than reserving: a table of three-letter tags
        // does not pay for the one file that carries a script and a region.
        let of = |language: &str| {
            let json = format!(
                r#"{{"tracks":[{{"id":"t0","type":"audio","codec":"AC-3","language":"{language}"}}],"files":[]}}"#
            );
            let state: crate::model::State = serde_json::from_str(&json).expect("a state");

            Layout::default().fitted(&state).columns.language
        };

        // Widths here are the tag's room *plus* the cell the seam takes: this is the
        // last column of the editable run, so it carries the bar that separates it
        // from the name.
        //
        // Four of content is the floor, so the everyday tags get a blank each side.
        assert_eq!(of("en"), 4 + 1);
        assert_eq!(of("und"), 4 + 1);

        // And five the ceiling. `en-NZ` fits exactly, which is where the padding goes:
        // a column carrying a long tag has no air to spare. The bar still has its own
        // cell, or it would take the `Z` -- which is what it did before the column
        // learned to grow for it.
        assert_eq!(of("en-NZ"), 5 + 1);

        // Past that the value elides rather than the column growing further.
        assert_eq!(of("zh-Hans-CN"), 5 + 1);
    }

    #[test]
    fn the_columns_fill_the_width_exactly() {
        // The name column takes whatever is left, so "whatever is left" has to
        // be measured with the gaps that are actually drawn. Charging one gap
        // per column when some of them are zero left the table short of its own
        // right border by the number of gaps that were not there.
        let columns = Columns::default();

        for width in 60u16..240 {
            let shown = columns_for_width(&columns, width);
            let starts = starts_of(&shown);
            let filled =
                starts.last().copied().unwrap_or(0) + shown.last().map_or(0, |(_, width)| *width);

            // Below the minimum the name column stops shrinking and the table
            // overflows instead, which is the deliberate floor rather than slack.
            assert!(
                filled >= width || shown.last().is_some_and(|(_, name)| *name <= 6),
                "{width} columns leaves {} unused",
                width - filled
            );
            assert!(
                filled <= width || width < 70,
                "{width} columns overflows to {filled}"
            );
        }
    }

    #[test]
    fn a_wide_table_shows_everything_and_a_narrow_one_drops_in_order() {
        let columns = Columns::default();

        let wide: Vec<Column> = columns_for_width(&columns, 200)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert!(
            wide.contains(&Column::Codec)
                && wide.contains(&Column::Detail)
                && wide.contains(&Column::Size)
        );
        assert!(
            !wide.contains(&Column::Enabled),
            "enabled is hidden for now, at any width"
        );

        // Narrow enough that exactly one optional column fits. Derived rather
        // than written down: a fixed number goes stale the moment a column
        // changes width, which is how this test broke when the flag columns
        // grew to fit their captions.
        let narrowest = (30..200)
            .map(|width| (width, columns_for_width(&columns, width)))
            .find(|(_, shown)| shown.iter().any(|(column, _)| *column == Column::Codec))
            .map(|(width, _)| width)
            .expect("the codec column should fit at some width");

        let narrow: Vec<Column> = columns_for_width(&columns, narrowest)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert!(
            narrow.contains(&Column::Codec),
            "codec survives longest: {narrow:?}"
        );
        assert!(
            narrow.contains(&Column::Default),
            "the editable tick columns always fit: {narrow:?}"
        );
        assert!(
            narrow.contains(&Column::Forced),
            "the editable tick columns always fit: {narrow:?}"
        );
    }

    #[test]
    fn splitting_is_pure() {
        // Relied on by the snapshot tests and by --preview: the same numbers and
        // the same size must always give the same rectangles.
        let layout = Layout::default();
        assert_eq!(layout.split(area(100, 30)), layout.split(area(100, 30)));
    }
}
