//! The properties of whatever the cursor is on.
//!
//! The field list is not written here. It comes from merge.trackSchema, so
//! "default duration is video-only" is something the core says rather than
//! something this crate believes -- and a property added to the core shows up
//! here with no Rust change. Until the schema is wired in (M2) this shows the
//! values already present in the state.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{fit, inner, style, titled_block, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let block = titled_block(view.layout, "Properties", false);
    let body = inner(view.layout, area);

    let label_width = 10usize;
    let value_width = (body.width as usize).saturating_sub(label_width + 1);

    let mut lines: Vec<Line> = Vec::new();

    match view.state.tracks.get(view.track_cursor) {
        None => lines.push(Line::from(Span::styled("(no track)", style::dim()))),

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

            // Grouped rather than styled. Marking read-only fields by dimming
            // them made most of the pane faint, and washing text out to say
            // "you cannot change this" costs more than a heading does. A
            // heading also says *why* they cannot be changed.
            let section = |lines: &mut Vec<Line>, title: &str| {
                lines.push(Line::from(Span::styled(title.to_owned(), style::dim().add_modifier(Modifier::UNDERLINED))));
            };

            let field = |lines: &mut Vec<Line>, label: &str, value: &str| {
                lines.push(Line::from(vec![
                    Span::styled(fit(label, label_width), style::dim()),
                    Span::styled(fit(value, value_width), style::normal()),
                ]));
            };

            section(&mut lines, "You can change");
            field(&mut lines, "Language", &track.language);
            field(&mut lines, "Name", &track.name);
            field(&mut lines, "Copy", if track.copy { "yes" } else { "no" });
            field(&mut lines, "Default", if track.default { "yes" } else { "no" });
            field(&mut lines, "Forced", if track.forced { "yes" } else { "no" });
            field(&mut lines, "Enabled", if track.enabled { "yes" } else { "no" });

            lines.push(Line::from(""));
            section(&mut lines, "From the file");
            field(&mut lines, "Type", &track.kind);
            field(&mut lines, "Codec", &track.codec);

            let detail = track.detail();
            if !detail.is_empty() {
                field(&mut lines, "Detail", &detail);
            }

            let size = track.human_size();
            if !size.is_empty() {
                field(&mut lines, "Size", &size);
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
