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

use ratatui::layout::Rect;

use crate::app::Pane;
use crate::layout::{columns_for_width, Column, Layout};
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
    let mut left = body.x;

    for (column, width) in columns_for_width(&layout.columns, body.width) {
        if x >= left && x < left + width {
            return Some(column);
        }
        left += width + 1;
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect { x: 0, y: 0, width: 100, height: 24 }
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
        let shown = columns_for_width(&layout.columns, body.width);

        // Walked against the same widths, cell by cell: every column's first and
        // last screen column belong to it, and the space after it does not.
        let mut left = body.x;
        for (column, width) in shown {
            assert_eq!(hit(&layout, area(), Offsets::default(), left, body.y + 3).and_then(|hit| hit.column), Some(column));
            assert_eq!(
                hit(&layout, area(), Offsets::default(), left + width - 1, body.y + 3).and_then(|hit| hit.column),
                Some(column)
            );
            assert_eq!(
                hit(&layout, area(), Offsets::default(), left + width, body.y + 3).and_then(|hit| hit.column),
                None,
                "the gap after {column:?} belongs to no column"
            );
            left += width + 1;
        }
    }
}
