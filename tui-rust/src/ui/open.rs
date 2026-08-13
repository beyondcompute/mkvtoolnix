//! Opening media/configurations and appending media.
//!
//! The path box is shared with Save, while the candidates and actions are not:
//! this surface may act on media and supports ordered multi-file marks.

use ratatui::layout::Rect;
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{Opening, Opens};

use super::{path_box, View};

pub fn hit(
    area: Rect,
    field: &Opening,
    state: &crate::model::State,
    x: u16,
    y: u16,
) -> Option<Option<usize>> {
    path_box::hit(area, &surface(field, state), x, y)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.opening() else {
        return;
    };

    path_box::render(frame, area, view, surface(field, view.state));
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
                dim: field.dims(entry),
            })
            .collect(),
        at: field.at(),
        fields_after: Vec::new(),
        actions: Vec::new(),
        title,
        empty: " nothing here by that name".to_owned(),
        footer,
    }
}
