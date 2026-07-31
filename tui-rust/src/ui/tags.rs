//! The tags of whichever track the cursor is on.
//!
//! A sub-table rather than more rows in the track table, because a tag is a name
//! and a value and the track table's columns are for tracks. Putting one in the
//! other means either columns that mean different things on different rows, or
//! twenty-five rows that use one column and leave nine blank.
//!
//! Read-only for now: this exists to be looked at while the design is chosen.
//! What it becomes is an editor -- the values are what a front-end can actually
//! change, since mkvmerge's own control over tags is one bit per track and
//! anything finer means writing the tag file itself.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{fit, inner, titled_block, View};

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    // Never focused yet -- there is nothing in it to move between until it can
    // be edited. Drawn as an unfocused pane so it does not claim to be one.
    let focused = false;
    let body = inner(view.layout, area);

    let track = view.state.tracks.get(view.track_cursor);
    let owner = track.and_then(|track| view.state.tagged_track(track)).or(track);

    let title = match owner {
        Some(track) => format!("Tags of {}", view.state.describe_track(track)),
        None => "Tags".to_owned(),
    };

    let tags = owner.map(|track| track.tags()).unwrap_or_default();
    let block = titled_block(view.layout, view.theme, title, focused);

    // The name column is as wide as the widest name, within reason: tag names
    // are short and fixed by whoever wrote the file, so sizing to content here
    // costs nothing and a fixed width would either truncate "_STATISTICS_TAGS"
    // or leave a gutter on a file whose names are all short.
    let widest = tags.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0);
    let name_width = widest.clamp(8, (body.width as usize).saturating_sub(12)).min(28);
    let value_width = (body.width as usize).saturating_sub(name_width + 1);

    let mut lines: Vec<Line> = Vec::new();

    if tags.is_empty() {
        lines.push(Line::from(Span::styled("no tags on this track", view.theme.dim())));
    }

    for (name, value) in tags {
        lines.push(Line::from(vec![
            Span::styled(fit(&name, name_width), view.theme.dim()),
            Span::raw(" "),
            Span::styled(fit(&value, value_width), view.theme.normal()),
        ]));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
