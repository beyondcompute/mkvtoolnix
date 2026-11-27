//! Adaptive `?` keyboard reference overlay, generated directly from [`crate::keys::default_keymap`].

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::{Action, Direction, Focus};

use super::{View, display_width, fit};

/// Scroll geometry reported after rendering the help overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Page {
    pub rows: usize,
    pub max_scroll: usize,
    pub area: Rect,
}

#[derive(Debug, Clone)]
struct Entry {
    key: String,
    label: String,
}

struct Section {
    title: &'static str,
    entries: Vec<Entry>,
}

fn sections_for() -> (Section, Section, Section, Section) {
    let keymap = crate::keys::default_keymap();
    let hints = crate::keys::hints(&keymap);

    let key_for = |target: Action| -> Option<&'static str> {
        hints
            .iter()
            .find(|(_, actions)| actions.contains(&target))
            .map(|(key, _)| *key)
    };

    let push = |entries: &mut Vec<Entry>, action: Action, label: Option<&str>| {
        if let Some(key) = key_for(action) {
            entries.push(Entry {
                key: key.to_owned(),
                label: label.unwrap_or(action.label()).to_owned(),
            });
        }
    };

    let mut tracks = Vec::new();
    for (action, label) in [
        (Action::ToggleCopy, None),
        (Action::Edit, None),
        (Action::Reorder(Direction::Up), None),
    ] {
        push(&mut tracks, action, label);
    }
    match (key_for(Action::EditRow), key_for(Action::EditColumn)) {
        (Some(row), Some(column)) => tracks.push(Entry {
            key: format!("{row} / {column}"),
            label: "edit track / column".to_owned(),
        }),
        _ => {
            push(&mut tracks, Action::EditRow, None);
            push(&mut tracks, Action::EditColumn, None);
        }
    }
    for (action, label) in [
        (Action::View, None),
        (Action::CoverArt, None),
        (Action::Encode, None),
        (Action::ClearCell, Some("clear / remove")),
    ] {
        push(&mut tracks, action, label);
    }

    let mut files = Vec::new();
    for (action, label) in [
        (Action::Append, None),
        (Action::ToggleAppended, Some("append / un-append")),
        (Action::ClearCell, Some(Action::CloseFile.label())),
        (Action::Reorder(Direction::Up), None),
    ] {
        push(&mut files, action, label);
    }
    files.push(Entry {
        key: "≠ ▲ ×".to_owned(),
        label: "changed / short / missing".to_owned(),
    });

    let mut session = Vec::new();
    match (key_for(Action::Open), key_for(Action::OpenAttachments)) {
        (Some(open), Some(attach)) => session.push(Entry {
            key: format!("{open} / {attach}"),
            label: "open / attach".to_owned(),
        }),
        _ => {
            push(&mut session, Action::Open, None);
            push(&mut session, Action::OpenAttachments, None);
        }
    }
    push(&mut session, Action::Save, None);
    match (key_for(Action::Undo), key_for(Action::Redo)) {
        (Some(undo), Some(redo)) => session.push(Entry {
            key: format!("{undo} / {redo}"),
            label: "undo / redo".to_owned(),
        }),
        _ => {
            push(&mut session, Action::Undo, None);
            push(&mut session, Action::Redo, None);
        }
    }
    session.push(Entry {
        key: "d, enter".to_owned(),
        label: "edit destination".to_owned(),
    });
    push(&mut session, Action::Mux, None);
    push(&mut session, Action::CycleLog, None);
    push(&mut session, Action::Quit, None);

    let has_binding = |code: KeyCode, modifiers: KeyModifiers| {
        keymap
            .iter()
            .any(|b| crate::keys::matches_binding(b.code, b.modifiers, code, modifiers))
    };

    const NAV_ROWS: &[(KeyCode, &str, &str)] = &[
        (KeyCode::Up, "arrows", "move"),
        (KeyCode::Left, "left/right", "cells / details"),
        (KeyCode::Tab, "tab", "next pane"),
        (KeyCode::BackTab, "shift+tab", "previous pane"),
        (KeyCode::Char('f'), "f/t/p/d", "focus pane"),
        (KeyCode::PageUp, "pgup/dn", "scroll details"),
    ];

    let navigation: Vec<Entry> = NAV_ROWS
        .iter()
        .filter(|&&(code, _, _)| has_binding(code, KeyModifiers::NONE))
        .map(|&(_, key, label)| Entry {
            key: key.to_owned(),
            label: label.to_owned(),
        })
        .collect();

    (
        Section {
            title: "Tracks",
            entries: tracks,
        },
        Section {
            title: "Files",
            entries: files,
        },
        Section {
            title: "Session",
            entries: session,
        },
        Section {
            title: "Navigation",
            entries: navigation,
        },
    )
}

#[derive(Clone)]
enum Row {
    Heading(&'static str),
    Item(Entry),
    Blank,
}

fn column_rows(sections: &[&Section]) -> Vec<Row> {
    let mut rows = Vec::new();
    for section in sections {
        if section.entries.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::Blank);
        }
        rows.push(Row::Heading(section.title));
        for entry in &section.entries {
            rows.push(Row::Item(entry.clone()));
        }
    }
    rows
}

fn format_row(row: &Row, key_width: usize, width: usize, view: &View) -> Vec<Span<'static>> {
    match row {
        Row::Blank => vec![Span::raw(" ".repeat(width))],
        Row::Heading(title) => vec![Span::styled(
            fit(&format!(" {title}"), width),
            view.theme
                .accent()
                .add_modifier(ratatui::style::Modifier::BOLD),
        )],
        Row::Item(entry) => {
            let prefix = 2usize.min(width);
            let key_room = key_width.min(width.saturating_sub(prefix));
            let key_text = fit(&entry.key, key_room);
            let used = prefix + display_width(&key_text);
            let gap = usize::from(used < width);
            let label_room = width.saturating_sub(used + gap);
            let label_text = fit(&entry.label, label_room);
            let mut spans = vec![
                Span::raw(" ".repeat(prefix)),
                Span::styled(key_text, view.theme.heading()),
            ];
            if gap > 0 {
                spans.push(Span::raw(" "));
            }
            if label_room > 0 {
                spans.push(Span::styled(label_text, view.theme.normal()));
            }
            spans
        }
    }
}

fn max_key_width(rows: &[Row]) -> usize {
    rows.iter()
        .filter_map(|row| match row {
            Row::Item(entry) => Some(display_width(&entry.key)),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .min(12)
}

// Use the full frame when cramped so tiny terminals lose zero rows to outer margins.
fn box_width(area: Rect) -> u16 {
    if area.width < 52 {
        area.width
    } else {
        area.width.saturating_sub(4).min(96)
    }
}

fn panel_rect(area: Rect, total_rows: usize) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }

    let width = box_width(area);
    let needed = (total_rows as u16).saturating_add(4); // 2 border + 1 spacer + 1 footer
    let height = if area.height < 14 {
        area.height
    } else {
        needed.min(area.height.saturating_sub(2))
    };

    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<Page> {
    let help = view.mode.helping()?;

    let (tracks, files, session, navigation) = sections_for();

    // Pick 2 columns only when the inner box has room for both side by side.
    let inner_width = box_width(area).saturating_sub(2) as usize;
    let two_columns = inner_width >= 72;
    let left_width = inner_width.saturating_sub(3) / 2;
    let right_width = inner_width.saturating_sub(left_width + 3);

    let lines: Vec<Line<'static>> = if two_columns {
        let left_rows = column_rows(&[&tracks, &files]);
        let right_rows = column_rows(&[&session, &navigation]);
        let total = left_rows.len().max(right_rows.len());
        let left_key = max_key_width(&left_rows);
        let right_key = max_key_width(&right_rows);

        (0..total)
            .map(|i| {
                let mut spans = match left_rows.get(i) {
                    Some(row) => format_row(row, left_key, left_width, view),
                    None => vec![Span::raw(" ".repeat(left_width))],
                };
                spans.push(Span::styled(" │ ", view.theme.border(false)));
                match right_rows.get(i) {
                    Some(row) => spans.extend(format_row(row, right_key, right_width, view)),
                    None => spans.push(Span::raw(" ".repeat(right_width))),
                }
                Line::from(spans)
            })
            .collect()
    } else {
        let ordered = if view.focus == Focus::Files {
            [&files, &tracks, &session, &navigation]
        } else {
            [&tracks, &files, &session, &navigation]
        };
        let all_rows = column_rows(&ordered);
        let key_width = max_key_width(&all_rows);
        all_rows
            .iter()
            .map(|row| Line::from(format_row(row, key_width, inner_width, view)))
            .collect()
    };

    let panel = panel_rect(area, lines.len());
    if panel.width == 0 || panel.height == 0 {
        return Some(Page {
            rows: 0,
            max_scroll: 0,
            area: panel,
        });
    }

    let inner_height = panel.height.saturating_sub(2) as usize;
    let footer_rows = usize::from(inner_height > 0);
    let spacer_rows = usize::from(inner_height >= 3);
    let body_rows = inner_height.saturating_sub(footer_rows + spacer_rows);
    let max_scroll = lines.len().saturating_sub(body_rows);
    let offset = help.scroll().min(max_scroll);
    let scrollable = max_scroll > 0;

    let mut shown: Vec<Line<'static>> = lines
        .iter()
        .skip(offset)
        .take(body_rows)
        .cloned()
        .collect();
    while shown.len() < body_rows {
        shown.push(Line::default());
    }
    if spacer_rows > 0 {
        shown.push(if two_columns {
            Line::from(vec![
                Span::raw(" ".repeat(left_width)),
                Span::styled(" │ ", view.theme.border(false)),
                Span::raw(" ".repeat(right_width)),
            ])
        } else {
            Line::default()
        });
    }
    if footer_rows > 0 {
        let footer = format!(" {}", crate::app::help_keys_row(scrollable));
        shown.push(Line::from(Span::styled(
            fit(&footer, panel.width.saturating_sub(2) as usize),
            view.theme.footer(),
        )));
    }

    frame.render_widget(Clear, panel);
    frame.render_widget(
        Paragraph::new(shown).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(Span::styled(" keys ", view.theme.heading())),
            true,
        )),
        panel,
    );

    if scrollable && body_rows > 0 {
        super::overflow_marks(
            frame,
            view.layout,
            panel,
            None,
            offset,
            body_rows,
            lines.len(),
            None,
        );
        if panel.width >= 4 {
            super::scroll_track(
                frame,
                view.layout,
                view.theme,
                panel,
                0,
                offset,
                body_rows,
                lines.len(),
            );
        }
    }

    Some(Page {
        rows: body_rows,
        max_scroll,
        area: panel,
    })
}

#[cfg(test)]
mod tests {
    use crate::app::{Action, App, Rank};
    use crate::layout::Layout;

    fn render_help(width: u16, height: u16) -> (Vec<String>, super::Page) {
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Help);
        let (buffer, drawn) = crate::preview::render_in_mode(
            &app.state,
            &Layout::default(),
            width,
            height,
            app.mode(),
        );
        let text = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
            })
            .collect();
        (text, drawn.help.expect("help page"))
    }

    #[test]
    fn wide_help_shows_all_four_sections_balanced_without_scrolling() {
        let (text, page) = render_help(100, 24);
        let joined = text.join("\n");
        assert_eq!(page.max_scroll, 0, "should fit on 100x24 without scrolling");
        assert!(joined.contains("Tracks"), "{joined}");
        assert!(joined.contains("Files"), "{joined}");
        assert!(joined.contains("Session"), "{joined}");
        assert!(joined.contains("Navigation"), "{joined}");
        assert!(joined.contains("tab"), "{joined}");
        assert!(joined.contains("shift+tab"), "{joined}");
        assert!(
            joined.contains(" │ "),
            "wide layout should be two columns:\n{joined}"
        );

        let (tracks, files, session, navigation) = super::sections_for();
        let left = super::column_rows(&[&tracks, &files]).len();
        let right = super::column_rows(&[&session, &navigation]).len();
        assert_eq!(
            left, right,
            "left ({left}) and right ({right}) columns should stay balanced"
        );
        assert_eq!(
            page.area.height,
            left as u16 + 4,
            "modal should hug content with a single blank row above the footer"
        );
    }

    #[test]
    fn help_covers_every_non_spellable_keymap_hint() {
        let keymap = crate::keys::default_keymap();
        let (tracks, files, session, navigation) = super::sections_for();
        let listed: Vec<String> = [&tracks, &files, &session, &navigation]
            .into_iter()
            .flat_map(|section| section.entries.iter().map(|entry| entry.key.clone()))
            .collect();

        for (key, actions) in crate::keys::hints(&keymap) {
            let primary = actions[0];
            if primary == Action::Help || primary.rank() == Rank::Spellable {
                continue;
            }
            assert!(
                listed.iter().any(|shown| shown == key || shown.split(" / ").any(|part| part == key)),
                "keymap hint {key:?} ({primary:?}) is missing from the ? help overlay"
            );
        }
    }

    #[test]
    fn narrow_short_help_uses_one_column_and_scrolls() {
        let (text, page) = render_help(60, 12);
        let inside: Vec<String> = text
            .iter()
            .skip(page.area.y as usize)
            .take(page.area.height as usize)
            .map(|line| {
                line.chars()
                    .skip(page.area.x as usize + 1)
                    .take(page.area.width.saturating_sub(2) as usize)
                    .collect()
            })
            .collect();
        let joined = inside.join("\n");
        assert!(page.max_scroll > 0, "60x12 should scroll");
        assert!(joined.contains("Tracks"), "{joined}");
        assert!(
            !joined.contains(" │ "),
            "narrow layout should be one column:\n{joined}"
        );
        assert!(
            joined.contains("scroll"),
            "scrollable footer should mention scroll:\n{joined}"
        );
    }

    #[test]
    fn help_keys_scroll_and_close_cleanly() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Help);
        assert!(app.mode().helping().is_some());
        app.set_help_viewport(5, 10);

        // Modified keys are ignored.
        app.key_in_modal(KeyCode::Char('?'), KeyModifiers::CONTROL);
        assert!(app.mode().helping().is_some());

        app.key_in_modal(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.mode().helping().unwrap().scroll(), 1);
        app.key_in_modal(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.mode().helping().unwrap().scroll(), 6);
        app.key_in_modal(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(app.mode().helping().unwrap().scroll(), 10);
        app.key_in_modal(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.mode().helping().unwrap().scroll(), 0);

        // Closing works via ?, Shift+?, Esc, or q.
        for (code, modifiers) in [
            (KeyCode::Char('?'), KeyModifiers::NONE),
            (KeyCode::Char('?'), KeyModifiers::SHIFT),
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Char('q'), KeyModifiers::NONE),
        ] {
            app.act(Action::Help);
            assert!(app.mode().helping().is_some());
            app.key_in_modal(code, modifiers);
            assert!(app.mode().helping().is_none(), "{code:?} did not close help");
        }
    }

    #[test]
    fn help_never_panics_on_tiny_frames() {
        for (width, height) in [(0, 0), (1, 1), (10, 4), (20, 6), (40, 10)] {
            let _ = render_help(width, height);
        }
    }
}
