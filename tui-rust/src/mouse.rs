//! Where a click landed.
//!
//! Pure geometry, kept apart from `App` for the same reason the scroll offsets
//! are: the action layer does not know the terminal's size, and must not learn
//! it. A click arrives as a column and a row; this turns those into "the fourth
//! track, in the copy column", and the application decides what that means.
//!
//! It reads the same `Layout::split` and `columns_for_width` the renderer reads,
//! so the hit test cannot drift from the picture unless the renderer stops using
//! them -- which is also why the row arithmetic mirrors `ui::inner` rather than
//! adding one for the border on its own.

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::{Action, Direction, Pane};
use crate::layout::{Column, Layout};
use crate::ui::inner;

/// Where each list has scrolled to. The row under the pointer is a screen row;
/// which item that is depends on what the pane has scrolled past.
#[derive(Debug, Clone, Copy, Default)]
pub struct Offsets {
    pub tracks: usize,
    pub files: usize,
    pub properties: usize,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub pane: Pane,
    /// Which item of the pane's list, when the pointer is on one. `None` for a
    /// click on a pane's border, its header, or the blank below a short list --
    /// all of which still name a pane, which is why this is not simply no hit.
    pub row: Option<usize>,
    /// Whether it landed on the line of the header that carries the captions.
    ///
    /// Its own fact rather than "row is None", which is equally true of the
    /// border and of the blank below a short list. The header can hold a control
    /// -- the tags captions stand in for it once they have scrolled past, tick
    /// and all -- and only the caller knows whether it is doing so today.
    ///
    /// The caption line, not the whole header: `Rule` draws a second line under
    /// it, and a click on a rule is a click on furniture.
    pub header: bool,
    /// Which column of the track table. `None` outside it, and for a pointer
    /// resting in the gap between two columns.
    pub column: Option<Column>,
    /// Whether the pointer is in the list's autoscroll zone. Two terminal rows
    /// plus the border: terminal mouse coordinates are cells, so one row is the
    /// narrowest reliable target and proved too easy to fall out of.
    pub edge: Option<Direction>,
}

/// Which pane, row and column the given screen position falls in.
///
/// `None` when the position is in no pane at all -- the status bar, or the log
/// placeholder, neither of which the cursor can be in.
pub fn hit(layout: &Layout, area: Rect, offsets: Offsets, x: u16, y: u16) -> Option<Hit> {
    let panes = layout.split(area);

    // The properties pane first: its wrapped lines are rows now that some carry
    // controls, so a click can aim Enter at the value it visibly landed on.
    if let Some(editor) = panes.editor {
        if contains(editor, x, y) {
            let body = inner(layout, editor);
            return Some(Hit {
                pane: Pane::Properties,
                row: row_in(body, y, 0, offsets.properties),
                header: false,
                column: None,
                edge: None,
            });
        }
    }

    if let Some(files) = panes.files {
        if contains(files, x, y) {
            let body = inner(layout, files);

            return Some(Hit {
                pane: Pane::Files,
                row: row_in(body, y, 0, offsets.files),
                header: false,
                column: None,
                edge: edge_in(body, y, 0),
            });
        }
    }

    if contains(panes.tracks, x, y) {
        let body = inner(layout, panes.tracks);
        let header = layout.tracks_header.height();

        return Some(Hit {
            pane: Pane::Tracks,
            row: row_in(body, y, header, offsets.tracks),
            header: (header > 0) && (y == body.y),
            column: column_in(layout, body, x),
            edge: edge_in(body, y, header),
        });
    }

    None
}

fn contains(area: Rect, x: u16, y: u16) -> bool {
    x >= area.x && x < area.x + area.width && y >= area.y && y < area.y + area.height
}

/// Which item of a list a screen row is, given the rows the header takes and how
/// far the list has scrolled. `None` on the header itself, or above it.
fn row_in(body: Rect, y: u16, header: u16, offset: usize) -> Option<usize> {
    let first = body.y + header;
    (y >= first && y < body.y + body.height).then(|| (y - first) as usize + offset)
}

/// The forgiving zone that keeps a held row moving past a viewport edge.
/// Includes the pane border and the nearest two list rows. The caller still
/// checks whether content is actually hidden in that direction.
fn edge_in(body: Rect, y: u16, header: u16) -> Option<Direction> {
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

/// Which column of the track table a screen column falls in.
///
/// Walks the same widths the renderer lays the row out with, including the
/// single space between cells -- and a pointer resting in one of those spaces is
/// in no column, rather than in whichever neighbour the arithmetic rounds to.
fn column_in(layout: &Layout, body: Rect, x: u16) -> Option<Column> {
    let shown = layout.columns_for(body.width);

    for (index, start) in crate::layout::starts_of(&shown).into_iter().enumerate() {
        let (column, width) = shown[index];
        let left = body.x + start;

        if x >= left && x < left + width {
            return Some(column);
        }
    }

    None
}

/// What the caller knows about what the pointer is over.
///
/// `Pointer` works in rows and columns and deliberately knows nothing about
/// tracks, files or tags, so the questions it cannot answer arrive together --
/// as a struct rather than as three positional arguments, two of which are
/// booleans that would sit side by side.
#[derive(Debug, Clone, Copy, Default)]
pub struct Under {
    /// Where the cursor of the pane under the pointer is, and where the pointer
    /// is, in whatever units a step of that pane's list moves.
    ///
    /// Rows for the track table, where a step is a row. Band positions for the
    /// files pane, where a step is one place among the file's own siblings and
    /// may cross several rows, because a file carries whatever is appended to it.
    /// A drag counted in the wrong units overshoots and then argues with itself.
    pub cursor: usize,
    /// Where the pointer is, in those same units. `None` when it is not over a
    /// row of that list.
    pub target: Option<usize>,
    /// Whether the row under the pointer can be picked up and moved.
    pub movable: bool,
    /// Whether the tracks pane's header is standing in for the tags captions,
    /// whose tick keeps or drops every tags row at once.
    pub sticky_tags: bool,
    /// Whether a box is drawn over the panes.
    ///
    /// The keyboard has always known: a box takes the keys before the keymap is
    /// consulted, so `q` types a q into a path rather than quitting. The pointer
    /// did not, and clicked straight through -- ticking a track hidden behind the
    /// open-file box, or picking one up and dragging it, with the box on screen
    /// the whole time. Worse than a control that does nothing, which is where
    /// this pass started: a click that does something you cannot see.
    pub covered: bool,
}

/// The pointer's state between events.
///
/// Terminal mouse reporting has no notion of a drag: it says "a button went
/// down", then "a motion happened while a button was held". Which of those
/// motions is a drag of *something*, and of what, is ours to remember -- so it
/// is remembered here, where it can be tested, rather than in the event loop
/// where it cannot.
#[derive(Debug, Default)]
pub struct Pointer {
    /// The scrollbar being dragged, and where in its thumb it was taken hold of.
    ///
    /// Kept because a drag is only a drag by remembering: the terminal reports a
    /// press and then motions, and which of those motions belongs to the bar
    /// rather than to the rows under it is this.
    ///
    /// The grab is what stops the thumb jumping. Press its middle and the list
    /// should move by what the pointer moves, not snap the thumb's top under the
    /// pointer -- that jump is what makes a scrollbar feel like it is arguing.
    bar: Option<(Pane, u16)>,
    /// Which pane the button went down in, when it went down on a row that can
    /// move and has not been released.
    ///
    /// The pane rather than a flag: both lists can be dragged now, and a drag that
    /// wanders from one pane into the other must do nothing rather than move
    /// whatever the other pane's cursor happens to be on.
    held: Option<Pane>,
    /// A held row resting at a viewport edge with more content beyond it.
    /// Motion events set this; the event loop's idle poll repeats the ordinary
    /// reorder step until the pointer moves away or the button comes up.
    edge: Option<Direction>,
    /// Where the left button went down. A click is completed on button-up so a
    /// press can still become a row drag without also activating the cell it
    /// started on.
    pressed: Option<Hit>,
    /// Whether a drag event occurred since `pressed`. The terminal supplies the
    /// distinction; remembering it is what lets button-up mean click only when
    /// the gesture really was one.
    moved: bool,
}

impl Pointer {
    /// Whether a row is being held anywhere. For the undo grouping, which asks
    /// about the gesture rather than about a pane.
    pub fn is_dragging(&self) -> bool {
        self.held.is_some()
    }

    /// The pane holding a row and the edge it is asking to move through.
    ///
    /// Mouse handling can report the request, but cannot say whether it is
    /// legal: that answer belongs to `App`. Keeping the two parts separate lets
    /// the live loop turn them into honest render feedback without teaching
    /// pointer geometry about track or file ordering.
    pub fn drag_request(&self) -> Option<(Pane, Option<Direction>)> {
        self.held.map(|pane| (pane, self.edge))
    }

    /// Remembers where the latest drag motion left the pointer.
    ///
    /// The pane qualifier prevents a drag wandering into the other list from
    /// starting that list's autoscroll. `None` means it left the edge.
    pub fn dragged_to(&mut self, edge: Option<(Pane, Direction)>) {
        self.edge = edge
            .filter(|(pane, _)| Some(*pane) == self.held)
            .map(|(_, direction)| direction);
    }

    /// One step for the idle poll while a held row remains at an edge.
    pub fn autoscroll(&self) -> Option<Action> {
        self.edge.map(Action::Reorder)
    }

    /// What a press or a drag on a scrollbar means.
    ///
    /// Answered before the panes are: a bar is drawn in a pane's own border, so
    /// every cell of it is also a cell of the pane, and asking the pane first
    /// would make a press on the bar select whatever row it is beside -- which is
    /// what it did.
    ///
    /// `bars` is what the last frame drew. The mapping from a row to an offset
    /// belongs to the bar that was drawn rather than to the state as it is now:
    /// they agree while nothing has changed, and when something has, the picture
    /// under the pointer is the one being pointed at.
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

                self.bar = Some((bar.pane, bar.grab(y)));

                // A press on the track scrolls to it, because the grab is zero
                // there and the thumb comes to the pointer. A press on the thumb
                // scrolls nowhere and waits for the motion, which is what holding
                // something means.
                vec![Action::ScrollTo(bar.pane, bar.offset_at(y, bar.grab(y)))]
            }

            MouseEventKind::Drag(MouseButton::Left) => {
                let Some((pane, grab)) = self.bar else {
                    return Vec::new();
                };
                let Some(bar) = bars.iter().find(|bar| bar.pane == pane) else {
                    return Vec::new();
                };

                // Wherever the pointer is, including off the side of the bar: a
                // drag that wanders into the table should go on scrolling, as it
                // does in every list ever drawn.
                vec![Action::ScrollTo(pane, bar.offset_at(y, grab))]
            }

            // The button coming up ends it, wherever it comes up: a drag that
            // wandered off the bar is still that drag until it is let go.
            MouseEventKind::Up(MouseButton::Left) => {
                self.bar = None;
                Vec::new()
            }

            _ => Vec::new(),
        }
    }

    /// Whether a scrollbar is being dragged, which is what makes the pointer's
    /// other answers not apply.
    pub fn on_the_bar(&self) -> bool {
        self.bar.is_some()
    }

    fn dragging(&self) -> bool {
        self.held.is_some()
    }
}

impl Pointer {
    /// What a mouse event means, as actions the keyboard could also have produced.
    ///
    /// `under` carries what the caller knows and this deliberately does not:
    /// where the pane's cursor is, whether the row can be picked up, and whether
    /// the header is currently standing in for the tags captions.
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

        // Nothing under the pointer belongs to the panes while a box is over
        // them. Refused here rather than in the event loop, so it is a rule with
        // a test rather than a line in a match nobody can reach.
        if covered {
            return Vec::new();
        }
        let on_track = |landed: &Hit, column| {
            landed.pane == Pane::Tracks && landed.row.is_some() && landed.column == Some(column)
        };

        if kind == MouseEventKind::Down(MouseButton::Left) {
            self.pressed = landed;
            self.moved = false;
        } else if kind == MouseEventKind::Drag(MouseButton::Left) {
            self.moved = true;
        }

        match (kind, landed) {
            (MouseEventKind::Down(MouseButton::Left), Some(landed)) => {
                // Any *movable* row can be picked up, not only its grip: the
                // grip says which rows can move, and having to hit it made a
                // one-column target of something the whole row affords. Rows
                // with no grip are not picked up at all -- the core refuses to
                // move them, so a drag there would be a gesture that reports
                // progress and produces none.
                //
                // Nothing is lost by being generous about *where* on the row,
                // because a press that does not move produces no motion events
                // at all -- which is also what separates a cell click from a
                // row drag on button-up.
                // Either list. The files pane got this when dragging one file past
                // another became a thing you would try -- and the pane it was
                // picked up in is remembered, so a drag that wanders into the other
                // one does nothing rather than moving the wrong thing.
                let list = matches!(landed.pane, Pane::Tracks | Pane::Files);
                self.held = (list && landed.row.is_some() && movable).then_some(landed.pane);

                let mut actions = vec![Action::Point(landed.pane, landed.row)];

                // The tags captions, in the header, where they go once the
                // section has scrolled past them. The tick there is the same
                // control as the one on the row -- keep or drop every tags row --
                // so pressing it does the same thing.
                //
                // `ToggleAllTags` rather than the cursor and then `ToggleCopy`,
                // which is how the row itself is clicked. That row is off the top
                // of the list in this state: putting the cursor on it would
                // scroll the list back to show a control that is already on
                // screen, and the tick would jump out from under the pointer. A
                // stuck header is not somewhere to navigate to; it is somewhere
                // to press.
                if (landed.pane == Pane::Tracks)
                    && landed.header
                    && sticky_tags
                    && (landed.column == Some(Column::Copy))
                {
                    actions.push(Action::ToggleAllTags);
                }

                actions
            }

            // Dragging the grip carries the track to the row under the pointer,
            // a step at a time, because a step is what the core offers -- and
            // each step is a question the core may answer no to.
            (MouseEventKind::Drag(MouseButton::Left), Some(landed)) if self.dragging() => {
                match target {
                    // Only in the pane it was picked up in, and only on a row. One
                    // action for both lists: it means "move this", and which list is
                    // decided by the focus the press already set.
                    Some(target) if Some(landed.pane) == self.held => {
                        let direction = if target > cursor {
                            Direction::Down
                        } else {
                            Direction::Up
                        };
                        vec![Action::Reorder(direction); target.abs_diff(cursor)]
                    }
                    // Off the list, or on its header: hold the row where it is rather
                    // than guessing which end was meant.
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

                match clicked {
                    Some(landed) if on_track(&landed, Column::Copy) => vec![
                        Action::PointCell(
                            landed.row.expect("a track cell has a row"),
                            Column::Copy,
                        ),
                        Action::ToggleCopy,
                    ],
                    Some(landed)
                        if landed.pane == Pane::Tracks
                            && landed.row.is_some()
                            && landed.column.is_some() =>
                    {
                        vec![Action::PointCell(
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

/// Whether a pointer zone borders hidden content in its direction. The hit test
/// deliberately makes that zone wider than one row; this function prevents it
/// from scrolling when the list already ends there.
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

    proptest! {
        /// A click never names a row the pane is not showing.
        ///
        /// The arithmetic is a screen row minus a border minus a header plus a
        /// scroll offset, which is four chances to be off by one, and being off
        /// by one here means selecting the track above the one you clicked.
        #[test]
        fn a_hit_names_a_row_the_pane_has_on_screen(
            // The point is generated inside the terminal rather than filtered
            // into it. Assuming x < width threw away most of what it generated
            // and tripped proptest's reject limit, which fails the test without
            // finding anything.
            (width, height, x, y) in (20u16..200, 6u16..60)
                .prop_flat_map(|(width, height)| (Just(width), Just(height), 0..width, 0..height)),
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

        /// Reading across the table, the columns come in the order the renderer
        /// draws them, each as many screen columns wide as it was given, each
        /// separated by exactly the one space the row is joined with.
        ///
        /// Stated as a walk rather than as two sampled points because the
        /// failure it guards against is a boundary that is off by one -- and a
        /// boundary is only visible next to its neighbours.
        #[test]
        fn the_columns_tile_the_row_in_order(width in 20u16..300) {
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
                // The space the renderer joins cells with belongs to no column:
                // a pointer resting in it has not picked a neighbour. Toggles
                // are drawn flush and have no such space.
                let after = shown.get(index + 1).map_or(1, |(next, _)| crate::layout::gap_between(column, *next));
                for _ in 0..after {
                    expected.push(None);
                }
            }

            let seen: Vec<Option<Column>> =
                (body.x..body.x + body.width).map(|x| column_in(&layout, body, x)).collect();

            // Trailing space beyond the last column is no column either.
            expected.resize(seen.len(), None);
            prop_assert_eq!(seen, expected);
        }

        /// Edge feedback must never promise scrolling where the viewport has
        /// nothing hidden. This is the geometry half of drag feedback; whether
        /// the held row may legally reorder is the application's separate half.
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

        // A one-row table header ends at y=10; list rows begin at 11. The outer
        // borders sit immediately beyond this body at 9 and 20.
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

    /// On the pane's header line, where the tags captions go once they stick.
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
    fn clicking_a_tick_places_the_cursor_and_then_toggles_it() {
        // The press places the row immediately, but the cell only acts on
        // release: until then this may still become a drag.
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
        assert_eq!(
            released,
            vec![Action::PointCell(4, Column::Copy), Action::ToggleCopy]
        );

        // Any other editable cell focuses that column without activating it.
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
            vec![Action::PointCell(4, Column::Name)]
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
        // Once the tags section scrolls past its captions, they take the pane's
        // header -- tick and all. The tick was drawn there and did nothing: the
        // header is not a row, so the hit test named no row and the click meant
        // only "work in this pane".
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

        // No cursor placed on the row it stands for. That row is off the top of
        // the list: putting the cursor there would scroll the list back to show a
        // control that is already on screen, and the tick would jump out from
        // under the pointer.
        assert_eq!(
            actions,
            vec![Action::Point(Pane::Tracks, None), Action::ToggleAllTags]
        );

        // Only that lane, and only while it is standing in for them. The rest of
        // the header is captions, and an ordinary header is captions throughout.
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

    /// A scrollbar as the renderer would report it: down the right border of a
    /// pane, one cell per visible row.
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
        // Every cell of a scrollbar is also a cell of the pane it is drawn in --
        // it *is* the pane's border -- so a press on it used to select whatever
        // row it was next to. The one place the pointer did something other than
        // what it was over.
        let mut pointer = Pointer::default();
        let bars = vec![a_bar(Pane::Tracks, 10, 40, 0)];

        let press = pointer.on_a_bar(MouseEventKind::Down(MouseButton::Left), &bars, 79, 8);

        assert_eq!(press.len(), 1, "a press on the bar did nothing");
        assert!(
            matches!(press[0], Action::ScrollTo(Pane::Tracks, _)),
            "it did something else: {press:?}"
        );
        assert!(pointer.on_the_bar(), "the bar was not taken hold of");

        // While it is held, motion anywhere is that drag -- including off the bar
        // and over the table, which is what every list does.
        let over_the_table =
            pointer.on_a_bar(MouseEventKind::Drag(MouseButton::Left), &bars, 20, 11);
        assert!(
            matches!(
                over_the_table.as_slice(),
                [Action::ScrollTo(Pane::Tracks, _)]
            ),
            "{over_the_table:?}"
        );

        // And the button coming up ends it, wherever it comes up.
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

        // A press anywhere else is not the bar's business: the panes answer for
        // it, as they did before.
        assert_eq!(
            pointer.on_a_bar(MouseEventKind::Down(MouseButton::Left), &bars, 40, 8),
            vec![]
        );
        assert!(!pointer.on_the_bar());
    }

    #[test]
    fn each_bar_is_dragged_in_its_own_pane() {
        // Three panes have one, and a drag that started on the tracks bar must
        // not scroll the files pane because the pointer wandered over it.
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
        // The keyboard has always known a box is modal -- it takes the keys
        // before the keymap is consulted, which is why `q` types a q into a path
        // instead of quitting. The pointer did not: a click landed on the table
        // *behind* the open-file box and ticked a track nobody could see, or
        // picked one up and dragged it.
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

        // Including the wheel, which would otherwise scroll a list under a box
        // that is not showing it.
        assert!(
            !pointer.is_dragging(),
            "a press through a box picked something up"
        );
    }

    #[test]
    fn a_drag_from_the_grip_is_one_step_per_row_crossed() {
        let mut pointer = Pointer::default();

        // Nothing is dragged until the button goes down on a grip.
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

        // Dragged off the table: the track waits where it is rather than being
        // carried to whichever end the pointer is nearest.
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

        // And the button coming up ends it, so a later motion moves nothing.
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

        // Moving off the edge stops the clock, and an edge with no hidden rows
        // beyond it never starts one.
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

        // A held track cannot start autoscrolling the files pane it wandered
        // into, and release forgets the edge entirely.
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
        // The grip marks which rows can move; it is not the only handle on them.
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
        // Chapters, tags and attachments have no place in the track order, so
        // the core refuses every step. A drag there would report progress and
        // produce none.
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
        // The files pane got this when dragging one file past another became a
        // thing you would try. The pane it was picked up in is remembered, so a
        // drag that wanders into the other list does nothing -- moving whatever the
        // other cursor happens to be on would be the wrong thing done confidently.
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

        // Two rows down, two steps: one action per position, because one position
        // is what the core offers and each step is a question it may answer no to.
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

        // Into the other list: nothing.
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
        // The header, a border, the blank under a short list, another pane: a
        // press there is not holding a track, so a motion after it must not
        // reorder whatever the cursor happens to be on.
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
        // Over nothing at all -- the status bar -- it is not a scroll of the
        // pane that happens to be nearest.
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

        // The first row of the table, and the third.
        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, first).and_then(|hit| hit.row),
            Some(0)
        );
        assert_eq!(
            hit(&layout, area(), Offsets::default(), 5, first + 2).and_then(|hit| hit.row),
            Some(2)
        );

        // The header is not a row, and neither is the border above it.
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
        // The failure this prevents is the one every hit test has: clicking the
        // top visible row of a scrolled list and selecting the first item of the
        // list instead.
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

        // The status bar is in no pane, so a click there is not a click on
        // anything -- rather than a click on whichever pane is nearest.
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

        // Walked against the same widths, cell by cell: every column's first and
        // last screen column belong to it, and the space after it does not.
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
            // Only where there is a gap. Toggles are drawn flush against their
            // neighbours, so the column after one of those is the next column
            // rather than a blank.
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
}
