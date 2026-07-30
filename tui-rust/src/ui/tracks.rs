//! The track table — the surface you live in.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::layout::{columns_for_width, Column};

use super::{colour_for_kind, fit, inner, titled_block, Focus, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let focused = view.focus == Focus::Tracks;
    let block = titled_block(view.layout, &format!("Tracks ({})", view.state.tracks.len()), focused);
    let body = inner(view.layout, area);

    // Which columns fit is decided by the layout, not here: dropping the codec
    // at 60 columns is a layout decision and belongs with the other ones.
    let shown = columns_for_width(&view.layout.columns, body.width);

    let mut lines: Vec<Line> = Vec::new();

    // A caption row. Without it the glyph columns are a puzzle -- "D" and "F"
    // mean nothing until something names them, and the detail column looks like
    // stray text rather than a field.
    let header: Vec<String> = shown
        .iter()
        .map(|(column, width)| {
            let title = match column {
                Column::Copy => "",
                Column::Kind => "type",
                Column::Codec => "codec",
                Column::Language => "lang",
                // The caption *is* the legend: each letter sits over the position
                // it occupies, so "D" in a row means default without anything
                // needing to be memorised.
                Column::Flags => "DF!",
                Column::Detail => "detail",
                Column::Name => "name",
            };
            fit(title, *width as usize)
        })
        .collect();

    lines.push(Line::from(Span::styled(
        header.join(" "),
        Style::default().fg(Color::DarkGray).add_modifier(Modifier::UNDERLINED),
    )));

    for (index, track) in view.state.tracks.iter().enumerate() {
        let selected = view.selected.iter().any(|id| *id == track.id);
        let cursor = index == view.track_cursor;

        // An appended track is indented, so the tree is visible without a
        // separate column claiming space for it.
        let kind = if track.appended {
            format!("  ↳{}", track.kind)
        } else {
            track.kind.clone()
        };

        let cells: Vec<String> = shown
            .iter()
            .map(|(column, width)| {
                let value = match column {
                    Column::Copy => if track.copy { "[x]".to_owned() } else { "[ ]".to_owned() },
                    Column::Kind => kind.clone(),
                    Column::Codec => track.codec.clone(),
                    Column::Language => track.language.clone(),
                    Column::Flags => track.flag_glyphs(),
                    Column::Detail => track.detail(),
                    Column::Name => track.name.clone(),
                };
                fit(&value, *width as usize)
            })
            .collect();

        let mut style = Style::default();
        if !track.copy {
            // An excluded track is still listed, because it can be brought back;
            // dimming says "not going into the output" without hiding it.
            style = style.fg(Color::DarkGray);
        }
        if selected {
            style = style.add_modifier(Modifier::BOLD);
        }
        // Only the focused pane shows a cursor at all. A greyed one in the pane
        // you are not in reads as a second, weaker cursor and makes you look
        // twice to find which is live.
        if cursor && focused {
            style = style.bg(Color::Cyan).fg(Color::Black);
        }

        // The type column carries its own colour, so a mixed list can be scanned
        // for "the audio tracks" by hue rather than by reading each row. Under
        // the cursor the row's own highlight wins -- two competing emphases in
        // one row is worse than one.
        if cursor && focused {
            lines.push(Line::from(Span::styled(cells.join(" "), style)));
        } else {
            let mut spans: Vec<Span> = Vec::new();
            for (position, ((column, _), cell)) in shown.iter().zip(cells.iter()).enumerate() {
                let mut cell_style = style;
                if *column == Column::Kind && track.copy {
                    cell_style = cell_style.fg(colour_for_kind(&track.kind));
                }
                spans.push(Span::styled(cell.clone(), cell_style));
                if position + 1 < cells.len() {
                    spans.push(Span::styled(" ", style));
                }
            }
            lines.push(Line::from(spans));
        }
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "no files yet — press a to add one",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
