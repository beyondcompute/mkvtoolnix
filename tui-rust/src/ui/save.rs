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
    let actions = actions(field);
    let (before, after) = furniture(field);
    path_box::hit(
        area,
        before,
        after,
        field.matches().len() + 1,
        field.list_at(),
        &actions,
        x,
        y,
    )
}

fn actions(field: &Saving) -> Vec<path_box::Action> {
    let chosen = |at| field.is_chosen(at);
    if let Some(creating) = field.creating_directory() {
        return vec![
            path_box::Action {
                shown: "Create",
                chosen: chosen(field.save_at()),
                available: !creating.value().trim().is_empty(),
                at: field.save_at(),
            },
            path_box::Action {
                shown: "Cancel",
                chosen: field.new_directory_at().is_some_and(chosen),
                available: true,
                at: field
                    .new_directory_at()
                    .expect("destination has two actions"),
            },
        ];
    }

    let mut actions = vec![path_box::Action {
        shown: if field.is_destination() {
            "Use destination"
        } else {
            "Save"
        },
        chosen: chosen(field.save_at()),
        available: field.can_save(),
        at: field.save_at(),
    }];
    if let Some(at) = field.new_directory_at() {
        actions.push(path_box::Action {
            shown: "New directory…",
            chosen: chosen(at),
            available: field.directory_error().is_none(),
            at,
        });
    }
    actions
}

fn furniture(field: &Saving) -> (usize, usize) {
    let before = if field.is_destination() && field.creating_directory().is_none() {
        1
    } else {
        2
    };
    let after = usize::from(
        field.directory_error().is_some()
            || field
                .creating_directory()
                .is_some_and(|creating| creating.error().is_some()),
    );
    (before, after)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(field) = view.mode.saving() else {
        return;
    };

    let (title, empty) = if field.creating_directory().is_some() {
        (" new directory ", " no files or directories here")
    } else if field.is_destination() {
        (" destination ", " no files or directories here")
    } else {
        (
            " save configuration ",
            " no directories or configurations here",
        )
    };

    // A caret only where the selection is. Drawn unconditionally, it claimed the
    // field was where Enter would land while a highlighted button said otherwise
    // -- two cursors on one surface, of which at most one can be right.
    let caret = field.on_field().then(|| field.caret());

    let fields_before = if let Some(creating) = field.creating_directory() {
        vec![
            path_box::Field {
                label: Some("in"),
                value: field.directory().to_owned(),
                caret: None,
                dim: true,
            },
            path_box::Field {
                label: Some("directory name"),
                value: creating.value().to_owned(),
                caret: field.on_field().then(|| creating.caret()),
                dim: false,
            },
        ]
    } else if field.is_destination() {
        vec![path_box::Field {
            label: Some("destination"),
            value: field.value(),
            caret,
            dim: false,
        }]
    } else {
        vec![
            path_box::Field {
                label: Some("directory"),
                value: field.directory().to_owned(),
                caret: None,
                dim: true,
            },
            path_box::Field {
                label: Some("file name"),
                value: field.name().to_owned(),
                caret,
                dim: false,
            },
        ]
    };
    let error = field
        .creating_directory()
        .and_then(|creating| creating.error())
        .or_else(|| field.directory_error());

    path_box::render(
        frame,
        area,
        view,
        path_box::Surface {
            fields_before,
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
            fields_after: error
                .map(|error| path_box::Field {
                    label: None,
                    value: error.to_owned(),
                    caret: None,
                    dim: true,
                })
                .into_iter()
                .collect(),
            actions: actions(field),
            title: title.to_owned(),
            empty: empty.to_owned(),
            // Built from the key table, so the row cannot name a key the box
            // does not answer to or stay silent about one it does.
            footer: format!(" {}", crate::app::saving_keys_row(field)),
        },
    );
}
