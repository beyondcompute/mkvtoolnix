//! Drawing. A pure function of state plus layout.
//!
//! `render` takes `&State` and `&Layout` and mutates nothing. That is what makes
//! a frame snapshot-testable and what lets `--preview` produce the same picture
//! without a terminal: anything the renderer would want to compute and remember
//! (a scroll offset, say) is computed by the caller and passed in, or two runs
//! over the same state could differ by render history.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::{BorderStyle, Layout};
use crate::model::State;
use crate::theme::Theme;

pub use crate::app::Focus;
pub(crate) use crate::layout::display_width;

pub mod editor;
pub mod encode;
pub mod open;
pub mod files;
pub mod status;
pub mod tracks;

/// One entry in the hint bar.
///
/// A struct rather than a tuple because it grew a fourth field, and
/// `(&str, &str, bool, Scope)` is four things nobody can read at the call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub key: &'static str,
    pub label: &'static str,
    /// Whether pressing it right now would do anything.
    pub available: bool,
    pub scope: crate::app::Scope,
    /// Never dropped, however little room there is.
    ///
    /// Quitting, and only quitting. "I cannot get out" is the one thing a
    /// terminal program must never be, so its room is reserved before the
    /// others are laid out. Said here rather than assumed from position: the
    /// bar used to reserve room for whichever hint happened to be last, which
    /// was quit only because the keymap ended with it -- reordering the bar
    /// silently un-reserved it.
    pub essential: bool,
    /// What pressing it does, when it names one thing.
    ///
    /// `None` for a hint that stands for a pair -- "arrows move", "shift+K/J
    /// reorder". Those are legends for two keys and a click on one cannot say
    /// which was meant, so they are read rather than pressed.
    pub action: Option<crate::app::Action>,
}

/// Everything the renderer needs. Grouped into one struct so adding an input
/// does not mean changing the signature of every pane.
pub struct View<'a> {
    pub state: &'a State,
    pub layout: &'a Layout,
    pub theme: &'a Theme,
    pub focus: Focus,
    /// Index into [`crate::app::rows_of`], not `state.tracks`: synthetic and
    /// rearranged rows make those two numbering schemes differ. The caller is
    /// responsible for keeping it valid across a refresh.
    pub row_cursor: usize,
    pub file_cursor: usize,
    /// First row of each list to draw. Computed by the caller, like every other
    /// piece of render history -- two runs over the same state must not differ.
    pub track_offset: usize,
    pub file_offset: usize,
    /// First line of the properties pane to draw. Lines, not fields: the pane is
    /// wrapped text, and a field can be three rows tall.
    pub properties_offset: usize,
    /// Ids of files a scan is running on and has been for long enough to say so.
    pub measuring: Vec<String>,
    /// What the keyboard is doing. One value rather than a field per mode:
    /// two options can disagree, and a renderer reading one without asking which
    /// is how the output path came to be typed into a track's name.
    pub mode: &'a crate::app::Mode,
    /// How far a running mux has got. `state.muxing` says whether one is
    /// running; this only says how far, so a lost notification is a stale
    /// number rather than a bar that never goes away.
    pub progress: Option<u8>,
    /// How far a running re-encode has got, as the sidecar last said. `None`
    /// when nothing is encoding. Separate from `progress`: the two processes
    /// are separate, and one number for both would show the mux's percentage
    /// under the encoder's label the moment they overlapped.
    pub encoding: crate::app::Encoding,
    /// When the running mux started, for the estimate beside its bar.
    pub mux_pace: Option<crate::pace::Pace>,
    /// Whether the cell under the cursor would take a letter as text. From the
    /// application: the renderer says what is true, it does not work out what is.
    pub cell_takes_text: bool,
    /// Whether a track is being held by the pointer. The row it marks is the
    /// cursor row: a dragged track keeps the cursor, so there is no second
    /// position to carry and no way for the two to disagree.
    pub dragging: bool,
    /// Milliseconds since the application started, for anything that animates.
    /// Passed in rather than read here, so a frame stays a pure function of its
    /// inputs and a snapshot test still means something.
    pub elapsed_ms: u128,
    /// Which cell of the cursor's row is selected, when the table has one.
    pub cell: Option<crate::layout::Column>,
    /// Ids of tracks the next edit would apply to.
    pub selected: Vec<String>,
    /// Id of the file the row under the tracks cursor came from, which the files
    /// pane marks. Passed in rather than worked out here: which row the cursor is
    /// on is the application's business, and this renderer already has two
    /// numbering schemes not to confuse.
    pub source_file: Option<&'a str>,
    /// A transient message for the status bar.
    pub message: Option<String>,
    /// Key hints. Passed in rather than derived here, because availability
    /// depends on application
    /// state and the renderer is not allowed to reach for it.
    pub hints: Vec<Hint>,
}

/// Where a hint was drawn, and what pressing it would do.
///
/// Produced by the renderer rather than worked out again afterwards. Where a
/// hint lands depends on decisions the bar makes while drawing -- what wrapped,
/// what was dropped for want of room -- and a hit test that recomputed them
/// would be a second implementation of the layout, disagreeing on exactly the
/// narrow terminals the first one is interesting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub area: Rect,
    pub action: crate::app::Action,
}

impl Spot {
    pub fn holds(&self, x: u16, y: u16) -> bool {
        (x >= self.area.x) && (x < self.area.x + self.area.width) && (y >= self.area.y) && (y < self.area.y + self.area.height)
    }
}

/// A scrollbar as it was drawn, and what dragging it would mean.
///
/// The same reason the hints report themselves: where the thumb is depends on
/// arithmetic the renderer does, and a pointer that worked it out again would be
/// a second copy of it. This one also carries the numbers the mapping needs --
/// how many rows the pane shows and how long the list is -- so that dragging is
/// answered by the bar that was actually drawn rather than by the state as it is
/// by the time the drag arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub pane: crate::app::Pane,
    /// The track: one column wide, one cell per visible row.
    pub area: Rect,
    pub rows: usize,
    pub total: usize,
    pub offset: usize,
}

impl Bar {
    pub fn holds(&self, x: u16, y: u16) -> bool {
        (x == self.area.x) && (y >= self.area.y) && (y < self.area.y + self.area.height)
    }

    /// Which cells the thumb covers -- the same call that drew it.
    pub fn thumb(&self) -> std::ops::Range<usize> {
        thumb(self.rows, self.total, self.offset)
    }

    /// Where in the thumb a press landed, so a drag can keep it there.
    ///
    /// Pressing the middle of the thumb and dragging should move the list by what
    /// the pointer moves, not snap the thumb's top under the pointer -- that jump
    /// is the thing that makes a scrollbar feel like it is fighting you. A press
    /// on the track has no grab: there is nothing to hold, so the thumb comes to
    /// the pointer.
    pub fn grab(&self, y: u16) -> u16 {
        let row = y.saturating_sub(self.area.y) as usize;
        let thumb = self.thumb();

        match thumb.contains(&row) {
            true => (row - thumb.start) as u16,
            false => 0,
        }
    }

    /// The offset that puts the thumb where the pointer is.
    ///
    /// The inverse of what `thumb` does with an offset. Both ends are exact
    /// without needing to round -- dragging to the top gives the first row and to
    /// the bottom the last, where the widget this replaced stopped one short.
    ///
    /// The half-step in the middle is a choice rather than a correction, and a
    /// test cannot tell: a fifty-row list in a ten-row pane has more offsets than
    /// cells, so a band of them share each cell and any of them draws the thumb
    /// in the same place. This takes the middle of the band, which is what the
    /// cell means; flooring would take its first row and look identical.
    pub fn offset_at(&self, y: u16, grab: u16) -> usize {
        let length = self.thumb().len();
        let travel = self.rows.saturating_sub(length);
        let scrolled = self.total.saturating_sub(self.rows);

        if (travel == 0) || (scrolled == 0) {
            return self.offset;
        }

        let start = (y.saturating_sub(self.area.y).saturating_sub(grab) as usize).min(travel);

        ((start * scrolled) + travel / 2) / travel
    }
}

/// What a drawn frame offers the pointer.
#[derive(Debug, Default, Clone)]
pub struct Drawn {
    /// The hints, which are buttons.
    pub hints: Vec<Spot>,
    /// The scrollbars, which can be dragged.
    pub bars: Vec<Bar>,
}

/// Draws a frame, and reports what on it can be pressed or dragged.
pub fn render(frame: &mut Frame, view: &View) -> Drawn {
    let panes = view.layout.split(frame.area());
    let mut drawn = Drawn::default();

    if let Some(area) = panes.files {
        let (spots, bar) = files::render(frame, area, view);
        drawn.hints.extend(spots);
        drawn.bars.extend(bar);
    }

    drawn.bars.extend(tracks::render(frame, panes.tracks, view));

    if let Some(area) = panes.editor {
        drawn.bars.extend(editor::render(frame, area, view));
    }

    if let Some(area) = panes.log {
        // Deliberately a placeholder until there is something to log: an empty
        // bordered box is more honest than a pane that pretends to work.
        frame.render_widget(
            Paragraph::new("").block(titled_block(view.layout, view.theme, "Messages", false)),
            area,
        );
    }

    drawn.hints.extend(status::render(frame, panes.status, view));

    // Last, so it is over everything. It owns the keyboard while it is open,
    // and a surface that takes every key while sitting under a pane border
    // would be lying about which of the two you are talking to.
    encode::render(frame, frame.area(), view);
    open::render(frame, frame.area(), view);

    // Nothing behind a box is pressable or draggable, and the boxes have no hints
    // of their own on the frame -- their keys are named inside them, in their own
    // footer, and their list scrolls with the choice.
    match view.mode.covers_the_panes() {
        true => Drawn::default(),
        false => drawn,
    }
}


/// A pane border, respecting the configured style. Centralised so a preset can
/// change every pane at once.
/// Takes a `Line` rather than a string so a title can be part plain and part
/// subdued -- the tracks pane's tags count is the case -- without every caller
/// having to assemble a block for itself.
pub fn titled_block(layout: &Layout, theme: &Theme, title: impl Into<Line<'static>>, focused: bool) -> Block<'static> {
    let mut spans = vec![Span::raw(" ")];
    spans.extend(title.into().spans);
    spans.push(Span::raw(" "));
    let title = Line::from(spans);

    match layout.borders {
        BorderStyle::None => Block::default().title(title),
        style => {
            let border_type = if style == BorderStyle::Rounded { BorderType::Rounded } else { BorderType::Plain };

            Block::default()
                .borders(Borders::ALL)
                .border_type(border_type)
                // The focused pane is the only one that needs to stand out, and
                // colouring its border costs no space -- a marker in the title
                // would. Bold as well as coloured: the hue separates at a
                // glance, and the weight is what carries when the two panes are
                // side by side and the eye is comparing lines rather than
                // looking for one.
                .border_style(if focused {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    // Its own colour rather than `secondary`, which is for text.
                    // A border is furniture: it has to be findable, not read, so
                    // it can sit far closer to the page than anything carrying
                    // words -- and the quieter it is, the more the focused pane
                    // stands out without being made louder.
                    Style::default().fg(theme.border_idle)
                })
                // Patched, not set: the line's own style is the default each
                // span falls back to, so a span that named a colour keeps it and
                // one that did not becomes bold with the rest.
                .title(title.patch_style(if focused {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                }))
        }
    }
}

/// Shortens to fit, keeping the end. File names differ at the end far more often
/// than at the start, so cutting the front is what preserves the distinguishing
/// part.
pub fn elide_start(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }

    if width <= 1 {
        return "…".repeat(width);
    }

    let kept = suffix_within(text, width - 1);
    format!("…{kept}")
}

/// Shortens to fit, keeping both ends and dropping the middle.
///
/// For values whose two ends each carry meaning and whose middle does not -- a
/// release name like "Suzume.2022.1080p.CR.WEB-DL.AAC2.0.Eng-Jpn-Ger-Spa-Fra-
/// Ita-Por-Rus.H.264.MSubs-ToonsHub.mkv", where the title is at the front, the
/// extension at the back, and forty characters of codec inventory in between.
/// Cutting either end alone loses one of the two things you were reading it for.
pub fn elide_middle(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }

    if width <= 2 {
        return "…".repeat(width);
    }

    // Two thirds to the front, so the marker sits past the middle rather than at
    // it. Halves read as a name cut in two; what is wanted is a name with a bite
    // out of it near the end -- the title and the interesting part of a release
    // name are at the front, and the tail only has to carry the extension and
    // whatever immediately precedes it.
    //
    // The tail gets the remainder, which keeps it at least one cell at every width
    // this can be called with.
    let keep = width - 1;
    let head = (keep * 2).div_ceil(3);
    let start = prefix_within(text, head);
    // A wide grapheme may not fit the nominal half. Give its unused cells to
    // the other end, then return any corresponding slack to the front.
    let end = suffix_within(text, keep - display_width(start));
    let start = prefix_within(text, keep - display_width(end));

    format!("{start}…{end}")
}

/// Shortens to fit, keeping the start. For anything read left to right.
pub fn elide_end(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }

    if width <= 1 {
        return "…".repeat(width);
    }

    let kept = prefix_within(text, width - 1);
    format!("{kept}…")
}

/// Pads or truncates to exactly `width`, so columns line up without every pane
/// doing its own arithmetic.
pub fn fit(text: &str, width: usize) -> String {
    let shortened = elide_end(text, width);
    let length = display_width(&shortened);
    format!("{shortened}{}", " ".repeat(width.saturating_sub(length)))
}

/// The longest whole-grapheme prefix no wider than `width` terminal cells.
pub(crate) fn prefix_within(text: &str, width: usize) -> &str {
    let mut end = 0;
    let mut used = 0usize;

    for (at, grapheme) in text.grapheme_indices(true) {
        let Some(next) = used.checked_add(display_width(grapheme)) else { break };
        if next > width {
            break;
        }
        used = next;
        end = at + grapheme.len();
    }

    &text[..end]
}

/// The longest whole-grapheme suffix no wider than `width` terminal cells.
pub(crate) fn suffix_within(text: &str, width: usize) -> &str {
    let mut start = text.len();
    let mut used = 0usize;

    for (at, grapheme) in text.grapheme_indices(true).rev() {
        let Some(next) = used.checked_add(display_width(grapheme)) else { break };
        if next > width {
            break;
        }
        used = next;
        start = at;
    }

    &text[start..]
}

/// A display-cell-sized window around a grapheme-indexed text caret.
///
/// The caret is drawn by reversing the character under it, or one blank cell at
/// the end. Text before it gets first claim on the remaining room, matching the
/// usual left-to-right editing view; whatever is left shows text after it.
pub(crate) fn caret_window(text: &str, caret: usize, width: usize) -> (String, String, String, String) {
    if width == 0 {
        return (String::new(), String::new(), String::new(), String::new());
    }

    let caret = caret.min(text.graphemes(true).count());
    let at = text.grapheme_indices(true).nth(caret).map_or(text.len(), |(at, _)| at);
    let (before_all, from_caret) = text.split_at(at);
    let under_length = from_caret.graphemes(true).next().map_or(0, str::len);
    let (under, after_all) = from_caret.split_at(under_length);

    // A double-width character cannot be drawn in a one-cell field. The blank
    // still makes the caret visible; widening the field reveals the character.
    let under = if under.is_empty() || display_width(under) == 0 || display_width(under) > width {
        " "
    } else {
        under
    };
    let remaining = width.saturating_sub(display_width(under));
    let before = suffix_within(before_all, remaining);
    let remaining = remaining.saturating_sub(display_width(before));
    let after = prefix_within(after_all, remaining);
    let used = display_width(before) + display_width(under) + display_width(after);

    (before.to_owned(), under.to_owned(), after.to_owned(), " ".repeat(width.saturating_sub(used)))
}

/// A colour per track type. Scanning a mixed list for "the audio tracks" is the
/// commonest thing anyone does here, and hue does that faster than reading a
/// word in a column.
pub fn colour_for_kind(theme: &Theme, kind: &str) -> Color {
    match kind {
        "video" => Color::Magenta,
        "audio" => Color::Cyan,
        "subtitles" => Color::Yellow,
        // From the theme, where the others are ANSI names: blue is the one hue
        // the sixteen do not give in a form that survives both grounds. See
        // `Theme::glyph_blue`.
        "chapters" | "tags" | "global-tags" => theme.glyph_blue,
        "attachment" => Color::Green,
        // Unknown type: the terminal's own foreground rather than a fixed grey.
        _ => Color::Reset,
    }
}

/// A table header, styled as the layout asks.
///
/// Returns one or two lines, which is why it returns a Vec: the choice between
/// an underline and a rule is a choice about how many rows a header occupies,
/// and a caller that assumed one would silently lose the other.
pub fn header_lines(style: crate::layout::HeaderStyle, theme: &Theme, focused: bool, caption: Line<'static>, width: u16) -> Vec<Line<'static>> {
    use crate::layout::HeaderStyle;

    match style {
        HeaderStyle::Bare => vec![caption],

        HeaderStyle::Underline => vec![caption.patch_style(Modifier::UNDERLINED)],

        HeaderStyle::Rule => vec![caption, rule(theme, focused, width)],
    }
}

/// One frame of a spinner, chosen by elapsed time rather than by a counter, so
/// two spinners on one screen turn together and a dropped frame does not slow it
/// down.
///
/// Braille dots: they are what every modern command-line tool spins, so a font
/// that cannot draw them is a font that cannot draw cargo either.
pub fn spinner_frame(elapsed_ms: u128) -> &'static str {
    // The eight-dot braille set, not the six-dot one. Both tile at one column,
    // but these are drawn nearly solid where "⠋" is three specks -- and a
    // spinner has to be seen out of the corner of the eye, beside a caption, in
    // a header nobody is looking at.
    const FRAMES: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

    FRAMES[(elapsed_ms / 90) as usize % FRAMES.len()]
}

/// Writes a list pane's column captions into its top border.
///
/// The captions had a row, and under them the border had drawn a line: two rows
/// saying one thing between them -- "these are the columns, and the pane starts
/// here". Sharing one gives the other back to the list, which is the part
/// anyone is actually reading.
///
/// A caption that would run into the pane's title is dropped rather than
/// shortened. The first column of a list is the one its title already names --
/// "Files" over the file names, "Tracks" over the tracks -- so the caption it
/// displaces is the one that was saying the least.
pub fn captions_in_border(
    frame: &mut Frame,
    layout: &Layout,
    area: Rect,
    title: &str,
    captions: &[(u16, String)],
) {
    if layout.borders == BorderStyle::None || area.width < 4 || area.height == 0 {
        return;
    }

    // What `titled_block` draws: a space, the title, a space, starting one in
    // from the corner.
    let title_end = area.x + 2 + title.chars().count() as u16 + 1;
    let last = area.x + area.width - 1;
    // The style an unfocused pane title carries: the terminal's own foreground,
    // no weight of its own. These sit in the border beside the title and are the
    // same kind of thing as it -- furniture naming what is below -- so drawing
    // them heavier than the title made them read as the more important of the
    // two.
    let style = Style::default();

    for (offset, caption) in captions {
        let start = area.x + 1 + offset;
        if start < title_end {
            continue;
        }

        // A blank each side, so the caption sits in the border rather than being
        // welded to it: "─container──" reads as one long word beginning with a
        // rule.
        let padded = format!(" {caption} ");
        let start = start.saturating_sub(1).max(title_end);

        for (index, character) in padded.chars().enumerate() {
            let x = start + index as u16;
            if x >= last {
                break;
            }
            frame.buffer_mut()[(x, area.y)].set_symbol(&character.to_string()).set_style(style);
        }
    }
}

/// Whether the files pane is drawing the keys that belong to it.
///
/// One answer for the pane that draws them and the bar that then leaves them out.
/// Two would be a key advertised twice, or -- the way it actually goes wrong --
/// advertised nowhere on the one layout that has no borders.
pub fn files_carry_their_hints(layout: &Layout) -> bool {
    layout.borders != crate::layout::BorderStyle::None
}

/// The keys a pane owns, right-aligned into its bottom border.
///
/// Its captions name its columns from the top border; these say what can be done
/// to what is between them. Both are furniture in the frame rather than rows,
/// which is what makes them free: a line of hints inside the pane would cost a
/// file.
///
/// Dropped rather than crammed when the border is too narrow to hold them clear
/// of the overflow marks, which sit in the middle of the same line. The bar does
/// the same thing at its own narrow widths -- a hint that does not fit is not
/// shown -- and the key goes on working either way.
pub fn hints_in_border(frame: &mut Frame, layout: &Layout, theme: &Theme, area: Rect, hints: &[Hint]) -> Vec<Spot> {
    if !files_carry_their_hints(layout) || (area.height == 0) || (area.width < 8) {
        return Vec::new();
    }

    let mine: Vec<&Hint> = hints.iter().filter(|hint| hint.scope == crate::app::Scope::Files).collect();
    if mine.is_empty() {
        return Vec::new();
    }

    // " o open  a append " -- the same shape the bar uses, with a blank each side
    // so the run sits in the border rather than being welded to it. Two blanks
    // *between* hints and one at each end: the bar can afford a trailing pair
    // because it runs into open space, and this one runs into a corner.
    let mut pieces: Vec<(String, Style, Option<crate::app::Action>)> = vec![(" ".to_owned(), Style::default(), None)];

    for (index, hint) in mine.iter().enumerate() {
        if index > 0 {
            pieces.push(("  ".to_owned(), Style::default(), None));
        }

        // The same pair the bar uses, including the grey: a key that would do
        // nothing here is dim rather than absent, so it can be learned from where
        // it is rather than noticed when it appears.
        let (key, label) = match hint.available {
            true => (theme.heading(), theme.normal()),
            false => (theme.dim(), theme.dim()),
        };

        // Both pieces carry it, so the whole "o open" is the target rather than
        // the letter. A dead key is not a target at all: the mark is there to be
        // read, and pressing it would be a press that does nothing.
        let pressable = hint.available.then_some(hint.action).flatten();

        pieces.push(((*hint.key).to_owned(), key, pressable));
        pieces.push((format!(" {}", hint.label), label, pressable));
    }

    pieces.push((" ".to_owned(), Style::default(), None));

    let width: usize = pieces.iter().map(|(text, _, _)| display_width(text)).sum();
    let last = area.x + area.width - 1;
    let Some(start) = last.checked_sub(width as u16) else { return Vec::new() };

    // Clear of the overflow marks, which are four characters in the centre of
    // this same line.
    if start <= area.x + area.width / 2 + 2 {
        return Vec::new();
    }

    let y = area.y + area.height - 1;
    let mut x = start;
    let mut spots = Vec::new();

    for (text, style, action) in pieces {
        let from = x;

        // `set_stringn` rather than a cell at a time: it measures in cells and
        // clips to the room left, where writing one symbol per character puts a
        // wide grapheme in one cell and leaves the next holding whatever was
        // under it. Nothing here is wide today; the arithmetic beside it is in
        // cells, and these two must be in the same unit.
        let room = last.saturating_sub(x) as usize;
        if room == 0 {
            return spots;
        }

        frame.buffer_mut().set_stringn(x, y, &text, room, style);
        x += display_width(&text).min(room) as u16;

        // The key and its label are drawn as two pieces and pressed as one word:
        // "o" and "open" are the same intention, and a one-character target is a
        // target you miss. So a piece that carries on where the last one ended,
        // for the same action, widens it rather than starting another.
        if let Some(action) = action {
            match spots.last_mut() {
                Some(last) if (last.action == action) && (last.area.x + last.area.width == from) => {
                    last.area.width = x - last.area.x;
                }
                _ => spots.push(Spot { area: Rect { x: from, y, width: x - from, height: 1 }, action }),
            }
        }
    }

    spots
}

/// A horizontal rule, as a line of box-drawing characters.
///
/// Not `Modifier::UNDERLINED` on the header text, which is what this replaces:
/// an underline is a text attribute and so takes each span's colour, so a
/// header with columns in different colours came out as a line in different
/// colours -- visibly jagged. A rule is its own row, in one colour, and owes
/// nothing to whatever is above it.
pub fn rule(theme: &Theme, focused: bool, width: u16) -> Line<'static> {
    // The pane's own border colour, not a grey of its own. It is a line across
    // the pane drawn in the same character its frame is drawn in, so anything
    // else made it read as a third thing between the header and the rows.
    let colour = if focused { theme.accent } else { theme.border_idle };

    Line::from(Span::styled("─".repeat(width as usize), Style::default().fg(colour)))
}

/// The tracks pane's title: what the file holds, not what fits on screen.
///
/// A window ("1-28 of 53") answers a question the scrollbar and the overflow
/// marks already answer, and it answers it with three numbers that change as you
/// move -- so the one number that does not change, and is the reason you looked
/// at the title, is the hardest to read off it.
///
/// Tags rows are counted separately because they are not tracks. Half the rows
/// of a real file are tags, and folding them in doubles the apparent size of
/// something you are about to make decisions about.
/// The tags count is subdued, because it is a caveat on the number beside it
/// rather than a second number of equal standing: what you came to the title for
/// is how many tracks there are.
pub fn tracks_title(theme: &Theme, census: crate::model::Census, width: u16) -> Line<'static> {
    let counted = format!("{}", census.streams);

    // Everything that is not a stream, named. The list is flat -- one pane, one
    // scroll, because what is being decided is what goes into the output and
    // that is one decision -- so the title is where the kinds get named.
    let mut caveats = String::new();
    for (count, what) in [
        (census.chapters, "chapters"),
        (census.attachments, "attachments"),
        (census.tags, "tags"),
    ] {
        if count > 0 {
            caveats.push_str(&format!(" · {count} {what}"));
        }
    }

    // A title is drawn into the top border and truncated there, silently. Rather
    // than let it be cut mid-word, drop the naming and keep the numbers, and
    // below that keep only the number the title is for.
    let full = format!("Tracks ({counted}{caveats})");
    if caveats.is_empty() || full.chars().count() + 4 <= width as usize {
        return Line::from(vec![
            Span::raw(format!("Tracks ({counted}")),
            Span::styled(caveats, theme.dim().remove_modifier(Modifier::BOLD)),
            Span::raw(")"),
        ]);
    }

    let short = format!(" + {}", census.chapters + census.attachments + census.tags);
    if format!("Tracks ({counted}{short})").chars().count() + 4 <= width as usize {
        return Line::from(vec![
            Span::raw(format!("Tracks ({counted}")),
            Span::styled(short, theme.dim().remove_modifier(Modifier::BOLD)),
            Span::raw(")"),
        ]);
    }

    Line::from(format!("Tracks ({counted})"))
}

/// A pane title that says which rows are on screen when not all of them are.
///
/// "Tracks (8)" is a lie the moment the eighth row is below the fold, and a list
/// that silently ends is the failure this exists to prevent. Costs no rows,
/// unlike a marker line, and reads without being decoded.
pub fn list_title(what: &str, offset: usize, rows: usize, total: usize) -> String {
    if rows == 0 || total <= rows {
        return format!("{what} ({total})");
    }

    format!("{what} ({}-{} of {total})", offset + 1, (offset + rows).min(total))
}

/// A scrollbar drawn *into* the pane's right border.
///
/// The track symbol is the border character itself, so nothing is covered up and
/// no column is taken from the content; only the thumb differs, as a heavier
/// stroke on the same line. The default block symbols were tried first and read
/// as a broken border rather than as a scrollbar.
///
/// Confined to the rows the list occupies, below the title and the column
/// captions -- a thumb beside the header would be pointing at a row that is not
/// part of the list.
///
/// Skipped entirely when there is no border to draw in: it would have to take a
/// column of content instead, and the title already says the same thing.
///
/// It runs the full height of those rows, both ends flush. Giving up a cell at an
/// end was considered and declined: the thumb arriving at an end is what says
/// there is nothing more that way, and a cell of track beyond it says the
/// opposite. What it would have bought is that the thumb never sits directly
/// above the pane's corner, which is a smaller thing than the signal it costs.
#[allow(clippy::too_many_arguments)]
pub fn scrollbar(
    frame: &mut Frame,
    layout: &Layout,
    theme: &Theme,
    focused: bool,
    pane: crate::app::Pane,
    area: Rect,
    header_height: u16,
    offset: usize,
    rows: usize,
    total: usize,
) -> Option<Bar> {
    // Nothing drawn, nothing to drag. A pane whose list fits has no bar, and a
    // borderless one has nowhere to put it.
    // A pane with no width has no border to draw one in, and the arithmetic
    // below would step off the left of it. Its siblings check the same thing --
    // `captions_in_border` and `overflow_marks` both refuse a pane too narrow to
    // hold what they draw.
    if layout.borders == BorderStyle::None || rows == 0 || total <= rows || area.width == 0 {
        return None;
    }

    // The track is the border, so it is the border's colour -- which follows
    // focus, as `titled_block` does. Anything else draws a second line down a
    // pane that already has one.
    let track = if focused { Style::default().fg(theme.accent) } else { Style::default().fg(theme.border_idle) };
    // The text colour, not a hue of its own. It has to stand against the track,
    // which is the frame -- and the frame changes colour with focus, so anything
    // coloured would clash with one state or the other. Black on either.
    let thumb_style = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);

    let thumb = thumb(rows, total, offset);
    let x = area.x + area.width - 1;
    let first = area.y + 1 + header_height;

    for (row, y) in (first..).take(rows).enumerate() {
        // The double vertical. Box-drawing characters are designed to tile, so
        // they join between rows where block elements do not -- ▌ ▐ ▊ and even █
        // leave gaps in fonts that draw them short of the cell.
        //
        // It is wider rather than heavier: two thin strokes where the track has
        // one. That is the only way the box-drawing set offers to grow past ┃,
        // which is its thickest single stroke.
        //
        // A filled block in the pane's colour was tried here and reverted -- it
        // read as a slab down the side of the table.
        let (symbol, style) = if thumb.contains(&row) { ("\u{2551}", thumb_style) } else { ("\u{2502}", track) };
        frame.buffer_mut().set_string(x, y, symbol, style);
    }

    Some(Bar { pane, area: Rect { x, y: first, width: 1, height: rows as u16 }, rows, total, offset })
}

/// Which cells of the track the thumb covers.
///
/// Ours rather than the widget's, and that is the whole point of it. ratatui's
/// `Scrollbar` rounds the thumb's two ends independently, so its length is the
/// difference of two roundings and changes as you scroll: on a 53-row list in a
/// 20-row pane it alternates between seven cells and eight. A cell appearing and
/// disappearing at one end reads as the bar coming apart, and it was reported as
/// exactly that. Its position also stops moving one row early, since it clamps
/// the offset to one short of the end.
///
/// Here the length is worked out once from the geometry, so nothing but a resize
/// can change it, and the start is measured against the room the thumb leaves --
/// which puts it hard against the top at the first row and hard against the
/// bottom at the last, with no cell of track showing beyond it at either end.
///
/// The caller has already established that the list overflows: `rows` is both the
/// pane's row count and the track's length, which is why there is one parameter
/// for the two and no way for them to disagree.
fn thumb(rows: usize, total: usize, offset: usize) -> std::ops::Range<usize> {
    // Proportional, and never nothing: a list a thousand rows long still has to
    // say where in it you are.
    let length = ((rows * rows + total / 2) / total).clamp(1, rows);

    // How far each can travel: the offset over its own range, the thumb over the
    // cells it does not fill. Both ends are exact because the two ranges are
    // measured the same way -- offset 0 to the top cell, the last offset to the
    // last cell.
    // Saturating, though `scrollbar` refuses a list that fits before calling
    // this: `Bar` is public now, so the arithmetic is reachable from a value
    // somebody else built, and a scrollbar is not worth a panic.
    let scrolled = total.saturating_sub(rows).max(1);
    let travel = rows.saturating_sub(length);
    let start = (offset.min(scrolled) * travel + scrolled / 2) / scrolled;

    start..start + length
}

/// Marks the edges of a pane whose list runs past them.
///
/// A scrollbar says how much there is; this says which way it goes, in the place
/// you are already looking when a list appears to stop. Drawn into the border
/// rather than taking a row, so nothing is displaced by it.
///
/// Only where content actually continues: a mark on both edges of a list you are
/// in the middle of is right, and a mark below the last row would be a lie.
/// `rule_row` is where the up-mark goes when the pane draws a rule under its
/// column captions: a mark in the top border points at the title, while one on
/// the rule points at the row the hidden rows are hidden behind. Only a rule
/// qualifies -- an underline is the caption text wearing an attribute, and
/// stamping arrowheads into it would break the word above them.
pub fn overflow_marks(
    frame: &mut Frame,
    layout: &Layout,
    theme: &Theme,
    focused: bool,
    area: Rect,
    rule_row: Option<u16>,
    offset: usize,
    rows: usize,
    total: usize,
) {
    // Arrowheads rather than dots: a dotted run says "something continues" and
    // leaves you to work out which way from where it sits. These say it. Four is
    // long enough to read as a deliberate run rather than as characters that
    // happened to land in the border.
    const UP: &str = "⌃⌃⌃⌃";
    const DOWN: &str = "⌄⌄⌄⌄";

    let width = UP.chars().count() as u16;
    if layout.borders == BorderStyle::None || rows == 0 || total <= rows || area.width < width + 4 {
        return;
    }

    let x = area.x + (area.width - width) / 2;
    // Each mark takes the colour of the line it interrupts, so it reads as part
    // of that line rather than as something sitting on top of it. The border
    // follows focus (see `titled_block`); the rule under the captions does not,
    // and a mark on it that lit up with focus would be the one thing on that
    // line that did.
    let on_border = if focused { Style::default().fg(theme.accent) } else { theme.dim() };

    let mut edges: Vec<(u16, &str, Style)> = Vec::new();
    if offset > 0 {
        match rule_row {
            Some(y) => edges.push((y, UP, theme.dim())),
            None => edges.push((area.y, UP, on_border)),
        }
    }
    if offset + rows < total {
        edges.push((area.y + area.height - 1, DOWN, on_border));
    }

    for (y, mark, style) in edges {
        for (index, character) in mark.chars().enumerate() {
            frame.buffer_mut()[(x + index as u16, y)].set_symbol(&character.to_string()).set_style(style);
        }
    }
}

/// Rectangle inset by the border, for panes that place their own content.
pub fn inner(layout: &Layout, area: Rect) -> Rect {
    match layout.borders {
        BorderStyle::None => area,
        _ => Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        },
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Dragging the thumb to a row and reading the thumb back gives that row.
    ///
    /// The two halves are separate arithmetic -- one places the thumb from the
    /// offset, the other recovers the offset from the thumb -- and a scrollbar
    /// that cannot round-trip is one that creeps as you drag it, or that will not
    /// reach its own ends. Both were true of the widget this replaced.
    #[test]
    fn dragging_the_thumb_lands_where_it_is_dragged() {
        use crate::app::Pane;

        for (rows, total) in [(5usize, 20usize), (20, 53), (3, 4), (10, 1000), (7, 8)] {
            let bar = Bar {
                pane: Pane::Tracks,
                area: Rect { x: 40, y: 2, width: 1, height: rows as u16 },
                rows,
                total,
                offset: 0,
            };

            let length = bar.thumb().len();
            let travel = rows - length;

            for top in 0..=travel {
                // Taken hold of by its top, and put down `top` rows from the
                // start of the track.
                let offset = bar.offset_at(bar.area.y + top as u16, 0);
                let landed = Bar { offset, ..bar };

                assert_eq!(
                    landed.thumb().start,
                    top,
                    "{rows} of {total}: dragged to {top}, the thumb went to {}",
                    landed.thumb().start
                );
            }

            // Both ends exactly, which is the half the old widget got wrong: it
            // stopped one short of the bottom, so the last rows of a list could
            // not be reached by dragging.
            assert_eq!(bar.offset_at(bar.area.y, 0), 0, "{rows} of {total}: the top is not the top");
            assert_eq!(
                bar.offset_at(bar.area.y + rows as u16 * 2, 0),
                total - rows,
                "{rows} of {total}: the bottom is not the bottom"
            );
        }
    }

    #[test]
    fn a_thumb_taken_by_the_middle_does_not_jump() {
        use crate::app::Pane;

        // Press the middle of the thumb and it should stay under the pointer:
        // the list moves by what the pointer moves. Snapping the thumb's top to
        // the press is the thing that makes a scrollbar feel like it is arguing
        // with you, and it is what happens when the grab is forgotten.
        let bar = Bar {
            pane: Pane::Tracks,
            area: Rect { x: 40, y: 2, width: 1, height: 10 },
            rows: 10,
            total: 40,
            offset: 12,
        };

        let thumb = bar.thumb();
        assert!(thumb.len() > 1, "the fixture needs a thumb with a middle");

        let middle = bar.area.y + thumb.start as u16 + 1;
        let grab = bar.grab(middle);

        assert_eq!(grab, 1, "the grab is not where it was taken hold of");

        // Said of the thumb rather than of the offset. Thirty offsets share seven
        // cells here, so the offset that comes back is the middle of the band the
        // thumb is in rather than the one that went in -- and that is fine, and
        // is what a scrollbar is. What must not move is the thumb.
        let pressed = Bar { offset: bar.offset_at(middle, grab), ..bar };
        assert_eq!(pressed.thumb(), thumb, "pressing the thumb moved it");

        // And the press without the grab is the jump this avoids: the thumb's top
        // goes to the pointer, so the whole thumb slides up under your finger.
        let jumped = Bar { offset: bar.offset_at(middle, 0), ..bar };
        assert_ne!(jumped.thumb(), thumb, "the fixture cannot show the jump");

        // A press on the track has nothing to hold, so the thumb comes to it.
        let below = bar.area.y + thumb.end as u16 + 1;
        assert_eq!(bar.grab(below), 0, "a press on the track was treated as a grab");
        assert!(bar.offset_at(below, 0) > bar.offset, "a press below the thumb did not scroll down");
    }

    /// A key that would do nothing is greyed where it stands, not taken away.
    ///
    /// The bar's own treatment for the keys that are always part of the program,
    /// and the reason these two moved into the border rather than becoming
    /// contextual: a hint that vanishes and comes back is harder to learn than
    /// one that greys. The preview marks every hint available so a golden shows
    /// the widest bar, so this asks the function directly.
    #[test]
    fn a_key_in_the_border_greys_rather_than_leaving() {
        use crate::app::Scope;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let theme = Theme::dark();
        let layout = Layout::default();
        let hints = vec![
            Hint { key: "o", label: "open", available: true, scope: Scope::Files, essential: false, action: Some(crate::app::Action::Open) },
            Hint { key: "a", label: "append", available: false, scope: Scope::Files, essential: false, action: Some(crate::app::Action::Append) },
            // Not this pane's, and so not this pane's business.
            Hint { key: "q", label: "quit", available: true, scope: Scope::Global, essential: true, action: Some(crate::app::Action::Quit) },
        ];

        let mut terminal = Terminal::new(TestBackend::new(60, 4)).expect("the test backend cannot fail");
        let area = Rect::new(0, 0, 60, 4);
        let mut spots = Vec::new();
        terminal
            .draw(|frame| spots = hints_in_border(frame, &layout, &theme, area, &hints))
            .expect("drawing cannot fail");

        let buffer = terminal.backend().buffer().clone();
        let bottom = area.height - 1;
        let line: String = (0..area.width).map(|x| buffer[(x, bottom)].symbol()).collect();

        assert!(line.contains("o open"), "the border did not take the keys: {line:?}");
        assert!(line.contains("a append"), "an unavailable key was dropped: {line:?}");
        assert!(!line.contains("q quit"), "the pane drew a key that is not its own: {line:?}");

        let at = |needle: &str| line.find(needle).map(|byte| line[..byte].chars().count() as u16).expect(needle);

        assert_eq!(buffer[(at("o open"), bottom)].style().fg, theme.heading().fg, "the live key is not lit");
        assert_eq!(buffer[(at("a append"), bottom)].style().fg, theme.dim().fg, "the dead key is not dim");

        // And it is pressable where it is drawn: the whole word, not the letter.
        // A one-character target is a target you miss.
        let open = spots.iter().find(|spot| spot.action == crate::app::Action::Open).expect("open can be pressed");

        assert!(open.holds(at("o open"), bottom), "the spot is not where the words are");
        assert!(open.holds(at("o open") + 5, bottom), "the label is not part of the target");
        assert!(!open.holds(at("o open") - 1, bottom), "the target runs past the words");

        // The dead one is not a target at all. A press that does nothing is worse
        // than no press: it reads as the program having missed the click.
        assert!(
            !spots.iter().any(|spot| spot.action == crate::app::Action::Append),
            "an unavailable hint can be pressed"
        );
    }

    /// The count is what the title is for; the tags part is a caveat on it and
    /// says so by being quieter. A test rather than a look, because `TestBackend`
    /// records symbols and discards styling -- the golden frames cannot see this.
    #[test]
    fn the_title_names_each_kind_and_only_the_streams_are_bold() {
        use crate::model::Census;

        let theme = Theme::light();
        let census = Census { streams: 27, chapters: 1, attachments: 0, tags: 15 };
        let title = tracks_title(&theme, census, 60);
        let text: String = title.spans.iter().map(|span| span.content.as_ref()).collect();

        // Each kind named, and the kinds that are not there are not mentioned.
        assert_eq!(text, "Tracks (27 · 1 chapters · 15 tags)");

        // The naming is a caveat on the count, so it is subdued -- and refuses
        // the bold a focused title patches over everything.
        assert_eq!(title.spans[1].content, " · 1 chapters · 15 tags");
        assert_eq!(title.spans[1].style, theme.dim().remove_modifier(Modifier::BOLD));
        assert_eq!(title.spans[0].style, Style::default(), "the count keeps the title's own weight");

        // Too narrow to name them: the numbers survive, the words go.
        let narrow: String =
            tracks_title(&theme, census, 30).spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(narrow, "Tracks (27 + 16)");

        // Narrower still: only the number the title is for.
        let tiny: String = tracks_title(&theme, census, 14).spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(tiny, "Tracks (27)");

        // Nothing to caveat, nothing said.
        let bare = tracks_title(&theme, Census { streams: 27, ..Census::default() }, 60);
        let text: String = bare.spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, "Tracks (27)", "nothing to caveat, nothing said");
        assert!(bare.spans.iter().all(|span| span.content.trim() != "·"), "and no stray separator");
    }

    fn interesting_text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                6 => proptest::char::range('a', 'z'),
                2 => Just(' '),
                1 => prop_oneof![Just('日'), Just('é'), Just('́'), Just('→')],
            ],
            0..30usize,
        )
        .prop_map(|characters| characters.into_iter().collect())
    }

    proptest! {
        /// Every column in the table is laid out by `fit`, so a result of the
        /// wrong length shifts everything to its right on that row only -- a
        /// ragged table rather than a visibly broken one.
        #[test]
        fn fit_always_produces_exactly_the_width(text in interesting_text(), width in 0usize..40) {
            prop_assert_eq!(display_width(&fit(&text, width)), width);
        }

        #[test]
        fn eliding_never_exceeds_the_width(text in interesting_text(), width in 0usize..40) {
            prop_assert!(display_width(&elide_end(&text, width)) <= width);
            prop_assert!(display_width(&elide_start(&text, width)) <= width);
            prop_assert!(display_width(&elide_middle(&text, width)) <= width);
        }

        /// Text that fits must come back untouched. An elision marker on a value
        /// that was already whole says the value is longer than it is.
        #[test]
        fn text_that_fits_is_returned_unchanged(text in interesting_text()) {
            let width = display_width(&text);
            prop_assert_eq!(elide_end(&text, width), text.clone());
            prop_assert_eq!(elide_start(&text, width), text.clone());
            prop_assert_eq!(elide_middle(&text, width), text);
        }

        /// The direction each one exists for: `elide_start` keeps the end, where
        /// file names differ, and `elide_end` keeps the start, for anything read
        /// left to right.
        #[test]
        fn eliding_keeps_the_end_it_promises(text in interesting_text(), width in 2usize..40) {
            let from_start = elide_start(&text, width);
            let from_end = elide_end(&text, width);

            prop_assert!(text.ends_with(from_start.trim_start_matches('…')));
            prop_assert!(text.starts_with(from_end.trim_end_matches('…')));
        }

        #[test]
        fn caret_windows_fill_exactly_the_available_cells(
            text in interesting_text(),
            position in any::<usize>(),
            width in 0usize..40,
        ) {
            let caret = position % (text.graphemes(true).count() + 1);
            let (before, under, after, padding) = caret_window(&text, caret, width);
            let displayed = display_width(&before) + display_width(&under) + display_width(&after) + display_width(&padding);

            prop_assert_eq!(displayed, width);
            prop_assert!(width == 0 || !under.is_empty(), "a non-empty field must show its caret");
        }
    }

    #[test]
    fn eliding_a_path_keeps_the_end_where_names_differ() {
        // "Show.S01E01.mkv" and "Show.S01E02.mkv" share every character but one,
        // near the end. Cutting the start is what keeps them distinguishable.
        let first = elide_start("/media/archive/Show.S01E01.mkv", 20);
        let second = elide_start("/media/archive/Show.S01E02.mkv", 20);

        assert_ne!(first, second, "elision must not merge two different files");
        assert!(first.ends_with("E01.mkv"));
        assert_eq!(display_width(&first), 20);
    }

    #[test]
    fn eliding_the_middle_keeps_both_ends() {
        let name = "Suzume.2022.1080p.CR.WEB-DL.AAC2.0.Eng-Jpn-Ger-Spa.H.264-ToonsHub.mkv";
        let short = elide_middle(name, 28);

        assert_eq!(display_width(&short), 28);
        assert!(short.starts_with("Suzume"), "the title is at the front: {short}");
        assert!(short.ends_with(".mkv"), "the extension is at the back: {short}");
        assert!(short.contains('…'));

        assert_eq!(elide_middle("short.mkv", 28), "short.mkv", "no marker when it already fits");
    }

    #[test]
    fn eliding_text_keeps_the_start() {
        assert_eq!(elide_end("Director's commentary", 12), "Director's …");
        assert_eq!(elide_end("short", 12), "short", "no marker when it already fits");
    }

    #[test]
    fn fitting_measures_terminal_cells_not_rust_characters() {
        // Each ideograph is one `char` but two cells. Counting characters lets
        // the second one overwrite the column to the right.
        assert_eq!(fit("日本", 3), "日…");
        assert_eq!(display_width(&fit("日本", 3)), 3);
        assert_eq!(elide_start("日本", 3), "…本");

        // Two thirds of a two-cell budget is two cells, so the front takes both
        // and the tail gets none: at this width the middle elision degenerates to
        // an end one. That is the bias working rather than failing -- what must
        // hold is that the marker is inside the budget and no grapheme is split in
        // half, and both do.
        assert_eq!(elide_middle("日本", 3), "日…");
        assert_eq!(display_width(&elide_middle("日本", 3)), 3);
    }

    proptest! {
        /// The three things a thumb has to do, at every geometry a pane can have.
        ///
        /// The first is the one that was wrong, and it was wrong in the widget we
        /// used to hand this to: a length that changes as you scroll shows a cell
        /// appearing and disappearing at one end, which reads as the bar coming
        /// apart rather than as movement. The other two are what make the ends
        /// mean something -- a thumb that stops one cell short of the bottom says
        /// there is more below when there is not.
        #[test]
        fn a_thumb_keeps_its_length_moves_one_way_and_reaches_both_ends(
            rows in 1usize..40,
            beyond in 1usize..200,
        ) {
            let total = rows + beyond;
            let scrolled = total - rows;

            let first = thumb(rows, total, 0);
            prop_assert_eq!(first.start, 0, "the first row does not put the thumb at the top");
            prop_assert!(!first.is_empty(), "a thumb of nothing says nothing");
            prop_assert_eq!(thumb(rows, total, scrolled).end, rows, "the last row does not reach the bottom");

            let mut previous = first.clone();
            for offset in 0..=scrolled {
                let thumb = thumb(rows, total, offset);

                prop_assert_eq!(thumb.len(), first.len(), "the length changed at offset {}", offset);
                prop_assert!(thumb.end <= rows, "past the end of the track at offset {}", offset);
                prop_assert!(thumb.start >= previous.start, "the thumb went backwards at offset {}", offset);

                previous = thumb;
            }
        }
    }

    #[test]
    fn fit_produces_exactly_the_asked_width() {
        for text in ["", "a", "exactly-ten", "much longer than the column"] {
            for width in [0, 1, 5, 11, 40] {
                assert_eq!(display_width(&fit(text, width)), width, "{text:?} at {width}");
            }
        }
    }

    #[test]
    fn eliding_counts_display_cells_not_bytes_or_characters() {
        // A CJK track name is two display cells per character and several bytes
        // per character. None of those units can safely stand in for another.
        let name = "日本語音声トラック";
        let elided = elide_end(name, 5);
        assert_eq!(display_width(&elided), 5, "got {elided:?}");
    }
}
