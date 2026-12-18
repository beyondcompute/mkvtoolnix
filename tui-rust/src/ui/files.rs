//! Source files pane.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::CursorState;

use super::{Focus, View, display_width, elide_middle, fit, inner, titled_block};

/// Mark for a missing file.
const MISSING: &str = "×";
/// Mark for a short or sparse file.
const MARK: &str = "▲";
/// Mark for a file modified on disk since identification (`CHANGED` takes precedence over `MARK`).
const CHANGED: &str = "≠";
const MARK_WIDTH: usize = 2;
/// Left-gutter pointer marking the source file of the row under the track cursor.
const SOURCE: &str = "▸";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileBadge {
    Missing,
    Changed,
    Incomplete,
    Scanning,
    None,
}

impl FileBadge {
    fn of(file: &crate::model::File, scanning: bool) -> Self {
        if file.is_missing() {
            Self::Missing
        } else if file.stale {
            Self::Changed
        } else if file.is_incomplete() {
            Self::Incomplete
        } else if scanning {
            Self::Scanning
        } else {
            Self::None
        }
    }
}

fn scanning(view: &View, file: &crate::model::File) -> bool {
    view.measuring.iter().any(|scanning| scanning == &file.id)
}

pub fn render(
    frame: &mut Frame,
    area: Rect,
    view: &View,
) -> (Vec<super::Spot>, Option<super::Bar>, super::PaneBox) {
    let focused = view.focus == Focus::Files;
    let body = inner(view.layout, area);

    let total = view.state.files.len();
    let rows = body.height as usize;
    let offset = view.file_offset.min(total.saturating_sub(rows));

    let title = super::list_title("Files", offset, rows, total);
    let block = titled_block(view.layout, view.theme, title.clone(), focused);

    let size_width = view
        .state
        .files
        .iter()
        .map(|file| {
            if file.is_missing() {
                "missing".len()
            } else {
                match file.size_and_expected() {
                    (size, None) => size.chars().count(),
                    (size, Some(whole)) => size.chars().count() + 3 + whole.chars().count(),
                }
            }
        })
        .max()
        .unwrap_or(0)
        .max(9);
    let container_width = 10usize;
    const PADDING: usize = 1;
    const GUTTER: usize = 2;
    let content_width = (body.width as usize).saturating_sub(GUTTER + PADDING);
    let name_width = content_width.saturating_sub(size_width + container_width + MARK_WIDTH + 2);

    let source = view.source_file.filter(|_| view.state.files.len() > 1);

    let mut lines: Vec<Line> = Vec::new();

    let captions = vec![
        (GUTTER as u16, "file".to_owned()),
        (
            (GUTTER + MARK_WIDTH + name_width + 1).min(u16::MAX as usize) as u16,
            "container".to_owned(),
        ),
        (
            (GUTTER + MARK_WIDTH + name_width + container_width + 2)
                .saturating_add(size_width)
                .saturating_sub("size".len())
                .min(u16::MAX as usize) as u16,
            "size".to_owned(),
        ),
    ];

    for (index, file) in view.state.files.iter().enumerate().skip(offset).take(rows) {
        let prefix = if file.appended { " + " } else { "" };

        // Elide the basename separately from `prefix` so `+` survives narrow widths.
        let room = name_width.saturating_sub(display_width(prefix));
        let shown = match room {
            0 => elide_middle(&format!("{prefix}{}", file.base_name()), name_width),
            room => format!("{prefix}{}", elide_middle(file.base_name(), room)),
        };

        let (size, expected) = file.size_and_expected();

        let drag = view
            .dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Files);
        let held = drag.filter(|_| index == view.file_cursor);

        let cursor_state = CursorState::for_row(index == view.file_cursor && focused, focused);
        let mut row = match held.is_some() {
            true => view.theme.held_row(),
            false => view.theme.row(cursor_state),
        };
        if file.appended && held.is_none() {
            row = view.theme.excluded_cell(row, cursor_state);
        }

        let from_here = source == Some(file.id.as_str());
        let marked = if from_here {
            row.patch(view.theme.source_mark(cursor_state))
        } else {
            row
        };

        let badge = FileBadge::of(file, scanning(view, file));
        let badge_span = match badge {
            FileBadge::Missing => Span::styled(
                format!(" {MISSING}"),
                row.patch(view.theme.alert_mark(cursor_state))
                    .remove_modifier(Modifier::DIM)
                    .add_modifier(Modifier::BOLD),
            ),
            FileBadge::Changed => Span::styled(
                format!(" {CHANGED}"),
                row.patch(view.theme.alert_mark(cursor_state))
                    .remove_modifier(Modifier::DIM)
                    .add_modifier(Modifier::BOLD),
            ),
            FileBadge::Incomplete => Span::styled(
                format!(" {MARK}"),
                row.patch(view.theme.alert_mark(cursor_state))
                    .remove_modifier(Modifier::DIM)
                    .add_modifier(Modifier::BOLD),
            ),
            FileBadge::Scanning => Span::styled(
                format!(" {}", super::spinner_frame(view.elapsed_ms)),
                row.patch(view.theme.working_mark(cursor_state))
                    .remove_modifier(Modifier::DIM),
            ),
            FileBadge::None => Span::styled(" ".repeat(MARK_WIDTH), row),
        };

        let size_span = if file.is_missing() {
            Span::styled(
                format!("{:>width$}", "missing", width = size_width),
                view.theme.alert_notice(),
            )
        } else {
            match &expected {
                None => Span::styled(format!("{size:>size_width$}"), row),
                Some(whole) => Span::styled(
                    format!(
                        "{:>width$}",
                        format!("{size} / {whole}"),
                        width = size_width
                    ),
                    view.theme.alert_notice(),
                ),
            }
        };

        lines.push(Line::from(vec![
            Span::styled(
                match (held, from_here) {
                    (Some(drag), _) => format!("{} ", drag.mark()),
                    (None, true) => format!("{SOURCE} "),
                    (None, false) => " ".repeat(GUTTER),
                },
                marked,
            ),
            Span::styled(shown.clone(), marked),
            badge_span,
            Span::styled(
                " ".repeat(name_width.saturating_sub(display_width(&shown))),
                row,
            ),
            Span::styled(format!(" {} ", fit(&file.container, container_width)), row),
            size_span,
            Span::styled(" ".repeat(PADDING), row),
        ]));
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled("(none)", view.theme.dim())));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
    super::captions_in_border(frame, view.layout, area, &title, &captions);
    let bar = super::scrollbar(
        frame,
        view.layout,
        view.theme,
        crate::app::Pane::Files,
        area,
        0,
        offset,
        rows,
        total,
        focused,
    );
    super::drag_edge_marks(
        frame,
        view.layout,
        area,
        None,
        offset,
        rows,
        total,
        view.dragging
            .filter(|drag| drag.pane() == crate::app::Pane::Files),
    );
    (
        Vec::new(),
        bar,
        super::PaneBox {
            area,
            body,
            header: 0,
            offset,
            total,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::FileBadge;
    use crate::model::File;

    #[test]
    fn file_badge_precedence_is_strict_and_marks_incomplete_without_declared_size() {
        let missing: File = serde_json::from_str(
            r#"{"id":"f0","fileName":"/x/a.mkv","completeness":"missing","stale":true}"#,
        )
        .unwrap();
        assert_eq!(FileBadge::of(&missing, true), FileBadge::Missing);

        let changed: File = serde_json::from_str(
            r#"{"id":"f1","fileName":"/x/b.mkv","completeness":"short","stale":true}"#,
        )
        .unwrap();
        assert_eq!(FileBadge::of(&changed, true), FileBadge::Changed);

        let short_no_declared: File = serde_json::from_str(
            r#"{"id":"f2","fileName":"/x/c.mkv","completeness":"short","size":1024}"#,
        )
        .unwrap();
        assert_eq!(FileBadge::of(&short_no_declared, true), FileBadge::Incomplete);

        let complete: File = serde_json::from_str(
            r#"{"id":"f3","fileName":"/x/d.mkv","completeness":"complete","size":1024}"#,
        )
        .unwrap();
        assert_eq!(FileBadge::of(&complete, true), FileBadge::Scanning);
        assert_eq!(FileBadge::of(&complete, false), FileBadge::None);
    }
}
