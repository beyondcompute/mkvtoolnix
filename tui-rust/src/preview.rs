//! Off-screen frame rendering helpers for CLI diagnostics and snapshot tests.

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use crate::layout::Layout;
use crate::model::State;
use crate::theme::Theme;
use crate::ui::{self, Focus, View};

/// Renders one frame of `state` with the track cursor at `cursor`.
pub fn render_state(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    cursor: usize,
) -> String {
    render_buffer_to_text(&render_scrolled(state, layout, width, height, cursor, 0))
}

/// Renders one frame of `state` and returns it as newline-joined rows with trailing blanks trimmed.
pub fn render_to_text(state: &State, layout: &Layout, width: u16, height: u16) -> String {
    render_buffer_to_text(&render_to_buffer(state, layout, width, height))
}

fn render_buffer_to_text(buffer: &ratatui::buffer::Buffer) -> String {
    let mut rows: Vec<String> = Vec::new();

    for y in 0..buffer.area.height {
        let mut row = String::new();
        let mut x = 0u16;
        while x < buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            row.push_str(symbol);
            let advance = ui::display_width(symbol).max(1) as u16;
            x = x.saturating_add(advance);
        }
        rows.push(row.trim_end().to_owned());
    }

    rows.join("\n")
}

/// Renders one frame to an in-memory ratatui `Buffer` with cell styles intact.
pub fn render_to_buffer(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    render_scrolled(state, layout, width, height, 0, 0)
}

/// Renders one frame with focus on `focus`.
pub fn render_focused(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    focus: Focus,
) -> ratatui::buffer::Buffer {
    render_view(state, layout, width, height, 0, 0, focus, None)
}

/// Renders one frame at `row_cursor` and `track_offset`.
pub fn render_scrolled(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
) -> ratatui::buffer::Buffer {
    render_view(
        state,
        layout,
        width,
        height,
        row_cursor,
        track_offset,
        Focus::Tracks,
        None,
    )
}

/// Renders one frame with the track at `row_cursor` held by a pointer drag.
pub fn render_dragged(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
) -> ratatui::buffer::Buffer {
    render_view(
        state,
        layout,
        width,
        height,
        row_cursor,
        0,
        Focus::Tracks,
        Some(ui::DragFeedback::Held(crate::app::Pane::Tracks)),
    )
}

/// Renders one frame with the file at `file_cursor` held by a pointer drag.
pub fn render_file_dragged(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    file_cursor: usize,
) -> ratatui::buffer::Buffer {
    render_file_drag_feedback(
        state,
        layout,
        width,
        height,
        file_cursor,
        ui::DragFeedback::Held(crate::app::Pane::Files),
    )
}

pub fn render_file_drag_feedback(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    file_cursor: usize,
    dragging: ui::DragFeedback,
) -> ratatui::buffer::Buffer {
    let layout = &layout.fitted(state);
    let mut terminal =
        Terminal::new(TestBackend::new(width, height)).expect("the test backend cannot fail");
    let theme = Theme::dark();

    let facts = crate::app::Facts::of(state);
    let view = View {
        messages: &[],
        log: crate::app::Log::Hidden,
        now_ms: 0,
        state,
        facts: &facts,
        schema: &[],
        layout,
        theme: &theme,
        focus: Focus::Files,
        row_cursor: 0,
        file_cursor,
        track_offset: 0,
        file_offset: 0,
        properties_offset: 0,
        properties_cursor: 0,
        measuring: Vec::new(),
        mode: &crate::app::Mode::Browsing,
        progress: None,
        encoding: crate::app::Encoding::Idle,
        mux_pace: None,
        cell_takes_text: false,
        dragging: Some(dragging),
        elapsed_ms: 0,
        cell: None,
        selected: Vec::new(),
        source_file: None,
        message: None,
        interrupt_armed: false,
        hints: Vec::new(),
    };

    terminal
        .draw(|frame| {
            ui::render(frame, &view);
        })
        .expect("drawing cannot fail");

    terminal.backend().buffer().clone()
}

/// Renders one frame with an active `cell` cursor on `row_cursor`.
pub fn render_view_with_cell(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    focus: Focus,
    cell: Option<crate::layout::Column>,
) -> ratatui::buffer::Buffer {
    render_view_cell(
        state, layout, width, height, row_cursor, 0, focus, None, cell,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_view(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
    focus: Focus,
    dragging: Option<ui::DragFeedback>,
) -> ratatui::buffer::Buffer {
    render_view_cell(
        state,
        layout,
        width,
        height,
        row_cursor,
        track_offset,
        focus,
        dragging,
        None,
    )
}

/// Renders one frame with an active in-place track name prompt.
pub fn render_prompt(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    prompt: &crate::app::Prompt,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        row_cursor,
        0,
        Focus::Tracks,
        None,
        Some(crate::layout::Column::Name),
        Vec::new(),
        &crate::app::Mode::Entering(prompt.clone()),
        None,
    )
    .0
}

/// Renders one frame with the language match list open.
pub fn render_typing(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    typing: &crate::app::Typing,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        row_cursor,
        0,
        Focus::Tracks,
        None,
        Some(crate::layout::Column::Language),
        Vec::new(),
        &crate::app::Mode::Choosing(typing.clone()),
        None,
    )
    .0
}

/// Renders one frame with the Open dialog open.
pub fn render_opening(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    field: &crate::app::Opening,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        0,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Opening(field.clone()),
        None,
    )
    .0
}

/// Renders one frame with the confirmation dialog open.
pub fn render_confirm(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    confirm: &crate::app::Confirm,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        0,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Confirming(confirm.clone()),
        None,
    )
    .0
}

/// Renders one frame with the Save dialog open.
pub fn render_saving(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    field: &crate::app::Saving,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        0,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Saving(field.clone()),
        None,
    )
    .0
}

fn render_view_cell(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
    focus: Focus,
    dragging: Option<ui::DragFeedback>,
    cell: Option<crate::layout::Column>,
) -> ratatui::buffer::Buffer {
    render_view_measuring(
        state,
        layout,
        width,
        height,
        row_cursor,
        track_offset,
        focus,
        dragging,
        cell,
        Vec::new(),
    )
}

/// Renders one frame with background size scans active on `measuring` file IDs.
#[allow(clippy::too_many_arguments)]
pub fn render_view_measuring(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
    focus: Focus,
    dragging: Option<ui::DragFeedback>,
    cell: Option<crate::layout::Column>,
    measuring: Vec<String>,
) -> ratatui::buffer::Buffer {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        row_cursor,
        track_offset,
        focus,
        dragging,
        cell,
        measuring,
        &crate::app::Mode::Browsing,
        None,
    )
    .0
}

/// Renders one frame with active mux or encode progress in the status bar.
#[allow(clippy::too_many_arguments)]
pub fn render_running(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    progress: Option<u8>,
    mux_pace: Option<crate::pace::Pace>,
    encoding: crate::app::Encoding,
) -> ratatui::buffer::Buffer {
    let layout = &layout.fitted(state);
    let mut terminal =
        Terminal::new(TestBackend::new(width, height)).expect("the test backend cannot fail");
    let theme = Theme::dark();

    let facts = crate::app::Facts::of(state);
    let view = View {
        messages: &[],
        log: crate::app::Log::Hidden,
        now_ms: 0,
        state,
        facts: &facts,
        schema: &[],
        layout,
        theme: &theme,
        focus: Focus::Tracks,
        row_cursor: 0,
        file_cursor: 0,
        track_offset: 0,
        file_offset: 0,
        properties_offset: 0,
        properties_cursor: 0,
        measuring: Vec::new(),
        mode: &crate::app::Mode::Browsing,
        progress,
        encoding,
        mux_pace,
        cell_takes_text: false,
        dragging: None,
        elapsed_ms: 0,
        cell: None,
        selected: Vec::new(),
        source_file: None,
        message: None,
        interrupt_armed: false,
        hints: Vec::new(),
    };

    terminal
        .draw(|frame| {
            ui::render(frame, &view);
        })
        .expect("drawing cannot fail");

    terminal.backend().buffer().clone()
}

/// Renders one frame and returns both the buffer and interactive pointer spots/scrollbars.
pub fn render_with_spots(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    said_with_spots(state, layout, width, height, None)
}

/// Renders one frame at `row_cursor` and `track_offset`, returning the buffer and pointer targets.
pub fn render_scrolled_with_spots(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        row_cursor,
        track_offset,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Browsing,
        None,
    )
}

/// Renders one frame in `mode` as text.
pub fn render_mode_to_text(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    mode: &crate::app::Mode,
) -> String {
    let (buffer, _) = render_in_mode(state, layout, width, height, mode);

    render_buffer_to_text(&buffer)
}

/// Renders one frame in `mode`, returning the buffer and pointer targets.
pub fn render_in_mode(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    mode: &crate::app::Mode,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        0,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        mode,
        None,
    )
}

/// Renders one frame in `theme`, with the tracks pane focused and the cursor on `row_cursor`.
pub fn render_in_theme(
    state: &State,
    layout: &Layout,
    theme: &Theme,
    width: u16,
    height: u16,
    row_cursor: usize,
) -> ratatui::buffer::Buffer {
    let (buffer, _) = render_view_full(
        state,
        layout,
        theme,
        width,
        height,
        row_cursor,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Browsing,
        None,
    );

    buffer
}

/// Renders one frame with an optional status `said` message, returning the buffer and pointer targets.
pub fn said_with_spots(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    said: Option<String>,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    render_view_full(
        state,
        layout,
        &Theme::dark(),
        width,
        height,
        0,
        0,
        Focus::Tracks,
        None,
        None,
        Vec::new(),
        &crate::app::Mode::Browsing,
        said,
    )
}

fn render_view_full(
    state: &State,
    layout: &Layout,
    theme: &Theme,
    width: u16,
    height: u16,
    row_cursor: usize,
    track_offset: usize,
    focus: Focus,
    dragging: Option<ui::DragFeedback>,
    cell: Option<crate::layout::Column>,
    measuring: Vec<String>,
    mode: &crate::app::Mode,
    said: Option<String>,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    let layout = &layout.fitted(state);

    let mut terminal =
        Terminal::new(TestBackend::new(width, height)).expect("the test backend cannot fail");

    let cursor_track = crate::app::rows_of(state)
        .get(row_cursor)
        .and_then(|row| row.track())
        .and_then(|at| state.track(at));
    let selected = cursor_track
        .map(|track| vec![track.id.clone()])
        .unwrap_or_default();
    let facts = crate::app::Facts::of(state);
    let view = View {
        messages: &[],
        log: crate::app::Log::Hidden,
        now_ms: 0,
        state,
        facts: &facts,
        schema: &[],
        layout,
        theme,
        focus,
        row_cursor,
        file_cursor: 0,
        track_offset,
        file_offset: 0,
        properties_offset: 0,
        properties_cursor: 0,
        measuring,
        mode,
        progress: None,
        encoding: crate::app::Encoding::Idle,
        mux_pace: None,
        cell_takes_text: mode.choosing().is_some() || cell == Some(crate::layout::Column::Language),
        dragging,
        elapsed_ms: 0,
        cell,
        selected,
        source_file: cursor_track.and_then(|track| track.file.as_deref()),
        message: said,
        interrupt_armed: false,
        hints: crate::keys::hints(&crate::keys::default_keymap())
            .into_iter()
            .filter(|(_, actions)| actions != &[crate::app::Action::CycleLog])
            .map(|(hint, actions)| ui::Hint {
                age_ms: u128::MAX,
                key: hint,
                label: actions[0].label(),
                available: true,
                scope: actions[0].scope(),
                rank: actions[0].rank(),
                action: (actions.len() == 1).then(|| actions[0]),
            })
            .collect(),
    };

    let mut drawn = ui::Drawn::default();
    terminal
        .draw(|frame| drawn = ui::render(frame, &view))
        .expect("drawing cannot fail");

    (terminal.backend().buffer().clone(), drawn)
}

/// Renders the full frame and every track's unclipped properties for `--inspect`.
pub fn inspect(state: &State, layout: &Layout, width: u16, mode: crate::theme::Mode) -> String {
    let theme = Theme::of(mode);
    let fitted = layout.fitted(state);
    let mut frame_layout = layout.clone();
    if state.files.is_empty() {
        frame_layout.files_height = 0;
    }
    let pane = frame_layout.editor_width.saturating_sub(2).max(20);
    let files_rows = if frame_layout.files_height == 0 {
        0
    } else {
        frame_layout
            .files_height
            .saturating_add(frame_layout.gutter)
    };
    let stacked_editor = if width < fitted.editor_width + fitted.minimum_tracks_width() {
        frame_layout
            .editor_height
            .saturating_add(frame_layout.gutter)
    } else {
        0
    };
    let frame_height = files_rows
        .saturating_add(stacked_editor)
        .saturating_add(2)
        .saturating_add(frame_layout.tracks_header.height())
        .saturating_add(crate::app::rows_of(state).len() as u16)
        .saturating_add(2);
    let mut out = vec![render_to_text(state, &frame_layout, width, frame_height)];

    for (index, track) in state.tracks.iter().enumerate() {
        let heading = format!("── {index}: {} ", state.describe_track(track));
        out.push(format!(
            "\n{heading}{}",
            "─".repeat((pane as usize).saturating_sub(ui::display_width(&heading)))
        ));

        for line in
            ui::editor::lines_for(state, &[], layout, &theme, Some(track), 1, pane, false).lines
        {
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            out.push(text.trim_end().to_owned());
        }
    }

    out.join("\n")
}

/// Displayed row occupied by `state.tracks[track]`.
pub fn row_for_track(state: &State, track: usize) -> Option<usize> {
    crate::app::rows_of(state)
        .iter()
        .position(|row| row.track() == Some(crate::model::TrackIndex(track)))
}

/// Built-in fixture state with multiple files, appended tracks, chapters, and tags.
pub fn sample_state() -> State {
    serde_json::from_str(
        r#"{
          "global": {"destination":"/media/archive/Show.S01E01.mkv","title":"Show S01E01","webm":false,"splitting":false},
          "files": [
            {"id":"f0","fileName":"/media/incoming/Show.S01E01.part1.mkv","container":"Matroska","appended":false,"size":2483027968,"properties":{}},
            {"id":"f1","fileName":"/media/incoming/Show.S01E01.part2.mkv","container":"Matroska","appended":true,"size":1936982016,"properties":{}},
            {"id":"f2","fileName":"/media/incoming/commentary.eng.ac3","container":"AC-3","appended":false,"size":184549376,"properties":{}}
          ],
          "tracks": [
            {"id":"t0","type":"video","codec":"AVC/H.264/MPEG-4p10","language":"und","name":"","copy":true,"enabled":true,"default":true,"forced":false,"appended":false,"file":"f0",
             "properties":{"pixel_dimensions":"1920x1080"}},
            {"id":"t1","type":"video","codec":"AVC/H.264/MPEG-4p10","language":"und","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":true,"appendedTo":"t0","file":"f1",
             "properties":{"pixel_dimensions":"1920x1080"}},
            {"id":"t2","type":"audio","codec":"AC-3","language":"en","name":"Surround","copy":true,"enabled":true,"default":true,"forced":false,"appended":false,"file":"f0",
             "properties":{"audio_channels":6,"audio_sampling_frequency":48000,
                           "tag_number_of_bytes":"402653184","tag_bps":"640000","tag_number_of_frames":"84375",
                           "tag_title":"Surround 5.1","tag_encoder_settings":"aften -b 640",
                           "tag__statistics_writing_app":"mkvmerge v98.0"}},
            {"id":"t3","type":"audio","codec":"AC-3","language":"en","name":"Stereo","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,
             "properties":{"audio_channels":2,"audio_sampling_frequency":44100,"tag_number_of_bytes":"100663296"}},
            {"id":"t4","type":"audio","codec":"AC-3","language":"en","name":"Director's commentary","copy":false,"enabled":true,"default":false,"forced":false,"appended":false,"file":"f2",
             "properties":{"audio_channels":2,"audio_sampling_frequency":48000}},
            {"id":"t5","type":"subtitles","codec":"SubRip/SRT","language":"en","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,"properties":{}},
            {"id":"t6","type":"subtitles","codec":"SubRip/SRT","language":"de","name":"Forced","copy":true,"enabled":false,"default":false,"forced":true,"appended":false,"properties":{}},
            {"id":"t7","type":"chapters","codec":"","language":"","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,"file":"f0","entries":12,"properties":{}},
            {"id":"t8","type":"global-tags","codec":"","language":"","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,"file":"f0","entries":3,"properties":{}},
            {"id":"t9","type":"global-tags","codec":"","language":"","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,"file":"f2","entries":1,"properties":{}}
          ]
        }"#,
    )
    .expect("the sample state should be valid")
}
