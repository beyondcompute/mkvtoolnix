//! Pure frame renderer and shared UI widgets.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders};
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::Layout;
use crate::model::State;
use crate::theme::Theme;

pub use crate::app::Focus;
pub(crate) use crate::layout::display_width;

pub mod confirm;
pub mod cover_art;
pub mod editor;
pub mod encode;
pub mod files;
pub mod help;
pub mod log;
pub mod open;
mod path_box;
pub mod save;
pub mod status;
pub mod tracks;

/// Visual feedback for a pointer-held row during a reorder drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragFeedback {
    Held(crate::app::Pane),
    Scrolling(crate::app::Pane, crate::app::Direction),
    Blocked(crate::app::Pane, crate::app::Direction),
}

impl DragFeedback {
    pub fn pane(self) -> crate::app::Pane {
        match self {
            Self::Held(pane) | Self::Scrolling(pane, _) | Self::Blocked(pane, _) => pane,
        }
    }

    pub fn mark(self) -> char {
        match self {
            Self::Held(_) => '↕',
            Self::Scrolling(_, crate::app::Direction::Up) => '↑',
            Self::Scrolling(_, crate::app::Direction::Down) => '↓',
            Self::Blocked(_, _) => '×',
        }
    }
}

/// One entry in the status hint bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub key: &'static str,
    pub label: &'static str,
    pub available: bool,
    pub scope: crate::app::Scope,
    pub rank: crate::app::Rank,
    pub handover: bool,
    /// Action triggered by clicking this hint (`None` for paired navigation legends).
    pub action: Option<crate::app::Action>,
}

/// Immutable input bundle for rendering a single frame.
pub struct View<'a> {
    pub state: &'a State,
    pub facts: &'a crate::app::Facts,
    pub schema: &'a [crate::wire::Property],
    pub layout: &'a Layout,
    pub theme: &'a Theme,
    pub focus: Focus,
    /// Index into [`crate::app::rows_of`].
    pub row_cursor: usize,
    pub file_cursor: usize,
    pub track_offset: usize,
    pub file_offset: usize,
    pub properties_offset: usize,
    pub properties_cursor: usize,
    pub measuring: Vec<String>,
    pub mode: &'a crate::app::Mode,
    pub muxing: crate::app::Muxing,
    pub extracting: crate::app::Muxing,
    pub encoding: crate::app::Encoding,
    pub cell_takes_text: bool,
    pub dragging: Option<DragFeedback>,
    pub elapsed_ms: u128,
    pub cell: Option<crate::layout::Column>,
    pub selected: Vec<String>,
    pub source_file: Option<&'a str>,
    pub notice: Option<crate::app::Notice>,
    pub interrupt_armed: bool,
    pub messages: &'a [crate::app::Message],
    pub log: crate::app::Log,
    pub now_ms: u128,
    pub hints: Vec<Hint>,
}

#[cfg(test)]
impl<'a> View<'a> {
    pub(crate) fn test_default(
        state: &'a State,
        facts: &'a crate::app::Facts,
        layout: &'a Layout,
        theme: &'a Theme,
        mode: &'a crate::app::Mode,
    ) -> Self {
        Self {
            state,
            facts,
            schema: &[],
            layout,
            theme,
            focus: Focus::Tracks,
            row_cursor: 0,
            file_cursor: 0,
            track_offset: 0,
            file_offset: 0,
            properties_offset: 0,
            properties_cursor: 0,
            measuring: Vec::new(),
            mode,
            muxing: crate::app::Muxing::Idle,
            extracting: crate::app::Muxing::Idle,
            encoding: crate::app::Encoding::Idle,
            cell_takes_text: false,
            dragging: None,
            elapsed_ms: 0,
            cell: None,
            selected: Vec::new(),
            source_file: None,
            notice: None,
            interrupt_armed: false,
            messages: &[],
            log: crate::app::Log::Hidden,
            now_ms: 0,
            hints: Vec::new(),
        }
    }
}

/// A clickable hint region drawn on the current frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub area: Rect,
    pub action: crate::app::Action,
}

impl Spot {
    pub fn holds(&self, x: u16, y: u16) -> bool {
        (x >= self.area.x)
            && (x < self.area.x + self.area.width)
            && (y >= self.area.y)
            && (y < self.area.y + self.area.height)
    }
}

/// A rendered scrollbar track and its geometry for pointer hit-testing and dragging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub pane: crate::app::Pane,
    pub area: Rect,
    pub rows: usize,
    pub total: usize,
    pub offset: usize,
}

impl Bar {
    pub fn holds(&self, x: u16, y: u16) -> bool {
        (x == self.area.x) && (y >= self.area.y) && (y < self.area.y + self.area.height)
    }

    pub fn thumb(&self) -> std::ops::Range<usize> {
        thumb(self.rows, self.total, self.offset)
    }

    /// Offset within the thumb where a press landed, so dragging preserves the grab point.
    pub fn grab(&self, y: u16) -> u16 {
        let row = y.saturating_sub(self.area.y) as usize;
        let thumb = self.thumb();

        match thumb.contains(&row) {
            true => (row - thumb.start) as u16,
            false => 0,
        }
    }

    /// List scroll offset that places the thumb at pointer row `y` with `grab`.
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

/// Rendered geometry and scroll window of a scrollable pane, emitted directly by `render`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PaneBox {
    pub area: Rect,
    pub body: Rect,
    pub header: u16,
    pub offset: usize,
    pub total: usize,
}

impl PaneBox {
    pub fn visible_rows(&self) -> usize {
        self.body.height.saturating_sub(self.header) as usize
    }
}

/// Rendered geometry of the track table, including exact column spans and sticky-tags state.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TracksDrawn {
    pub pane: PaneBox,
    pub columns: Vec<(u16, u16, crate::layout::Column)>,
    pub sticky_tags: bool,
}

/// Rendered main-pane geometry emitted directly by `ui::render`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PanesDrawn {
    pub files: Option<PaneBox>,
    pub tracks: Option<TracksDrawn>,
    pub editor: Option<PaneBox>,
}

/// Interactive pointer targets produced while drawing a frame.
#[derive(Debug, Default, Clone)]
pub struct Drawn {
    pub panes: PanesDrawn,
    pub hints: Vec<Spot>,
    pub bars: Vec<Bar>,
    pub log: Option<log::Page>,
    pub help: Option<help::Page>,
    pub confirm: Option<confirm::Rendered>,
    pub path_box: Option<path_box::Rendered>,
    pub encode: Option<encode::Rendered>,
    pub cover_art: Option<Rect>,
    pub language_popup: Option<tracks::LanguagePopup>,
}

/// Modal overlay area: reserves the 2-row status bar on normal terminals (`height >= 12`).
pub(crate) fn modal_area(area: Rect) -> Rect {
    if area.height >= 12 {
        Rect {
            height: area.height.saturating_sub(2),
            ..area
        }
    } else {
        area
    }
}

/// Draws a frame and returns its clickable and draggable regions.
pub fn render(frame: &mut Frame, view: &View) -> Drawn {
    let panes = view.layout.split(frame.area());
    let mut drawn = Drawn::default();

    if let Some(area) = panes.files {
        let (spots, bar, pane) = files::render(frame, area, view);
        drawn.hints.extend(spots);
        drawn.bars.extend(bar);
        drawn.panes.files = Some(pane);
    }

    let (tracks_bar, tracks_drawn, language_popup) = tracks::render(frame, panes.tracks, view);
    drawn.bars.extend(tracks_bar);
    drawn.panes.tracks = Some(tracks_drawn);
    drawn.language_popup = language_popup;

    if let Some(area) = panes.editor {
        let (bar, pane) = editor::render(frame, area, view);
        drawn.bars.extend(bar);
        drawn.panes.editor = Some(pane);
    }

    if let (Some(area), crate::app::Log::Viewer { position }) = (panes.log, view.log) {
        drawn.log = Some(log::render(frame, area, view, position));
    }

    drawn
        .hints
        .extend(status::render(frame, panes.status, view));

    // Render modal overlays last so they sit above pane borders, while reserving
    // the status bar on normal terminals so active progress and alerts stay visible.
    let modal_area = modal_area(frame.area());
    drawn.encode = encode::render(frame, modal_area, view);
    drawn.path_box = open::render(frame, modal_area, view)
        .or_else(|| save::render(frame, modal_area, view));
    drawn.confirm = confirm::render(frame, modal_area, view);
    drawn.help = help::render(frame, modal_area, view);
    if let crate::app::Mode::CoverArt(editor) = view.mode {
        if let Some(picker) = &editor.picker {
            drawn.path_box = Some(open::render_image_picker(
                frame,
                modal_area,
                view.layout,
                view.theme,
                picker,
                editor.error.as_deref(),
            ));
        } else {
            let plan = editor.plan.clone().unwrap_or_default();
            let renames: Vec<_> = plan
                .renames
                .into_iter()
                .map(|rename| (rename.from, rename.to))
                .collect();
            drawn.cover_art = cover_art::render(
                frame,
                modal_area,
                cover_art::View {
                    dialog: &editor.dialog,
                    images: &editor.images(),
                    output_names: &plan.names,
                    renames: &renames,
                    theme: view.theme,
                    layout: view.layout,
                    error: editor.error.as_deref(),
                    ready: editor.plan.is_some(),
                },
            );
        }
    }

    match view.mode.covers_the_panes() {
        true => Drawn {
            help: drawn.help,
            confirm: drawn.confirm,
            path_box: drawn.path_box,
            encode: drawn.encode,
            cover_art: drawn.cover_art,
            ..Drawn::default()
        },
        false => drawn,
    }
}

/// Overwrites an in-bounds cell's symbol while preserving its style.
pub fn stamp(frame: &mut Frame, x: u16, y: u16, symbol: &str) {
    if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
        cell.set_symbol(symbol);
    }
}

pub fn titled_block(
    _layout: &Layout,
    theme: &Theme,
    title: impl Into<Line<'static>>,
    focused: bool,
) -> Block<'static> {
    let mut spans = vec![Span::raw(" ")];
    spans.extend(title.into().spans);
    spans.push(Span::raw(" "));
    let title = Line::from(spans);

    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme.border(focused))
        .title(title.patch_style(if focused {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }))
}

/// Replaces ASCII control characters (`\n`, `\r`, `\t`, etc.) with spaces so
/// `unicode-width` display counts always match rendered cells.
pub(crate) fn single_line(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.bytes().any(|b| b.is_ascii_control()) {
        return std::borrow::Cow::Borrowed(text);
    }
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    std::borrow::Cow::Owned(clean)
}

/// Shortens `text` to `width` cells by eliding from the start (preserving basenames).
pub fn elide_start(text: &str, width: usize) -> String {
    let text = single_line(text);
    if display_width(&text) <= width {
        return text.into_owned();
    }

    if width <= 1 {
        return "…".repeat(width);
    }

    let kept = suffix_within(&text, width - 1);
    format!("…{kept}")
}

/// Shortens `text` to `width` cells by keeping two-thirds at the front and one-third at the end.
pub fn elide_middle(text: &str, width: usize) -> String {
    let text = single_line(text);
    if display_width(&text) <= width {
        return text.into_owned();
    }

    if width <= 2 {
        return "…".repeat(width);
    }

    let keep = width - 1;
    let head = (keep * 2).div_ceil(3);
    let start = prefix_within(&text, head);
    let end = suffix_within(&text, keep - display_width(start));
    let start = prefix_within(&text, keep - display_width(end));

    format!("{start}…{end}")
}

/// Shortens `text` to `width` cells by eliding at the end.
pub fn elide_end(text: &str, width: usize) -> String {
    let text = single_line(text);
    if display_width(&text) <= width {
        return text.into_owned();
    }

    if width <= 1 {
        return "…".repeat(width);
    }

    let kept = prefix_within(&text, width - 1);
    format!("{kept}…")
}

/// Pads or truncates `text` to exactly `width` display cells.
pub fn fit(text: &str, width: usize) -> String {
    let shortened = elide_end(text, width);
    let length = display_width(&shortened);
    format!("{shortened}{}", " ".repeat(width.saturating_sub(length)))
}

/// Longest whole-grapheme prefix of `text` no wider than `width` terminal cells.
pub(crate) fn prefix_within(text: &str, width: usize) -> &str {
    let mut end = 0;
    let mut used = 0usize;

    for (at, grapheme) in text.grapheme_indices(true) {
        let Some(next) = used.checked_add(display_width(grapheme)) else {
            break;
        };
        if next > width {
            break;
        }
        used = next;
        end = at + grapheme.len();
    }

    &text[..end]
}

/// Longest whole-grapheme suffix of `text` no wider than `width` terminal cells.
pub(crate) fn suffix_within(text: &str, width: usize) -> &str {
    let mut start = text.len();
    let mut used = 0usize;

    for (at, grapheme) in text.grapheme_indices(true).rev() {
        let Some(next) = used.checked_add(display_width(grapheme)) else {
            break;
        };
        if next > width {
            break;
        }
        used = next;
        start = at;
    }

    &text[start..]
}

/// Display-cell window around a grapheme-indexed text caret.
fn caret_window(text: &str, caret: usize, width: usize) -> (String, String, String, String) {
    if width == 0 {
        return (String::new(), String::new(), String::new(), String::new());
    }

    let caret = caret.min(text.graphemes(true).count());
    let at = text
        .grapheme_indices(true)
        .nth(caret)
        .map_or(text.len(), |(at, _)| at);
    let (before_all, from_caret) = text.split_at(at);
    let under_length = from_caret.graphemes(true).next().map_or(0, str::len);
    let (under, after_all) = from_caret.split_at(under_length);

    let under = if under.is_empty() || display_width(under) == 0 || display_width(under) > width {
        " "
    } else {
        under
    };
    let remaining = width.saturating_sub(display_width(under));
    let lookahead = prefix_within(after_all, remaining.min(8).min(remaining / 3));
    let before = suffix_within(before_all, remaining.saturating_sub(display_width(lookahead)));
    let after = prefix_within(after_all, remaining.saturating_sub(display_width(before)));
    let used = display_width(before) + display_width(under) + display_width(after);

    (
        before.to_owned(),
        under.to_owned(),
        after.to_owned(),
        " ".repeat(width.saturating_sub(used)),
    )
}

/// Renders an editable text field windowed around `caret`, reversing `style` for the caret cell.
pub fn caret_spans(value: &str, caret: usize, width: usize, style: Style) -> Vec<Span<'static>> {
    let (before, under, after, padding) = caret_window(value, caret, width);

    vec![
        Span::styled(before, style),
        Span::styled(under, style.add_modifier(Modifier::REVERSED)),
        Span::styled(after, style),
        Span::styled(padding, style),
    ]
}

/// Formats a table header according to `style`.
pub fn header_lines(
    style: crate::layout::HeaderStyle,
    theme: &Theme,
    focused: bool,
    caption: Line<'static>,
    width: u16,
) -> Vec<Line<'static>> {
    use crate::layout::HeaderStyle;

    match style {
        HeaderStyle::Underline => vec![caption.patch_style(Modifier::UNDERLINED)],
        HeaderStyle::Rule => vec![caption, rule(theme, focused, width)],
    }
}

/// Eight-dot braille spinner frame indexed by elapsed time.
pub fn spinner_frame(elapsed_ms: u128) -> &'static str {
    const FRAMES: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

    FRAMES[(elapsed_ms / 90) as usize % FRAMES.len()]
}

/// Stamps column captions into a list pane's top border after its title.
pub fn captions_in_border(
    frame: &mut Frame,
    _layout: &Layout,
    area: Rect,
    title: &str,
    captions: &[(u16, String)],
) {
    if area.width < 4 || area.height == 0 {
        return;
    }

    let title_width = display_width(title).min(u16::MAX as usize) as u16;
    let title_end = area
        .x
        .saturating_add(2)
        .saturating_add(title_width)
        .saturating_add(1);
    let last = area.x + area.width - 1;
    let style = Style::default();

    for (offset, caption) in captions {
        let start = area.x.saturating_add(1).saturating_add(*offset);
        if start < title_end {
            continue;
        }

        let padded = format!(" {caption} ");
        let padded_width = display_width(&padded).min(u16::MAX as usize) as u16;
        let start = start.saturating_sub(1).max(title_end);
        // Skip captions that would be truncated against the right border rather than stamping a fragment.
        if start.saturating_add(padded_width) > last {
            continue;
        }

        let mut x = start;
        for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(padded.as_str(), true)
        {
            let width = display_width(grapheme) as u16;
            if width == 0 {
                continue;
            }
            if x.saturating_add(width) > last {
                break;
            }
            if let Some(cell) = frame.buffer_mut().cell_mut((x, area.y)) {
                cell.set_symbol(grapheme).set_style(style);
            }
            for trail in 1..width {
                if let Some(cell) = frame.buffer_mut().cell_mut((x + trail, area.y)) {
                    cell.set_symbol(" ").set_style(style);
                }
            }
            x += width;
        }
    }
}

/// Box-drawing horizontal rule in the pane's border color.
pub fn rule(theme: &Theme, focused: bool, width: u16) -> Line<'static> {
    Line::from(Span::styled(
        "─".repeat(width as usize),
        theme.rule(focused),
    ))
}

/// Tracks pane title with stream count and subdued non-stream caveats.
pub fn tracks_title(theme: &Theme, census: crate::model::Census, width: u16) -> Line<'static> {
    let counted = format!("{}", census.streams);

    let mut caveats = String::new();
    for (count, singular, plural) in [
        (census.chapters, "chapter", "chapters"),
        (census.attachments, "attachment", "attachments"),
        (census.tags, "tag", "tags"),
    ] {
        if count > 0 {
            let what = if count == 1 { singular } else { plural };
            caveats.push_str(&format!(" · {count} {what}"));
        }
    }

    let full = format!("Tracks ({counted}{caveats})");
    if caveats.is_empty() || full.chars().count() + 4 <= width as usize {
        return Line::from(vec![
            Span::raw(format!("Tracks ({counted}")),
            Span::styled(caveats, theme.caveat()),
            Span::raw(")"),
        ]);
    }

    let short = format!(" + {}", census.chapters + census.attachments + census.tags);
    if format!("Tracks ({counted}{short})").chars().count() + 4 <= width as usize {
        return Line::from(vec![
            Span::raw(format!("Tracks ({counted}")),
            Span::styled(short, theme.caveat()),
            Span::raw(")"),
        ]);
    }

    Line::from(format!("Tracks ({counted})"))
}

/// Pane title showing visible row range when the list overflows.
pub fn list_title(what: &str, offset: usize, rows: usize, total: usize) -> String {
    if rows == 0 || total <= rows {
        return format!("{what} ({total})");
    }

    format!(
        "{what} ({}-{} of {total})",
        offset + 1,
        (offset + rows).min(total)
    )
}

/// Draws a scrollbar into the pane's right border and returns a draggable `Bar`.
#[allow(clippy::too_many_arguments)]
pub fn scrollbar(
    frame: &mut Frame,
    layout: &Layout,
    theme: &Theme,
    pane: crate::app::Pane,
    area: Rect,
    header_height: u16,
    offset: usize,
    rows: usize,
    total: usize,
    focused: bool,
) -> Option<Bar> {
    let area = scroll_track(
        frame,
        layout,
        theme,
        area,
        header_height,
        offset,
        rows,
        total,
        focused,
    )?;

    Some(Bar {
        pane,
        area,
        rows,
        total,
        offset,
    })
}

/// Draws a scrollbar thumb into the right border without registering a draggable pane handle.
#[allow(clippy::too_many_arguments)]
pub fn scroll_track(
    frame: &mut Frame,
    _layout: &Layout,
    theme: &Theme,
    area: Rect,
    header_height: u16,
    offset: usize,
    rows: usize,
    total: usize,
    focused: bool,
) -> Option<Rect> {
    if rows == 0 || total <= rows || area.width == 0 {
        return None;
    }

    let thumb_style = theme.scrollbar_thumb(focused);
    let thumb = thumb(rows, total, offset);
    let x = area.x + area.width - 1;
    let first = area.y + 1 + header_height;

    for (row, y) in (first..).take(rows).enumerate() {
        if !thumb.contains(&row) {
            continue;
        }
        frame.buffer_mut().set_string(x, y, "\u{2551}", thumb_style);
    }

    Some(Rect {
        x,
        y: first,
        width: 1,
        height: rows as u16,
    })
}

/// Fixed-length thumb cell range within a track of `rows` cells for a list of `total` items at `offset`.
fn thumb(rows: usize, total: usize, offset: usize) -> std::ops::Range<usize> {
    let length = ((rows * rows + total / 2) / total).clamp(1, rows);
    let scrolled = total.saturating_sub(rows).max(1);
    let travel = rows.saturating_sub(length);
    let start = (offset.min(scrolled) * travel + scrolled / 2) / scrolled;

    start..start + length
}

/// Stamps overflow arrowheads (or active drag marks) into the top/rule and bottom edges of `area`.
pub fn overflow_marks(
    frame: &mut Frame,
    _layout: &Layout,
    area: Rect,
    rule_row: Option<u16>,
    offset: usize,
    rows: usize,
    total: usize,
    dragging: Option<DragFeedback>,
) {
    const UP: &str = "⌃⌃⌃⌃";
    const DOWN: &str = "⌄⌄⌄⌄";
    const MOVING_UP: &str = "↑↑↑↑";
    const MOVING_DOWN: &str = "↓↓↓↓";
    const BLOCKED: &str = "××××";

    let width = UP.chars().count() as u16;
    if rows == 0 || total <= rows || area.width < width + 4 {
        return;
    }

    let x = area.x + (area.width - width) / 2;

    let mark = |direction, ordinary| match dragging {
        Some(DragFeedback::Scrolling(_, active)) if active == direction => match direction {
            crate::app::Direction::Up => MOVING_UP,
            crate::app::Direction::Down => MOVING_DOWN,
        },
        Some(DragFeedback::Blocked(_, active)) if active == direction => BLOCKED,
        _ => ordinary,
    };

    let mut edges: Vec<(u16, &str)> = Vec::new();
    if offset > 0 {
        edges.push((
            rule_row.unwrap_or(area.y),
            mark(crate::app::Direction::Up, UP),
        ));
    }
    if offset + rows < total {
        edges.push((
            area.y + area.height - 1,
            mark(crate::app::Direction::Down, DOWN),
        ));
    }

    for (y, mark) in edges {
        for (index, character) in mark.chars().enumerate() {
            stamp(frame, x + index as u16, y, &character.to_string());
        }
    }
}

/// Content rectangle inset by the 1-cell pane border.
pub fn inner(_layout: &Layout, area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    #[test]
    fn stamp_updates_only_an_existing_cell_symbol() {
        let mut terminal = Terminal::new(TestBackend::new(1, 1)).unwrap();
        terminal
            .draw(|frame| {
                frame.buffer_mut()[(0, 0)].set_style(Style::default().add_modifier(Modifier::BOLD));
                stamp(frame, 0, 0, "├");
                stamp(frame, 1, 0, "x");
                stamp(frame, 0, 1, "y");
            })
            .unwrap();

        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.symbol(), "├");
        assert!(cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn autoscroll_strengthens_the_existing_edge_mark() {
        let at_bottom = |dragging| {
            let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    frame.render_widget(Block::bordered(), area);
                    overflow_marks(frame, &Layout::default(), area, None, 0, 3, 8, dragging);
                })
                .unwrap();

            (0..20)
                .map(|x| terminal.backend().buffer()[(x, 4)].symbol())
                .collect::<String>()
        };

        assert!(at_bottom(None).contains("⌄⌄⌄⌄"));
        assert!(
            at_bottom(Some(DragFeedback::Scrolling(
                crate::app::Pane::Tracks,
                crate::app::Direction::Down,
            )))
            .contains("↓↓↓↓")
        );
        assert!(
            at_bottom(Some(DragFeedback::Blocked(
                crate::app::Pane::Tracks,
                crate::app::Direction::Down,
            )))
            .contains("××××")
        );
    }

    #[test]
    fn dragging_the_thumb_lands_where_it_is_dragged() {
        use crate::app::Pane;

        for (rows, total) in [(5usize, 20usize), (20, 53), (3, 4), (10, 1000), (7, 8)] {
            let bar = Bar {
                pane: Pane::Tracks,
                area: Rect {
                    x: 40,
                    y: 2,
                    width: 1,
                    height: rows as u16,
                },
                rows,
                total,
                offset: 0,
            };

            let length = bar.thumb().len();
            let travel = rows - length;

            for top in 0..=travel {
                let offset = bar.offset_at(bar.area.y + top as u16, 0);
                let landed = Bar { offset, ..bar };

                assert_eq!(
                    landed.thumb().start,
                    top,
                    "{rows} of {total}: dragged to {top}, the thumb went to {}",
                    landed.thumb().start
                );
            }

            assert_eq!(
                bar.offset_at(bar.area.y, 0),
                0,
                "{rows} of {total}: the top is not the top"
            );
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

        let bar = Bar {
            pane: Pane::Tracks,
            area: Rect {
                x: 40,
                y: 2,
                width: 1,
                height: 10,
            },
            rows: 10,
            total: 40,
            offset: 12,
        };

        let thumb = bar.thumb();
        assert!(thumb.len() > 1, "the fixture needs a thumb with a middle");

        let middle = bar.area.y + thumb.start as u16 + 1;
        let grab = bar.grab(middle);

        assert_eq!(grab, 1, "the grab is not where it was taken hold of");

        let pressed = Bar {
            offset: bar.offset_at(middle, grab),
            ..bar
        };
        assert_eq!(pressed.thumb(), thumb, "pressing the thumb moved it");

        let jumped = Bar {
            offset: bar.offset_at(middle, 0),
            ..bar
        };
        assert_ne!(jumped.thumb(), thumb, "the fixture cannot show the jump");

        let below = bar.area.y + thumb.end as u16 + 1;
        assert_eq!(
            bar.grab(below),
            0,
            "a press on the track was treated as a grab"
        );
        assert!(
            bar.offset_at(below, 0) > bar.offset,
            "a press below the thumb did not scroll down"
        );
    }

    #[test]
    fn the_title_names_each_kind_and_only_the_streams_are_bold() {
        use crate::model::Census;

        let theme = Theme::light();
        let census = Census {
            streams: 27,
            chapters: 1,
            attachments: 0,
            tags: 15,
        };
        let title = tracks_title(&theme, census, 60);
        let text: String = title
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(text, "Tracks (27 · 1 chapter · 15 tags)");
        assert_eq!(title.spans[1].content, " · 1 chapter · 15 tags");
        assert_eq!(title.spans[1].style, theme.caveat());
        assert_eq!(
            title.spans[0].style,
            Style::default(),
            "the count keeps the title's own weight"
        );

        let narrow: String = tracks_title(&theme, census, 30)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(narrow, "Tracks (27 + 16)");

        let tiny: String = tracks_title(&theme, census, 14)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(tiny, "Tracks (27)");

        let bare = tracks_title(
            &theme,
            Census {
                streams: 27,
                ..Census::default()
            },
            60,
        );
        let text: String = bare
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(text, "Tracks (27)", "nothing to caveat, nothing said");
        assert!(
            bare.spans.iter().all(|span| span.content.trim() != "·"),
            "and no stray separator"
        );
    }

    #[test]
    fn the_title_uses_singular_labels_for_single_items() {
        use crate::model::Census;

        let title = tracks_title(
            &Theme::light(),
            Census {
                streams: 5,
                chapters: 1,
                attachments: 1,
                tags: 1,
            },
            80,
        );
        let text: String = title
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(text, "Tracks (5 · 1 chapter · 1 attachment · 1 tag)");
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

        #[test]
        fn text_that_fits_is_returned_unchanged(text in interesting_text()) {
            let width = display_width(&text);
            prop_assert_eq!(elide_end(&text, width), text.clone());
            prop_assert_eq!(elide_start(&text, width), text.clone());
            prop_assert_eq!(elide_middle(&text, width), text);
        }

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
    fn caret_window_keeps_extension_visible_on_long_filename() {
        let name = "The.Lord.of.the.Rings.The.Fellowship.of.the.Ring.2001.2160p.REMUX.HEVC.mkv";
        let caret = crate::app::stem_caret(name);
        let (before, under, after, padding) = caret_window(name, caret, 40);
        assert_eq!(under, ".");
        assert_eq!(after, "mkv");
        assert!(before.ends_with("REMUX.HEVC"), "got before={before:?}");
        assert_eq!(
            display_width(&before) + display_width(&under) + display_width(&after) + display_width(&padding),
            40
        );
    }

    #[test]
    fn eliding_a_full_path_keeps_the_basename_where_paths_differ() {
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
        assert!(
            short.starts_with("Suzume"),
            "the title is at the front: {short}"
        );
        assert!(
            short.ends_with(".mkv"),
            "the extension is at the back: {short}"
        );
        assert!(short.contains('…'));

        assert_eq!(
            elide_middle("short.mkv", 28),
            "short.mkv",
            "no marker when it already fits"
        );
    }

    #[test]
    fn eliding_text_keeps_the_start() {
        assert_eq!(elide_end("Director's commentary", 12), "Director's …");
        assert_eq!(
            elide_end("short", 12),
            "short",
            "no marker when it already fits"
        );
    }

    #[test]
    fn fitting_measures_terminal_cells_not_rust_characters() {
        assert_eq!(fit("日本", 3), "日…");
        assert_eq!(display_width(&fit("日本", 3)), 3);
        assert_eq!(elide_start("日本", 3), "…本");
        assert_eq!(elide_middle("日本", 3), "日…");
        assert_eq!(display_width(&elide_middle("日本", 3)), 3);
    }

    proptest! {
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
    fn eliding_counts_display_cells_not_bytes_or_characters() {
        let name = "日本語音声トラック";
        let elided = elide_end(name, 5);
        assert_eq!(display_width(&elided), 5, "got {elided:?}");
    }
}
