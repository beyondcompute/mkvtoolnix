//! Adaptive `?` keyboard reference overlay, generated directly from [`crate::keys::default_keymap`].

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::{Action, Focus, Scope};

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
    available: bool,
}

struct Section {
    title: String,
    entries: Vec<Entry>,
}

fn focus_name(focus: Focus) -> &'static str {
    match focus {
        Focus::Files => "Files",
        Focus::Tracks => "Tracks",
        Focus::Properties => "Properties",
        Focus::Destination => "Destination",
    }
}

fn sections_for(view: &View) -> (Section, Section, Section) {
    let keymap = crate::keys::default_keymap();

    let mut here = Vec::new();
    let mut session = Vec::new();

    for (key, actions) in crate::keys::hints(&keymap) {
        let primary = actions[0];
        if primary == Action::Help || primary.rank() == crate::app::Rank::Spellable {
            continue;
        }
        let (label, available) = view
            .hints
            .iter()
            .find(|hint| hint.action == Some(primary))
            .map_or((primary.label(), true), |hint| (hint.label, hint.available));
        let entry = Entry {
            key: key.to_owned(),
            label: label.to_owned(),
            available,
        };
        match primary.scope() {
            Scope::Contextual => here.push(entry),
            Scope::Global | Scope::Session => session.push(entry),
        }
    }

    // Surface currently available contextual actions first so small screens show them immediately.
    here.sort_by_key(|entry| !entry.available);

    let has_binding = |code: KeyCode, modifiers: KeyModifiers| {
        keymap
            .iter()
            .any(|b| crate::keys::matches_binding(b.code, b.modifiers, code, modifiers))
    };

    let mut navigation = Vec::new();
    if has_binding(KeyCode::Up, KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "arrows".to_owned(),
            label: "move".to_owned(),
            available: true,
        });
    }
    if has_binding(KeyCode::Left, KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "left/right".to_owned(),
            label: "cells / details".to_owned(),
            available: true,
        });
    }
    if has_binding(KeyCode::Tab, KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "tab".to_owned(),
            label: "next pane".to_owned(),
            available: true,
        });
    }
    if has_binding(KeyCode::BackTab, KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "shift+tab".to_owned(),
            label: "previous pane".to_owned(),
            available: true,
        });
    }
    if has_binding(KeyCode::Char('f'), KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "f/t/p/d".to_owned(),
            label: "focus pane".to_owned(),
            available: true,
        });
    }
    if has_binding(KeyCode::PageUp, KeyModifiers::NONE) {
        navigation.push(Entry {
            key: "pgup/dn".to_owned(),
            label: "scroll details".to_owned(),
            available: true,
        });
    }

    (
        Section {
            title: format!("Here ({})", focus_name(view.focus)),
            entries: here,
        },
        Section {
            title: "Session".to_owned(),
            entries: session,
        },
        Section {
            title: "Navigation".to_owned(),
            entries: navigation,
        },
    )
}

#[derive(Clone)]
enum Row {
    Heading(String),
    Item(Entry),
    Blank,
}

fn column_rows(sections: &[&Section]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if section.entries.is_empty() {
            continue;
        }
        if index > 0 && !rows.is_empty() {
            rows.push(Row::Blank);
        }
        rows.push(Row::Heading(section.title.clone()));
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
            view.theme.accent().add_modifier(ratatui::style::Modifier::BOLD),
        )],
        Row::Item(entry) => {
            let (key_style, label_style) = if entry.available {
                (view.theme.heading(), view.theme.normal())
            } else {
                (view.theme.dim(), view.theme.dim())
            };
            let prefix = 2usize.min(width);
            let key_room = key_width.min(width.saturating_sub(prefix));
            let key_text = fit(&entry.key, key_room);
            let used = prefix + display_width(&key_text);
            let gap = usize::from(used < width);
            let label_room = width.saturating_sub(used + gap);
            let label_text = fit(&entry.label, label_room);
            let mut spans = vec![
                Span::raw(" ".repeat(prefix)),
                Span::styled(key_text, key_style),
            ];
            if gap > 0 {
                spans.push(Span::raw(" "));
            }
            if label_room > 0 {
                spans.push(Span::styled(label_text, label_style));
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

fn panel_rect(area: Rect, total_rows: usize) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }

    // Use the full frame when cramped so tiny terminals lose zero rows to outer margins.
    let width = if area.width < 52 {
        area.width
    } else {
        area.width.saturating_sub(4).min(96)
    };
    let needed = (total_rows as u16).saturating_add(4); // 2 border + 1 blank/sep + 1 footer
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

    let (here, session, navigation) = sections_for(view);

    // Pick 2 columns only when the inner box has room for both side by side.
    let tentative_width = if area.width < 52 {
        area.width
    } else {
        area.width.saturating_sub(4).min(96)
    };
    let inner_width = tentative_width.saturating_sub(2) as usize;
    let two_columns = inner_width >= 72;

    let lines: Vec<Line<'static>> = if two_columns {
        let left_rows = column_rows(&[&here]);
        let right_rows = column_rows(&[&session, &navigation]);
        let total = left_rows.len().max(right_rows.len());
        let left_width = inner_width.saturating_sub(3) / 2;
        let right_width = inner_width.saturating_sub(left_width + 3);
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
        let all_rows = column_rows(&[&here, &session, &navigation]);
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
    let body_rows = inner_height.saturating_sub(footer_rows);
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
    if footer_rows > 0 {
        let footer = crate::app::help_keys_row(scrollable);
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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::app::{Action, App};
    use crate::layout::Layout;
    use crate::theme::Theme;

    fn render_help(width: u16, height: u16) -> (Vec<String>, super::Page) {
        let mut app = App::new(crate::preview::sample_state());
        app.act(Action::Help);
        let layout = Layout::default();
        let theme = Theme::dark();
        let view = crate::ui::View {
            messages: app.messages(),
            now_ms: 0,
            state: &app.state,
            facts: app.facts(),
            schema: app.schema(),
            layout: &layout,
            theme: &theme,
            focus: app.focus(),
            row_cursor: app.tracks.cursor(),
            file_cursor: app.files.cursor(),
            track_offset: app.tracks.offset(),
            file_offset: app.files.offset(),
            properties_offset: app.properties.scroll(),
            properties_cursor: app.property_cursor(),
            measuring: Vec::new(),
            mode: app.mode(),
            progress: None,
            encoding: app.encoding,
            mux_pace: None,
            cell_takes_text: false,
            dragging: None,
            elapsed_ms: 0,
            cell: None,
            selected: Vec::new(),
            source_file: app.source_file(),
            message: None,
            log: app.log(),
            hints: Vec::new(),
        };

        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("test backend");
        let mut drawn = crate::ui::Drawn::default();
        terminal
            .draw(|frame| drawn = crate::ui::render(frame, &view))
            .expect("render");
        let buffer = terminal.backend().buffer();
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
    fn wide_help_uses_two_columns_and_fits_without_scrolling() {
        let (text, page) = render_help(100, 24);
        let joined = text.join("\n");
        assert_eq!(page.max_scroll, 0, "should fit on 100x24 without scrolling");
        assert!(joined.contains("Here (Tracks)"), "{joined}");
        assert!(joined.contains("Session"), "{joined}");
        assert!(joined.contains("Navigation"), "{joined}");
        assert!(joined.contains("tab"), "{joined}");
        assert!(joined.contains("shift+tab"), "{joined}");
        assert!(joined.contains(" │ "), "wide layout should be two columns:\n{joined}");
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
        assert!(joined.contains("Here (Tracks)"), "{joined}");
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
