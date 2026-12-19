//! Frame layout, rendering, and input-event driver shared between the live
//! terminal loop and stateful TUI tests.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};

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

/// User-visible progress phrase shown for 1 frame right before a blocking RPC.
pub(crate) fn pending_label(request: &Request) -> Option<&'static str> {
    match request {
        Request::Mux { .. } => Some("starting mux\u{2026}"),
        Request::Extract { .. } => Some("starting extract\u{2026}"),
        Request::Encode { .. } => Some("starting encode\u{2026}"),
        Request::ProbeSource { .. } => Some("inspecting audio\u{2026}"),
        Request::LoadAllEncoders => Some("inspecting codecs\u{2026}"),
        Request::AddFiles { .. }
        | Request::AppendFiles { .. }
        | Request::AddAttachments { .. } => Some("opening\u{2026}"),
        Request::OpenConfig { .. } => Some("opening configuration\u{2026}"),
        Request::ApplyCoverArt => Some("applying cover art\u{2026}"),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_app_frame(
    frame: &mut ratatui::Frame,
    application: &mut app::App,
    theme: &theme::Theme,
    base_layout: &Layout,
    keymap: &[keys::Binding],
    dragging: Option<ui::DragFeedback>,
    elapsed_ms: u128,
    now_ms: u128,
    pending: Option<&str>,
) -> (FrameInfo, ui::Drawn) {
    let base = Layout {
        log_height: match application.log() {
            app::Log::Hidden | app::Log::Line => 0,
            app::Log::Viewer { .. } => 12,
        },
        ..base_layout.clone()
    };
    let settings = base.fitted(&application.state);

    let panes = settings.split(frame.area());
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
            theme,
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

    let hints = bar_hints(application, keymap);

    let view = ui::View {
        messages: application.messages(),
        now_ms,
        state: &application.state,
        facts: application.facts(),
        schema: application.schema(),
        layout: &settings,
        theme,
        focus: application.focus(),
        row_cursor: application.tracks.cursor(),
        file_cursor: application.files.cursor(),
        track_offset: application.tracks.offset(),
        file_offset: application.files.offset(),
        properties_offset: application.properties.scroll(),
        properties_cursor: application.property_cursor(),
        measuring: application.spinning(),
        mode: application.mode(),
        muxing: application.muxing(),
        extracting: application.extracting(),
        encoding: application.encode_progress(),
        cell_takes_text: application.cell_takes_text(),
        dragging,
        elapsed_ms,
        cell: application.cell().map(|cell| cell.column()),
        selected: application.selected(),
        source_file: application.source_file(),
        notice: application.notice().cloned(),
        pending,
        interrupt_armed: application.quit_armed(),
        log: application.log(),
        hints,
    };

    let drawn = ui::render(frame, &view);
    (
        FrameInfo {
            layout: settings,
            panes,
            track_rows,
            file_rows,
            properties_rows,
            properties_lines,
        },
        drawn,
    )
}

struct StagingHost<'a, H> {
    inner: &'a mut H,
    theme: &'a theme::Theme,
    base_layout: &'a Layout,
    keymap: &'a [keys::Binding],
    elapsed_ms: u128,
    now_ms: u128,
}

impl<H: Host> Host for StagingHost<'_, H> {
    fn apply(
        &mut self,
        application: &mut app::App,
        request: Request,
        reordering: &mut Option<wire::MoveCheckpoint>,
    ) {
        if let Some(label) = pending_label(&request) {
            self.inner.draw(&mut |frame| {
                let _ = draw_app_frame(
                    frame,
                    application,
                    self.theme,
                    self.base_layout,
                    self.keymap,
                    None,
                    self.elapsed_ms,
                    self.now_ms,
                    Some(label),
                );
            });
        }
        self.inner.apply(application, request, reordering);
    }

    fn languages(&mut self, query: &str) -> Result<Vec<crate::model::Language>, String> {
        self.inner.languages(query)
    }

    fn externalize(&mut self, application: &mut app::App, request: Request) -> Option<Request> {
        self.inner.externalize(application, request)
    }

    fn view(&mut self, application: &mut app::App, request: Request) -> Option<Request> {
        self.inner.view(application, request)
    }

    fn drain(&mut self, application: &mut app::App) -> bool {
        self.inner.drain(application)
    }

    fn draw(&mut self, draw: &mut dyn FnMut(&mut ratatui::Frame)) {
        self.inner.draw(draw);
    }
}

/// Complete interactive TUI session state owned independently of terminal I/O.
pub struct Stage {
    pub app: app::App,
    pub pointer: mouse::Pointer,
    pub drawn: ui::Drawn,
    pub keymap: Vec<keys::Binding>,
    pub base_layout: Layout,
    pub theme: theme::Theme,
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
        if !self.pointer.is_dragging() {
            self.reordering = None;
        }

        let dragging = self.pointer.drag_request().map(|(pane, edge)| match edge {
            None => ui::DragFeedback::Held(pane),
            Some(direction) if self.app.is_available(app::Action::Reorder(direction)) => {
                ui::DragFeedback::Scrolling(pane, direction)
            }
            Some(direction) => ui::DragFeedback::Blocked(pane, direction),
        });

        let mut frame_result = None;
        if let Err(error) = terminal.draw(|frame| {
            let (info, drawn) = draw_app_frame(
                frame,
                &mut self.app,
                &self.theme,
                &self.base_layout,
                &self.keymap,
                dragging,
                self.elapsed_ms,
                self.now_ms,
                None,
            );
            self.drawn = drawn;
            frame_result = Some(info);
        }) {
            return Err(error.to_string());
        }

        if let Some(page) = self.drawn.help {
            self.app.set_help_viewport(page.rows, page.max_scroll);
        }

        if self.app.mode().owns_the_keyboard() {
            self.pointer.reset();
            self.app.set_pointer_dragging(false);
        }

        frame_result.ok_or_else(|| "terminal draw did not produce frame geometry".to_owned())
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
        let mut host = StagingHost {
            inner: host,
            theme: &self.theme,
            base_layout: &self.base_layout,
            keymap: &self.keymap,
            elapsed_ms: self.elapsed_ms,
            now_ms: self.now_ms,
        };
        let host = &mut host;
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

                if self.app.mode().saving().is_some() {
                    if let MouseEventKind::Down(MouseButton::Left) = mouse.kind
                        && let Some(field_index) = self
                            .drawn
                            .path_box
                            .as_ref()
                            .and_then(|box_| box_.hit_field(mouse.column, mouse.row))
                    {
                        self.app.focus_saving_field(field_index);
                        return;
                    }

                    let landed = self
                        .drawn
                        .path_box
                        .as_ref()
                        .and_then(|box_| box_.hit(mouse.column, mouse.row));

                    match (mouse.kind, landed) {
                        (MouseEventKind::Down(MouseButton::Left), Some(Some(entry))) => {
                            if let Some(request) = self.app.click_in_saving(entry) {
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
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(hit) = self
                                .drawn
                                .encode
                                .as_ref()
                                .and_then(|box_| box_.hit(mouse.column, mouse.row))
                            {
                                match hit {
                                    crate::ui::encode::Hit::Row(panel, index) => {
                                        self.app.click_encode(panel, index);
                                    }
                                    crate::ui::encode::Hit::Panel(panel) => {
                                        self.app.focus_encode_panel(panel);
                                    }
                                }
                            }
                        }
                        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                            let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                            if let Some(panel) = self
                                .drawn
                                .encode
                                .as_ref()
                                .and_then(|box_| box_.panel_at(mouse.column, mouse.row))
                            {
                                self.app.wheel_encode(panel, down);
                            } else if self
                                .drawn
                                .encode
                                .as_ref()
                                .is_some_and(|box_| box_.contains(mouse.column, mouse.row))
                            {
                                self.app.step_encode(down);
                            }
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

            Event::Paste(text) => {
                if self.pointer.is_dragging() || self.pointer.on_the_bar() {
                    self.pointer.reset();
                    self.app.set_pointer_dragging(false);
                    self.reordering = None;
                }
                self.app.disarm_quit();

                if self.app.mode().saving().is_some() {
                    self.app.paste_in_saving(&text);
                } else if self.app.mode().opening().is_some() {
                    self.app.paste_in_opening(&text);
                } else if self.app.mode().entering().is_some() {
                    self.app.paste_in_prompt(&text);
                } else if let Some(editor) = self.app.cover_editor() {
                    editor.paste_in_picker(&text);
                } else if !self.app.mode().owns_the_keyboard() && self.app.cell_takes_text() {
                    for ch in crate::app::sanitize_pasted_line(&text).chars() {
                        language_key_with(
                            host,
                            &mut self.app,
                            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                            &mut self.reordering,
                        );
                    }
                }
                return;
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

    #[test]
    fn saving_mouse_clicks_focus_fields_enter_dirs_fill_files_and_handle_paste() {
        use crossterm::event::MouseEvent;

        let root = tempfile::tempdir().expect("tempdir");
        let exports = root.path().join("exports");
        std::fs::create_dir(&exports).expect("exports");
        std::fs::write(root.path().join("previous.mtxcfg"), "{}").expect("previous");

        let state: State = serde_json::from_value(serde_json::json!({
            "files": [{"id": "f0", "fileName": root.path().join("Film.mkv")}],
            "tracks": [{"id": "t0", "type": "audio", "file": "f0", "codec": "AC-3", "copy": true}],
            "global": {"destination": root.path().join("Film (1).mkv")}
        }))
        .expect("state");

        let mut stage = Stage::new(
            app::App::starting_from(state, Some(crate::paths::with_separator(root.path()))),
            theme::Theme::dark(),
        );
        let mut host = NoopHost;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).expect("terminal");

        stage.app.act(app::Action::Save);
        stage.render(&mut terminal).expect("render");

        let click = |stage: &mut Stage, host: &mut NoopHost, x: u16, y: u16| {
            stage.step_event(
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: x,
                    row: y,
                    modifiers: KeyModifiers::NONE,
                }),
                host,
            );
        };

        // 1. Clicking the `directory` field focuses it.
        let dir_rect = stage.drawn.path_box.as_ref().expect("path_box").fields[0].0;
        click(&mut stage, &mut host, dir_rect.x + 2, dir_rect.y);
        assert!(stage.app.saving().unwrap().on_directory());

        // 2. Clicking the `file name` field focuses it.
        let name_rect = stage.drawn.path_box.as_ref().expect("path_box").fields[1].0;
        click(&mut stage, &mut host, name_rect.x + 2, name_rect.y);
        assert!(stage.app.saving().unwrap().on_name());

        // 3. Clicking a file row (`previous.mtxcfg`) fills `file name` and focuses Name without committing.
        let prev_idx = stage
            .app
            .saving()
            .unwrap()
            .matches()
            .iter()
            .position(|e| e.name == "previous.mtxcfg")
            .expect("previous.mtxcfg")
            + 1;
        let prev_rect = stage
            .drawn
            .path_box
            .as_ref()
            .expect("path_box")
            .rows
            .iter()
            .find(|(_, idx)| *idx == prev_idx)
            .expect("previous row rect")
            .0;
        click(&mut stage, &mut host, prev_rect.x + 2, prev_rect.y);
        assert!(stage.app.saving().unwrap().on_name());
        assert_eq!(stage.app.saving().unwrap().name(), "previous.mtxcfg");
        assert!(stage.app.mode().confirming().is_none());

        // 4. Clicking a directory row (`exports/`) enters it immediately while keeping `previous.mtxcfg`.
        stage.render(&mut terminal).expect("render");
        let exp_idx = stage
            .app
            .saving()
            .unwrap()
            .matches()
            .iter()
            .position(|e| e.name == "exports")
            .expect("exports")
            + 1;
        let exp_rect = stage
            .drawn
            .path_box
            .as_ref()
            .expect("path_box")
            .rows
            .iter()
            .find(|(_, idx)| *idx == exp_idx)
            .expect("exports row rect")
            .0;
        click(&mut stage, &mut host, exp_rect.x + 2, exp_rect.y);
        assert_eq!(
            stage.app.saving().unwrap().directory(),
            crate::paths::with_separator(&exports)
        );
        assert_eq!(stage.app.saving().unwrap().name(), "previous.mtxcfg");
        assert!(stage.app.saving().unwrap().on_name());

        // 5. Bracketed paste splits a full path cleanly through `Stage::step_event`.
        stage.step_event(
            Event::Paste(format!("{}/final.mtxcfg\n", root.path().display())),
            &mut host,
        );
        assert_eq!(
            stage.app.saving().unwrap().directory(),
            crate::paths::with_separator(root.path())
        );
        assert_eq!(stage.app.saving().unwrap().name(), "final.mtxcfg");
    }

    #[test]
    fn slow_requests_paint_one_frame_pending_banner_before_blocking_rpc() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        struct CaptureHost {
            terminal: Terminal<TestBackend>,
            captured_rows: Vec<(Request, Vec<String>)>,
        }

        impl Host for CaptureHost {
            fn apply(
                &mut self,
                _application: &mut app::App,
                request: Request,
                _reordering: &mut Option<wire::MoveCheckpoint>,
            ) {
                let buf = self.terminal.backend().buffer();
                let lines = (0..buf.area.height)
                    .map(|y| {
                        (0..buf.area.width)
                            .map(|x| buf[(x, y)].symbol())
                            .collect::<String>()
                    })
                    .collect();
                self.captured_rows.push((request, lines));
            }

            fn languages(&mut self, _query: &str) -> Result<Vec<crate::model::Language>, String> {
                Ok(Vec::new())
            }

            fn draw(&mut self, draw: &mut dyn FnMut(&mut ratatui::Frame)) {
                let _ = self.terminal.draw(|frame| draw(frame));
            }
        }

        let state: State = serde_json::from_value(serde_json::json!({
            "files": [{"id": "f0", "fileName": "/tmp/show.mkv", "container": "Matroska"}],
            "tracks": [{"id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "PCM", "copy": true}],
            "global": {"destination": "/tmp/nonexistent-out-spinner-test.mkv"}
        }))
        .expect("state");

        let mut app = app::App::starting_from(state, None);
        app.learn_encoders(app::Encoders::Ready(vec![app::Encoder::codec(
            "libopus", "Opus", true, false, None,
        )]));
        let mut stage = Stage::new(app, theme::Theme::dark());
        stage.elapsed_ms = 90;
        let mut host = CaptureHost {
            terminal: Terminal::new(TestBackend::new(90, 24)).expect("terminal"),
            captured_rows: Vec::new(),
        };
        stage.render(&mut host.terminal).expect("initial render");
        let baseline = host
            .terminal
            .backend()
            .buffer()
            .content()
            .to_vec();

        // 1. Pressing Space toggles copy (fast RPC): no pre-RPC pending draw occurs.
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
            &mut host,
        );
        assert_eq!(host.captured_rows.len(), 1);
        assert!(matches!(host.captured_rows[0].0, Request::SetCopy { .. }));
        assert_eq!(
            host.terminal.backend().buffer().content(),
            baseline.as_slice(),
            "fast request should not trigger a pre-RPC pending draw"
        );

        // 2. Pressing `m` paints `starting mux…` + spinner without mutating `app.notice`.
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
            &mut host,
        );
        let (req, lines) = host.captured_rows.last().expect("mux request");
        assert!(matches!(req, Request::Mux { .. }));
        let spinner = crate::ui::spinner_frame(90);
        assert!(
            lines.iter().any(|l| l.contains(spinner) && l.contains("starting mux\u{2026}")),
            "expected pre-RPC mux banner in:\n{}",
            lines.join("\n")
        );
        assert!(stage.app.notice().is_none());

        // 3. Pressing `r` paints `inspecting audio…` before probing source.
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
            &mut host,
        );
        let (req, lines) = host.captured_rows.last().expect("probe request");
        assert!(matches!(req, Request::ProbeSource { .. }));
        assert!(
            lines
                .iter()
                .any(|l| l.contains(spinner) && l.contains("inspecting audio\u{2026}")),
            "expected pre-RPC probe banner in:\n{}",
            lines.join("\n")
        );

        // 4. Opening re-encode modal and pressing Enter dismisses the modal AND paints `starting encode…`.
        stage.app.open_encode(app::Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(128_000),
            ..app::Source::default()
        });
        stage.render(&mut host.terminal).expect("render modal");
        stage.step_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut host,
        );
        let (req, lines) = host.captured_rows.last().expect("encode request");
        assert!(matches!(req, Request::Encode { .. }));
        assert!(stage.app.mode().encoding().is_none());
        assert!(
            lines
                .iter()
                .any(|l| l.contains(spinner) && l.contains("starting encode\u{2026}")),
            "expected pre-RPC encode banner in:\n{}",
            lines.join("\n")
        );
        assert!(
            !lines.iter().any(|l| l.contains("codec") && l.contains("bitrate")),
            "re-encode modal should already be dismissed in pre-RPC frame:\n{}",
            lines.join("\n")
        );
    }
}
