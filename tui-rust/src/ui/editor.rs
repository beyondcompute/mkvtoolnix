//! The properties of whatever the cursor is on.
//!
//! The field list is not written here. It comes from merge.trackSchema, so
//! "default duration is video-only" is something the core says rather than
//! something this crate believes -- and a property added to the core shows up
//! here with no Rust change. Until the schema is wired in (M2) this shows the
//! values already present in the state.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{fit, inner, titled_block, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let block = titled_block(view.layout, view.theme, "Properties", false);
    let body = inner(view.layout, area);

    let label_width = 10usize;
    let value_width = (body.width as usize).saturating_sub(label_width + 1);

    let mut lines: Vec<Line> = Vec::new();

    match view.state.tracks.get(view.track_cursor) {
        None => lines.push(Line::from(Span::styled("(no track)", view.theme.dim()))),

        Some(track) => {
            // When several tracks are selected an edit applies to all of them,
            // so say so rather than showing one track's values as if they were
            // the whole story.
            if view.selected.len() > 1 {
                lines.push(Line::from(Span::styled(
                    format!("editing {} tracks", view.selected.len()),
                    Style::default().fg(Color::Yellow),
                )));
                lines.push(Line::from(""));
            }

            let theme = view.theme;
            let header_style = view.layout.header;
            let section = |lines: &mut Vec<Line>, title: &str| {
                // Not padded to the pane width: these caption a short list of
                // fields rather than a table, so an underline running the full
                // width would draw a line across the pane and read as a
                // divider instead of as a heading.
                lines.extend(super::header_lines(header_style, theme, title.to_owned(), body.width));
            };

            // Grouped *and* greyed: the heading says why a value cannot be
            // changed, the grey says which ones without reading the heading.
            let field = |lines: &mut Vec<Line>, label: &str, value: &str, editable: bool| {
                lines.push(Line::from(vec![
                    Span::styled(fit(label, label_width), theme.dim()),
                    Span::styled(
                        fit(value, value_width),
                        if editable { theme.normal() } else { theme.read_only() },
                    ),
                ]));
            };

            section(&mut lines, "You can change");
            field(&mut lines, "Language", &track.language, true);
            field(&mut lines, "Name", &track.name, true);
            field(&mut lines, "Copy", if track.copy { "yes" } else { "no" }, true);
            field(&mut lines, "Default", if track.default { "yes" } else { "no" }, true);
            field(&mut lines, "Forced", if track.forced { "yes" } else { "no" }, true);
            field(&mut lines, "Enabled", if track.enabled { "yes" } else { "no" }, true);

            lines.push(Line::from(""));
            section(&mut lines, "From the file");
            field(&mut lines, "Type", &track.kind, false);
            field(&mut lines, "Codec", &track.codec, false);

            let detail = track.detail();
            if !detail.is_empty() {
                field(&mut lines, "Detail", &detail, false);
            }

            let size = track.human_size();
            if !size.is_empty() {
                field(&mut lines, "Size", &size, false);
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
