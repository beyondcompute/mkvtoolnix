//! Raw-mode terminal session, Kitty keyboard diagnostics, and the interactive event loop.

use std::path::Path;

use ratatui::layout::Rect;

use crate::core::client::Client;
use crate::hints::bar_hints;
use crate::layout::Layout;
use crate::model::State;
use crate::session::{apply, drain_encoder, drain_notifications};
use crate::{app, keys, model, mouse, session, theme, ui, wire};

use super::dispatch::{dispatch_actions, language_key};

/// Requests the Kitty keyboard enhancement protocol for unambiguous modifiers and release events.
fn request_unambiguous_keys() -> bool {
    keys::push_keyboard_enhancement()
}

fn release_unambiguous_keys() {
    keys::pop_keyboard_enhancement();
}

/// Prints raw key events as delivered by the terminal (`--keys`).
pub fn report_keys() -> Result<(), String> {
    use crossterm::event::{self, Event};

    struct ReportKeysGuard;
    impl Drop for ReportKeysGuard {
        fn drop(&mut self) {
            release_unambiguous_keys();
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }

    crossterm::terminal::enable_raw_mode()
        .map_err(|e| format!("--keys needs to run in a terminal, not a pipe ({e})"))?;
    let _guard = ReportKeysGuard;

    let enhanced = request_unambiguous_keys();

    println!(
        "terminal: TERM={} TERM_PROGRAM={}\r",
        std::env::var("TERM").unwrap_or_else(|_| "(unset)".into()),
        std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "(unset)".into())
    );
    println!(
        "enhanced keyboard protocol: {}\r",
        if enhanced {
            "YES — modifiers arrive intact, and key releases are reported"
        } else {
            "NO — modifiers may be stripped or mangled, and there are no key releases"
        }
    );
    println!("\r");
    println!("Press keys; each line shows what arrived. q to stop.\r");
    println!("Worth trying: up, alt+up, then hold d and press up.\r");
    println!("If 'Release' ever appears in the kind column, holding a key is detectable.\r");
    println!("\r");

    loop {
        match event::read() {
            Ok(Event::Key(key)) => {
                let modifiers = if key.modifiers.is_empty() {
                    "none".to_owned()
                } else {
                    format!("{:?}", key.modifiers)
                        .replace("KeyModifiers(", "")
                        .replace(')', "")
                };

                println!(
                    "  code {:<12?} modifiers {:<20} kind {:?}\r",
                    key.code, modifiers, key.kind
                );

                if key.code == crossterm::event::KeyCode::Char('q') {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    Ok(())
}

/// Takes over the terminal and runs the interactive event loop until quit.
#[allow(clippy::too_many_arguments)]
pub fn interactive(
    mut client: Client,
    mut encoder: Option<Client>,
    encoders: app::Encoders,
    state: State,
    opening_directory: Option<String>,
    mode: theme::Mode,
    measure: bool,
    scratch: &Path,
    supports_cover_art: bool,
) -> Result<(), String> {
    use crossterm::event::{self, Event};
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    use crossterm::terminal::{
        disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
    };
    use ratatui::backend::CrosstermBackend;
    use ratatui::Terminal;

    use app::{Action, App};

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_unambiguous_keys();
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        previous_hook(info);
    }));

    enable_raw_mode().map_err(|e| {
        format!("this needs a terminal; try --once to render a single frame instead ({e})")
    })?;
    request_unambiguous_keys();
    let mut out = std::io::stdout();
    if let Err(error) = crossterm::execute!(out, EnterAlternateScreen) {
        release_unambiguous_keys();
        let _ = disable_raw_mode();
        return Err(error.to_string());
    }
    let _ = crossterm::execute!(out, EnableMouseCapture);

    let mut terminal = match Terminal::new(CrosstermBackend::new(out)) {
        Ok(terminal) => terminal,
        Err(error) => {
            release_unambiguous_keys();
            let _ = disable_raw_mode();
            let mut out = std::io::stdout();
            let _ = crossterm::execute!(out, DisableMouseCapture, LeaveAlternateScreen);
            return Err(error.to_string());
        }
    };
    let keymap = keys::default_keymap();
    let mut application = App::starting_from(state, opening_directory);

    application.learn_cover_art(supports_cover_art);
    application.learn_encoders(encoders);
    application.knows_media(session::media_extensions(&mut client));
    application.learn_schema(
        client
            .ask(wire::TrackSchema {})
            .map(|schema| schema.properties)
            .unwrap_or_default(),
    );
    application.learn_desktop(crate::viewer::desktop());

    let mut pointer = mouse::Pointer::default();
    let mut drawn = ui::Drawn::default();
    let started_at = std::time::Instant::now();
    let mut hint_since: std::collections::HashMap<&'static str, u128> =
        std::collections::HashMap::new();

    application.measuring(measure);
    if !application.state.files.is_empty() {
        session::measure(&mut client, &mut application);
    }
    let base = Layout::default();
    let theme = theme::Theme::of(mode);

    const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
    let mut watched_at = std::time::Instant::now();
    let mut reordering = None;

    let outcome = loop {
        let base = Layout {
            log_height: match application.log() {
                app::Log::Hidden | app::Log::Line => 0,
                app::Log::Viewer { .. } => 12,
            },
            ..base.clone()
        };
        let settings = base.fitted(&application.state);

        if !pointer.is_dragging() {
            reordering = None;
        }

        let panes = settings.split(
            terminal
                .size()
                .map(|size| Rect::new(0, 0, size.width, size.height))
                .unwrap_or_default(),
        );
        let track_rows = ui::inner(&settings, panes.tracks)
            .height
            .saturating_sub(settings.tracks_header.height()) as usize;
        let file_rows = panes
            .files
            .map(|area| ui::inner(&settings, area).height as usize)
            .unwrap_or(0);
        let properties = panes.editor.map(|area| ui::inner(&settings, area));
        let properties_rows = properties.map(|area| area.height as usize).unwrap_or(0);

        let properties_body = properties.map(|area| {
            ui::editor::lines_for(
                &application.state,
                application.schema(),
                &settings,
                &theme,
                application.current_track(),
                application.selected().len(),
                area.width,
                false,
            )
        });
        let properties_lines = properties_body
            .as_ref()
            .map(|body| body.lines.len())
            .unwrap_or(0);

        application.set_viewport(track_rows, file_rows, properties_rows, properties_lines);
        application.set_pane_visibility(panes.files.is_some(), panes.editor.is_some());
        let mut property_lines = vec![None; properties_lines];
        if let Some(body) = properties_body {
            for (line, property) in body.properties {
                property_lines[line] = Some(property);
            }
        }
        application.set_property_lines(property_lines);

        let table = ui::inner(&settings, panes.tracks);
        application.set_editable_columns(
            settings
                .columns_for(table.width)
                .into_iter()
                .filter(|(column, _)| column.is_editable())
                .map(|(column, _)| column)
                .collect(),
        );

        let hints = bar_hints(
            &application,
            &keymap,
            &mut hint_since,
            started_at.elapsed().as_millis(),
        );

        let dragging = pointer.drag_request().map(|(pane, edge)| match edge {
            None => ui::DragFeedback::Held(pane),
            Some(direction) if application.is_available(app::Action::Reorder(direction)) => {
                ui::DragFeedback::Scrolling(pane, direction)
            }
            Some(direction) => ui::DragFeedback::Blocked(pane, direction),
        });

        let view = ui::View {
            messages: application.messages(),
            now_ms: app::Message::now(),
            state: &application.state,
            facts: application.facts(),
            schema: application.schema(),
            layout: &settings,
            theme: &theme,
            focus: application.focus(),
            row_cursor: application.tracks.cursor(),
            file_cursor: application.files.cursor(),
            track_offset: application.tracks.offset(),
            file_offset: application.files.offset(),
            properties_offset: application.properties.scroll(),
            properties_cursor: application.property_cursor(),
            measuring: application.spinning(),
            mode: application.mode(),
            progress: application.progress,
            encoding: application.encoding,
            mux_pace: application.mux_pace,
            cell_takes_text: application.cell_takes_text(),
            dragging,
            elapsed_ms: started_at.elapsed().as_millis(),
            cell: application.cell().map(|cell| cell.column()),
            selected: application.selected(),
            source_file: application.source_file(),
            message: application.message.clone(),
            log: application.log(),
            hints,
        };

        if let Err(error) = terminal.draw(|frame| drawn = ui::render(frame, &view)) {
            break Err(error.to_string());
        }

        if let Some(page) = drawn.help {
            application.set_help_viewport(page.rows, page.max_scroll);
        }

        if application.mode().owns_the_keyboard() {
            pointer.reset();
        }

        match event::poll(std::time::Duration::from_millis(120)) {
            Ok(false) => {
                drain_encoder(&mut client, &mut encoder, &mut application);
                if drain_notifications(&mut client, &mut application) {
                    continue;
                }

                let focused_pane = match application.focus() {
                    app::Focus::Tracks => Some(app::Pane::Tracks),
                    app::Focus::Files => Some(app::Pane::Files),
                    app::Focus::Properties => Some(app::Pane::Properties),
                    app::Focus::Destination => None,
                };
                if !application.mode().owns_the_keyboard()
                    && pointer.is_dragging()
                    && pointer
                        .drag_request()
                        .is_some_and(|(pane, _)| Some(pane) == focused_pane)
                    && let Some(action) = pointer.autoscroll()
                    && application.is_available(action)
                    && let Some(request) = application.act(action)
                {
                    apply(
                        &mut client,
                        &mut encoder,
                        &mut application,
                        request,
                        &mut reordering,
                    );
                }

                if watched_at.elapsed() >= WATCH_EVERY {
                    watched_at = std::time::Instant::now();

                    match client.ask(wire::WholeState {}) {
                        Ok(state) => application.adopt(state),
                        Err(error) => application.message = Some(error.to_string()),
                    }
                }

                continue;
            }
            Err(error) => break Err(error.to_string()),
            Ok(true) => {}
        }

        let event = match event::read() {
            Ok(event) => event,
            Err(error) => break Err(error.to_string()),
        };

        drain_encoder(&mut client, &mut encoder, &mut application);
        drain_notifications(&mut client, &mut application);

        let actions: Vec<Action> = match event {
            Event::Key(key) => {
                if key.kind == crossterm::event::KeyEventKind::Release {
                    continue;
                }

                // Clear any active pointer drag or stale autoscroll/reordering checkpoint on keyboard input.
                if pointer.is_dragging() || pointer.on_the_bar() {
                    pointer.reset();
                    reordering = None;
                }

                if application.mode().owns_the_keyboard() {
                    if let Some(request) = application.key_in_modal(key.code, key.modifiers) {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }
                    continue;
                }

                if application.cell_takes_text()
                    && language_key(
                        &mut client,
                        &mut encoder,
                        &mut application,
                        key,
                        &mut reordering,
                    )
                {
                    continue;
                }

                if let Some(page) = drawn
                    .log
                    .filter(|_| key.modifiers.is_empty() && application.focus() != app::Focus::Properties)
                {
                    use app::Direction;
                    use crossterm::event::KeyCode;

                    let scroll = match key.code {
                        KeyCode::PageUp => Some((Direction::Up, page.older_rows)),
                        KeyCode::PageDown => Some((Direction::Down, page.rows)),
                        KeyCode::End => Some((Direction::Down, usize::MAX)),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        application.scroll_log(direction, page.through, rows);
                        continue;
                    }
                }

                keys::action_for(&keymap, key).into_iter().collect()
            }

            Event::Mouse(mouse) => {
                let area = terminal.get_frame().area();

                if application.mode().owns_the_keyboard() {
                    pointer.reset();
                }

                if application.mode().helping().is_some() {
                    use crossterm::event::{MouseButton, MouseEventKind};
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            application.scroll_help(app::Direction::Down, 3);
                        }
                        MouseEventKind::ScrollUp => {
                            application.scroll_help(app::Direction::Up, 3);
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            let inside = drawn.help.is_some_and(|page| {
                                mouse.column >= page.area.x
                                    && mouse.column < page.area.x + page.area.width
                                    && mouse.row >= page.area.y
                                    && mouse.row < page.area.y + page.area.height
                            });
                            if !inside {
                                application.close_help();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if let Some(question) = application
                    .mode()
                    .confirming()
                    .map(|c| c.question().to_owned())
                {
                    use crossterm::event::{MouseButton, MouseEventKind};
                    if let (MouseEventKind::Down(MouseButton::Left), Some(Some(answer))) = (
                        mouse.kind,
                        ui::confirm::hit(area, &question, mouse.column, mouse.row),
                    ) && let Some(request) = application.answer(answer)
                    {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }

                    continue;
                }

                if let Some(field) = application.mode().opening() {
                    let landed = ui::open::hit(
                        area,
                        field,
                        &application.state,
                        mouse.column,
                        mouse.row,
                    );

                    use crossterm::event::{MouseButton, MouseEventKind};

                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            application.point_in_opening(entry);
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            application.step_opening(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            application.step_opening(false);
                        }
                        _ => {}
                    }

                    continue;
                }

                if let Some(field) = application.mode().saving() {
                    let landed = ui::save::hit(area, field, mouse.column, mouse.row);

                    use crossterm::event::{MouseButton, MouseEventKind};
                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            let action = entry >= field.save_at();
                            application.point_in_saving(entry);
                            if action
                                && let Some(request) = application.key_in_saving(
                                    crossterm::event::KeyCode::Enter,
                                    crossterm::event::KeyModifiers::NONE,
                                )
                            {
                                apply(
                                    &mut client,
                                    &mut encoder,
                                    &mut application,
                                    request,
                                    &mut reordering,
                                );
                            }
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            application.step_saving(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            application.step_saving(false);
                        }
                        _ => {}
                    }

                    continue;
                }

                if application.mode().encoding().is_some() {
                    use crossterm::event::MouseEventKind;
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            application.step_encode(true);
                        }
                        MouseEventKind::ScrollUp => {
                            application.step_encode(false);
                        }
                        _ => {}
                    }
                    continue;
                }

                if matches!(application.mode(), app::Mode::CoverArt(_)) {
                    use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
                    let key = match mouse.kind {
                        MouseEventKind::ScrollDown => Some(KeyCode::Down),
                        MouseEventKind::ScrollUp => Some(KeyCode::Up),
                        _ => None,
                    };
                    if let Some(code) = key
                        && let Some(request) = application.key_in_modal(code, KeyModifiers::NONE)
                    {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }
                    continue;
                }

                if application.mode().owns_the_keyboard() {
                    continue;
                }

                if let Some(page) = drawn
                    .log
                    .filter(|page| page.area.contains((mouse.column, mouse.row).into()))
                {
                    use app::Direction;
                    use crossterm::event::MouseEventKind;

                    let scroll = match mouse.kind {
                        MouseEventKind::ScrollUp => Some((Direction::Up, page.older_rows.min(3))),
                        MouseEventKind::ScrollDown => Some((Direction::Down, page.rows.min(3))),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        application.scroll_log(direction, page.through, rows);
                        continue;
                    }
                }

                let holding = pointer.on_the_bar();
                let dragged = pointer.on_a_bar(mouse.kind, &drawn.bars, mouse.column, mouse.row);

                if holding || !dragged.is_empty() {
                    if matches!(
                        mouse.kind,
                        event::MouseEventKind::Down(event::MouseButton::Left)
                    ) {
                        reordering = None;
                    }
                    for action in dragged {
                        if application.is_available(action) {
                            application.act(action);
                        }
                    }

                    if let Some(request) = application.settle_the_surface() {
                        apply(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            request,
                            &mut reordering,
                        );
                    }

                    continue;
                }

                if let event::MouseEventKind::Down(event::MouseButton::Left) = mouse.kind
                    && let Some(spot) = drawn
                        .hints
                        .iter()
                        .find(|spot| spot.holds(mouse.column, mouse.row))
                {
                    pointer.reset();
                    reordering = None;
                    // Route clicking "enter change"/"enter choose" and "ctrl+u cancel"
                    // on the Language cell through language_key so mouse matches keyboard.
                    if spot.action == Action::Edit && application.cell_takes_text() {
                        language_key(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            crossterm::event::KeyEvent::new(
                                crossterm::event::KeyCode::Enter,
                                crossterm::event::KeyModifiers::NONE,
                            ),
                            &mut reordering,
                        );
                        Vec::new()
                    } else if spot.action == Action::ClearCell && application.typing().is_some() {
                        language_key(
                            &mut client,
                            &mut encoder,
                            &mut application,
                            crossterm::event::KeyEvent::new(
                                crossterm::event::KeyCode::Char('u'),
                                crossterm::event::KeyModifiers::CONTROL,
                            ),
                            &mut reordering,
                        );
                        Vec::new()
                    } else {
                        vec![spot.action]
                    }
                } else {
                    if matches!(
                        mouse.kind,
                        event::MouseEventKind::Down(event::MouseButton::Left)
                    ) {
                        reordering = None;
                    }
                    let offsets = mouse::Offsets {
                        tracks: application.tracks.offset(),
                        files: application.files.offset(),
                        properties: application.properties.scroll(),
                    };
                    let landed = mouse::hit(&settings, area, offsets, mouse.column, mouse.row);
                    let over = landed.and_then(|landed| landed.row.map(|row| (landed.pane, row)));

                    let (cursor, target, movable) = match over {
                        Some((app::Pane::Tracks, row)) => (
                            application
                                .track_drag_position(application.tracks.cursor())
                                .unwrap_or(0),
                            application.track_drag_position(row),
                            application
                                .track_at_row(row)
                                .is_some_and(model::Track::has_a_place_in_the_order),
                        ),
                        Some((app::Pane::Files, row)) => (
                            application
                                .band_position(application.files.cursor())
                                .unwrap_or(0),
                            application.band_position(row),
                            row < application.state.files.len(),
                        ),
                        _ => (0, None, false),
                    };

                    let sticky_tags =
                        app::tags_captions_stuck(&application.rows(), application.tracks.offset());
                    let covered = application.mode().covers_the_panes();

                    let edge = landed.and_then(|landed| match landed.pane {
                        app::Pane::Tracks => mouse::drag_edge(
                            landed.pane,
                            landed.edge,
                            application.tracks.offset(),
                            track_rows,
                            application.rows().len(),
                        ),
                        app::Pane::Files => mouse::drag_edge(
                            landed.pane,
                            landed.edge,
                            application.files.offset(),
                            file_rows,
                            application.state.files.len(),
                        ),
                        app::Pane::Properties => None,
                    });

                    let actions = pointer.actions(
                        mouse.kind,
                        landed,
                        mouse::Under {
                            cursor,
                            target,
                            movable,
                            sticky_tags,
                            covered,
                        },
                    );
                    pointer.dragged_to(
                        if matches!(
                            mouse.kind,
                            crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
                        ) {
                            edge
                        } else {
                            None
                        },
                    );
                    actions
                }
            }

            Event::Resize(..) => {
                application.scroll_log(app::Direction::Down, 0, usize::MAX);
                Vec::new()
            }

            _ => Vec::new(),
        };

        dispatch_actions(
            &mut terminal,
            &mut client,
            &mut encoder,
            scratch,
            &mut application,
            &mut reordering,
            actions,
        );

        if !application.running {
            break Ok(());
        }
    };

    release_unambiguous_keys();
    let raw_err = disable_raw_mode().err().map(|e| e.to_string());
    let screen_err = crossterm::execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    )
    .err()
    .map(|e| e.to_string());
    let cleanup = match (raw_err, screen_err) {
        (None, None) => Ok(()),
        (Some(e), _) | (None, Some(e)) => Err(e),
    };

    if let Some(encoder) = encoder.as_mut() {
        encoder.shutdown();
    }
    client.shutdown();

    outcome.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_key_events_are_preserved_and_release_is_dropped() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

        let key_press =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Press);
        let key_repeat =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Repeat);
        let key_release =
            KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Release);

        assert_ne!(key_press.kind, KeyEventKind::Release);
        assert_ne!(key_repeat.kind, KeyEventKind::Release);
        assert_eq!(key_release.kind, KeyEventKind::Release);

        let keymap = keys::default_keymap();
        assert_eq!(keys::action_for(&keymap, key_press), Some(app::Action::Quit));
        assert_eq!(keys::action_for(&keymap, key_repeat), Some(app::Action::Quit));
    }
}
