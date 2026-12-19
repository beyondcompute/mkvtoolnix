//! Save configuration and output destination dialog surface.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::Saving;
use crate::command::ExtractKind;

use super::{View, path_box};

pub fn hit(area: Rect, field: &Saving, x: u16, y: u16) -> Option<Option<usize>> {
    path_box::hit(super::modal_area(area), &surface(field), x, y)
}

fn actions(field: &Saving) -> Vec<path_box::Action> {
    let chosen = |at| field.is_chosen(at);
    if let Some(creating) = field.creating_directory() {
        return vec![path_box::Action {
            shown: "Create",
            chosen: chosen(field.save_at()),
            available: !creating.value().trim().is_empty(),
            at: field.save_at(),
        }];
    }

    let overridden_chapters = matches!(
        field.extract_kind(),
        Some(ExtractKind::Chapters { overridden: true })
    );
    let mut actions = vec![path_box::Action {
        shown: if field.is_destination() {
            "Use destination"
        } else if overridden_chapters {
            "Extract orig"
        } else if field.is_extract() {
            "Extract"
        } else {
            "Save"
        },
        chosen: chosen(field.save_at()),
        available: field.can_save(),
        at: field.save_at(),
    }];
    if let Some(at) = field.extract_and_add_at() {
        actions.push(path_box::Action {
            shown: if overridden_chapters {
                "Extract & add orig"
            } else {
                "Extract & add"
            },
            chosen: chosen(at),
            available: field.can_save(),
            at,
        });
    }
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

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<path_box::Rendered> {
    let field = view.mode.saving()?;

    Some(path_box::render(
        frame,
        area,
        view.layout,
        view.theme,
        surface(field),
    ))
}

fn surface<'a>(field: &'a Saving) -> path_box::Surface<'a> {
    let (title, empty) = if field.creating_directory().is_some() {
        (
            " new directory ".to_owned(),
            " no files or directories here".to_owned(),
        )
    } else if field.is_destination() {
        (
            " destination ".to_owned(),
            " no files or directories here".to_owned(),
        )
    } else {
        match field.extract_kind() {
            Some(ExtractKind::Subtitle { extension, .. }) => {
                let format = crate::paths::subtitle_format_label(extension);
                (
                    format!(" extract subtitle ({format}) "),
                    format!(" no directories or .{extension} files here"),
                )
            }
            Some(ExtractKind::Chapters { overridden: true }) => (
                " extract original chapters ".to_owned(),
                " no directories or XML files here".to_owned(),
            ),
            Some(ExtractKind::Chapters { overridden: false }) => (
                " extract chapters ".to_owned(),
                " no directories or XML files here".to_owned(),
            ),
            Some(ExtractKind::Attachment) => (
                " extract attachment ".to_owned(),
                " no files or directories here".to_owned(),
            ),
            None => (
                " save configuration ".to_owned(),
                " no directories or configurations here".to_owned(),
            ),
        }
    };

    let fields_before = if let Some(creating) = field.creating_directory() {
        let dir_shown = if field.directory().is_empty() {
            "./".to_owned()
        } else {
            field.directory().to_owned()
        };
        vec![
            path_box::Field {
                label: Some("in"),
                value: dir_shown,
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
    } else {
        let dir_shown = if field.directory().is_empty() && !field.on_directory() {
            "./".to_owned()
        } else {
            field.directory().to_owned()
        };
        vec![
            path_box::Field {
                label: Some("directory"),
                value: dir_shown,
                caret: field.on_directory().then(|| field.directory_caret()),
                dim: false,
            },
            path_box::Field {
                label: Some("file name"),
                value: field.name().to_owned(),
                caret: field.on_name().then(|| field.name_caret()),
                dim: false,
            },
        ]
    };
    let error = field
        .creating_directory()
        .and_then(|creating| creating.error())
        .or_else(|| field.validation_error())
        .or_else(|| field.directory_error());
    let warning = error.is_none().then(|| field.warning()).flatten();

    let parent_offset = usize::from(field.has_parent());
    let len = parent_offset + field.matches().len();
    let rows = path_box::Rows::Lazy {
        len,
        build: Box::new(move |at| {
            if at < parent_offset {
                path_box::Row {
                    shown: "../".to_owned(),
                    chosen: field.is_chosen(0),
                    marked: false,
                    attachment_marked: false,
                    attachable_dim: false,
                    apart: false,
                    kind: path_box::RowKind::Parent,
                    order: None,
                    badge: None,
                    dim: false,
                }
            } else {
                let entry = &field.matches()[at - parent_offset];
                path_box::Row {
                    shown: entry.shown(),
                    chosen: field.is_chosen(at),
                    marked: false,
                    attachment_marked: false,
                    attachable_dim: false,
                    apart: false,
                    kind: if entry.directory {
                        path_box::RowKind::Directory
                    } else {
                        path_box::RowKind::File
                    },
                    order: None,
                    badge: None,
                    dim: false,
                }
            }
        }),
    };
    let footer = format!(" {}", crate::app::saving_keys_row(field));

    path_box::Surface {
        fields_before,
        rows,
        at: field.list_at(),
        error: error.map(str::to_owned),
        warning,
        actions: actions(field),
        title,
        empty,
        footer,
    }
}
