//! Saving a merge configuration.
//!
//! This shares path-box drawing with Open, not its object model. The list
//! contains directories to enter and existing `.mtxcfg` files to replace;
//! media files are not save targets and therefore never appear here.

use ratatui::layout::Rect;
use ratatui::Frame;

use crate::app::Saving;

use super::{path_box, View};

pub fn hit(area: Rect, field: &Saving, x: u16, y: u16) -> Option<Option<usize>> {
    path_box::hit(
        area,
        2,
        0,
        field.matches().len() + 1,
        field.list_at(),
        Some(field.save_at()),
        x,
        y,
    )
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.saving() else {
        return;
    };

    path_box::render(
        frame,
        area,
        view,
        path_box::Surface {
            fields_before: vec![
                path_box::Field {
                    label: Some("directory"),
                    value: field.directory().to_owned(),
                    caret: false,
                    dim: true,
                },
                path_box::Field {
                    label: Some("file name"),
                    value: field.name().to_owned(),
                    caret: true,
                    dim: false,
                },
            ],
            rows: std::iter::once(path_box::Row {
                shown: "../".to_owned(),
                chosen: field.is_chosen(0),
                marked: false,
                dim: true,
            })
            .chain(
                field
                    .matches()
                    .iter()
                    .enumerate()
                    .map(|(at, entry)| path_box::Row {
                        shown: entry.shown(),
                        chosen: field.is_chosen(at + 1),
                        marked: false,
                        dim: entry.directory,
                    }),
            )
            .collect(),
            at: field.list_at(),
            fields_after: Vec::new(),
            action: Some(path_box::Action {
                shown: "Save",
                chosen: field.is_chosen(field.save_at()),
            }),
            title: " save configuration ".to_owned(),
            empty: " no directories or configurations here",
            footer: " enter activates  arrows select  esc cancels".to_owned(),
        },
    );
}
