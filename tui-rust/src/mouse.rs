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
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub pane: Pane,
    /// Which item of the pane's list, when the pointer is on one. `None` for a
    /// click on a pane's border, its header, or the blank below a short list --
    /// all of which still name a pane, which is why this is not simply no hit.
    pub row: Option<usize>,
    /// Which column of the track table. `None` outside it, and for a pointer
    /// resting in the gap between two columns.
    pub column: Option<Column>,
}

/// Which pane, row and column the given screen position falls in.
///
/// `None` when the position is in no pane at all -- the status bar, or the log
/// placeholder, neither of which the cursor can be in.
pub fn hit(layout: &Layout, area: Rect, offsets: Offsets, x: u16, y: u16) -> Option<Hit> {
    let panes = layout.split(area);

    // The properties pane first: it has no rows to speak of. Its arrows scroll
    // it, so a click in it says only "work in this pane now".
    if let Some(editor) = panes.editor {
        if contains(editor, x, y) {
            return Some(Hit { pane: Pane::Properties, row: None, column: None });
        }
    }

    if let Some(files) = panes.files {
        if contains(files, x, y) {
            return Some(Hit { pane: Pane::Files, row: row_in(inner(layout, files), y, 0, offsets.files), column: None });
        }
    }

    if contains(panes.tracks, x, y) {
        let body = inner(layout, panes.tracks);
        let header = layout.tracks_header.height();

        return Some(Hit {
            pane: Pane::Tracks,
            row: row_in(body, y, header, offsets.tracks),
            column: column_in(layout, body, x),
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


/// The pointer's state between events.
///
/// Terminal mouse reporting has no notion of a drag: it says "a button went
/// down", then "a motion happened while a button was held". Which of those
/// motions is a drag of *something*, and of what, is ours to remember -- so it
/// is remembered here, where it can be tested, rather than in the event loop
/// where it cannot.
#[derive(Debug, Default)]
pub struct Pointer {
    /// Which pane the button went down in, when it went down on a row that can
    /// move and has not been released.
    ///
    /// The pane rather than a flag: both lists can be dragged now, and a drag that
    /// wanders from one pane into the other must do nothing rather than move
    /// whatever the other pane's cursor happens to be on.
    held: Option<Pane>,
}

impl Pointer {
    /// Whether a row is being held. The list marks it while it is, which is the
    /// only sign a drag is happening at all.
    pub fn is_dragging(&self) -> bool {
        self.held.is_some()
    }

    fn dragging(&self) -> bool {
        self.held.is_some()
    }
}

impl Pointer {
    /// What an event means, as actions to carry out in order.
    ///
    /// A list because one event can mean more than one thing: clicking a tick
    /// both places the cursor and toggles it, and a drag that crosses three rows
    /// is three moves. `track_cursor` is where the table's cursor is now, which
    /// is what a drag is measured from.
    /// What a mouse event means, as actions the keyboard could also have produced.
    ///
    /// `cursor` is the cursor of the pane the pointer is *over*, and `movable`
    /// whether the row it is over can be picked up -- both worked out by the
    /// caller, which knows about tracks and files where this deliberately knows
    /// about rows and columns.
    pub fn actions(&mut self, kind: MouseEventKind, landed: Option<Hit>, cursor: usize, movable: bool) -> Vec<Action> {
        let on_track = |landed: &Hit, column| landed.pane == Pane::Tracks && landed.row.is_some() && landed.column == Some(column);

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
                // at all -- which is also what will separate a tap from a hold
                // when tapping a cell starts editing it.
                // Either list. The files pane got this when dragging one file past
                // another became a thing you would try -- and the pane it was
                // picked up in is remembered, so a drag that wanders into the other
                // one does nothing rather than moving the wrong thing.
                let list = matches!(landed.pane, Pane::Tracks | Pane::Files);
                self.held = (list && landed.row.is_some() && movable).then_some(landed.pane);

                let mut actions = vec![Action::Point(landed.pane, landed.row)];

                // The cell that is a control. The cursor is placed first and the
                // toggle applied second, in that order, because the toggle acts
                // on the track under the cursor -- the same path a keypress
                // takes, rather than a second way of saying it.
                if on_track(&landed, Column::Copy) {
                    actions.push(Action::ToggleCopy);
                }

                actions
            }

            // Dragging the grip carries the track to the row under the pointer,
            // a step at a time, because a step is what the core offers -- and
            // each step is a question the core may answer no to.
            (MouseEventKind::Drag(MouseButton::Left), Some(landed)) if self.dragging() => match landed.row {
                // Only in the pane it was picked up in, and only on a row. One
                // action for both lists: it means "move this", and which list is
                // decided by the focus the press already set.
                Some(target) if Some(landed.pane) == self.held => {
                    let direction = if target > cursor { Direction::Down } else { Direction::Up };
                    vec![Action::Reorder(direction); target.abs_diff(cursor)]
                }
                // Off the list, or on its header: hold the row where it is rather
                // than guessing which end was meant.
                _ => Vec::new(),
            },

            (MouseEventKind::Up(MouseButton::Left), _) => {
                self.held = None;
                Vec::new()
            }

            (MouseEventKind::ScrollUp, Some(landed)) => vec![Action::Wheel(landed.pane, Direction::Up)],
            (MouseEventKind::ScrollDown, Some(landed)) => vec![Action::Wheel(landed.pane, Direction::Down)],

            _ => Vec::new(),
        }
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

            let Some(landed) = hit(&layout, area, Offsets { tracks: offset, files: offset }, x, y) else { return Ok(()) };
            let Some(row) = landed.row else { return Ok(()) };

            let (rect, header) = match landed.pane {
                Pane::Tracks => (panes.tracks, layout.tracks_header.height()),
                Pane::Files => (panes.files.expect("a hit on a pane that was placed"), 0),
                Pane::Properties => unreachable!("that pane reports no rows"),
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
    }

    fn area() -> Rect {
        Rect { x: 0, y: 0, width: 100, height: 24 }
    }

    fn on(pane: Pane, row: Option<usize>, column: Option<Column>) -> Option<Hit> {
        Some(Hit { pane, row, column })
    }

    #[test]
    fn clicking_a_tick_places_the_cursor_and_then_toggles_it() {
        // In that order, and as two actions rather than one: the toggle acts on
        // the track under the cursor, which is the path a keypress takes too.
        let mut pointer = Pointer::default();
        let actions = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(4), Some(Column::Copy)),
            0,
            true,
        );

        assert_eq!(actions, vec![Action::Point(Pane::Tracks, Some(4)), Action::ToggleCopy]);

        // Any other cell of the same row places the cursor and nothing more.
        let actions = pointer.actions(
            MouseEventKind::Down(MouseButton::Left),
            on(Pane::Tracks, Some(4), Some(Column::Name)),
            0,
            true,
        );
        assert_eq!(actions, vec![Action::Point(Pane::Tracks, Some(4))]);
    }

    #[test]
    fn a_drag_from_the_grip_is_one_step_per_row_crossed() {
        let mut pointer = Pointer::default();

        // Nothing is dragged until the button goes down on a grip.
        assert_eq!(pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(5), None), 2, true), vec![]);

        pointer.actions(MouseEventKind::Down(MouseButton::Left), on(Pane::Tracks, Some(2), Some(Column::Grip)), 0, true);

        let down = pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(5), None), 2, true);
        assert_eq!(down, vec![Action::Reorder(Direction::Down); 3]);

        let up = pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(1), None), 4, true);
        assert_eq!(up, vec![Action::Reorder(Direction::Up); 3]);

        // Dragged off the table: the track waits where it is rather than being
        // carried to whichever end the pointer is nearest.
        assert_eq!(pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Files, Some(0), None), 4, true), vec![]);
        assert_eq!(pointer.actions(MouseEventKind::Drag(MouseButton::Left), None, 4, true), vec![]);

        // And the button coming up ends it, so a later motion moves nothing.
        pointer.actions(MouseEventKind::Up(MouseButton::Left), None, 4, true);
        assert_eq!(pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(9), None), 4, true), vec![]);
    }

    #[test]
    fn any_cell_of_a_row_picks_the_row_up() {
        // The grip marks which rows can move; it is not the only handle on them.
        let mut pointer = Pointer::default();
        pointer.actions(MouseEventKind::Down(MouseButton::Left), on(Pane::Tracks, Some(2), Some(Column::Name)), 0, true);

        assert_eq!(
            pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(4), None), 2, true),
            vec![Action::Reorder(Direction::Down); 2]
        );
    }

    #[test]
    fn a_row_that_cannot_move_is_not_picked_up() {
        // Chapters, tags and attachments have no place in the track order, so
        // the core refuses every step. A drag there would report progress and
        // produce none.
        let mut pointer = Pointer::default();
        pointer.actions(MouseEventKind::Down(MouseButton::Left), on(Pane::Tracks, Some(2), Some(Column::Name)), 0, false);

        assert!(!pointer.is_dragging());
        assert_eq!(pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(7), None), 2, false), vec![]);
    }

    #[test]
    fn a_file_can_be_dragged_and_a_drag_stays_in_its_own_pane() {
        // The files pane got this when dragging one file past another became a
        // thing you would try. The pane it was picked up in is remembered, so a
        // drag that wanders into the other list does nothing -- moving whatever the
        // other cursor happens to be on would be the wrong thing done confidently.
        let mut pointer = Pointer::default();

        pointer.actions(MouseEventKind::Down(MouseButton::Left), on(Pane::Files, Some(1), None), 1, true);
        assert!(pointer.is_dragging(), "a file row should be pickable");

        // Two rows down, two steps: one action per position, because one position
        // is what the core offers and each step is a question it may answer no to.
        assert_eq!(
            pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Files, Some(3), None), 1, true),
            vec![Action::Reorder(Direction::Down); 2]
        );

        // Into the other list: nothing.
        assert_eq!(
            pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(9), None), 1, true),
            vec![],
            "a drag that left its pane moved something in the other one"
        );

        pointer.actions(MouseEventKind::Up(MouseButton::Left), None, 0, false);
        assert!(!pointer.is_dragging(), "the button came up and the row is still held");
    }

    #[test]
    fn a_press_on_no_row_at_all_drags_nothing() {
        // The header, a border, the blank under a short list, another pane: a
        // press there is not holding a track, so a motion after it must not
        // reorder whatever the cursor happens to be on.
        let mut pointer = Pointer::default();

        for start in [on(Pane::Tracks, None, Some(Column::Name)), on(Pane::Files, Some(0), None), on(Pane::Properties, None, None)] {
            pointer.actions(MouseEventKind::Down(MouseButton::Left), start, 0, true);
            assert_eq!(
                pointer.actions(MouseEventKind::Drag(MouseButton::Left), on(Pane::Tracks, Some(7), None), 2, true),
                vec![],
                "a press on {start:?} should hold nothing"
            );
        }
    }

    #[test]
    fn the_wheel_names_the_pane_under_the_pointer() {
        let mut pointer = Pointer::default();

        assert_eq!(
            pointer.actions(MouseEventKind::ScrollDown, on(Pane::Files, Some(0), None), 0, true),
            vec![Action::Wheel(Pane::Files, Direction::Down)]
        );
        assert_eq!(
            pointer.actions(MouseEventKind::ScrollUp, on(Pane::Properties, None, None), 0, true),
            vec![Action::Wheel(Pane::Properties, Direction::Up)]
        );
        // Over nothing at all -- the status bar -- it is not a scroll of the
        // pane that happens to be nearest.
        assert_eq!(pointer.actions(MouseEventKind::ScrollUp, None, 0, true), vec![]);
    }

    #[test]
    fn a_click_on_a_track_row_names_that_track() {
        let layout = Layout::default();
        let panes = layout.split(area());
        let body = inner(&layout, panes.tracks);
        let first = body.y + layout.tracks_header.height();

        // The first row of the table, and the third.
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, first).and_then(|hit| hit.row), Some(0));
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, first + 2).and_then(|hit| hit.row), Some(2));

        // The header is not a row, and neither is the border above it.
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, first - 1).and_then(|hit| hit.row), None);
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, panes.tracks.y).and_then(|hit| hit.row), None);
    }

    #[test]
    fn a_scrolled_list_counts_from_what_it_has_scrolled_past() {
        // The failure this prevents is the one every hit test has: clicking the
        // top visible row of a scrolled list and selecting the first item of the
        // list instead.
        let layout = Layout::default();
        let body = inner(&layout, layout.split(area()).tracks);
        let first = body.y + layout.tracks_header.height();

        let offsets = Offsets { tracks: 7, files: 0 };
        assert_eq!(hit(&layout, area(), offsets, 5, first).and_then(|hit| hit.row), Some(7));
        assert_eq!(hit(&layout, area(), offsets, 5, first + 3).and_then(|hit| hit.row), Some(10));
    }

    #[test]
    fn each_pane_answers_for_its_own_area() {
        let layout = Layout::default();
        let panes = layout.split(area());

        let files = panes.files.expect("the default layout shows the files pane");
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, files.y + 1).map(|hit| hit.pane), Some(Pane::Files));

        let editor = panes.editor.expect("and the properties pane");
        assert_eq!(hit(&layout, area(), Offsets::default(), editor.x + 2, editor.y + 2).map(|hit| hit.pane), Some(Pane::Properties));

        assert_eq!(hit(&layout, area(), Offsets::default(), 5, panes.tracks.y + 3).map(|hit| hit.pane), Some(Pane::Tracks));

        // The status bar is in no pane, so a click there is not a click on
        // anything -- rather than a click on whichever pane is nearest.
        assert_eq!(hit(&layout, area(), Offsets::default(), 5, panes.status.y), None);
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
            assert_eq!(hit(&layout, area(), Offsets::default(), left, body.y + 3).and_then(|hit| hit.column), Some(column));
            assert_eq!(
                hit(&layout, area(), Offsets::default(), left + width - 1, body.y + 3).and_then(|hit| hit.column),
                Some(column)
            );
            // Only where there is a gap. Toggles are drawn flush against their
            // neighbours, so the column after one of those is the next column
            // rather than a blank.
            if shown.get(index + 1).is_none_or(|(next, _)| crate::layout::gap_between(column, *next) > 0) {
                assert_eq!(
                    hit(&layout, area(), Offsets::default(), left + width, body.y + 3).and_then(|hit| hit.column),
                    None,
                    "the gap after {column:?} belongs to no column"
                );
            }
        }
    }
}
