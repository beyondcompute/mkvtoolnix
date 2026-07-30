//! The track table — the surface you live in.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::layout::{columns_for_width, Column};

use super::{colour_for_kind, fit, inner, titled_block, Focus, View};

/// A set flag reads as a tick and an unset one as nothing. A column of "no"s
/// carries no information, and the blank is what makes a set flag stand out.
fn tick(on: bool) -> String {
    if on { "✓".to_owned() } else { String::new() }
}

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
                Column::Grip => "",
                Column::Copy => "copy",
                Column::Glyph => "",
                Column::Kind => "type",
                Column::Codec => "codec",
                Column::Language => "lang",
                Column::Default => "def",
                Column::Forced => "frc",
                Column::Enabled => "enb",
                Column::Detail => "detail",
                Column::Size => "size",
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
        let selected = view.selected.contains(&track.id);
        let cursor = index == view.track_cursor;
        // Only tracks with a position in the track order can move. Presentation,
        // not a merge rule: the core still decides, and declines regardless.
        let reorderable = matches!(track.kind.as_str(), "video" | "audio" | "subtitles" | "buttons");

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
                    // Marks a row that can be reordered. Chapters and attachments
                    // have no place in the track order, so theirs stays blank --
                    // "you can move this" is visible without pressing anything.
                    Column::Grip => if reorderable { "⋮".to_owned() } else { String::new() },
                    // A tick, not a checkbox: these are cells the cursor stops on
                    // and toggles in place, so they should read as values rather
                    // than as widgets.
                    Column::Copy => tick(track.copy),
                    Column::Glyph => track.glyph().to_owned(),
                    Column::Kind => kind.clone(),
                    Column::Codec => track.codec.clone(),
                    Column::Language => track.language.clone(),
                    Column::Default => tick(track.default),
                    Column::Forced => tick(track.forced),
                    Column::Enabled => tick(track.enabled),
                    Column::Detail => track.detail(),
                    // Right-aligned: sizes are compared with each other.
                    Column::Size => format!("{:>width$}", track.human_size(), width = *width as usize),
                    Column::Name => track.name.clone(),
                };
                fit(&value, *width as usize)
            })
            .collect();

        let mut style = Style::default();
        if !track.copy {
            // An excluded track is still listed, because it can be brought back.
            // Marked by dimming the *whole row* -- which is why read-only cells
            // cannot also be marked by dimming: inside an excluded row the two
            // would be the same colour and neither would be readable. Editable
            // cells are brightened instead, so the two distinctions stay
            // independent.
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

                // Editable cells are brightened rather than read-only ones being
                // dimmed. Marking the negative would collide with the row-level
                // dimming above, and a positive mark also says the more useful
                // thing: these are the cells you can put a cursor on.
                if column.is_editable() && track.copy {
                    cell_style = cell_style.fg(Color::White);
                }

                if *column == Column::Glyph {
                    cell_style = cell_style.fg(colour_for_kind(&track.kind));
                }

                if *column == Column::Grip {
                    cell_style = cell_style.fg(Color::DarkGray);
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
