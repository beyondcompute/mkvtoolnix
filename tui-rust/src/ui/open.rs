//! Opening media/configurations and appending media.
//!
//! The path box is shared with Save, while the candidates and actions are not:
//! this surface may act on media and supports ordered multi-file marks.

use ratatui::layout::Rect;
use ratatui::Frame;

use crate::app::{Opening, Opens};

use super::{path_box, View};

pub fn hit(area: Rect, field: &Opening, x: u16, y: u16) -> Option<Option<usize>> {
    path_box::hit(area, 1, 0, field.matches().len(), field.at(), None, x, y)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.opening() else {
        return;
    };

    let title = match field.what() {
        Opens::Beside => " open ".to_owned(),
        Opens::After(id) => {
            let onto = view
                .state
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

    let footer = match field.marked() {
        0 if field.chosen().is_none() => " enter opens what is typed  esc cancels".to_owned(),
        0 => " enter opens  space marks  ctrl+u up  tab completes  esc cancels".to_owned(),
        1 => " 1 marked  enter opens it  space unmarks  esc clears".to_owned(),
        many => format!(" {many} marked  enter opens them  space marks  esc clears"),
    };

    path_box::render(
        frame,
        area,
        view,
        path_box::Surface {
            fields_before: vec![path_box::Field {
                label: None,
                value: field.query().to_owned(),
                caret: true,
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
            action: None,
            title,
            empty: " nothing here by that name",
            footer,
        },
    );
}
