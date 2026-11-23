//! Opening media/configurations and appending media.
//!
//! The path box is shared with Save, while the candidates and actions are not:
//! this surface may act on media and supports ordered multi-file marks.

use ratatui::layout::Rect;
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{Opening, Opens};
use crate::layout::BorderStyle;

use super::{path_box, View};

pub fn hit(
    area: Rect,
    borders: BorderStyle,
    field: &Opening,
    state: &crate::model::State,
    x: u16,
    y: u16,
) -> Option<Option<usize>> {
    path_box::hit(area, borders, &surface(field, state), x, y)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.opening() else {
        return;
    };

    path_box::render(frame, area, view, surface(field, view.state));
}

/// Which position a marked row has, beside its tick.
///
/// The tick says it is in the set and the number says where in it, in the blank
/// the mark column already leaves before the name -- so the order costs no
/// column and the thing that has always meant "marked" goes on meaning it.
///
/// The order is worth showing because it is a fact about what will happen: the
/// files are added in the order they were marked, so it decides which is
/// appended onto which. With one marked there is no order, and the tick stands
/// alone as it always did.
///
/// Unmarking renumbers the rest, which is the rule the column has always
/// followed: it describes the set as it is now, not as it was built.
fn order_of(field: &Opening, entry: &crate::paths::Entry) -> Option<&'static str> {
    let at = field.mark_of(entry)?;

    (field.marked() > 1).then(|| crate::model::superscript(at))
}

/// What the box holds. One description, drawn by `render` and measured by
/// `hit`, so the two cannot disagree about where anything is.
fn surface(field: &Opening, state: &crate::model::State) -> path_box::Surface {
    let title = match field.what() {
        Opens::Beside => " open ".to_owned(),
        Opens::After(id) => {
            let onto = state
                .files
                .iter()
                .find(|file| file.id == *id)
                .map(|file| {
                    file.file_name
                        .rsplit('/')
                        .next()
                        .unwrap_or(&file.file_name)
                        .to_owned()
                })
                .unwrap_or_else(|| "a file".to_owned());
            format!(" append to {onto} ")
        }
    };

    // Built from the key table, so the row cannot name a key the box does not
    // answer to or stay silent about one it does.
    let footer = format!(" {}", crate::app::opening_keys_row(field));

    path_box::Surface {
        fields_before: vec![path_box::Field {
            label: None,
            value: field.query().to_owned(),
            caret: Some(field.query().graphemes(true).count()),
            dim: false,
        }],
        rows: field
            .matches()
            .iter()
            .enumerate()
            .map(|(at, entry)| path_box::Row {
                shown: entry.shown(),
                chosen: field.is_chosen(at),
                marked: field.is_marked(entry),
                // A configuration is not a file to add: opening one replaces
                // everything open, which is why it asks first. It looked exactly
                // like the media beside it, so the one row in the list whose
                // Enter means something else said so only after you pressed it.
                apart: crate::paths::is_configuration(&entry.name),
                order: order_of(field, entry),
                dim: field.dims(entry),
            })
            .collect(),
        at: field.at(),
        error: None,
        actions: Vec::new(),
        title,
        empty: " nothing here by that name".to_owned(),
        footer,
    }
}
