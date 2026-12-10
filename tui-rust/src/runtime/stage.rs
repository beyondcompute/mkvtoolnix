//! Frame layout, rendering, and input-event driver shared between the live
//! terminal loop and stateful TUI tests.

use std::collections::HashMap;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::command::Request;
use crate::core::client::Client;
use crate::hints::bar_hints;
use crate::layout::{Layout, Panes};
use crate::session::{apply, drain_encoder, drain_notifications, languages};
use crate::{app, keys, model, mouse, theme, ui, wire};

use super::dispatch::{Host, dispatch_actions_with, language_key_with};

/// Viewport geometry computed during a single [`Stage::render`] pass.
#[derive(Debug, Clone)]
pub struct FrameInfo {
    pub layout: Layout,
    pub panes: Panes,
    pub track_rows: usize,
    pub file_rows: usize,
    pub properties_rows: usize,
    pub properties_lines: usize,
}

/// Complete interactive TUI session state owned independently of terminal I/O.
pub struct Stage {
    pub app: app::App,
    pub pointer: mouse::Pointer,
    pub drawn: ui::Drawn,
    pub keymap: Vec<keys::Binding>,
    pub base_layout: Layout,
    pub theme: theme::Theme,
    pub hint_since: HashMap<&'static str, u128>,
    pub reordering: Option<wire::MoveCheckpoint>,
    pub elapsed_ms: u128,
    pub now_ms: u128,
}

impl Stage {
    pub fn new(app: app::App, theme: theme::Theme) -> Self {
        Self {
            app,
            pointer: mouse::Pointer::default(),
            drawn: ui::Drawn::default(),
            keymap: keys::default_keymap(),
            base_layout: Layout::default(),
            theme,
            hint_since: HashMap::new(),
            reordering: None,
            elapsed_ms: 0,
            now_ms: 1_000,
        }
    }

    /// Synchronizes viewports, renders a frame into `terminal`, and refreshes `self.drawn`.
    pub fn render<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
    ) -> Result<FrameInfo, String> {
        let base = Layout {
            log_height: match self.app.log() {
                app::Log::Hidden | app::Log::Line => 0,
                app::Log::Viewer { .. } => 12,
            },
            ..self.base_layout.clone()
        };
        let settings = base.fitted(&self.app.state);

        if !self.pointer.is_dragging() {
            self.reordering = None;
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
                &self.app.state,
                self.app.schema(),
                &settings,
                &self.theme,
                self.app.current_track(),
                self.app.selected().len(),
                area.width,
                false,
            )
        });
        let properties_lines = properties_body
            .as_ref()
            .map(|body| body.lines.len())
            .unwrap_or(0);

        self.app
            .set_viewport(track_rows, file_rows, properties_rows, properties_lines);
        self.app
            .set_pane_visibility(panes.files.is_some(), panes.editor.is_some());
        let mut property_lines = vec![None; properties_lines];
        if let Some(body) = properties_body {
            for (line, property) in body.properties {
                property_lines[line] = Some(property);
            }
        }
        self.app.set_property_lines(property_lines);

        let table = ui::inner(&settings, panes.tracks);
        self.app.set_editable_columns(
            settings
                .columns_for(table.width)
                .into_iter()
                .filter(|(column, _)| column.is_editable())
                .map(|(column, _)| column)
                .collect(),
        );

        let hints = bar_hints(
            &self.app,
            &self.keymap,
            &mut self.hint_since,
            self.elapsed_ms,
        );

        let dragging = self.pointer.drag_request().map(|(pane, edge)| match edge {
            None => ui::DragFeedback::Held(pane),
            Some(direction) if self.app.is_available(app::Action::Reorder(direction)) => {
                ui::DragFeedback::Scrolling(pane, direction)
            }
            Some(direction) => ui::DragFeedback::Blocked(pane, direction),
        });

        let view = ui::View {
            messages: self.app.messages(),
            now_ms: self.now_ms,
            state: &self.app.state,
            facts: self.app.facts(),
            schema: self.app.schema(),
            layout: &settings,
            theme: &self.theme,
            focus: self.app.focus(),
            row_cursor: self.app.tracks.cursor(),
            file_cursor: self.app.files.cursor(),
            track_offset: self.app.tracks.offset(),
            file_offset: self.app.files.offset(),
            properties_offset: self.app.properties.scroll(),
            properties_cursor: self.app.property_cursor(),
            measuring: self.app.spinning(),
            mode: self.app.mode(),
            muxing: self.app.muxing(),
            extracting: self.app.extracting(),
            encoding: self.app.encode_progress(),
            cell_takes_text: self.app.cell_takes_text(),
            dragging,
            elapsed_ms: self.elapsed_ms,
            cell: self.app.cell().map(|cell| cell.column()),
            selected: self.app.selected(),
            source_file: self.app.source_file(),
            notice: self.app.notice().cloned(),
            interrupt_armed: self.app.quit_armed(),
            log: self.app.log(),
            hints,
        };

        if let Err(error) = terminal.draw(|frame| self.drawn = ui::render(frame, &view)) {
            return Err(error.to_string());
        }

        if let Some(page) = self.drawn.help {
            self.app.set_help_viewport(page.rows, page.max_scroll);
        }

        if self.app.mode().owns_the_keyboard() {
            self.pointer.reset();
            self.app.set_pointer_dragging(false);
        }

        Ok(FrameInfo {
            layout: settings,
            panes,
            track_rows,
            file_rows,
            properties_rows,
            properties_lines,
        })
    }

    /// Drains async host notifications and drives drag-edge autoscroll when idle.
    /// Returns `true` if draining refreshed state (caller should immediately redraw).
    pub fn step_tick<H: Host>(&mut self, host: &mut H) -> bool {
        self.app.set_pointer_dragging(self.pointer.is_dragging());
        if host.drain(&mut self.app) {
            return true;
        }

        let focused_pane = match self.app.focus() {
            app::Focus::Tracks => Some(app::Pane::Tracks),
            app::Focus::Files => Some(app::Pane::Files),
            app::Focus::Properties => Some(app::Pane::Properties),
            app::Focus::Destination => None,
        };
        if !self.app.mode().owns_the_keyboard()
            && self.pointer.is_dragging()
            && self
                .pointer
                .drag_request()
                .is_some_and(|(pane, _)| Some(pane) == focused_pane)
            && let Some(action) = self.pointer.autoscroll()
            && self.app.is_available(action)
            && let Some(request) = self.app.act(action)
        {
            host.apply(&mut self.app, request, &mut self.reordering);
        }

        false
    }

    /// Routes one input event through production modal/hint/pane handlers and dispatches actions.
    pub fn step_event<H: Host>(&mut self, event: Event, host: &mut H) {
        self.app.set_pointer_dragging(self.pointer.is_dragging());
        let _ = host.drain(&mut self.app);

        let actions: Vec<app::Action> = match event {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Release {
                    return;
                }

                // Clear any active pointer drag or stale autoscroll/reordering checkpoint on keyboard input.
                if self.pointer.is_dragging() || self.pointer.on_the_bar() {
                    self.pointer.reset();
                    self.app.set_pointer_dragging(false);
                    self.reordering = None;
                }

                // Enable raw mode suppresses ISIG, so handle Ctrl+C explicitly:
                // quit immediately when idle (even from inside a modal), or require
                // a second Ctrl+C confirmation (ignoring key repeat) while active.
                if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
                    if key.kind == KeyEventKind::Repeat && self.app.quit_armed() {
                        return;
                    }
                    self.app.request_quit(true);
                    return;
                }

                if self.app.mode().owns_the_keyboard() {
                    self.app.disarm_quit();
                    if let Some(request) = self.app.key_in_modal(key.code, key.modifiers) {
                        host.apply(&mut self.app, request, &mut self.reordering);
                    }
                    return;
                }

                if self.app.cell_takes_text()
                    && language_key_with(host, &mut self.app, key, &mut self.reordering)
                {
                    self.app.disarm_quit();
                    return;
                }

                if let Some(page) = self
                    .drawn
                    .log
                    .filter(|_| key.modifiers.is_empty() && self.app.focus() != app::Focus::Properties)
                {
                    let scroll = match key.code {
                        KeyCode::PageUp => Some((app::Direction::Up, page.older_rows)),
                        KeyCode::PageDown => Some((app::Direction::Down, page.rows)),
                        KeyCode::End => Some((app::Direction::Down, usize::MAX)),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        self.app.disarm_quit();
                        self.app.scroll_log(direction, page.through, rows);
                        return;
                    }
                }

                match keys::action_for(&self.keymap, key) {
                    Some(app::Action::Quit)
                        if key.kind == KeyEventKind::Repeat && self.app.quit_armed() =>
                    {
                        Vec::new()
                    }
                    Some(app::Action::Quit) => vec![app::Action::Quit],
                    Some(action) => {
                        self.app.disarm_quit();
                        vec![action]
                    }
                    None => {
                        self.app.disarm_quit();
                        Vec::new()
                    }
                }
            }

            Event::Mouse(mouse) => {
                if matches!(mouse.kind, MouseEventKind::Down(_)) {
                    self.app.disarm_quit();
                }
                if self.app.mode().owns_the_keyboard() {
                    self.pointer.reset();
                    self.app.set_pointer_dragging(false);
                }

                if self.app.mode().helping().is_some() {
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            self.app.scroll_help(app::Direction::Down, 3);
                        }
                        MouseEventKind::ScrollUp => {
                            self.app.scroll_help(app::Direction::Up, 3);
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            let inside = self.drawn.help.is_some_and(|page| {
                                mouse.column >= page.area.x
                                    && mouse.column < page.area.x + page.area.width
                                    && mouse.row >= page.area.y
                                    && mouse.row < page.area.y + page.area.height
                            });
                            if !inside {
                                self.app.close_help();
                            }
                        }
                        _ => {}
                    }
                    return;
                }

                if self.app.mode().confirming().is_some() {
                    if let (MouseEventKind::Down(MouseButton::Left), Some(Some(answer))) = (
                        mouse.kind,
                        self.drawn
                            .confirm
                            .as_ref()
                            .and_then(|box_| box_.hit(mouse.column, mouse.row)),
                    ) && let Some(request) = self.app.answer(answer)
                    {
                        host.apply(&mut self.app, request, &mut self.reordering);
                    }

                    return;
                }

                if self.app.mode().opening().is_some() {
                    let landed = self
                        .drawn
                        .path_box
                        .as_ref()
                        .and_then(|box_| box_.hit(mouse.column, mouse.row));

                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            self.app.point_in_opening(entry);
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            self.app.step_opening(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            self.app.step_opening(false);
                        }
                        _ => {}
                    }

                    return;
                }

                if let Some(field) = self.app.mode().saving() {
                    let landed = self
                        .drawn
                        .path_box
                        .as_ref()
                        .and_then(|box_| box_.hit(mouse.column, mouse.row));

                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            let action = entry >= field.save_at();
                            self.app.point_in_saving(entry);
                            if action
                                && let Some(request) = self
                                    .app
                                    .key_in_saving(KeyCode::Enter, KeyModifiers::NONE)
                            {
                                host.apply(&mut self.app, request, &mut self.reordering);
                            }
                        }
                        (MouseEventKind::ScrollDown, Some(_)) => {
                            self.app.step_saving(true);
                        }
                        (MouseEventKind::ScrollUp, Some(_)) => {
                            self.app.step_saving(false);
                        }
                        _ => {}
                    }

                    return;
                }

                if self.app.mode().encoding().is_some() {
                    match mouse.kind {
                        MouseEventKind::ScrollDown => {
                            self.app.step_encode(true);
                        }
                        MouseEventKind::ScrollUp => {
                            self.app.step_encode(false);
                        }
                        _ => {}
                    }
                    return;
                }

                if matches!(self.app.mode(), app::Mode::CoverArt(_)) {
                    if self
                        .app
                        .cover_editor()
                        .is_some_and(|editor| editor.picker.is_some())
                    {
                        let landed = self
                            .drawn
                            .path_box
                            .as_ref()
                            .and_then(|box_| box_.hit(mouse.column, mouse.row));
                        if let Some(editor) = self.app.cover_editor() {
                            match (mouse.kind, landed) {
                                (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                                    editor.point_in_picker(entry);
                                }
                                (MouseEventKind::ScrollDown, Some(_)) => {
                                    editor.step_picker(true);
                                }
                                (MouseEventKind::ScrollUp, Some(_)) => {
                                    editor.step_picker(false);
                                }
                                _ => {}
                            }
                        }
                    } else if self
                        .drawn
                        .cover_art
                        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
                    {
                        let key = match mouse.kind {
                            MouseEventKind::ScrollDown => Some(KeyCode::Down),
                            MouseEventKind::ScrollUp => Some(KeyCode::Up),
                            _ => None,
                        };
                        if let Some(code) = key
                            && let Some(request) = self.app.key_in_modal(code, KeyModifiers::NONE)
                        {
                            host.apply(&mut self.app, request, &mut self.reordering);
                        }
                    }
                    return;
                }

                if matches!(self.app.mode(), app::Mode::Entering(_)) {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                        && let Some(request) = self.app.commit_prompt()
                    {
                        host.apply(&mut self.app, request, &mut self.reordering);
                    }
                    return;
                }

                if self.app.mode().owns_the_keyboard() {
                    return;
                }

                if let Some(popup) = self
                    .drawn
                    .language_popup
                    .as_ref()
                    .filter(|popup| popup.area.contains((mouse.column, mouse.row).into()))
                {
                    match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(index) = popup.hit(mouse.column, mouse.row)
                                && let Some(request) = self.app.select_match(index)
                            {
                                host.apply(&mut self.app, request, &mut self.reordering);
                            }
                            return;
                        }
                        MouseEventKind::ScrollDown => {
                            self.app.step_match(true);
                            return;
                        }
                        MouseEventKind::ScrollUp => {
                            self.app.step_match(false);
                            return;
                        }
                        _ => {}
                    }
                }

                if let Some(page) = self
                    .drawn
                    .log
                    .filter(|page| page.area.contains((mouse.column, mouse.row).into()))
                {
                    let scroll = match mouse.kind {
                        MouseEventKind::ScrollUp => {
                            Some((app::Direction::Up, page.older_rows.min(3)))
                        }
                        MouseEventKind::ScrollDown => Some((app::Direction::Down, page.rows.min(3))),
                        _ => None,
                    };
                    if let Some((direction, rows)) = scroll {
                        self.app.scroll_log(direction, page.through, rows);
                        return;
                    }
                }

                let holding = self.pointer.on_the_bar();
                let dragged =
                    self.pointer
                        .on_a_bar(mouse.kind, &self.drawn.bars, mouse.column, mouse.row);

                if holding || !dragged.is_empty() {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        self.reordering = None;
                    }
                    for action in dragged {
                        if self.app.is_available(action) {
                            self.app.act(action);
                        }
                    }

                    if let Some(request) = self.app.settle_the_surface() {
                        host.apply(&mut self.app, request, &mut self.reordering);
                    }

                    return;
                }

                if let MouseEventKind::Down(MouseButton::Left) = mouse.kind
                    && let Some(spot) = self
                        .drawn
                        .hints
                        .iter()
                        .find(|spot| spot.holds(mouse.column, mouse.row))
                {
                    self.pointer.reset();
                    self.reordering = None;
                    // Route clicking "enter change"/"enter choose" and "ctrl+u cancel"
                    // on the Language cell through language_key so mouse matches keyboard.
                    if spot.action == app::Action::Edit && self.app.cell_takes_text() {
                        language_key_with(
                            host,
                            &mut self.app,
                            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                            &mut self.reordering,
                        );
                        Vec::new()
                    } else if spot.action == app::Action::ClearCell && self.app.typing().is_some() {
                        language_key_with(
                            host,
                            &mut self.app,
                            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
                            &mut self.reordering,
                        );
                        Vec::new()
                    } else {
                        vec![spot.action]
                    }
                } else {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        self.reordering = None;
                    }
                    let landed = mouse::hit_drawn(&self.drawn.panes, mouse.column, mouse.row);
                    let over = landed.and_then(|landed| landed.row.map(|row| (landed.pane, row)));

                    let (cursor, target, movable) = match over {
                        Some((app::Pane::Tracks, row)) => (
                            self.app
                                .track_drag_position(self.app.tracks.cursor())
                                .unwrap_or(0),
                            self.app.track_drag_position(row),
                            self.app
                                .track_at_row(row)
                                .is_some_and(model::Track::has_a_place_in_the_order),
                        ),
                        Some((app::Pane::Files, row)) => (
                            self.app
                                .band_position(self.app.files.cursor())
                                .unwrap_or(0),
                            self.app.band_position(row),
                            row < self.app.state.files.len(),
                        ),
                        _ => (0, None, false),
                    };

                    let sticky_tags = self
                        .drawn
                        .panes
                        .tracks
                        .as_ref()
                        .is_some_and(|tracks| tracks.sticky_tags);
                    let covered = self.app.mode().covers_the_panes();

                    let edge = landed.and_then(|landed| match landed.pane {
                        app::Pane::Tracks => self.drawn.panes.tracks.as_ref().and_then(|tracks| {
                            mouse::drag_edge(
                                landed.pane,
                                landed.edge,
                                tracks.pane.offset,
                                tracks.pane.visible_rows(),
                                tracks.pane.total,
                            )
                        }),
                        app::Pane::Files => self.drawn.panes.files.and_then(|files| {
                            mouse::drag_edge(
                                landed.pane,
                                landed.edge,
                                files.offset,
                                files.visible_rows(),
                                files.total,
                            )
                        }),
                        app::Pane::Properties => None,
                    });

                    let actions = self.pointer.actions(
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
                    self.pointer.dragged_to(
                        if matches!(mouse.kind, MouseEventKind::Drag(MouseButton::Left)) {
                            edge
                        } else {
                            None
                        },
                    );
                    self.app.set_pointer_dragging(self.pointer.is_dragging());
                    actions
                }
            }

            Event::Resize(..) => {
                self.app.scroll_log(app::Direction::Down, 0, usize::MAX);
                Vec::new()
            }

            _ => Vec::new(),
        };

        dispatch_actions_with(host, &mut self.app, &mut self.reordering, actions);
    }
}

/// [`Host`] backed directly by `mkvtoolnix-core` (and optional `mtx-encode`) without
/// spawning `$EDITOR` or desktop viewers, for integration tests driving [`Stage`].
pub struct CoreHost<'a> {
    pub client: &'a mut Client,
    pub encoder: &'a mut Option<Client>,
}

impl Host for CoreHost<'_> {
    fn apply(
        &mut self,
        application: &mut app::App,
        request: Request,
        reordering: &mut Option<wire::MoveCheckpoint>,
    ) {
        apply(self.client, self.encoder, application, request, reordering);
    }

    fn languages(&mut self, query: &str) -> Result<Vec<crate::model::Language>, String> {
        languages(self.client, query)
    }

    fn drain(&mut self, application: &mut app::App) -> bool {
        drain_encoder(self.client, self.encoder, application);
        drain_notifications(self.client, application)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::State;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    struct NoopHost;
    impl Host for NoopHost {
        fn apply(&mut self, _: &mut app::App, _: Request, _: &mut Option<wire::MoveCheckpoint>) {}
        fn languages(&mut self, _: &str) -> Result<Vec<crate::model::Language>, String> {
            Ok(Vec::new())
        }
        fn externalize(&mut self, _: &mut app::App, _: Request) -> Option<Request> {
            None
        }
        fn view(&mut self, _: &mut app::App, _: Request) -> Option<Request> {
            None
        }
        fn drain(&mut self, _: &mut app::App) -> bool {
            false
        }
    }

    #[test]
    fn ctrl_c_quits_immediately_when_idle_even_in_modal() {
        let mut stage = Stage::new(app::App::new(State::default()), theme::Theme::dark());
        let mut host = NoopHost;
        stage.app.act(app::Action::Help);
        assert!(stage.app.mode().helping().is_some());

        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut host,
        );
        assert!(!stage.app.running);
    }

    #[test]
    fn ctrl_c_requires_double_press_while_mux_or_encode_is_running() {
        let mut stage = Stage::new(app::App::new(State::default()), theme::Theme::dark());
        let mut host = NoopHost;
        stage.app.state.muxing = true;

        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut host,
        );
        assert!(stage.app.running);
        assert!(
            stage
                .app
                .message()
                .is_some_and(|m| m.contains("Ctrl+C again"))
        );

        // Another key disarms the pending confirmation.
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            &mut host,
        );
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut host,
        );
        assert!(stage.app.running);

        // Second consecutive Ctrl+C exits cleanly.
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut host,
        );
        assert!(!stage.app.running);
    }

    #[test]
    fn quit_arming_ignores_key_repeat_for_ctrl_c_and_q() {
        use crossterm::event::KeyEventKind;

        let mut stage = Stage::new(app::App::new(State::default()), theme::Theme::dark());
        let mut host = NoopHost;

        // When idle (where pressed `q` would exit), a released `q` must keep the app running.
        stage.step_event(
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            )),
            &mut host,
        );
        assert!(stage.app.running);

        stage.app.state.muxing = true;

        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut host,
        );
        assert!(stage.app.running && stage.app.quit_armed());

        // Held repeat Ctrl+C must not confirm quit.
        stage.step_event(
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
                KeyEventKind::Repeat,
            )),
            &mut host,
        );
        assert!(stage.app.running && stage.app.quit_armed());

        // Same for `q` repeat and release when armed.
        stage.app.disarm_quit();
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            &mut host,
        );
        assert!(stage.app.running && stage.app.quit_armed());
        stage.step_event(
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
            )),
            &mut host,
        );
        assert!(stage.app.running && stage.app.quit_armed());
        stage.step_event(
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            )),
            &mut host,
        );
        assert!(stage.app.running && stage.app.quit_armed());
    }
}
