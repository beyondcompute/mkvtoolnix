//! Open and Append file dialog surface.

use ratatui::Frame;
use ratatui::layout::Rect;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{Opening, Opens};
use crate::layout::Layout;
use crate::theme::Theme;

use super::{View, path_box};

pub fn hit(
    area: Rect,
    field: &Opening,
    state: &crate::model::State,
    x: u16,
    y: u16,
) -> Option<Option<usize>> {
    path_box::hit(super::modal_area(area), &surface(field, state), x, y)
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<path_box::Rendered> {
    let field = view.mode.opening()?;

    Some(path_box::render(
        frame,
        area,
        view.layout,
        view.theme,
        surface(field, view.state),
    ))
}

pub fn render_image_picker(
    frame: &mut Frame,
    area: Rect,
    layout: &Layout,
    theme: &Theme,
    field: &Opening,
    error: Option<&str>,
) -> path_box::Rendered {
    path_box::render(
        frame,
        area,
        layout,
        theme,
        listing(field, " open image ".to_owned(), error),
    )
}

/// Superscript mark position when more than one media file is marked.
fn order_of(field: &Opening, entry: &crate::paths::Entry) -> Option<&'static str> {
    let at = field.media_mark_of(entry)?;

    (field.marked_media() > 1).then(|| crate::model::superscript(at))
}

fn surface(field: &Opening, state: &crate::model::State) -> path_box::Surface<'static> {
    let title = match field.what() {
        Opens::Beside => " open ".to_owned(),
        Opens::Attachments => " add attachments ".to_owned(),
        Opens::After(id) => {
            let onto = state
                .files
                .iter()
                .find(|file| file.id == *id)
                .map(|file| file.base_name().to_owned())
                .unwrap_or_else(|| "a file".to_owned());
            format!(" append to {onto} ")
        }
    };
    listing(field, title, field.error())
}

fn listing(field: &Opening, title: String, error: Option<&str>) -> path_box::Surface<'static> {
    let footer = match field.is_truncated() {
        true => format!(
            " {} · first 200 (type to filter)",
            crate::app::opening_keys_row(field)
        ),
        false => format!(" {}", crate::app::opening_keys_row(field)),
    };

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
            .map(|(at, entry)| {
                let attachment_marked = field.is_marked_attachment(entry);
                let media_marked = field.media_mark_of(entry).is_some();
                path_box::Row {
                    shown: entry.shown(),
                    chosen: field.is_chosen(at),
                    marked: media_marked,
                    attachment_marked,
                    attachable_dim: field.attachable_dim(entry),
                    apart: !entry.directory && crate::paths::is_configuration(&entry.name),
                    kind: if entry.directory {
                        if entry.name == ".." {
                            path_box::RowKind::Parent
                        } else {
                            path_box::RowKind::Directory
                        }
                    } else {
                        path_box::RowKind::File
                    },
                    order: order_of(field, entry),
                    badge: (attachment_marked && matches!(field.what(), Opens::Beside))
                        .then_some(" attachment! "),
                    dim: field.dims(entry),
                }
            })
            .collect::<Vec<_>>()
            .into(),
        at: field.at(),
        error: error.map(str::to_owned),
        warning: None,
        actions: Vec::new(),
        title,
        empty: " nothing here by that name".to_owned(),
        footer,
    }
}
