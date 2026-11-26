//! Pointer hit-testing and mouse drag state machine.
//!
//! Translates screen coordinates into pane, row, and column hits using the same
//! `Layout::split` and column widths as the renderer, and converts mouse events
//! into `Action`s without coupling `App` to terminal geometry.

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::{Action, Direction, Pane};
use crate::layout::{Column, Layout};
use crate::ui::inner;

/// Current scroll offsets for each scrollable pane.
#[derive(Debug, Clone, Copy, Default)]
pub struct Offsets {
    pub tracks: usize,
    pub files: usize,
    pub properties: usize,
}

/// Resolved pane, list row, column, and autoscroll edge under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub pane: Pane,
    /// List index under the pointer (`None` on borders, headers, or empty space below rows).
    pub row: Option<usize>,
    /// True when the pointer is on the caption line of the tracks header.
    pub header: bool,
    /// Track table column (`None` outside the tracks pane or in inter-column gaps).
    pub column: Option<Column>,
    /// Autoscroll edge zone (the pane border plus the two nearest list rows).
    pub edge: Option<Direction>,
}

/// Resolves screen coordinates `(x, y)` against the exact pane geometry emitted by [`crate::ui::render`].
pub fn hit_drawn(panes: &crate::ui::PanesDrawn, x: u16, y: u16) -> Option<Hit> {
    if let Some(editor) = panes.editor
        && contains(editor.area, x, y)
    {
        return Some(Hit {
            pane: Pane::Properties,
            row: row_in(editor.body, x, y, editor.header, editor.offset),
            header: false,
            column: None,
            edge: None,
        });
    }

    if let Some(files) = panes.files
        && contains(files.area, x, y)
    {
        return Some(Hit {
            pane: Pane::Files,
            row: row_in(files.body, x, y, files.header, files.offset),
            header: false,
            column: None,
            edge: edge_in(files.body, y, files.header),
        });
    }

    if let Some(tracks) = &panes.tracks
        && contains(tracks.pane.area, x, y)
    {
        let body = tracks.pane.body;
        let header = tracks.pane.header;

        return Some(Hit {
            pane: Pane::Tracks,
            row: row_in(body, x, y, header, tracks.pane.offset),
            header: (header > 0)
                && (body.height > 0)
                && (y == body.y)
                && (x >= body.x)
                && (x < body.x + body.width),
            column: column_in_drawn(body, &tracks.columns, x),
            edge: edge_in(body, y, header),
        });
    }

    None
}

/// Resolves screen coordinates `(x, y)` to a [`Hit`], or `None` outside the three main panes.
pub fn hit(layout: &Layout, area: Rect, offsets: Offsets, x: u16, y: u16) -> Option<Hit> {
    let split = layout.split(area);
    let tracks_body = inner(layout, split.tracks);
    let shown = layout.columns_for(tracks_body.width);
    let columns = crate::layout::starts_of(&shown)
        .into_iter()
        .zip(shown)
        .map(|(start, (column, width))| (tracks_body.x.saturating_add(start), width, column))
        .collect();

    let panes = crate::ui::PanesDrawn {
        files: split.files.map(|area| crate::ui::PaneBox {
            area,
            body: inner(layout, area),
            header: 0,
            offset: offsets.files,
            total: 0,
        }),
        tracks: Some(crate::ui::TracksDrawn {
            pane: crate::ui::PaneBox {
                area: split.tracks,
                body: tracks_body,
                header: layout.tracks_header.height(),
                offset: offsets.tracks,
                total: 0,
            },
            columns,
            sticky_tags: false,
        }),
        editor: split.editor.map(|area| crate::ui::PaneBox {
            area,
            body: inner(layout, area),
            header: 0,
            offset: offsets.properties,
            total: 0,
        }),
    };

    hit_drawn(&panes, x, y)
}

fn contains(area: Rect, x: u16, y: u16) -> bool {
    x >= area.x && x < area.x + area.width && y >= area.y && y < area.y + area.height
}

fn row_in(body: Rect, x: u16, y: u16, header: u16, offset: usize) -> Option<usize> {
    if x < body.x || x >= body.x + body.width {
        return None;
    }
    let first = body.y + header;
    (y >= first && y < body.y + body.height).then(|| (y - first) as usize + offset)
}

/// Autoscroll zone covering the pane border and the nearest two list rows.
fn edge_in(body: Rect, y: u16, header: u16) -> Option<Direction> {
    if body.height.saturating_sub(header) == 0 {
        return None;
    }
    const ROWS: u16 = 2;

    let first = body.y.saturating_add(header);
    let last = body.y.saturating_add(body.height.saturating_sub(1));
    let from_top = y.saturating_sub(first);
    let from_bottom = last.saturating_sub(y);

    if from_top < ROWS && from_top <= from_bottom {
        Some(Direction::Up)
    } else if from_bottom < ROWS {
        Some(Direction::Down)
    } else {
        None
    }
}

/// Resolves screen column `x` to a track table [`Column`] from rendered column spans (`None` in inter-column gaps).
fn column_in_drawn(body: Rect, columns: &[(u16, u16, Column)], x: u16) -> Option<Column> {
    if x < body.x || x >= body.x + body.width {
        return None;
    }

    columns.iter().find_map(|&(left, width, column)| {
        (x >= left && x < left.saturating_add(width)).then_some(column)
    })
}

/// Application state about the target under the pointer needed to interpret a mouse event.
#[derive(Debug, Clone, Copy, Default)]
pub struct Under {
    /// Current cursor position in the pane's reorder step units (rows for tracks, sibling bands for files).
    pub cursor: usize,
    /// Pointer target in the same reorder step units (`None` when not over a list row).
    pub target: Option<usize>,
    /// Whether the row under the pointer can be dragged to reorder.
    pub movable: bool,
    /// Whether the tracks header is currently showing the sticky tags caption row.
    pub sticky_tags: bool,
    /// Whether a modal dialog is open over the panes (blocking background pane clicks/drags).
    pub covered: bool,
}

/// Pointer drag and click state across mouse events.
#[derive(Debug, Default)]
pub struct Pointer {
    /// Active scrollbar drag: `(pane, grab_offset_within_thumb)`.
    bar: Option<(Pane, u16)>,
    /// Pane in which a movable row is currently held for drag-reordering.
    held: Option<Pane>,
    /// Active autoscroll edge while a held row rests at a viewport boundary.
    edge: Option<Direction>,
    /// Hit where the left mouse button went down (completed as a cell click on button-up if `!moved`).
    pressed: Option<Hit>,
    /// Whether a drag motion occurred since `pressed`.
    moved: bool,
    /// Last screen row seen during an active row drag, used to prevent boundary oscillation across multi-row blocks.
    last_drag_row: Option<usize>,
}

impl Pointer {
    /// Whether a row is currently being dragged.
    pub fn is_dragging(&self) -> bool {
        self.held.is_some()
    }

    /// The pane holding a dragged row and any autoscroll edge it is requesting.
    pub fn drag_request(&self) -> Option<(Pane, Option<Direction>)> {
        self.held.map(|pane| (pane, self.edge))
    }

    /// Updates the autoscroll edge for the active drag pane.
    pub fn dragged_to(&mut self, edge: Option<(Pane, Direction)>) {
        self.edge = edge
            .filter(|(pane, _)| Some(*pane) == self.held)
            .map(|(_, direction)| direction);
    }

    /// Emits one reorder step on idle ticks while a dragged row rests at an autoscroll edge.
    pub fn autoscroll(&self) -> Option<Action> {
        self.edge.map(Action::Reorder)
    }

    /// Handles presses and drags on pane scrollbars (checked before pane row hits because
    /// scrollbars sit on the pane border).
    pub fn on_a_bar(
        &mut self,
        kind: MouseEventKind,
        bars: &[crate::ui::Bar],
        x: u16,
        y: u16,
    ) -> Vec<Action> {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(bar) = bars.iter().find(|bar| bar.holds(x, y)) else {
                    return Vec::new();
                };

                self.held = None;
                self.edge = None;
                self.pressed = None;
                self.moved = false;
                self.last_drag_row = None;
                self.bar = Some((bar.pane, bar.grab(y)));

                vec![Action::ScrollTo(bar.pane, bar.offset_at(y, bar.grab(y)))]
            }

            MouseEventKind::Drag(MouseButton::Left) => {
                let Some((pane, grab)) = self.bar else {
                    return Vec::new();
                };
                let Some(bar) = bars.iter().find(|bar| bar.pane == pane) else {
                    return Vec::new();
                };

                vec![Action::ScrollTo(pane, bar.offset_at(y, grab))]
            }

            MouseEventKind::Up(MouseButton::Left) => {
                self.bar = None;
                Vec::new()
            }

            _ => Vec::new(),
        }
    }

    /// Whether a scrollbar is currently being dragged.
    pub fn on_the_bar(&self) -> bool {
        self.bar.is_some()
    }

    /// Resets any active drag, scrollbar, or autoscroll state.
    pub fn reset(&mut self) {
        self.bar = None;
        self.held = None;
        self.edge = None;
        self.pressed = None;
        self.moved = false;
        self.last_drag_row = None;
    }

    fn dragging(&self) -> bool {
        self.held.is_some()
    }
}

impl Pointer {
    /// Translates a mouse event on the main panes into [`Action`]s.
    pub fn actions(
        &mut self,
        kind: MouseEventKind,
        landed: Option<Hit>,
        under: Under,
    ) -> Vec<Action> {
        let Under {
            cursor,
            target,
            movable,
            sticky_tags,
            covered,
        } = under;

        if covered {
            self.reset();
            return Vec::new();
        }
        if kind == MouseEventKind::Down(MouseButton::Left) {
            self.pressed = landed;
            self.moved = false;
        } else if kind == MouseEventKind::Drag(MouseButton::Left) {
            self.moved = true;
        }

        match (kind, landed) {
            (MouseEventKind::Down(MouseButton::Left), Some(landed)) => {
                let list = matches!(landed.pane, Pane::Tracks | Pane::Files);
                self.held = (list && landed.row.is_some() && movable).then_some(landed.pane);
                self.edge = None;
                self.last_drag_row = self.held.and(landed.row);

                let mut actions = vec![Action::Point(landed.pane, landed.row)];

                if (landed.pane == Pane::Tracks)
                    && landed.header
                    && sticky_tags
                    && (landed.column == Some(Column::Copy))
                {
                    actions.push(Action::ToggleAllTags);
                }

                actions
            }

            (MouseEventKind::Drag(MouseButton::Left), Some(landed)) if self.dragging() => {
                match target {
                    Some(target) if Some(landed.pane) == self.held => {
                        let moved_direction = match (self.last_drag_row, landed.row) {
                            (Some(prev), Some(now)) if now == prev => return Vec::new(),
                            (Some(prev), Some(now)) if now < prev => Some(Direction::Up),
                            (Some(prev), Some(now)) if now > prev => Some(Direction::Down),
                            _ => None,
                        };
                        self.last_drag_row = landed.row;

                        if target == cursor {
                            return Vec::new();
                        }
                        let direction = if target > cursor {
                            Direction::Down
                        } else {
                            Direction::Up
                        };
                        // Never emit a reorder opposite to the pointer's vertical drag direction
                        // (prevents oscillation when dragging across multi-row appended blocks).
                        if moved_direction.is_some_and(|dir| dir != direction) {
                            return Vec::new();
                        }
                        vec![Action::Reorder(direction); target.abs_diff(cursor)]
                    }
                    _ => Vec::new(),
                }
            }

            (MouseEventKind::Up(MouseButton::Left), landed) => {
                let clicked = (!self.moved)
                    .then_some(self.pressed)
                    .flatten()
                    .zip(landed)
                    .filter(|(pressed, released)| {
                        pressed.pane == released.pane
                            && pressed.row == released.row
                            && pressed.column == released.column
                    })
                    .map(|(_, released)| released);

                self.held = None;
                self.bar = None;
                self.edge = None;
                self.pressed = None;
                self.moved = false;
                self.last_drag_row = None;

                match clicked {
                    Some(landed)
                        if landed.pane == Pane::Tracks
                            && landed.row.is_some()
                            && landed.column.is_some() =>
                    {
                        vec![Action::ActivateCell(
                            landed.row.expect("checked above"),
                            landed.column.expect("checked above"),
                        )]
                    }
                    _ => Vec::new(),
                }
            }

            (MouseEventKind::ScrollUp, Some(landed)) => {
                vec![Action::Wheel(landed.pane, Direction::Up)]
            }
            (MouseEventKind::ScrollDown, Some(landed)) => {
                vec![Action::Wheel(landed.pane, Direction::Down)]
            }

            _ => Vec::new(),
        }
    }
}

/// Returns `Some((pane, edge))` only when `edge` borders off-screen items in `pane`.
pub fn drag_edge(
    pane: Pane,
    edge: Option<Direction>,
    offset: usize,
    shown: usize,
    len: usize,
) -> Option<(Pane, Direction)> {
    if shown == 0 {
        return None;
    }

    match edge {
        Some(Direction::Up) if offset > 0 => Some((pane, Direction::Up)),
        Some(Direction::Down) if offset + shown < len => Some((pane, Direction::Down)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::*;

    #[test]
    fn two_row_tracks_pane_does_not_report_header_on_bottom_border() {
        let layout = Layout {
            files_height: 0,
            ..Default::default()
        };
        let area = Rect { x: 0, y: 0, width: 80, height: 3 };
        let offsets = Offsets::default();
        let panes = layout.split(area);
        assert_eq!(panes.tracks.height, 2, "tracks pane must have height 2");
        // y = 0 is top border, y = 1 is bottom border
        let landed = hit(&layout, area, offsets, 10, 1).expect("a hit in the tracks pane");
        assert!(!landed.header, "bottom border of a 2-row pane (body.height == 0) must not report header: true");
    }

    #[test]
    fn tiny_terminals_never_panic_or_report_phantom_hits() {
        let layout = Layout::default();
        let offsets = Offsets::default();
        for (width, height) in [
            (0, 0),
            (1, 0),
            (0, 1),
            (1, 1),
            (2, 2),
            (5, 2),
            (10, 3),
            (15, 5),
            (19, 5),
            (20, 5),
            (5, 20),
        ] {
            let area = Rect { x: 0, y: 0, width, height };
            let panes = layout.split(area);
            for x in 0..=width.saturating_add(2) {
                for y in 0..=height.saturating_add(2) {
                    if let Some(landed) = hit(&layout, area, offsets, x, y) {
                        assert!(
                            x < width && y < height,
                            "hit outside terminal area: ({x}, {y}) for {width}x{height}"
                        );
                        if let Some(col) = landed.column {
                            let body = inner(&layout, panes.tracks);
                            assert!(
                                body.width > 0,
                                "column {col:?} reported for 0-width inner body"
                            );
                            assert!(
                                x >= body.x && x < body.x + body.width,
                                "column {col:?} reported outside inner body: x={x}, body={body:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    proptest! {
        #[test]
        fn a_hit_names_a_row_the_pane_has_on_screen(
            (width, height, x, y) in (0u16..=200, 0u16..=60)
                .prop_flat_map(|(width, height)| {
                    let max_x = width.saturating_add(2).max(1);
                    let max_y = height.saturating_add(2).max(1);
                    (Just(width), Just(height), 0..max_x, 0..max_y)
                }),
            offset in 0usize..40,
        ) {
            let layout = Layout::default();
            let area = Rect { x: 0, y: 0, width, height };
            let panes = layout.split(area);

            let Some(landed) = hit(&layout, area, Offsets { tracks: offset, files: offset, properties: offset }, x, y) else { return Ok(()) };
            let Some(row) = landed.row else { return Ok(()) };

            let (rect, header) = match landed.pane {
                Pane::Tracks => (panes.tracks, layout.tracks_header.height()),
                Pane::Files => (panes.files.expect("a hit on a pane that was placed"), 0),
                Pane::Properties => (panes.editor.expect("a properties hit"), 0),
            };

            let body = inner(&layout, rect);
            let showing = (body.height.saturating_sub(header)) as usize;

            prop_assert!(row >= offset, "row {row} is above what the pane has scrolled to ({offset})");
            prop_assert!(row < offset + showing, "row {row} is below the {showing} rows the pane shows from {offset}");
        }

        #[test]
        fn the_columns_tile_the_row_in_order(width in 0u16..=300) {
            let layout = Layout::default();
            let area = Rect { x: 0, y: 0, width, height: 30 };
            let body = inner(&layout, layout.split(area).tracks);
            prop_assume!(body.width > 0);

            let mut expected: Vec<Option<Column>> = Vec::new();
            let shown = layout.columns_for(body.width);
            for (index, (column, cells)) in shown.iter().copied().enumerate() {
                for _ in 0..cells {
                    expected.push(Some(column));
                }
                let after = shown.get(index + 1).map_or(1, |(next, _)| crate::layout::gap_between(column, *next));
                for _ in 0..after {
                    expected.push(None);
                }
            }

            let columns: Vec<_> = crate::layout::starts_of(&shown)
                .into_iter()
                .zip(shown.iter().copied())
                .map(|(start, (column, width))| (body.x.saturating_add(start), width, column))
                .collect();
            let seen: Vec<Option<Column>> = (body.x..body.x + body.width)
                .map(|x| column_in_drawn(body, &columns, x))
                .collect();

            expected.resize(seen.len(), None);
            prop_assert_eq!(seen, expected);
        }

        #[test]
        fn a_drag_edge_exists_exactly_where_content_continues(
            pane in prop_oneof![Just(Pane::Tracks), Just(Pane::Files)],
            offset in 0usize..80,
            shown in 0usize..40,
            len in 0usize..120,
        ) {
            let up = drag_edge(pane, Some(Direction::Up), offset, shown, len);
            let down = drag_edge(pane, Some(Direction::Down), offset, shown, len);

            prop_assert_eq!(up, (shown > 0 && offset > 0).then_some((pane, Direction::Up)));
            prop_assert_eq!(
                down,
                (shown > 0 && offset + shown < len).then_some((pane, Direction::Down))
            );
            prop_assert_eq!(drag_edge(pane, None, offset, shown, len), None);
        }
    }

    fn area() -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 24,
        }
    }

    #[test]
    fn the_autoscroll_zone_includes_the_border_and_two_nearest_rows() {
        let body = Rect {
            x: 4,
            y: 10,
            width: 20,
            height: 10,
        };

        assert_eq!(edge_in(body, 9, 1), Some(Direction::Up));
        assert_eq!(edge_in(body, 11, 1), Some(Direction::Up));
        assert_eq!(edge_in(body, 12, 1), Some(Direction::Up));
        assert_eq!(edge_in(body, 13, 1), None);
        assert_eq!(edge_in(body, 17, 1), None);
        assert_eq!(edge_in(body, 18, 1), Some(Direction::Down));
        assert_eq!(edge_in(body, 19, 1), Some(Direction::Down));
        assert_eq!(edge_in(body, 20, 1), Some(Direction::Down));
    }

    fn on(pane: Pane, row: Option<usize>, column: Option<Column>) -> Option<Hit> {
        Some(Hit {
            pane,
            row,
            header: false,
            column,
            edge: None,
        })
    }

    fn on_header(column: Option<Column>) -> Option<Hit> {
        Some(Hit {
            pane: Pane::Tracks,
            row: None,
            header: true,
            column,
            edge: Some(Direction::Up),
        })
    }

    #[test]
    fn clicking_a_cell_activates_that_exact_cell_on_release() {
        let mut pointer = Pointer::default();
        let pressed = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(4), Some(Column::Copy)),
            Under {
                cursor: 0,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert_eq!(pressed, vec![Action::Point(Pane::Tracks, Some(4))]);

        let released = pointer.actions(
            MouseEventKind::Up(MouseButton::Left),
            on(Pane::Tracks, Some(4), Some(Column::Copy)),
            Under::default(),
        );
        assert_eq!(released, vec![Action::ActivateCell(4, Column::Copy)]);

        let pressed = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(4), Some(Column::Name)),
            Under {
                cursor: 0,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert_eq!(pressed, vec![Action::Point(Pane::Tracks, Some(4))]);
        assert_eq!(
            pointer.actions(
                MouseEventKind::Up(MouseButton::Left),
                on(Pane::Tracks, Some(4), Some(Column::Name)),
                Under::default(),
            ),
            vec![Action::ActivateCell(4, Column::Name)]
        );
    }

    #[test]
    fn dragging_a_cell_does_not_click_it_on_release() {
        let mut pointer = Pointer::default();
        let cell = on(Pane::Tracks, Some(4), Some(Column::Copy));
        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            cell,
            Under {
                cursor: 4,
                target: Some(4),
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        pointer.actions(
            MouseEventKind::Drag(MouseButton::Left),
            cell,
            Under {
                cursor: 4,
                target: Some(4),
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );

        assert_eq!(
            pointer.actions(
                MouseEventKind::Up(MouseButton::Left),
                cell,
                Under::default(),
            ),
            Vec::<Action>::new()
        );
    }

    #[test]
    fn the_tick_in_a_stuck_header_can_be_pressed() {
        let mut pointer = Pointer::default();
        let stuck = Under {
            cursor: 0,
            target: None,
            movable: false,
            sticky_tags: true,
            covered: false,
        };

        let actions = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on_header(Some(Column::Copy)),
            stuck,
        );

        assert_eq!(
            actions,
            vec![Action::Point(Pane::Tracks, None), Action::ToggleAllTags]
        );

        let elsewhere = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on_header(Some(Column::Name)),
            stuck,
        );
        assert_eq!(elsewhere, vec![Action::Point(Pane::Tracks, None)]);

        let ordinary = Under {
            cursor: 0,
            target: None,
            movable: false,
            sticky_tags: false,
            covered: false,
        };
        let unstuck = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on_header(Some(Column::Copy)),
            ordinary,
        );
        assert_eq!(unstuck, vec![Action::Point(Pane::Tracks, None)]);
    }

    fn a_bar(pane: Pane, rows: usize, total: usize, offset: usize) -> crate::ui::Bar {
        crate::ui::Bar {
            pane,
            area: Rect {
                x: 79,
                y: 3,
                width: 1,
                height: rows as u16,
            },
            rows,
            total,
            offset,
        }
    }

    #[test]
    fn a_bar_is_dragged_rather_than_selecting_the_row_beside_it() {
        let mut pointer = Pointer::default();
        let bars = vec![a_bar(Pane::Tracks, 10, 40, 0)];

        let press = pointer.on_a_bar(MouseEventKind::Down(MouseButton::Left), &bars, 79, 8);

        assert_eq!(press.len(), 1, "a press on the bar did nothing");
        assert!(
            matches!(press[0], Action::ScrollTo(Pane::Tracks, _)),
            "it did something else: {press:?}"
        );
        assert!(pointer.on_the_bar(), "the bar was not taken hold of");

        let over_the_table =
            pointer.on_a_bar(MouseEventKind::Drag(MouseButton::Left), &bars, 20, 11);
        assert!(
            matches!(
                over_the_table.as_slice(),
                [Action::ScrollTo(Pane::Tracks, _)]
            ),
            "{over_the_table:?}"
        );

        assert_eq!(
            pointer.on_a_bar(MouseEventKind::Up(MouseButton::Left), &bars, 20, 11),
            vec![]
        );
        assert!(
            !pointer.on_the_bar(),
            "the bar is still held after the release"
        );
        assert_eq!(
            pointer.on_a_bar(MouseEventKind::Drag(MouseButton::Left), &bars, 20, 15),
            vec![],
            "it went on dragging"
        );

        assert_eq!(
            pointer.on_a_bar(MouseEventKind::Down(MouseButton::Left), &bars, 40, 8),
            vec![]
        );
        assert!(!pointer.on_the_bar());
    }

    #[test]
    fn each_bar_is_dragged_in_its_own_pane() {
        let mut pointer = Pointer::default();
        let bars = vec![
            a_bar(Pane::Files, 4, 20, 0),
            a_bar(Pane::Properties, 12, 40, 0),
        ];

        pointer.on_a_bar(MouseEventKind::Down(MouseButton::Left), &bars, 79, 4);

        let dragged = pointer.on_a_bar(MouseEventKind::Drag(MouseButton::Left), &bars, 79, 9);
        assert!(
            matches!(dragged.as_slice(), [Action::ScrollTo(Pane::Files, _)]),
            "{dragged:?}"
        );
    }

    #[test]
    fn a_box_over_the_panes_takes_the_pointer_with_it() {
        let mut pointer = Pointer::default();
        let covered = Under {
            cursor: 0,
            target: None,
            movable: true,
            sticky_tags: true,
            covered: true,
        };

        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Drag(MouseButton::Left),
            MouseEventKind::ScrollDown,
            MouseEventKind::ScrollUp,
        ] {
            assert_eq!(
                pointer.actions(kind, on(Pane::Tracks, Some(3), Some(Column::Copy)), covered),
                vec![],
                "{kind:?}"
            );
            assert_eq!(
                pointer.actions(kind, on_header(Some(Column::Copy)), covered),
                vec![],
                "{kind:?} on the header"
            );
        }

        assert!(
            !pointer.is_dragging(),
            "a press through a box picked something up"
        );
    }

    #[test]
    fn covering_the_panes_resets_active_drag_and_autoscroll() {
        let mut pointer = Pointer::default();
        let free = Under {
            cursor: 0,
            target: Some(0),
            movable: true,
            sticky_tags: false,
            covered: false,
        };
        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(0), Some(Column::Copy)),
            free,
        );
        assert!(pointer.is_dragging());
        pointer.dragged_to(Some((Pane::Tracks, Direction::Down)));
        assert_eq!(pointer.autoscroll(), Some(Action::Reorder(Direction::Down)));

        // Modal covers the panes
        let covered = Under {
            covered: true,
            ..free
        };
        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(1), Some(Column::Copy)),
                covered,
            ),
            vec![]
        );
        assert!(!pointer.is_dragging());
        assert_eq!(pointer.autoscroll(), None);

        // Explicit reset also clears scrollbar and drag state
        pointer.reset();
        assert!(!pointer.on_the_bar());
        assert!(!pointer.is_dragging());
        assert_eq!(pointer.autoscroll(), None);
    }

    #[test]
    fn a_drag_from_the_grip_is_one_step_per_row_crossed() {
        let mut pointer = Pointer::default();

        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(5), None),
                Under {
                    cursor: 2,
                    target: Some(5),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );

        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(2), Some(Column::Grip)),
            Under {
                cursor: 0,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );

        let down = pointer.actions(
            MouseEventKind::Drag(MouseButton::Left),
            on(Pane::Tracks, Some(5), None),
            Under {
                cursor: 2,
                target: Some(5),
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert_eq!(down, vec![Action::Reorder(Direction::Down); 3]);

        let up = pointer.actions(
            MouseEventKind::Drag(MouseButton::Left),
            on(Pane::Tracks, Some(1), None),
            Under {
                cursor: 4,
                target: Some(1),
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert_eq!(up, vec![Action::Reorder(Direction::Up); 3]);

        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Files, Some(0), None),
                Under {
                    cursor: 4,
                    target: Some(0),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );
        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                None,
                Under {
                    cursor: 4,
                    target: None,
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );

        pointer.actions(
            MouseEventKind::Up(MouseButton::Left),
            None,
            Under {
                cursor: 4,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(9), None),
                Under {
                    cursor: 4,
                    target: Some(9),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );
    }

    #[test]
    fn a_held_row_at_an_edge_keeps_reordering_on_idle_ticks() {
        let mut pointer = Pointer::default();
        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(4), None),
            Under {
                cursor: 4,
                target: Some(4),
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );

        let bottom = drag_edge(Pane::Tracks, Some(Direction::Down), 0, 5, 12);
        assert_eq!(bottom, Some((Pane::Tracks, Direction::Down)));
        pointer.dragged_to(bottom);
        assert_eq!(
            pointer.drag_request(),
            Some((Pane::Tracks, Some(Direction::Down)))
        );
        assert_eq!(pointer.autoscroll(), Some(Action::Reorder(Direction::Down)));
        assert_eq!(pointer.autoscroll(), Some(Action::Reorder(Direction::Down)));

        pointer.dragged_to(drag_edge(Pane::Tracks, None, 0, 5, 12));
        assert_eq!(pointer.drag_request(), Some((Pane::Tracks, None)));
        assert_eq!(pointer.autoscroll(), None);
        assert_eq!(
            drag_edge(Pane::Tracks, Some(Direction::Down), 0, 5, 5),
            None
        );
        assert_eq!(
            drag_edge(Pane::Tracks, Some(Direction::Up), 3, 5, 12),
            Some((Pane::Tracks, Direction::Up))
        );

        pointer.dragged_to(Some((Pane::Files, Direction::Down)));
        assert_eq!(pointer.drag_request(), Some((Pane::Tracks, None)));
        assert_eq!(pointer.autoscroll(), None);
        pointer.actions(
            MouseEventKind::Up(MouseButton::Left),
            None,
            Under::default(),
        );
        assert_eq!(pointer.drag_request(), None);
        assert_eq!(pointer.autoscroll(), None);
    }

    #[test]
    fn any_cell_of_a_row_picks_the_row_up() {
        let mut pointer = Pointer::default();
        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(2), Some(Column::Name)),
            Under {
                cursor: 0,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );

        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(4), None),
                Under {
                    cursor: 2,
                    target: Some(4),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![Action::Reorder(Direction::Down); 2]
        );
    }

    #[test]
    fn a_row_that_cannot_move_is_not_picked_up() {
        let mut pointer = Pointer::default();
        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(2), Some(Column::Name)),
            Under {
                cursor: 0,
                target: None,
                movable: false,
                sticky_tags: false,
                covered: false,
            },
        );

        assert!(!pointer.is_dragging());
        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(7), None),
                Under {
                    cursor: 2,
                    target: Some(7),
                    movable: false,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );
    }

    #[test]
    fn a_file_can_be_dragged_and_a_drag_stays_in_its_own_pane() {
        let mut pointer = Pointer::default();

        pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Files, Some(1), None),
            Under {
                cursor: 1,
                target: None,
                movable: true,
                sticky_tags: false,
                covered: false,
            },
        );
        assert!(pointer.is_dragging(), "a file row should be pickable");

        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Files, Some(3), None),
                Under {
                    cursor: 1,
                    target: Some(3),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![Action::Reorder(Direction::Down); 2]
        );

        assert_eq!(
            pointer.actions(
                MouseEventKind::Drag(MouseButton::Left),
                on(Pane::Tracks, Some(9), None),
                Under {
                    cursor: 1,
                    target: Some(9),
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![],
            "a drag that left its pane moved something in the other one"
        );

        pointer.actions(
            MouseEventKind::Up(MouseButton::Left),
            None,
            Under {
                cursor: 0,
                target: None,
                movable: false,
                sticky_tags: false,
                covered: false,
            },
        );
        assert!(
            !pointer.is_dragging(),
            "the button came up and the row is still held"
        );
    }

    #[test]
    fn a_press_on_no_row_at_all_drags_nothing() {
        let mut pointer = Pointer::default();

        for start in [
            on(Pane::Tracks, None, Some(Column::Name)),
            on(Pane::Files, Some(0), None),
            on(Pane::Properties, None, None),
        ] {
            pointer.actions(
                MouseEventKind::Down(MouseButton::Left),
                start,
                Under {
                    cursor: 0,
                    target: None,
                    movable: true,
                    sticky_tags: false,
                    covered: false,
                },
            );
            assert_eq!(
                pointer.actions(
                    MouseEventKind::Drag(MouseButton::Left),
                    on(Pane::Tracks, Some(7), None),
                    Under {
                        cursor: 2,
                        target: Some(7),
                        movable: true,
                        sticky_tags: false,
                        covered: false
                    }
                ),
                vec![],
                "a press on {start:?} should hold nothing"
            );
        }
    }

    #[test]
    fn the_wheel_names_the_pane_under_the_pointer() {
        let mut pointer = Pointer::default();

        assert_eq!(
            pointer.actions(
                MouseEventKind::ScrollDown,
                on(Pane::Files, Some(0), None),
                Under {
                    cursor: 0,
                    target: None,
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![Action::Wheel(Pane::Files, Direction::Down)]
        );
        assert_eq!(
            pointer.actions(
                MouseEventKind::ScrollUp,
                on(Pane::Properties, None, None),
                Under {
                    cursor: 0,
                    target: None,
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![Action::Wheel(Pane::Properties, Direction::Up)]
        );
        assert_eq!(
            pointer.actions(
                MouseEventKind::ScrollUp,
                None,
                Under {
                    cursor: 0,
                    target: None,
                    movable: true,
                    sticky_tags: false,
                    covered: false
                }
            ),
            vec![]
        );
    }

    #[test]
    fn a_click_on_a_track_row_names_that_track() {
        let layout = Layout::default();
        let panes = layout.split(area());
        let body = inner(&layout, panes.tracks);
        let first = body.y + layout.tracks_header.height();

        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, first).and_then(|hit| hit.row),
            Some(0)
        );
        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, first + 2).and_then(|hit| hit.row),
            Some(2)
        );

        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, first - 1).and_then(|hit| hit.row),
            None
        );
        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, panes.tracks.y).and_then(|hit| hit.row),
            None
        );
    }

    #[test]
    fn a_scrolled_list_counts_from_what_it_has_scrolled_past() {
        let layout = Layout::default();
        let body = inner(&layout, layout.split(area()).tracks);
        let first = body.y + layout.tracks_header.height();

        let offsets = Offsets {
            tracks: 7,
            files: 0,
            properties: 0,
        };
        assert_eq!(
            hit(&layout, area(), offsets, 5, first).and_then(|hit| hit.row),
            Some(7)
        );
        assert_eq!(
            hit(&layout, area(), offsets, 5, first + 3).and_then(|hit| hit.row),
            Some(10)
        );
    }

    #[test]
    fn each_pane_answers_for_its_own_area() {
        let layout = Layout::default();
        let panes = layout.split(area());

        let files = panes
            .files
            .expect("the default layout shows the files pane");
        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, files.y + 1).map(|hit| hit.pane),
            Some(Pane::Files)
        );

        let editor = panes.editor.expect("and the properties pane");
        assert_eq!(
            hit(
                &layout,
                area(),
                Offsets::default(),
                editor.x + 2,
                editor.y + 2
            )
            .map(|hit| hit.pane),
            Some(Pane::Properties)
        );

        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, panes.tracks.y + 3).map(|hit| hit.pane),
            Some(Pane::Tracks)
        );

        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, panes.status.y),
            None
        );
    }

    #[test]
    fn the_columns_are_where_the_renderer_puts_them() {
        let layout = Layout::default();
        let body = inner(&layout, layout.split(area()).tracks);
        let shown = layout.columns_for(body.width);

        let starts = crate::layout::starts_of(&shown);
        for (index, (column, width)) in shown.iter().copied().enumerate() {
            let left = body.x + starts[index];
            assert_eq!(
                hit(&layout, area(), Offsets::default(), left, body.y + 3)
                    .and_then(|hit| hit.column),
                Some(column)
            );
            assert_eq!(
                hit(
                    &layout,
                    area(),
                    Offsets::default(),
                    left + width - 1,
                    body.y + 3
                )
                .and_then(|hit| hit.column),
                Some(column)
            );
            if shown
                .get(index + 1)
                .is_none_or(|(next, _)| crate::layout::gap_between(column, *next) > 0)
            {
                assert_eq!(
                    hit(
                        &layout,
                        area(),
                        Offsets::default(),
                        left + width,
                        body.y + 3
                    )
                    .and_then(|hit| hit.column),
                    None,
                    "the gap after {column:?} belongs to no column"
                );
            }
        }
    }

    #[test]
    fn left_and_right_pane_borders_never_hit_a_row() {
        let layout = Layout::default();
        let panes = layout.split(area());
        let tracks = panes.tracks;
        let row_y = inner(&layout, tracks).y + layout.tracks_header.height();

        let left = hit(&layout, area(), Offsets::default(), tracks.x, row_y).expect("tracks pane");
        assert_eq!(left.row, None, "left border must not hit a track row");
        let right = hit(
            &layout,
            area(),
            Offsets::default(),
            tracks.x + tracks.width - 1,
            row_y,
        )
        .expect("tracks pane");
        assert_eq!(right.row, None, "right border must not hit a track row");

        if let Some(files) = panes.files {
            let fy = inner(&layout, files).y;
            assert_eq!(
                hit(&layout, area(), Offsets::default(), files.x, fy).and_then(|h| h.row),
                None,
                "left border of files pane must not hit a row"
            );
        }
    }

    #[test]
    fn dragging_across_appended_block_never_oscillates_on_jitter_or_continued_drag() {
        let mut pointer = Pointer::default();
        let at_row = |row| {
            Some(Hit {
                pane: Pane::Tracks,
                row: Some(row),
                column: Some(Column::Name),
                header: false,
                edge: None,
            })
        };
        let under = |cursor, target| Under {
            cursor,
            target: Some(target),
            movable: true,
            sticky_tags: false,
            covered: false,
        };

        // Start drag on row 3 (below a 3-row block [parent(0), app1(1), app2(2)]).
        let _ = pointer.actions(MouseEventKind::Down(MouseButton::Left), at_row(3), under(1, 1));
        // Drag up to row 2: moves above the block (cursor=1 -> target=0 => Up).
        assert_eq!(
            pointer.actions(MouseEventKind::Drag(MouseButton::Left), at_row(2), under(1, 0)),
            vec![Action::Reorder(Direction::Up)]
        );
        // Horizontal jitter on row 2 after swap (where shifted ranks now read cursor=0, target=1) must not flip back.
        assert!(
            pointer
                .actions(MouseEventKind::Drag(MouseButton::Left), at_row(2), under(0, 1))
                .is_empty(),
            "same-row drag jitter must not oscillate"
        );
        // Continuing to drag UP onto row 1 (even though shifted rank reads target=1 > cursor=0) must not reverse Down.
        assert!(
            pointer
                .actions(MouseEventKind::Drag(MouseButton::Left), at_row(1), under(0, 1))
                .is_empty(),
            "continuing to drag upward must not emit Direction::Down"
        );
        // Explicitly dragging DOWN onto row 2 reverses cleanly.
        assert_eq!(
            pointer.actions(MouseEventKind::Drag(MouseButton::Left), at_row(2), under(0, 1)),
            vec![Action::Reorder(Direction::Down)]
        );
    }
}
