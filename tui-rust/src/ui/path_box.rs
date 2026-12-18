//! Shared layout, rendering, and hit-testing for path modal dialogs (Open and Save).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::layout::Layout;
use crate::theme::Theme;

use super::fit;

const LIST_ROWS: usize = 14;
const MAX_LIST_ROWS: usize = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    File,
    Directory,
    Parent,
}

pub struct Row {
    pub shown: String,
    pub chosen: bool,
    pub marked: bool,
    pub attachment_marked: bool,
    pub attachable_dim: bool,
    /// Highlighted in a distinct hue (e.g. `.mtxcfg` configuration files in Open).
    pub apart: bool,
    /// File row, child directory (`■`), or parent directory (`↑`).
    pub kind: RowKind,
    /// Superscript position in an ordered multi-file selection.
    pub order: Option<&'static str>,
    pub badge: Option<&'static str>,
    pub dim: bool,
}

pub struct Field {
    pub label: Option<&'static str>,
    pub value: String,
    pub caret: Option<usize>,
    pub dim: bool,
}

pub enum Rows<'a> {
    Owned(Vec<Row>),
    Lazy {
        len: usize,
        build: Box<dyn Fn(usize) -> Row + 'a>,
    },
}

impl Rows<'_> {
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(rows) => rows.len(),
            Self::Lazy { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn for_each_in(&self, from: usize, shown: usize, mut f: impl FnMut(usize, &Row)) {
        let end = from.saturating_add(shown).min(self.len());
        match self {
            Self::Owned(rows) => {
                for (offset, row) in rows[from..end].iter().enumerate() {
                    f(offset, row);
                }
            }
            Self::Lazy { build, .. } => {
                for (offset, index) in (from..end).enumerate() {
                    let row = build(index);
                    f(offset, &row);
                }
            }
        }
    }
}

impl From<Vec<Row>> for Rows<'static> {
    fn from(rows: Vec<Row>) -> Self {
        Self::Owned(rows)
    }
}

pub struct Surface<'a> {
    pub fields_before: Vec<Field>,
    pub rows: Rows<'a>,
    pub at: usize,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub actions: Vec<Action>,
    pub title: String,
    pub empty: String,
    pub footer: String,
}

pub struct Action {
    pub shown: &'static str,
    pub chosen: bool,
    pub available: bool,
    pub at: usize,
}

pub(super) fn box_width(area: Rect) -> u16 {
    area.width.saturating_sub(8).clamp(20, 80).min(area.width)
}

pub(super) fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

/// Geometry shared by drawing and hit testing. The form and terminal size
/// determine the layout, so changing the candidates or error keeps it in place.
struct Placement {
    area: Rect,
    inner: Rect,
    fields: usize,
    gap: bool,
    capacity: usize,
    shown: usize,
    from: usize,
    status: bool,
    actions: bool,
}

impl Placement {
    fn of(area: Rect, surface: &Surface<'_>) -> Self {
        const BORDER: u16 = 1;
        const FRAME: u16 = 2;
        let available = usize::from(area.height.saturating_sub(FRAME));
        let footer = usize::from(available > 0);
        let fields = surface.fields_before.len().min(available - footer);
        let mut remaining = available - footer - fields;
        let actions = !surface.actions.is_empty() && remaining > 0;
        remaining -= usize::from(actions);

        // Put errors or warnings in the gap above the buttons. On a short terminal keep
        // one list row ahead of this gap and leave the upper gap out as needed.
        let need_list = usize::from(!surface.rows.is_empty());
        let has_notice = surface.error.is_some() || surface.warning.is_some();
        let status = (actions && remaining > 1) || (has_notice && remaining > need_list);
        remaining -= usize::from(status);
        // Extra entries get the space left after the upper gap and one
        // uncovered terminal row above and below the dialog.
        let capacity = remaining
            .saturating_sub(3)
            .clamp(LIST_ROWS, MAX_LIST_ROWS)
            .min(remaining);
        let gap = remaining > capacity;
        let shown = surface.rows.len().min(capacity);
        let lines = fields
            + usize::from(gap)
            + capacity
            + usize::from(status)
            + usize::from(actions)
            + footer;

        let width = box_width(area);
        let height = (lines as u16 + FRAME).min(area.height);
        let area = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };

        let inner = Rect {
            x: area.x + BORDER.min(width),
            y: area.y + 1.min(height),
            width: width.saturating_sub(2 * BORDER),
            height: height.saturating_sub(FRAME),
        };

        Self {
            area,
            inner,
            fields,
            gap,
            capacity,
            shown,
            from: window(surface.at, surface.rows.len(), capacity),
            status,
            actions,
        }
    }
}

/// Rendered interactive geometry of a path dialog, emitted directly by `render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub area: Rect,
    pub fields: Vec<(Rect, usize)>,
    pub rows: Vec<(Rect, usize)>,
    pub buttons: Vec<(Rect, usize)>,
}

impl Rendered {
    /// Hit-tests `(x, y)` against rendered header input fields, returning the index into `fields_before`.
    pub fn hit_field(&self, x: u16, y: u16) -> Option<usize> {
        let point = (x, y).into();
        if !self.area.contains(point) {
            return None;
        }
        self.fields
            .iter()
            .find_map(|(rect, index)| rect.contains(point).then_some(*index))
    }

    /// Hit-tests `(x, y)`: `None` outside the dialog, `Some(None)` inside off controls,
    /// `Some(Some(index))` on a visible list row or action button.
    pub fn hit(&self, x: u16, y: u16) -> Option<Option<usize>> {
        let point = (x, y).into();
        if !self.area.contains(point) {
            return None;
        }
        if let Some(entry) = self
            .rows
            .iter()
            .find_map(|(rect, at)| rect.contains(point).then_some(*at))
        {
            return Some(Some(entry));
        }
        Some(
            self.buttons
                .iter()
                .find_map(|(rect, at)| rect.contains(point).then_some(*at)),
        )
    }
}

pub fn hit(area: Rect, surface: &Surface<'_>, x: u16, y: u16) -> Option<Option<usize>> {
    let placement = Placement::of(area, surface);
    build_body(surface, &Theme::dark(), &placement)
        .1
        .hit(x, y)
}

pub fn render(
    frame: &mut Frame,
    area: Rect,
    layout: &Layout,
    theme: &Theme,
    surface: Surface<'_>,
) -> Rendered {
    let placement = Placement::of(area, &surface);
    let (lines, rendered) = build_body(&surface, theme, &placement);

    frame.render_widget(Clear, placement.area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            layout,
            theme,
            Line::from(Span::styled(surface.title, theme.heading())),
            true,
        )),
        placement.area,
    );
    if placement.shown > 0 && surface.rows.len() > placement.shown && placement.area.width >= 4 {
        let list_header = (placement.fields + usize::from(placement.gap)) as u16;
        super::scroll_track(
            frame,
            layout,
            theme,
            placement.area,
            list_header,
            placement.from,
            placement.shown,
            surface.rows.len(),
            true,
        );
    }
    rendered
}

fn build_body(
    surface: &Surface<'_>,
    theme: &Theme,
    placement: &Placement,
) -> (Vec<Line<'static>>, Rendered) {
    let mut rendered = Rendered {
        area: placement.area,
        fields: Vec::new(),
        rows: Vec::new(),
        buttons: Vec::new(),
    };
    if placement.inner.height == 0 {
        return (Vec::new(), rendered);
    }
    let width = placement.inner.width;
    let path = theme.destination();

    // Align all field values to the widest visible label.
    let field_offset = surface.fields_before.len() - placement.fields;
    let fields = &surface.fields_before[field_offset..];
    let labels = fields
        .iter()
        .filter_map(|field| field.label)
        .map(|label| super::display_width(label) + 2)
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(placement.inner.height as usize);
    for (idx, field) in fields.iter().enumerate() {
        let field_row = lines.len();
        if width > 0 && field_row < placement.inner.height as usize {
            rendered.fields.push((
                Rect::new(
                    placement.inner.x,
                    placement.inner.y + field_row as u16,
                    width,
                    1,
                ),
                field_offset + idx,
            ));
        }
        lines.push(field_line(field, theme, width, path, labels));
    }
    if placement.gap {
        lines.push(Line::default());
    }
    let list_end = lines.len() + placement.capacity;

    if surface.rows.is_empty() && placement.capacity > 0 {
        lines.push(Line::from(Span::styled(
            padded_fit(&surface.empty, width as usize),
            theme.read_only(),
        )));
    } else {
        surface.rows.for_each_in(placement.from, placement.shown, |offset, row| {
            let row_line = lines.len();
            if width > 0 && row_line < placement.inner.height as usize {
                rendered.rows.push((
                    Rect::new(
                        placement.inner.x,
                        placement.inner.y + row_line as u16,
                        width,
                        1,
                    ),
                    placement.from + offset,
                ));
            }
            lines.push(build_row_line(row, width, theme));
        });
    }
    lines.resize_with(list_end, Line::default);

    if placement.status {
        let status = if let Some(error) = &surface.error {
            Line::from(Span::styled(
                padded_fit(&format!(" \u{00d7} {error}"), width as usize),
                theme.alert_notice(),
            ))
        } else if let Some(warning) = &surface.warning {
            Line::from(Span::styled(
                padded_fit(&format!(" \u{25b2} {warning}"), width as usize),
                theme.notice(),
            ))
        } else {
            Line::default()
        };
        lines.push(status);
    }
    if placement.actions {
        let action_row = lines.len();
        let (line, buttons) = action_line_with_rects(
            placement.inner.x,
            placement.inner.y.saturating_add(action_row as u16),
            width as usize,
            &surface.actions,
            theme,
        );
        if width > 0 && action_row < placement.inner.height as usize {
            rendered.buttons = buttons;
        }
        lines.push(line);
    }
    let footer = match (&surface.error, &surface.warning, placement.status) {
        (Some(error), _, false) => {
            padded_fit(&format!(" \u{00d7} {error} ·{}", surface.footer), width as usize)
        }
        (None, Some(warning), false) => padded_fit(
            &format!(" \u{25b2} {warning} ·{}", surface.footer),
            width as usize,
        ),
        _ => padded_fit(&surface.footer, width as usize),
    };
    lines.push(Line::from(Span::styled(footer, theme.footer())));
    (lines, rendered)
}

fn build_row_line(row: &Row, width: u16, theme: &Theme) -> Line<'static> {
    let style = if row.chosen {
        theme.text_entry()
    } else if row.attachable_dim {
        theme.attachable_dim()
    } else if row.dim {
        theme.dim()
    } else if row.apart {
        theme.configuration()
    } else {
        theme.normal()
    };
    let is_dir = matches!(row.kind, RowKind::Directory | RowKind::Parent);
    let mark_style = if row.chosen {
        theme.text_entry()
    } else if is_dir {
        theme.directory()
    } else {
        style
    };
    let marks = match row.kind {
        RowKind::Parent => " \u{2191} ".to_owned(),
        RowKind::Directory => " \u{25a0} ".to_owned(),
        RowKind::File => {
            let tick = if row.marked { "\u{2713}" } else { " " };
            match row.order {
                Some(order) => format!("{order}{tick} "),
                None => format!(" {tick} "),
            }
        }
    };

    let marks_width = if row.attachment_marked {
        3
    } else {
        super::display_width(&marks)
    };
    let badge_gap = 2usize;
    let badge_text = row.badge.filter(|badge| {
        (width as usize) >= marks_width + 12 + badge_gap + super::display_width(badge)
    });
    let badge_cost = badge_text.map_or(0, |badge| badge_gap + super::display_width(badge));
    let right_pad = usize::from(badge_text.is_none() && (width as usize) > marks_width);
    let entry_room = (width as usize).saturating_sub(marks_width + badge_cost + right_pad);
    let shown = super::elide_middle(&row.shown, entry_room);
    let used = marks_width + super::display_width(&shown) + badge_cost;
    let pad = " ".repeat((width as usize).saturating_sub(used));

    let mut spans = Vec::with_capacity(6);
    if row.attachment_marked {
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled("+", theme.attachment_mark(row.chosen)));
        spans.push(Span::styled(" ", style));
    } else {
        spans.push(Span::styled(marks, mark_style));
    }
    spans.push(Span::styled(shown, style));
    if let Some(badge) = badge_text {
        spans.push(Span::styled(format!("{pad}  "), style));
        spans.push(Span::styled(badge, theme.attachment_tag(row.chosen)));
    } else {
        spans.push(Span::styled(pad, style));
    }
    Line::from(spans)
}

pub(super) fn action_line(width: usize, actions: &[Action], theme: &Theme) -> Line<'static> {
    action_line_with_rects(0, 0, width, actions, theme).0
}

pub(super) fn action_line_with_rects(
    x: u16,
    y: u16,
    width: usize,
    actions: &[Action],
    theme: &Theme,
) -> (Line<'static>, Vec<(Rect, usize)>) {
    let mut spans = Vec::new();
    let mut rects = Vec::new();
    let mut used = 0;
    for ((from, to, _), action) in button_positions(width, actions).into_iter().zip(actions) {
        let slot = to.saturating_sub(from);
        let label = button(action.shown, slot);
        let drawn_width = super::display_width(&label);
        let left_pad = slot.saturating_sub(drawn_width) / 2;
        let leading = from.saturating_sub(used) + left_pad;
        if leading > 0 {
            spans.push(Span::raw(" ".repeat(leading)));
        }
        let style = if action.chosen && !action.available {
            theme.dim().add_modifier(ratatui::style::Modifier::REVERSED)
        } else if action.chosen {
            theme.text_entry()
        } else if !action.available {
            theme.dim()
        } else {
            theme.normal()
        };
        let start = from + left_pad;
        if drawn_width >= 2 && start + drawn_width <= width {
            rects.push((
                Rect::new(x.saturating_add(start as u16), y, drawn_width as u16, 1),
                action.at,
            ));
        }
        spans.push(Span::styled(label, style));
        used = start + drawn_width;
    }
    (Line::from(spans), rects)
}

/// Horizontal `(start, end, action_index)` spans for centred action buttons within `width`.
pub(super) fn button_positions(width: usize, actions: &[Action]) -> Vec<(usize, usize, usize)> {
    let gaps = actions.len().saturating_sub(1);
    let wanted: Vec<usize> = actions
        .iter()
        .map(|action| super::display_width(action.shown) + 4)
        .collect();

    let widths: Vec<usize> = if wanted.iter().sum::<usize>() + gaps <= width {
        wanted
    } else {
        let each = width.saturating_sub(gaps) / actions.len().max(1);
        wanted.iter().map(|wanted| each.min(*wanted)).collect()
    };

    let total = widths.iter().sum::<usize>() + gaps;
    let mut from = width.saturating_sub(total) / 2;
    actions
        .iter()
        .zip(widths)
        .map(|(action, wanted)| {
            let start = from.min(width);
            let end = (start + wanted).min(width);
            from = end + 1;
            (start, end, action.at)
        })
        .collect()
}

/// Formats a bracketed button label fitted to `width` cells.
pub(super) fn button(shown: &str, width: usize) -> String {
    if width < 2 {
        return String::new();
    }

    if width > 4 {
        let label = super::elide_middle(shown, width - 4);
        if super::display_width(&label) + 4 <= width {
            return format!("[ {label} ]");
        }
    }

    format!("[{}]", super::elide_middle(shown, width - 2))
}

fn padded_fit(text: &str, width: usize) -> String {
    if width <= 1 {
        fit(text, width)
    } else {
        format!("{} ", fit(text, width - 1))
    }
}

fn field_line(
    field: &Field,
    theme: &Theme,
    width: u16,
    path: Style,
    labels: usize,
) -> Line<'static> {
    let room = (width as usize).saturating_sub(2 + labels);
    let value = if field.dim { theme.dim() } else { path };
    let mut spans = vec![Span::raw(" ")];
    if labels > 0 {
        let label = field.label.unwrap_or("");
        let padding = labels.saturating_sub(super::display_width(label));
        spans.push(Span::styled(
            format!("{label}{}", " ".repeat(padding)),
            theme.dim(),
        ));
    }
    if let Some(caret) = field.caret {
        spans.extend(super::caret_spans(&field.value, caret, room, value));
    } else {
        spans.push(Span::styled(super::elide_start(&field.value, room), value));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_always_contains_the_position() {
        for most in [1usize, 3, 8, LIST_ROWS, MAX_LIST_ROWS] {
            for total in 1..25usize {
                for at in 0..total {
                    let from = window(at, total, most);
                    assert!(at >= from && at < from + total.min(most));
                }
            }
        }
    }

    fn buttons(shown: &[&'static str]) -> Vec<Action> {
        shown
            .iter()
            .enumerate()
            .map(|(at, shown)| Action {
                shown,
                chosen: false,
                available: true,
                at,
            })
            .collect()
    }

    #[test]
    fn buttons_stay_inside_the_box_at_every_width() {
        for width in 1..80usize {
            for shown in [
                &["Save"][..],
                &["Use destination", "New directory…"][..],
                &["Create", "Cancel"][..],
            ] {
                let actions = buttons(shown);
                let positions = button_positions(width, &actions);

                for ((from, to, _), action) in positions.iter().zip(&actions) {
                    assert!(
                        *to <= width,
                        "{:?} at width {width} ends at {to}",
                        action.shown
                    );
                    let drawn = button(action.shown, to - from);
                    assert!(
                        super::super::display_width(&drawn) <= to - from,
                        "{drawn:?} overflows the {} cells it was given",
                        to - from
                    );
                }

                for pair in positions.windows(2) {
                    assert!(pair[0].1 <= pair[1].0, "buttons overlap at width {width}");
                }
            }
        }
    }

    #[test]
    fn empty_surface_is_fitted_to_width() {
        let theme = Theme::dark();
        let surface = Surface {
            title: "Open".into(),
            fields_before: Vec::new(),
            empty: "very long empty message that exceeds short width".into(),
            rows: Vec::new().into(),
            at: 0,
            error: None,
            warning: None,
            actions: Vec::new(),
            footer: "esc cancel".into(),
        };
        let placement = Placement::of(Rect::new(0, 0, 30, 20), &surface);
        let (lines, _) = build_body(&surface, &theme, &placement);
        // Ensure no line exceeds placement.inner.width
        for line in &lines {
            let width: usize = line.spans.iter().map(|s| super::super::display_width(&s.content)).sum();
            assert!(width <= placement.inner.width as usize);
        }
    }

    #[test]
    fn error_with_empty_actions_does_not_clip_footer() {
        let theme = Theme::dark();
        let surface = Surface {
            title: "Open".into(),
            fields_before: Vec::new(),
            empty: "empty".into(),
            rows: vec![Row {
                order: None,
                marked: false,
                attachment_marked: false,
                attachable_dim: false,
                chosen: true,
                dim: false,
                apart: false,
                kind: RowKind::File,
                badge: None,
                shown: "file.mkv".into(),
            }]
            .into(),
            at: 0,
            error: Some("Permission denied".into()),
            warning: None,
            actions: Vec::new(),
            footer: "enter open  esc cancel".into(),
        };
        let placement = Placement::of(Rect::new(0, 0, 50, 20), &surface);
        assert!(placement.status, "status line should be allocated when there is an error and actions is empty");
        let (lines, _) = build_body(&surface, &theme, &placement);
        let last_line = lines.last().expect("footer line");
        let rendered: String = last_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered.contains("enter open  esc cancel"), "footer must retain key hints without clipping: {rendered}");
    }

    #[test]
    fn row_shown_keeps_one_cell_right_margin() {
        let theme = Theme::dark();
        // A 5-char name fits in width 9 with 3-cell marks and a 1-cell right margin.
        let surface = Surface {
            title: "Files".into(),
            fields_before: Vec::new(),
            empty: "".into(),
            rows: vec![Row {
                order: None,
                marked: false,
                attachment_marked: false,
                attachable_dim: false,
                chosen: false,
                dim: false,
                apart: false,
                kind: RowKind::File,
                badge: None,
                shown: "12345".into(),
            }]
            .into(),
            at: 0,
            error: None,
            warning: None,
            actions: Vec::new(),
            footer: "esc cancel".into(),
        };
        let placement = Placement {
            area: Rect::new(0, 0, 11, 10),
            inner: Rect::new(1, 1, 9, 8), // width = 9. marks = 3. right_pad = 1. room = 5.
            fields: 0,
            from: 0,
            capacity: 1,
            shown: 1,
            gap: false,
            status: false,
            actions: false,
        };
        let (lines, _) = build_body(&surface, &theme, &placement);
        let file_line = &lines[0];
        let shown_span = &file_line.spans[1];
        assert_eq!(shown_span.content, "12345", "5-char name should fit with 3-cell marks and 1-cell right margin");
        let rendered: String = file_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered, "   12345 ");
    }

    #[test]
    fn width_four_button_uses_tight_brackets_and_action_line_matches_positions() {
        assert_eq!(button("ok", 4), "[ok]");
        assert_ne!(button("Save", 4), "[  ]");

        let theme = Theme::dark();
        let actions = buttons(&["a", "Cancel"]);
        // Width 15 gives both buttons exact slots; force a narrow button narrower than its slot via width 12.
        let positions = button_positions(12, &actions);
        let line = action_line(12, &actions, &theme);
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let second_start = positions[1].0;
        assert_eq!(
            rendered.chars().nth(second_start),
            Some('['),
            "second button drifted from button_positions: {rendered:?} vs {positions:?}"
        );
    }

    #[test]
    fn marked_attachment_row_renders_plus_block_and_flush_badge() {
        for (theme, which) in [(Theme::dark(), "dark"), (Theme::light(), "light")] {
            let surface = Surface {
                title: " open ".into(),
                fields_before: Vec::new(),
                empty: String::new(),
                rows: vec![Row {
                    order: None,
                    marked: false,
                    attachment_marked: true,
                    attachable_dim: false,
                    chosen: true,
                    dim: false,
                    apart: false,
                    kind: RowKind::File,
                    badge: Some(" attachment! "),
                    shown: "poster.jpg".into(),
                }]
                .into(),
                at: 0,
                error: None,
                warning: None,
                actions: Vec::new(),
                footer: "esc cancel".into(),
            };

            let placement = Placement {
                area: Rect::new(0, 0, 50, 10),
                inner: Rect::new(1, 1, 40, 8),
                fields: 0,
                from: 0,
                capacity: 1,
                shown: 1,
                gap: false,
                status: false,
                actions: false,
            };
            let (lines, _) = build_body(&surface, &theme, &placement);
            let rendered: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(crate::ui::display_width(&rendered), 40, "{which}: {rendered:?}");
            assert!(rendered.starts_with(" + poster.jpg"), "{which}: {rendered:?}");
            assert!(rendered.ends_with(" attachment! "), "{which}: {rendered:?}");

            let plus_span = &lines[0].spans[1];
            assert_eq!(plus_span.content, "+");
            assert_eq!(plus_span.style, theme.attachment_mark(true), "{which}");
            let badge_span = lines[0].spans.last().expect("badge span");
            assert_eq!(badge_span.content, " attachment! ");
            assert_eq!(badge_span.style, theme.attachment_tag(true), "{which}");

            // Narrow box omits the right-aligned badge rather than crushing the filename.
            let narrow = Placement {
                area: Rect::new(0, 0, 26, 10),
                inner: Rect::new(1, 1, 24, 8),
                ..placement
            };
            let (narrow_lines, _) = build_body(&surface, &theme, &narrow);
            let narrow_rendered: String = narrow_lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(crate::ui::display_width(&narrow_rendered), 24);
            assert!(!narrow_rendered.contains("attachment!"), "{which}: {narrow_rendered:?}");
        }
    }

    #[test]
    fn overflowing_file_list_draws_scrollbar_aligned_to_list_rows() {
        let layout = Layout::default();
        let theme = Theme::dark();
        let rows: Vec<Row> = (0..15)
            .map(|n| Row {
                order: None,
                marked: false,
                attachment_marked: false,
                attachable_dim: false,
                chosen: n == 0,
                dim: false,
                apart: false,
                kind: RowKind::File,
                badge: None,
                shown: format!("track_{n:02}.mkv"),
            })
            .collect();

        let render_at = |at: usize, count: usize| {
            let shown_rows: Vec<_> = rows
                .iter()
                .take(count)
                .enumerate()
                .map(|(i, row)| Row {
                    chosen: i == at,
                    shown: row.shown.clone(),
                    ..*row
                })
                .collect();
            let surface = Surface {
                title: "open".into(),
                fields_before: vec![Field {
                    label: Some("directory"),
                    value: "/media".to_owned(),
                    caret: None,
                    dim: false,
                }],
                empty: String::new(),
                rows: shown_rows.into(),
                at,
                error: None,
                warning: None,
                actions: Vec::new(),
                footer: "esc cancel".into(),
            };
            let placement = Placement::of(Rect::new(0, 0, 60, 16), &surface);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 16)).unwrap();
            let mut rendered = None;
            terminal
                .draw(|frame| {
                    rendered = Some(render(frame, frame.area(), &layout, &theme, surface));
                })
                .unwrap();
            let area = rendered.expect("rendered").area;
            let right_x = area.x + area.width - 1;
            let list_header = (placement.fields + usize::from(placement.gap)) as u16;
            let list_start_y = area.y + 1 + list_header;
            let above_list = (area.y + 1..list_start_y)
                .map(|y| terminal.backend().buffer()[(right_x, y)].symbol().to_owned())
                .collect::<Vec<_>>();
            let list_border = (list_start_y..list_start_y + placement.shown as u16)
                .map(|y| terminal.backend().buffer()[(right_x, y)].symbol().to_owned())
                .collect::<Vec<_>>();
            (above_list, list_border)
        };

        let (above_top, top) = render_at(0, 15);
        assert!(!above_top.iter().any(|s| s == "\u{2551}"), "{above_top:?}");
        assert_eq!(top[0], "\u{2551}", "{top:?}");
        assert_ne!(top[top.len() - 1], "\u{2551}", "{top:?}");

        let (_, bottom) = render_at(14, 15);
        assert_ne!(bottom[0], "\u{2551}", "{bottom:?}");
        assert_eq!(bottom[bottom.len() - 1], "\u{2551}", "{bottom:?}");

        let (_, short) = render_at(0, 3);
        assert!(!short.iter().any(|s| s == "\u{2551}"), "{short:?}");
    }
}
