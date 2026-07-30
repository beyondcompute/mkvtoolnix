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
    let block = titled_block(view.layout, "Properties", false);
    let body = inner(view.layout, area);

    let label_width = 11usize;
    let value_width = (body.width as usize).saturating_sub(label_width + 1);

    let mut lines: Vec<Line> = Vec::new();

    match view.state.tracks.get(view.track_cursor) {
        None => lines.push(Line::from(Span::styled("(no track)", Style::default().fg(Color::DarkGray)))),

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

            let rows = [
                ("Type", track.kind.clone()),
                ("Codec", track.codec.clone()),
                ("Language", track.language.clone()),
                ("Name", track.name.clone()),
                ("Copy", if track.copy { "yes".into() } else { "no".into() }),
                // Spelled out here, where there is room -- the table shows the
                // same three as glyphs and this is the legend for them.
                ("Flags", {
                    let words = track.flag_words();
                    if words.is_empty() { "—".to_owned() } else { words }
                }),
            ];

            for (label, value) in rows {
                lines.push(Line::from(vec![
                    Span::styled(fit(label, label_width), Style::default().fg(Color::DarkGray)),
                    Span::raw(fit(&value, value_width)),
                ]));
            }

            let detail = track.detail();
            if !detail.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(vec![
                    Span::styled(fit("Detail", label_width), Style::default().fg(Color::DarkGray)),
                    Span::raw(fit(&detail, value_width)),
                ]));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
