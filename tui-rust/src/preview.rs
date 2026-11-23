//! Renders a frame to text, without a terminal.
//!
//! This exists because iterating on a terminal layout is otherwise slow and
//! private: you run the program, look at it, change a number, run it again, and
//! nobody else can see what you saw. Rendering to a string makes a design
//! reviewable -- in a commit, in a conversation, in a test.
//!
//! It is the same `ui::render` the real application calls, drawn into ratatui's
//! in-memory backend, so what this prints is what the application shows. That is
//! only true because rendering is a pure function of state and layout; if a pane
//! ever reached for the real terminal, this would quietly start lying.

use ratatui::backend::TestBackend;
use ratatui::Terminal;

use crate::layout::Layout;
use crate::model::State;
use crate::theme::Theme;
use crate::ui::{self, Focus, View};

/// Renders with an explicit layout, for comparing designs side by side.
pub fn render_with(layout: &Layout, width: u16, height: u16) -> String {
    render_to_text(&sample_state(), layout, width, height)
}

/// Draws one frame of real state, with the cursor wherever the caller wants it.
///
/// The cursor position is what decides the whole right-hand pane, so a preview
/// fixed at the first track can only ever show one track's details -- and the
/// rows worth looking at (a tags row, a track with statistics) are rarely first.
pub fn render_state(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    cursor: usize,
) -> String {
    let buffer = render_scrolled(state, layout, width, height, cursor, 0);
    let mut rows: Vec<String> = Vec::new();

    for y in 0..buffer.area.height {
        let mut row = String::new();
        for x in 0..buffer.area.width {
            row.push_str(buffer[(x, y)].symbol());
        }
        rows.push(row.trim_end().to_owned());
    }

    rows.join("\n")
}

/// Draws one frame and returns it as lines of text, trailing blanks trimmed.
pub fn render_to_text(state: &State, layout: &Layout, width: u16, height: u16) -> String {
    render_buffer_to_text(&render_to_buffer(state, layout, width, height))
}

/// A drawn frame as lines of text, trailing blanks trimmed.
fn render_buffer_to_text(buffer: &ratatui::buffer::Buffer) -> String {
    let mut rows: Vec<String> = Vec::new();

    for y in 0..buffer.area.height {
        let mut row = String::new();
        for x in 0..buffer.area.width {
            row.push_str(buffer[(x, y)].symbol());
        }
        rows.push(row.trim_end().to_owned());
    }

    rows.join("\n")
}

/// The same frame with its styling intact.
///
/// `render_to_text` throws colour away, so a golden frame cannot catch a colour
/// regression -- and one has now slipped through twice, most recently when the
/// type glyph moved into the type column and the read-only grey swallowed it.
/// Anything that cares about colour goes through here instead.
pub fn render_to_buffer(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    render_scrolled(state, layout, width, height, 0, 0)
}

/// The same, with the focus somewhere of the caller's choosing. For testing what
/// a pane looks like when you are not in it.
pub fn render_focused(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    focus: Focus,
) -> ratatui::buffer::Buffer {
    render_view(state, layout, width, height, 0, 0, focus, None)
}

/// The same, from a given cursor and scroll position.
///
/// Exists so that what a partly-scrolled pane looks like is testable at all: the
/// offset is the caller's to supply, so a preview that always passed zero could
/// only ever show the top of a list.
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

/// The same, with the track under the cursor held by the pointer. The mark a
/// drag leaves is on that row and nowhere else, which is the thing worth
/// checking and the thing a golden frame never shows -- goldens are rendered
/// with nothing held.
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

/// The same, with the file under the cursor held by the pointer.
///
/// Its own entry point because the files pane's drag has its own mark, and a
/// dragged row keeps the cursor -- so the state is "the cursor row, while a button
/// is down", which no other preview can produce.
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

fn render_file_drag_feedback(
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
        hints: Vec::new(),
    };

    terminal
        .draw(|frame| {
            ui::render(frame, &view);
        })
        .expect("drawing cannot fail");

    terminal.backend().buffer().clone()
}

/// The same, with a cell selected. For testing the mark the cursor leaves
/// inside its row.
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

fn render_view(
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

#[allow(clippy::too_many_arguments)]
/// The same frame with a name being typed in its cell.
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

/// The same frame with a language field open, for judging where its list lands.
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

/// The same frame with the open field over it, for judging a box that has no
/// golden of its own.
///
/// It has none because it reads the filesystem: what it lists depends on where it
/// is pointed. That is also why it went unlooked at long enough to grow a blank
/// row at the bottom -- a state with no picture is a state nobody sees until they
/// are using it.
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

/// The same, with a scan running on the named files.
#[allow(clippy::too_many_arguments)]
fn render_view_measuring(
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

#[allow(clippy::too_many_arguments)]
/// A frame with something running in it, for the row that only exists then.
///
/// The progress bars and their estimates are drawn from `progress`, `mux_pace` and
/// `encoding`, none of which any other preview sets -- so the status bar's busiest
/// state had no picture at all, and a colour there cannot be caught by a golden:
/// `render_to_text` throws styling away, which is how two colour regressions
/// slipped through before.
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
        hints: Vec::new(),
    };

    terminal
        .draw(|frame| {
            ui::render(frame, &view);
        })
        .expect("drawing cannot fail");

    terminal.backend().buffer().clone()
}

/// The frame, and what could be pressed on it.
///
/// The positions come from the renderer rather than from a second reading of the
/// picture: where a hint lands depends on what the bar wrapped and what it
/// dropped for want of room, and those decisions exist only while it draws.
#[allow(clippy::too_many_arguments)]
pub fn render_with_spots(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
) -> (ratatui::buffer::Buffer, ui::Drawn) {
    said_with_spots(state, layout, width, height, None)
}

/// The same, scrolled, so a test can look at what a drag produced.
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

/// A frame with a box open, as text -- for the goldens.
///
/// The boxes had no recorded picture, and that is why the re-encode one could
/// clip its own footer for a whole release without anybody seeing it: every other
/// surface is in `tests/frames` and shows up as a diff.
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

/// The same, in a mode of the caller's choosing -- for the boxes.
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

/// The same, with something on the message row -- which pushes the hints down a
/// line, and so is the case where a spot that did not move with them lands on the
/// message instead of on its key.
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
    // Fitted here because this is where every preview and every test reaches
    // the renderer. The live loop fits separately, since the mouse needs the
    // same widths the renderer used and gets them from the same binding.
    let layout = &layout.fitted(state);

    let mut terminal =
        Terminal::new(TestBackend::new(width, height)).expect("the test backend cannot fail");

    let theme = Theme::dark();
    // The row the cursor is on, which two fields are about: which tracks an edit
    // would reach, and which file that row came from. Read once, so a preview
    // cannot show a mark on one file and describe another.
    let cursor_track = crate::app::rows_of(state, layout.tags)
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
        theme: &theme,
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
        // Derived from the keymap rather than written out. A hardcoded list had
        // already drifted -- it still advertised alt+arrow for reordering after
        // the primary binding became J/K -- and a preview that shows keys the
        // application does not have is worse than no preview.
        //
        // Every one marked available, which is deliberate: contextual hints are
        // hidden when they would do nothing, so a golden frame that computed
        // availability would show a different-width bar for every cursor
        // position. This shows the widest bar that can occur, which is what a
        // layout golden is for.
        hints: crate::keys::hints(&crate::keys::default_keymap())
            .into_iter()
            .filter(|(_, actions)| actions != &[crate::app::Action::CycleLog])
            .map(|(hint, actions)| ui::Hint {
                // Settled, not arriving: a golden frame that caught a band
                // mid-fade would differ by when it was taken.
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

/// Every track's details at once, unclipped.
///
/// `--once` shows one frame, so it shows one track's pane and only as much of it
/// as fits. Judging what the pane should contain needs all of them and all of
/// each -- which is a different question from what a frame looks like, and gets
/// a different tool rather than a taller frame.
pub fn inspect(state: &State, layout: &Layout, width: u16, mode: crate::theme::Mode) -> String {
    let theme = Theme::of(mode);
    let pane = layout.editor_width.saturating_sub(2).max(20);
    let mut out = vec![render_to_text(
        state,
        layout,
        width,
        6 + crate::app::rows_of(state, layout.tags).len() as u16,
    )];

    for (index, track) in state.tracks.iter().enumerate() {
        let heading = format!("── {index}: {} ", state.describe_track(track));
        out.push(format!(
            "\n{heading}{}",
            "─".repeat((pane as usize).saturating_sub(heading.chars().count()))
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

/// The same real state under every tags treatment, one after another.
///
/// The workbench for choosing a design rather than arguing about one. It exists
/// because the treatments only misbehave at scale: a real file has 25 tags rows
/// in a list of 53, and the three-row sample cannot show what that feels like.
///
/// Renders through the ordinary path with a different `Layout` each time, so
/// what it prints is what the application would show -- and so that trying a
/// design costs a knob rather than a branch in the renderer.
pub fn gallery(state: &State, width: u16, height: u16, track: usize) -> String {
    use crate::layout::TagsTreatment;

    let census = state.census();
    let mut out = vec![format!(
        "{} tracks, {} chapters, {} attachments and {} tags rows, at {width}x{height}. Cursor on track {track}.",
        census.streams, census.chapters, census.attachments, census.tags,
    )];

    for (treatment, what) in [
        (
            TagsTreatment::Rows,
            "rows — as mkvmerge reports them, peers of the tracks",
        ),
        (
            TagsTreatment::Sub,
            "sub — a count on the track, and the tags as a sub-row beneath it",
        ),
        (
            TagsTreatment::Stacked,
            "stacked — a second table under the list, all the tags together",
        ),
    ] {
        let layout = Layout {
            tags: treatment,
            ..Layout::default()
        };
        // Compare the same object, not the same row number. Each treatment
        // deliberately places that object on a different row.
        let cursor = row_for_track(state, track, &layout).unwrap_or(0);
        out.push(format!("\n════ {treatment:?}: {what} ════\n"));
        // Scrolled to keep the cursor in view, the way the application would.
        // Rendering every variant from row zero would show the top of the list
        // four times and never the part being judged.
        let rows = height.saturating_sub(9) as usize;
        let offset = cursor.saturating_sub(rows / 2);
        let buffer = render_scrolled(state, &layout, width, height, cursor, offset);
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect();
        out.push(text.join("\n"));
    }

    out.join("\n")
}

/// The displayed row occupied by one entry of `state.tracks` in a particular
/// arrangement. Diagnostics accept a track number because that is stable and
/// meaningful to their caller; renderers accept a row because that is what
/// they draw.
pub fn row_for_track(state: &State, track: usize, layout: &Layout) -> Option<usize> {
    crate::app::rows_of(state, layout.tags)
        .iter()
        .position(|row| row.track() == Some(crate::model::TrackIndex(track)))
}

/// A state with enough shape to judge a layout by: a file with an appended one,
/// several tracks of different types, an excluded track, and two audio tracks
/// that differ only in their channel count -- the case the detail column exists
/// for.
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

#[cfg(test)]
mod tests {

    /// The chosen answer is highlighted, and neither is when the box opens.
    ///
    /// The footer follows: Enter is named only once an arrow has given it
    /// something to do, so the row never offers a key that would do nothing.
    #[test]
    fn the_reached_answer_is_the_highlighted_one() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::write(root.path().join("done.mkv"), "x").expect("an existing output");
        let mut state = sample_state();
        state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();

        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::EditDestination);
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        for character in "done.mkv".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);

        // The background behind each answer, and what the footer offers.
        let look = |app: &crate::app::App| -> (bool, bool, bool) {
            let confirm = app.mode().confirming().expect("a question").clone();
            let buffer = render_confirm(&state, &Layout::default(), 90, 20, &confirm);
            let banded = |needle: &str| {
                (0..buffer.area.height).any(|y| {
                    let line: String = (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect();
                    line.contains("yes") && {
                        let col = line.split(needle).next().unwrap().chars().count() as u16;
                        buffer[(col, y)].bg != ratatui::style::Color::Reset
                    }
                })
            };
            let (yes, no) = (banded("yes"), banded("no"));
            let offers_enter = characters(&buffer)
                .iter()
                .any(|line| line.contains("enter answers"));

            (yes, no, offers_enter)
        };

        assert_eq!(
            look(&app),
            (false, false, false),
            "the box opened with an answer already highlighted"
        );

        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(look(&app), (true, false, true));

        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(look(&app), (false, true, true));
    }

    /// A tags row whose values could not be read says why.
    ///
    /// The count and the values come from different places: mkvmerge counts the
    /// tags of every container it understands, while the core reads the values
    /// back with a Matroska parser. So an MP4 reports a number and yields
    /// nothing -- and the reason for that was discarded, which made a whole
    /// category of container look like a fault in one file.
    #[test]
    fn a_tags_row_that_could_not_be_read_says_why() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/x/film.mp4"}],
            "tracks": [{
                "id": "t0",
                "type": "global-tags",
                "file": "f0",
                "entries": 1,
                "metadataValues": [],
                "metadataUnread": "is not a Matroska file this can read",
            }],
        }))
        .expect("a state");

        // The row itself, not the captions above it: the pane describes what the
        // cursor is on, and a captions row belongs to no track.
        let layout = Layout::default();
        let at = crate::app::rows_of(&state, layout.tags)
            .iter()
            .position(|row| matches!(row, crate::app::Row::Tags(_)))
            .expect("a tags row");

        let text = characters(&render_scrolled(&state, &layout, 120, 24, at, 0));
        let joined = text.join("\n");

        assert!(
            joined.contains("not a Matroska file"),
            "the row does not say why its values are missing:\n{joined}"
        );
        assert!(
            !joined.contains("tag values are unavailable"),
            "it fell back to the reasonless wording:\n{joined}"
        );
    }

    /// The chosen row is a band of one length, whatever name it lands on.
    ///
    /// The highlight was as wide as the row's text, so moving the cursor down a
    /// listing of mixed names changed its width on every step -- which reads as
    /// the rows changing rather than the cursor moving.
    #[test]
    fn the_chosen_row_is_the_same_width_wherever_it_is() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let directory = tempfile::tempdir().expect("a temporary directory");
        for name in ["A.mkv", "a-considerably-longer-name.mkv"] {
            std::fs::write(directory.path().join(name), "x").expect("a file");
        }

        let state = sample_state();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::Open);
        app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        for character in format!("{}/", directory.path().display()).chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }

        // How many cells the highlighted row paints, wherever the cursor is.
        let band = |app: &crate::app::App| -> usize {
            let field = app.mode().opening().expect("the open box").clone();
            let buffer = render_opening(&state, &Layout::default(), 62, 15, &field);
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .filter(|x| buffer[(*x, y)].bg != ratatui::style::Color::Reset)
                        .count()
                })
                .max()
                .unwrap_or_default()
        };

        let mut widths = vec![band(&app)];
        for _ in 0..2 {
            app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
            widths.push(band(&app));
        }

        assert!(widths[0] > 0, "no row is highlighted at all");
        assert!(
            widths.iter().all(|width| *width == widths[0]),
            "the highlight changes width as the cursor moves: {widths:?}"
        );
    }

    /// A configuration is drawn apart from the media beside it.
    ///
    /// Opening one replaces everything open rather than joining it, which is why
    /// it asks first -- but it looked exactly like the files around it, so the
    /// one row in the list whose Enter means something else said so only after
    /// it had been pressed.
    #[test]
    fn a_configuration_is_not_drawn_like_the_media_beside_it() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let directory = tempfile::tempdir().expect("a temporary directory");
        for name in ["movie.mkv", "job.mtxcfg"] {
            std::fs::write(directory.path().join(name), "x").expect("a file");
        }

        let state = sample_state();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::Open);
        app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        for character in format!("{}/", directory.path().display()).chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }

        let field = app.mode().opening().expect("the open box").clone();
        let buffer = render_opening(&state, &Layout::default(), 70, 16, &field);

        // The colour of the first cell of each name, counted in cells: the box
        // border is multi-byte, so a byte offset is not a column.
        let hue = |wanted: &str| {
            (0..buffer.area.height).find_map(|y| {
                let line: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect();
                let before = line.split(wanted).next()?;
                line.contains(wanted)
                    .then(|| buffer[(before.chars().count() as u16, y)].fg)
            })
        };

        let media = hue("movie.mkv").expect("the media row");
        let configuration = hue("job.mtxcfg").expect("the configuration row");

        assert_ne!(
            configuration, media,
            "a configuration is drawn like the media beside it"
        );
    }

    /// Marked files say what order they will be added in.
    ///
    /// The order is a fact about what will happen -- the files are added in the
    /// order they were marked -- and a tick cannot say which came first. With
    /// one marked there is no order to show, so it stays a tick; unmarking one
    /// renumbers the rest, because the mark describes the set as it is now.
    #[test]
    fn marks_in_the_open_box_number_themselves_and_renumber() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let directory = tempfile::tempdir().expect("a temporary directory");
        for name in ["A.mkv", "B.mkv", "C.mkv"] {
            std::fs::write(directory.path().join(name), "x").expect("a file");
        }

        let state = sample_state();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::Open);
        app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        for character in format!("{}/", directory.path().display()).chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }

        // The three cells before the name, whole: the pair steps left when there
        // is an order to show, so a fixed offset would describe one state only.
        let marks = |app: &crate::app::App| -> Vec<(String, String)> {
            let field = app.mode().opening().expect("the open box").clone();
            characters(&render_opening(&state, &Layout::default(), 70, 16, &field))
                .iter()
                .filter_map(|line| {
                    let cells: Vec<char> = line.chars().collect();
                    let name = ["A.mkv", "B.mkv", "C.mkv"]
                        .into_iter()
                        .find(|name| line.contains(name))?;
                    let at = line.split(name).next()?.chars().count();

                    Some((name.to_owned(), cells[at - 3..at].iter().collect()))
                })
                .collect()
        };

        // Space steps past `..`, which is walked into rather than marked.
        let space = |app: &mut crate::app::App| {
            app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        };
        space(&mut app);

        // One marked is a tick and nothing beside it: a set of one has no order.
        space(&mut app);
        assert_eq!(
            marks(&app),
            vec![
                ("A.mkv".to_owned(), " \u{2713} ".to_owned()),
                ("B.mkv".to_owned(), "   ".to_owned()),
                ("C.mkv".to_owned(), "   ".to_owned()),
            ]
        );

        // A second and third keep every tick where it is and put the position
        // to its left, in the blank the column already had.
        space(&mut app);
        space(&mut app);
        assert_eq!(
            marks(&app),
            vec![
                ("A.mkv".to_owned(), "\u{b9}\u{2713} ".to_owned()),
                ("B.mkv".to_owned(), "\u{b2}\u{2713} ".to_owned()),
                ("C.mkv".to_owned(), "\u{b3}\u{2713} ".to_owned()),
            ]
        );

        // Back onto `A`, which marking stepped away from, to unmark it.
        while app
            .mode()
            .opening()
            .and_then(crate::app::Opening::chosen)
            .is_some_and(|entry| entry.name != "A.mkv")
        {
            app.key_in_opening(KeyCode::Up, KeyModifiers::NONE);
        }

        // Unmarking the first renumbers what is left rather than leaving a gap.
        space(&mut app);
        assert_eq!(
            marks(&app),
            vec![
                ("A.mkv".to_owned(), "   ".to_owned()),
                ("B.mkv".to_owned(), "\u{b9}\u{2713} ".to_owned()),
                ("C.mkv".to_owned(), "\u{b2}\u{2713} ".to_owned()),
            ]
        );
    }
    use proptest::prelude::*;

    use super::*;
    use crate::layout::{BorderStyle, EditorPosition, HeaderStyle, TagsTreatment};
    use crate::theme::CursorState;

    #[test]
    fn the_pane_omits_read_only_rows_that_have_nothing_in_them() {
        // A track with nothing on the read-only side: no codec, no resolution,
        // no sample rate. Labelling each of those against a blank asks a
        // question rather than answering one.
        //
        // Built here rather than taken from the sample, which grew a codec
        // substitute for chapters and quietly stopped being an example of this.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[
                 {"id":"t0","type":"chapters","codec":"","language":"","name":"","copy":true,"properties":{}}]}"#,
        )
        .expect("the fixture should parse");

        let text = render_to_text(&state, &Layout::default(), 100, 24);

        assert!(
            !text.contains("Codec  "),
            "a blank Codec row survived:\n{text}"
        );
        // The glyph rides the right edge of the label column, one space clear of
        // the value, so this row's value starts where every other row's does.
        assert!(
            text.contains("Type       § chapters"),
            "the type it does have should still show, with the table's glyph:\n{text}"
        );
        assert!(
            !text.contains("Resolution"),
            "a blank Resolution row survived:\n{text}"
        );
    }

    #[test]
    fn a_list_that_runs_past_its_pane_says_so_on_the_edge_it_runs_past() {
        let state = sample_state();
        let layout = Layout::default();

        let text_of = |buffer: ratatui::buffer::Buffer| -> Vec<String> {
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect()
                })
                .collect()
        };

        // A pane with room for six rows, and more tracks than that. Derived
        // from the state rather than written down, so growing the sample does
        // not silently turn this into a test of something else.
        let rows = 6usize;
        let total = crate::app::rows_of(&state, layout.tags).len();
        assert!(
            total > rows,
            "the sample needs more tracks than the pane shows"
        );
        let last = total - rows;

        // The tracks pane's own borders, found per render: the files pane above
        // it has marks of its own, and searching the whole frame would test
        // whichever pane happened to overflow.
        let tracks_edges = |lines: &[String]| -> (usize, usize) {
            let top = lines
                .iter()
                .position(|line| line.contains("Tracks ("))
                .expect("a tracks pane");
            // Found by the bottom-right corner rather than the bottom-left: the
            // focused pane's left edge is a rail, so every one of its rows
            // begins with the same character its bottom border does.
            let bottom = lines[top..]
                .iter()
                .position(|line| line.contains('┘'))
                .expect("its bottom")
                + top;
            (top, bottom)
        };

        let top = text_of(render_scrolled(&state, &layout, 100, 18, 0, 0));
        let (tracks_top, tracks_bottom) = tracks_edges(&top);
        // The up-mark rides the rule under the column captions, not the top
        // border: it points at the row the hidden rows are hidden behind, and
        // the border already carries the title.
        let rule = tracks_top + layout.tracks_header.height() as usize;

        assert!(
            !top[rule].contains("⌃"),
            "nothing is above the first row:\n{}",
            top[rule]
        );
        assert!(
            top[tracks_bottom].contains("⌄"),
            "the list continues below:\n{}",
            top[tracks_bottom]
        );

        // Centred in its pane, to the column: an odd mark in an even pane cannot
        // be exactly centred, and one column off is the closest there is.
        let border = &top[tracks_bottom];
        let left = border
            .chars()
            .position(|character| character == '⌄')
            .expect("a mark");
        let right = border
            .chars()
            .position(|character| character == '┘')
            .expect("the pane's corner");
        let marked = border.chars().filter(|&character| character == '⌄').count();
        assert!(
            (left as isize - (right - (left + marked)) as isize).abs() <= 1,
            "the mark should sit in the middle of the pane:\n{border}"
        );

        // Scrolled to the end: the marks swap, and each says which way.
        let end = text_of(render_scrolled(&state, &layout, 100, 18, total - 1, last));
        assert!(
            end[rule].contains("⌃"),
            "the list continues above:\n{}",
            end[rule]
        );
        assert!(
            !end[tracks_bottom].contains("⌄"),
            "nothing is below the last row:\n{}",
            end[tracks_bottom]
        );

        // And a pane with room for everything is marked on neither edge.
        let roomy = text_of(render_scrolled(
            &state,
            &layout,
            100,
            (total + 12) as u16,
            0,
            0,
        ));
        let (roomy_top, roomy_bottom) = tracks_edges(&roomy);
        assert!(
            !roomy[roomy_top..=roomy_bottom]
                .iter()
                .any(|line| line.contains("⌃") || line.contains("⌄")),
            "a list that fits should carry no marks:\n{}",
            roomy[roomy_top..=roomy_bottom].join("\n")
        );
    }

    #[test]
    fn a_section_heading_is_joined_to_the_frame() {
        // The tee is drawn into the border after the block, so it is the one
        // part of the heading a text golden can see -- and the one part that
        // silently stops happening if the heading's row is ever miscounted.
        let state = sample_state();
        let layout = Layout::default();

        // A tags row, whose pane carries the only heading there is.
        // A tags row, which is what carries the heading -- a chapters row has an
        // entry count too and is deliberately not told about tags.
        let tagged = state
            .tracks
            .iter()
            .position(|track| track.is_tags_row())
            .expect("the sample has one");
        let buffer = render_scrolled(&state, &layout, 100, 24, row_of(&state, tagged, &layout), 0);

        let tees: Vec<(u16, u16)> = (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| buffer[(x, y)].symbol() == "├")
            .collect();

        assert_eq!(tees.len(), 1, "one heading, one tee");

        // On the properties pane's left edge, and on the heading's own row.
        let (x, y) = tees[0];
        let editor = layout.split(buffer.area).editor.expect("the pane");
        assert_eq!(x, editor.x, "in the pane's left border");

        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_owned())
            .collect();
        assert!(row.contains("Tags:"), "beside the heading itself: {row}");
    }

    #[test]
    fn a_tags_row_keeps_its_columns_when_it_is_dropped() {
        // The tick is empty when the flag is off, so a cell built by formatting
        // it raw is a column shorter -- and the whole row slid left the moment
        // you deselected it. Everything after the tick has to stay put.
        let mut state = sample_state();
        let layout = Layout::default();

        let columns_of = |state: &State| -> Vec<usize> {
            let text = render_to_text(state, &layout, 130, 30);
            text.lines()
                .filter(|line| line.contains('⌗'))
                .map(|line| {
                    line.chars()
                        .position(|character| character == '⌗')
                        .unwrap_or_default()
                })
                .collect()
        };

        let kept = columns_of(&state);
        assert!(!kept.is_empty(), "the sample needs a tags row");

        for track in state.tracks.iter_mut().filter(|track| track.is_tags_row()) {
            track.copy = false;
        }

        assert_eq!(
            columns_of(&state),
            kept,
            "dropping a tags row moved its columns"
        );
    }

    #[test]
    fn a_dropped_track_says_so_in_every_cell() {
        // The regression this exists for: the row was set to the dim style and
        // then every cell overwrote the foreground -- the read-only grey for the
        // ones you cannot change, the lane's own text colour for the ones you
        // can, the kind's hue for the glyph. So "not going into the output" was
        // stated in a variable and never drawn, for months.
        //
        // Asserted on one cell of each of those three kinds, because one cell
        // would have passed against a fix that only reached that cell.
        let state = sample_state();
        let layout = Layout::default();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let text_of = |row: u16| -> String {
            (0..buffer.area.width)
                .map(|x| buffer[(x, row)].symbol())
                .collect()
        };

        // "Director's commentary" is the sample's one unticked track.
        let row = (0..buffer.area.height)
            .find(|&y| text_of(y).contains("Director"))
            .expect("the dropped track");
        let kept = (0..buffer.area.height)
            .find(|&y| text_of(y).contains("Surround"))
            .expect("a kept track");

        // One cell of each kind, found by what it says. The dividers are left
        // out deliberately: a bar is furniture between two cells, drawn white on
        // purpose, and it is not making a claim about the track.
        let cell = |row: u16, want: &str| -> ratatui::style::Style {
            let text: String = (0..buffer.area.width)
                .map(|x| buffer[(x, row)].symbol())
                .collect();
            let at = text.find(want).expect("the cell");
            let at = text[..at].chars().count() as u16;
            buffer[(at, row)].style()
        };

        let faint = |style: ratatui::style::Style| {
            style.add_modifier.contains(ratatui::style::Modifier::DIM)
        };

        for (what, want) in [
            ("the kind glyph", "\u{266a}"),
            ("a read-only cell", "AC-3"),
            ("an editable cell", "Director"),
        ] {
            assert!(
                faint(cell(row, want)),
                "{what} of the dropped row is not faint"
            );
            // And it still carries its own colour underneath: faint is applied
            // over the palette rather than instead of it, so the kind stays
            // findable by hue in a list that has dropped rows in it.
            assert_ne!(
                cell(row, "\u{266a}").fg,
                cell(row, "AC-3").fg,
                "the glyph lost its hue to the fade"
            );
        }

        // And the fade means "dropped" rather than "a track": a kept row must
        // not wear it, or the table says nothing by saying it everywhere.
        for want in ["\u{266a}", "AC-3", "Surround"] {
            assert!(!faint(cell(kept, want)), "a kept track is drawn faint");
        }
    }

    #[test]
    fn the_facts_in_a_tags_row_are_grey_and_the_tick_is_not() {
        // The grey is the only thing saying which cells can be changed, and a
        // text golden cannot see it. Type, the track it is for and the count are
        // read from the file; the tick is the one bit this row controls.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let row = (0..buffer.area.height)
            .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "\u{2317}"))
            .expect("a tags row");
        let at =
            |symbol: &str| (0..buffer.area.width).find(|&x| buffer[(x, row)].symbol() == symbol);

        let glyph = at("\u{2317}").expect("the tags glyph");
        assert_eq!(
            buffer[(glyph + 2, row)].style().fg,
            Some(theme.read_only),
            "the type is not editable"
        );

        let tick = at("\u{2713}").expect("the copy tick");
        assert_ne!(
            buffer[(tick, row)].style().fg,
            Some(theme.read_only),
            "but the tick is"
        );
    }

    #[test]
    fn the_captions_row_shows_the_cursor_on_its_one_control() {
        // A stop that draws nothing when you reach it reads as a keypress that
        // did nothing, and then as one that moved two rows.
        //
        // On the tick rather than across the row: this line is captions plus one
        // control, and the control is the only thing the cursor can act on.
        // Banding the whole row said "all of this is selected" about a line that
        // is mostly labels. Text goldens cannot see either, so it is asserted
        // against the buffer.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let rows = crate::app::rows_of(&state, layout.tags);
        let captions = rows
            .iter()
            .position(|row| *row == crate::app::Row::TagsCaptions)
            .expect("a captions row");

        let buffer = render_view_with_cell(
            &state,
            &layout,
            130,
            30,
            captions,
            Focus::Tracks,
            Some(crate::layout::Column::Copy),
        );

        let reversed: Vec<(u16, u16)> = (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                buffer[(x, y)]
                    .style()
                    .add_modifier
                    .contains(ratatui::style::Modifier::REVERSED)
            })
            .collect();

        assert!(!reversed.is_empty(), "the cursor is somewhere");

        let rows_marked: std::collections::BTreeSet<u16> =
            reversed.iter().map(|(_, y)| *y).collect();
        assert_eq!(rows_marked.len(), 1, "on exactly one row");

        let y = *rows_marked.iter().next().expect("a row");
        let line: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        assert!(
            line.contains("for track"),
            "and it is the captions row: {line}"
        );

        // Three columns of it -- the tick and its padding -- not the whole row.
        assert_eq!(
            reversed.len(),
            3,
            "the cursor is on the tick, not across the line: {line}"
        );

        // Reversed as the table above does it, but with the cursor lane's fixed
        // pair. The terminal foreground is only safe on its own background; the
        // lane is ours, so both halves of the reversed pair have to be ours too.
        for (x, y) in reversed {
            assert_eq!(
                buffer[(x, y)].style().fg,
                theme.editable_cell(CursorState::Focused).fg,
                "the cursor reverses the checked lane pair"
            );
        }
    }

    #[test]
    fn the_keep_all_control_is_stronger_than_the_captions_around_it() {
        // It is the one thing on that row you can press, and the captions' grey
        // is light enough to read as furniture. The editable lane's full-strength
        // text and bold weight make the control an action rather than another
        // word in the caption.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        // Found by what it says rather than by arithmetic over pane offsets,
        // which is a second model of the layout and would rot.
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();
        let y = text
            .iter()
            .position(|line| line.contains("for track"))
            .expect("the captions row") as u16;

        let tick = (0..buffer.area.width)
            .find(|&x| buffer[(x, y)].symbol() == "\u{2713}")
            .expect("its tick");
        assert_eq!(
            buffer[(tick, y)].style().fg,
            theme.editable_cell(CursorState::None).fg,
            "the tick uses the editable pair"
        );
        assert!(
            buffer[(tick, y)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD),
            "the tick is stronger than the caption"
        );

        let word = (0..buffer.area.width)
            .find(|&x| buffer[(x, y)].symbol() == "f")
            .expect("the word \"for\"");
        assert_eq!(
            buffer[(word, y)].style().fg,
            Some(theme.secondary),
            "the captions keep theirs"
        );
    }

    #[test]
    fn a_chapters_row_is_not_told_about_tags() {
        // It carries an entry count, as a tags row does, and that was enough to
        // earn it a "Tags:" heading over a sentence about tags -- on a row that
        // has none and never could. The count it carries is chapters.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let chapters = state
            .tracks
            .iter()
            .position(|track| track.kind == "chapters")
            .expect("the sample has one");
        let lines = ui::editor::lines_for(
            &state,
            &[],
            &layout,
            &theme,
            state.tracks.get(chapters),
            1,
            28,
            false,
        );
        let text: Vec<String> = lines
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert!(
            text.iter()
                .any(|line| line.starts_with("Entries") && line.contains("12")),
            "it still says how many: {text:?}"
        );
        assert!(
            !text.iter().any(|line| line.contains("Tags:")),
            "but nothing about tags: {text:?}"
        );

        // A global-tags row is the case that sentence is for, and keeps it.
        let global = state
            .tracks
            .iter()
            .position(|track| track.kind == "global-tags")
            .expect("the sample has one");
        let lines = ui::editor::lines_for(
            &state,
            &[],
            &layout,
            &theme,
            state.tracks.get(global),
            1,
            28,
            false,
        );
        let text: Vec<String> = lines
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert!(
            text.iter().any(|line| line.contains("Tags:")),
            "global tags keep the heading: {text:?}"
        );
    }

    #[test]
    fn a_tags_row_lists_as_many_tags_as_it_counts() {
        // The pane hides duration and bitrate on a track because it has just
        // shown them as facts. A tags row has no facts section, so hiding them
        // there listed two under a count of three -- the same disagreement the
        // table had, in the other half of the screen.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let at = state
            .tracks
            .iter()
            .position(|track| track.kind == "tags")
            .or_else(|| state.tracks.iter().position(|track| track.is_tags_row()))
            .expect("the sample has a tags row");

        let lines = ui::editor::lines_for(
            &state,
            &[],
            &layout,
            &theme,
            state.tracks.get(at),
            1,
            30,
            false,
        );
        let text: Vec<String> = lines
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        // The count is a count, not a codec.
        assert!(
            text.iter().any(|line| line.starts_with("Entries")),
            "labelled as what it is: {text:?}"
        );
        assert!(
            !text.iter().any(|line| line.starts_with("Codec")),
            "and not as a codec: {text:?}"
        );
    }

    /// The row a track sits on, in the arrangement the default layout draws.
    ///
    /// Tests kept passing a position in `state.tracks` where a position in the
    /// arrangement belongs -- the same confusion the pane had, for the same
    /// reason: both are `usize`.
    fn row_of(state: &State, track: usize, layout: &Layout) -> usize {
        row_for_track(state, track, layout).expect("the track is on some row")
    }

    /// A drag marks the pane it is happening in, and no other.
    ///
    /// Both lists can be dragged and both mark their held row, so the renderer's
    /// question is "is it mine", never "is anything being dragged". It was given
    /// the second: `Pointer` knows which pane holds the row -- `held` is an
    /// `Option<Pane>` -- and `is_dragging()` threw that away on the way to the
    /// view. Each pane then had to put the qualifier back by hand. The files pane
    /// did. The track table did not, so dragging a *file* banded the track under
    /// the tracks cursor and hung the held arrows on both its ends, in a pane
    /// that was neither focused nor holding anything.
    ///
    /// Checked both ways round, because the bug was asymmetric and the direction
    /// that worked is the one a test written from the fix would have picked.
    ///
    /// And in every tags arrangement, because there are two call sites: the
    /// stacked treatment draws track rows through its own renderer and the other
    /// two go through `tracks::render`. Written against the default alone, this
    /// test passed with the stacked call site fixed and the other still wrong --
    /// which is what a sabotage run showed, and the reason it is a loop.
    #[test]
    fn a_drag_marks_only_the_pane_it_is_in() {
        use crate::layout::TagsTreatment;

        for tags in [
            TagsTreatment::Stacked,
            TagsTreatment::Rows,
            TagsTreatment::Sub,
        ] {
            let state = sample_state();
            let layout = Layout {
                tags,
                ..Layout::default()
            };
            check_one_drag_marks_one_pane(&state, &layout, tags);
        }
    }

    fn check_one_drag_marks_one_pane(
        state: &State,
        layout: &Layout,
        tags: crate::layout::TagsTreatment,
    ) {
        let panes_of = |buffer: &ratatui::buffer::Buffer| {
            let text: Vec<String> = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect()
                })
                .collect();

            // The tracks pane's title is the boundary: everything above it is the
            // files pane, everything below is the table.
            let boundary = text
                .iter()
                .position(|line| line.contains("Tracks ("))
                .expect("a tracks pane");

            let marked: Vec<usize> = text
                .iter()
                .enumerate()
                .filter(|(_, line)| line.contains(HELD_MARK))
                .map(|(y, _)| y)
                .collect();

            let (in_files, in_tracks): (Vec<usize>, Vec<usize>) =
                marked.iter().partition(|y| **y < boundary);

            (in_files, in_tracks)
        };

        // Dragging a file marks the files pane and leaves the table alone.
        let (files, tracks) = panes_of(&render_file_dragged(state, layout, 100, 24, 0));
        assert!(
            !files.is_empty(),
            "the dragged file should be marked, {tags:?}"
        );
        assert!(
            tracks.is_empty(),
            "a file drag marked the track table at rows {tracks:?}, {tags:?}"
        );

        // And the other way round.
        let (files, tracks) = panes_of(&render_dragged(state, layout, 100, 24, 1));
        assert!(
            !tracks.is_empty(),
            "the dragged track should be marked, {tags:?}"
        );
        assert!(
            files.is_empty(),
            "a track drag marked the files pane at rows {files:?}, {tags:?}"
        );
    }

    /// The mark a held row wears at each end. Both panes use it, which is the
    /// point: it says "in the hand" and nothing about which list.
    const HELD_MARK: char = '↕';

    #[test]
    fn a_row_in_the_hand_wears_a_band_of_its_own() {
        // A dragged row *is* the cursor row -- the cursor goes with what it
        // carries -- so the cursor's band cannot be the thing that says it is
        // being dragged. What said it before was two glyphs at the ends of a row
        // that otherwise looked like every other row, which is a mark in a lane
        // nobody is looking at while their hand is moving.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let ground = |buffer: &ratatui::buffer::Buffer, y: u16| {
            (1..40)
                .map(|x| buffer[(x, y)].style().bg)
                .collect::<Vec<_>>()
        };

        // The files pane, dragging its second row.
        let dragged = render_file_dragged(&state, &layout, 100, 12, 1);
        let text = characters(&dragged);
        let row = text
            .iter()
            .position(|line| line.contains("part2.mkv"))
            .expect("the dragged row") as u16;

        // Asked of the theme rather than named: what matters is that the whole
        // row is one ground, that it is the held one, and that the held one is
        // not the cursor's.
        let held = theme.held_row().bg;
        let cursor = theme.row(CursorState::Focused).bg;

        assert_ne!(
            held, cursor,
            "the two bands are the same colour, so one of them says nothing"
        );
        assert_ne!(
            held,
            Some(ratatui::style::Color::Reset),
            "the held band is the page"
        );

        let bands = ground(&dragged, row);
        assert!(
            bands.iter().all(|bg| *bg == held),
            "the row is not one band: {bands:?}"
        );

        // And the table, where every cell had its own treatment -- the editable
        // lanes cut holes in the band until they were told to give way.
        let dragged = render_view(
            &state,
            &layout,
            100,
            20,
            4,
            0,
            Focus::Tracks,
            Some(ui::DragFeedback::Held(crate::app::Pane::Tracks)),
        );
        let text = characters(&dragged);
        let row = text
            .iter()
            .position(|line| line.starts_with("\u{2502}\u{2195}"))
            .expect("the held row") as u16;

        let bands = ground(&dragged, row);
        assert!(
            bands.iter().all(|bg| *bg == held),
            "the table's held row is not one band: {bands:?}"
        );
    }

    #[test]
    fn an_appended_file_keeps_its_mark_however_narrow_the_pane() {
        // The `+` is the whole of what tells a file joined onto the one above
        // from a file muxed beside it. It was part of the label being elided, and
        // a long name at a narrow width ate the mark and left two very different
        // things looking identical. A basename now keeps its meaningful front
        // and extension as well as keeping the separate mark.
        let state: State = serde_json::from_str(
            r#"{
              "global": {"destination":"/x/out.mkv"},
              "files": [
                {"id":"f0","fileName":"/m/Show.mkv","container":"Matroska","appended":false,"size":100,"properties":{}},
                {"id":"f1","fileName":"/m/Show.S01E01.2160p.WEB-DL.DDP5.1.Atmos.HDR.HEVC-GROUP.part2.mkv",
                 "container":"Matroska","appended":true,"appendedTo":"f0","size":100,"properties":{}}
              ],
              "tracks": []
            }"#,
        )
        .expect("the fixture should deserialise");

        for width in [110u16, 100, 90, 80, 70, 60, 55] {
            let text = characters(&render_to_buffer(&state, &Layout::default(), width, 12));
            let row = text
                .iter()
                .find(|line| line.contains('+'))
                .unwrap_or_else(|| panic!("{width}: no row"));

            assert!(
                row.contains('+'),
                "at {width} the appended file lost its mark: {row}"
            );
            assert!(
                row.contains("Show") && row.contains(".mkv"),
                "at {width} it did not keep both ends of the basename: {row}"
            );
        }
    }

    #[test]
    fn the_match_list_stands_above_the_cell_with_the_best_one_against_it() {
        // Above, and reading upwards: the answer nearest the question. Up walks
        // into the list from the cell and down comes back out of it, so the entry
        // the arrows reach first is the one they should reach first.
        let state = sample_state();
        let matches: Vec<crate::model::Language> =
            ["fin Finnish", "fij Fijian", "fil Filipino", "fra French"]
                .iter()
                .map(|entry| {
                    let (tag, name) = entry.split_once(' ').expect("a tag and a name");
                    crate::model::Language {
                        tag: tag.to_owned(),
                        name: name.to_owned(),
                        common: false,
                    }
                })
                .collect();

        let mut typing = crate::app::Typing::default();
        assert!(typing.accept("fi".to_owned(), matches));

        let layout = Layout::default();
        let cursor = row_of(&state, 2, &layout);
        let text = characters(&render_typing(&state, &layout, 110, 22, cursor, &typing));

        let at = |needle: &str| {
            text.iter()
                .position(|line| line.contains(needle))
                .unwrap_or_else(|| panic!("no {needle}"))
        };

        // The cell being typed into, and the list over it.
        let cell = at("fi\u{258f}");
        let (first, last) = (at("Finnish"), at("French"));

        assert!(
            first < cell,
            "the list is not above the cell: {first} against {cell}"
        );
        assert_eq!(
            first,
            cell - 1,
            "the best match is not the one against the cell"
        );
        assert!(
            last < first,
            "the list does not read upwards: French at {last}, Finnish at {first}"
        );

        // Contiguous, and in order away from the cell.
        assert_eq!(at("Fijian"), first - 1);
        assert_eq!(at("Filipino"), first - 2);
        assert_eq!(last, first - 3);
    }

    #[test]
    fn every_tags_arrangement_draws_the_chosen_language_match() {
        let state = sample_state();
        let matches: Vec<crate::model::Language> = (0..10)
            .map(|index| crate::model::Language {
                tag: format!("q{index}"),
                name: format!("Choice {index}"),
                common: false,
            })
            .collect();
        let mut typing = crate::app::Typing::default();
        assert!(typing.accept(String::new(), matches));
        for _ in 0..7 {
            typing.step(true);
        }
        assert_eq!(
            typing.chosen().map(|choice| choice.tag.as_str()),
            Some("q7")
        );

        for treatment in [
            TagsTreatment::Rows,
            TagsTreatment::Sub,
            TagsTreatment::Stacked,
        ] {
            let layout = Layout {
                tags: treatment,
                ..Layout::default()
            };
            let cursor = row_of(&state, 2, &layout);
            let buffer = render_typing(&state, &layout, 110, 30, cursor, &typing);
            let text: String = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");

            assert!(text.contains("q7"), "{treatment:?} hid the selected match");
        }
    }

    #[test]
    fn the_pane_describes_the_row_the_cursor_is_on() {
        // The bug this exists for: the cursor is a position in the arrangement
        // and the pane took a position in state.tracks. Both are usize, so it
        // compiled -- and past the captions row the pane described a different
        // track than the one highlighted.
        let state = sample_state();
        let layout = Layout::default();
        let rows = crate::app::rows_of(&state, layout.tags);

        for (at, row) in rows.iter().enumerate() {
            let buffer = render_scrolled(&state, &layout, 130, 30, at, 0);
            let text: Vec<String> = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect()
                })
                .collect();

            let Some(index) = row.track() else { continue };
            let track = state.track(index).expect("the row names a track");

            // The pane's first row names the type of whatever it is describing.
            let described = text
                .iter()
                .find_map(|line| {
                    line.split("Type ")
                        .nth(1)
                        .map(|rest| rest.trim().to_owned())
                })
                .expect("the pane names a type");

            assert!(
                described.contains(&track.kind),
                "row {at} is a {} but the pane describes {described:?}",
                track.kind
            );
        }
    }

    #[test]
    fn the_section_heading_lights_up_with_its_pane() {
        // It is the pane's own furniture, so it says what the pane says: dim
        // while you work elsewhere, awake when you are here -- like the frame
        // and like the tee that joins the heading to it.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let tagged = state
            .tracks
            .iter()
            .position(|track| track.is_tags_row())
            .expect("a tags row");
        let at = row_of(&state, tagged, &layout);

        let heading_colour = |focus: Focus| -> Option<ratatui::style::Color> {
            let buffer = render_view(&state, &layout, 130, 30, at, 0, focus, None);
            let pane_left = properties_pane_left(&buffer);
            (0..buffer.area.height)
                .flat_map(|y| (pane_left..buffer.area.width).map(move |x| (x, y)))
                .find(|&(x, y)| {
                    buffer[(x, y)].symbol() == "T"
                        && (x + 4 < buffer.area.width)
                        && buffer[(x + 4, y)].symbol() == ":"
                })
                .map(|(x, y)| buffer[(x, y)].fg)
        };

        assert_eq!(
            heading_colour(Focus::Properties),
            Some(theme.accent),
            "awake in the focused pane"
        );
        assert_eq!(
            heading_colour(Focus::Tracks),
            Some(theme.secondary),
            "and dim when the focus is elsewhere"
        );
    }

    #[test]
    fn the_pane_lists_every_tag_the_row_has() {
        // The confusion this ends: the count said two and the pane listed one,
        // because it hid the tags it had already shown as facts -- and hid them
        // on a track but not on that track's own tags row, so the same two tags
        // were "one" or "two" depending on which row you were looking at.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        for track in &state.tracks {
            let expected = state.tags_of(track);
            if expected.is_empty() {
                continue;
            }

            let lines =
                ui::editor::lines_for(&state, &[], &layout, &theme, Some(track), 1, 40, false);
            let text: Vec<String> = lines
                .lines
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect()
                })
                .collect();

            // On a prefix, because a long label is elided in a thirteen-column
            // gutter -- the claim is that every tag is listed, not that every
            // label fits.
            for (name, _) in &expected {
                let head: String = name.chars().take(8).collect();
                assert!(
                    text.iter().any(|line| line.starts_with(&head)),
                    "{name} is missing from the pane for {}: {text:?}",
                    track.id
                );
            }
        }
    }

    #[test]
    fn an_edited_tags_table_draws_the_active_values_and_marks_its_count() {
        let state: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/tagged.mkv"}],"tracks":[
                 {"id":"a0","type":"audio","file":"f0","trackId":0,"codec":"FLAC","copy":true,
                  "properties":{"tag_title":"Source title","tag_artist":"Source artist"}},
                 {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":2,"copy":true,
                  "overridden":true,"replacement":"/x/edited.xml","metadataValues":[
                    {"name":"TITLE","value":"Edited title"},{"name":"ARTIST","value":"Edited artist"}]}]}"#,
        )
        .expect("a state");
        let layout = Layout {
            tags: TagsTreatment::Stacked,
            ..Layout::default()
        };
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 120, 20);
        let text = characters(&buffer);

        assert!(
            text.iter().any(|line| line.contains("Edited title")),
            "the active edit is absent:\n{}",
            text.join("\n")
        );
        let (row, line) = text
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("Edited title"))
            .expect("the edited tags row");
        let tracks = layout.split(buffer.area).tracks;
        let table_line = (tracks.x..tracks.x + tracks.width)
            .map(|x| buffer[(x, row as u16)].symbol())
            .collect::<String>();
        assert!(
            table_line.contains('✓'),
            "the active edit is visibly unchecked: {table_line}"
        );
        assert!(
            !table_line.contains("Source title"),
            "the tags table mixes source and edited values: {table_line}"
        );
        let count = column_of(line, "2").expect("the effective count") as u16;
        let style = buffer[(count, row as u16)].style();
        assert_eq!(style.fg, Some(theme.accent), "the count is not accented");
        assert!(
            style.add_modifier.contains(ratatui::style::Modifier::BOLD),
            "the count is not bold"
        );

        // And when the tags row itself drives the properties pane, that pane
        // resolves through the same active-values rule.
        let on_tags = characters(&render_scrolled(&state, &layout, 120, 20, 2, 0));
        assert!(on_tags.iter().any(|line| line.contains("Edited title")));
        assert!(
            !on_tags.iter().any(|line| line.contains("Source title")),
            "the tags row's details fell back to the source:\n{}",
            on_tags.join("\n")
        );
    }

    #[test]
    fn the_selected_cell_is_marked_on_the_cursor_row_only() {
        // A mark inside a banded row has to be a different device, or it reads
        // as a second row -- and it belongs to the row the cursor is on, not to
        // that column everywhere.
        use ratatui::style::Modifier;

        let state = sample_state();
        let layout = Layout::default();

        // The copy cell, not the language one: a cell that takes text is marked
        // with the accent instead of a reverse -- a different kind of cell
        // rather than a louder one -- so it would answer for the wrong rule.
        let buffer = render_view_with_cell(
            &state,
            &layout,
            130,
            30,
            0,
            Focus::Tracks,
            Some(crate::layout::Column::Copy),
        );

        let reversed: Vec<u16> = (0..buffer.area.height)
            .filter(|&y| {
                (0..buffer.area.width).any(|x| {
                    buffer[(x, y)]
                        .style()
                        .add_modifier
                        .contains(Modifier::REVERSED)
                })
            })
            .collect();

        assert_eq!(reversed.len(), 1, "one row carries the mark");

        // And it is a few columns wide, not the whole row.
        let marked = (0..buffer.area.width)
            .filter(|&x| {
                buffer[(x, reversed[0])]
                    .style()
                    .add_modifier
                    .contains(Modifier::REVERSED)
            })
            .count();
        assert!(
            marked > 0 && marked <= 8,
            "a cell, not a row: {marked} columns"
        );

        // With the focus elsewhere there is no cell to mark.
        let idle = render_view_with_cell(
            &state,
            &layout,
            130,
            30,
            0,
            Focus::Properties,
            Some(crate::layout::Column::Language),
        );
        assert!(
            !(0..idle.area.height).any(|y| (0..idle.area.width).any(|x| idle[(x, y)]
                .style()
                .add_modifier
                .contains(Modifier::REVERSED))),
            "nothing is marked while the table does not have focus"
        );
    }

    /// Which *column* a piece of text starts at.
    ///
    /// Not `str::find`, which answers in bytes: a rendered row starts with │ and
    /// may contain ▲, so byte offsets and columns diverge -- and a test that
    /// indexes the buffer with a byte offset is looking at the wrong cell. It
    /// passed for a while because the cell it was checking is seventeen columns
    /// wide and being two out still landed inside it.
    fn column_of(line: &str, needle: &str) -> Option<usize> {
        let haystack: Vec<char> = line.chars().collect();
        let needle: Vec<char> = needle.chars().collect();

        haystack
            .windows(needle.len())
            .position(|window| window == needle.as_slice())
    }

    #[test]
    fn a_held_file_is_marked_while_it_is_dragged() {
        // Without a mark, a drag in this pane looked like nothing: the row moves
        // under the pointer, which is feedback of a sort, and a refused move --
        // which is what the band edge produces -- is indistinguishable from no
        // movement at all.
        let state = sample_state();
        let layout = Layout::default();

        let held = characters(&render_file_dragged(&state, &layout, 100, 20, 1));
        let row = held
            .iter()
            .find(|line| line.contains("part2.mkv"))
            .expect("the file's row");
        assert!(
            row.contains('\u{2195}'),
            "a held row carries no mark:\n{row}"
        );

        // And only while it is held: the same row, not dragged, is unmarked.
        let still = characters(&render_focused(&state, &layout, 100, 20, Focus::Files));
        assert!(
            !still.iter().any(|line| line.contains('\u{2195}')),
            "the mark is there when nothing is held:\n{}",
            still.join("\n")
        );
    }

    #[test]
    fn a_file_that_changed_underneath_us_is_marked_apart_from_an_incomplete_one() {
        // Two different statements, so two different marks. "▲" says part of
        // this file is missing; "≠" says what is on screen describes a file that
        // is no longer there -- the tracks, the sizes and the durations are all
        // from the identification done when it was added.
        let mut state = sample_state();
        state.files[0].stale = true;

        let layout = Layout::default();
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();

        let row = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("the file's row");

        let name_end = column_of(&text[row], "part1.mkv").expect("the name") + "part1.mkv".len();
        let after: String = text[row].chars().skip(name_end).take(2).collect();
        assert_eq!(after, " ≠", "the mark follows the name: {}", text[row]);
        assert!(
            !text[row].contains('▲'),
            "and it is not the incomplete mark: {}",
            text[row]
        );

        let mark_at = column_of(&text[row], "≠").expect("the mark") as u16;
        assert_eq!(
            buffer[(mark_at, row as u16)].style().fg,
            Some(theme.alert),
            "the mark shares the alert hue"
        );

        // A changed file whose length also happens to be short says the thing
        // that invalidates everything else, not the thing about how much of it
        // arrived.
        state.files[0].completeness = "short".to_owned();
        state.files[0].declared_size = Some(4_000_000_000);

        let buffer = render_to_buffer(&state, &layout, 130, 30);
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();
        let row = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("the file's row");

        assert!(
            text[row].contains('≠'),
            "changed wins over incomplete: {}",
            text[row]
        );
        assert!(
            !text[row].contains('▲'),
            "and only one mark is drawn: {}",
            text[row]
        );

        let whole = text
            .iter()
            .position(|line| line.contains("commentary.eng.ac3"))
            .expect("an unchanged file");
        assert!(
            !text[whole].contains('≠'),
            "a file that has not changed carries no mark"
        );
    }

    #[test]
    fn an_incomplete_file_says_so_in_the_column_that_owns_size() {
        // Not beside the name, which was the first attempt: the row already has
        // a column for size, and what is being said is that the number in it is
        // not the whole story. Saying it elsewhere printed the same figure twice
        // on one row -- and on a preallocated file left the misleading number in
        // the column and the true one in a note.
        let mut state = sample_state();
        state.files[0].completeness = "short".to_owned();
        state.files[0].declared_size = Some(4_000_000_000);

        let layout = Layout::default();
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();

        let row = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("the file's row");
        assert!(
            text[row].contains("2.31 GB / 3.73 GB"),
            "what is there over what there should be: {}",
            text[row]
        );
        assert_eq!(
            text[row].matches("2.31 GB").count(),
            1,
            "and the figure is not repeated: {}",
            text[row]
        );

        // On the alert ground rather than the notice one: a status message
        // interrupts and goes away, while a file that is not all there is a fact
        // about the file. Red for both the figures and the mark, so the two read
        // as one statement.
        let at = column_of(&text[row], "2.31 GB / 3.73 GB").expect("the cell") as u16;
        let cell = buffer[(at, row as u16)].style();
        assert_eq!(cell.bg, theme.alert_notice().bg);
        assert_eq!(cell.fg, theme.alert_notice().fg);

        let mark_at = column_of(&text[row], "▲").expect("the mark") as u16;
        assert_eq!(
            buffer[(mark_at, row as u16)].style().fg,
            Some(theme.alert),
            "the mark shares the hue"
        );

        // And a mark in the gutter, so the row can be found while scanning
        // rather than read. In a column of its own: at the end of the name it
        // read as part of the container beside it.
        // Immediately after the name, where the eye reads it as belonging to
        // the file rather than to the column beside it.
        let name_end = column_of(&text[row], "part1.mkv").expect("the name") + "part1.mkv".len();
        let after: String = text[row].chars().skip(name_end).take(2).collect();
        assert_eq!(after, " ▲", "the mark follows the name: {}", text[row]);

        let whole = text
            .iter()
            .position(|line| line.contains("commentary.eng.ac3"))
            .expect("a complete file");
        assert!(
            !text[whole].contains('▲'),
            "a finished file carries no mark"
        );

        let plain_at = column_of(&text[whole], "176 MB").expect("its size") as u16;
        assert_ne!(
            buffer[(plain_at, whole as u16)].style().bg,
            theme.alert_notice().bg
        );

        // The figures stay in one straight column, which is the whole point of
        // right-aligning them.
        let ends_at = |line: &str| {
            line.trim_end()
                .trim_end_matches('│')
                .trim_end()
                .chars()
                .count()
        };
        assert_eq!(
            ends_at(&text[whole]),
            ends_at(&text[row]),
            "the size column is straight"
        );
    }

    #[test]
    fn a_sparse_file_leads_with_what_is_present() {
        // The on-disk length is real and useless here -- the file is exactly as
        // long as it should be, with a hole in the middle -- so the cell leads
        // with what has blocks behind it.
        let mut state = sample_state();
        state.files[0].completeness = "sparse".to_owned();
        state.files[0].allocated_size = Some(100_000_000);

        let layout = Layout::default();
        let buffer = render_to_buffer(&state, &layout, 130, 30);
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();

        let row = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("the file's row");
        assert!(
            text[row].contains("95.4 MB / 2.31 GB"),
            "present over allocated: {}",
            text[row]
        );
        assert!(text[row].contains('▲'), "and the row is marked");
    }

    #[test]
    fn a_held_row_is_marked_at_both_ends() {
        // At both, because the row is wide: a single mark at the left is easy to
        // lose while looking at the name on the right. The right-hand one
        // overwrites the last character rather than claiming a column, which
        // would otherwise be blank every moment a button is not held.
        let state = sample_state();
        let layout = Layout::default();
        let held = 2usize;

        let text_of = |buffer: ratatui::buffer::Buffer| -> Vec<String> {
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect()
                })
                .collect()
        };

        let dragging = text_of(render_dragged(&state, &layout, 100, 24, held));
        let marked: Vec<&String> = dragging.iter().filter(|line| line.contains('↕')).collect();
        assert_eq!(
            marked.len(),
            1,
            "one row, not several:\n{}",
            dragging.join("\n")
        );

        let row = marked[0];
        assert_eq!(row.matches('↕').count(), 2, "one at each end: {row}");
        assert!(
            row.trim_start_matches(['│', ' ']).starts_with('↕'),
            "the grip becomes the arrow: {row}"
        );

        // The other rows keep their grips, so the list still says which of them
        // can move.
        assert!(
            dragging.iter().any(|line| line.contains('⋮')),
            "the untouched rows keep theirs"
        );

        // And nothing is marked when nothing is held.
        let still = text_of(render_scrolled(&state, &layout, 100, 24, held, 0));
        assert!(
            !still.iter().any(|line| line.contains('↕')),
            "no drag, no marks"
        );
    }

    #[test]
    fn edge_drag_feedback_uses_the_same_marks_in_both_lists() {
        // The row already has a held band. Only its existing mark changes, so
        // entering the edge zone does not introduce another control treatment.
        let state = sample_state();
        let layout = Layout::default();
        let text_of = |buffer: ratatui::buffer::Buffer| -> String {
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        for (direction, mark) in [
            (crate::app::Direction::Up, '↑'),
            (crate::app::Direction::Down, '↓'),
        ] {
            let tracks = text_of(render_view(
                &state,
                &layout,
                100,
                24,
                2,
                0,
                Focus::Tracks,
                Some(ui::DragFeedback::Scrolling(
                    crate::app::Pane::Tracks,
                    direction,
                )),
            ));
            assert_eq!(tracks.matches(mark).count(), 2, "track edge feedback");

            let files = text_of(render_file_drag_feedback(
                &state,
                &layout,
                100,
                24,
                0,
                ui::DragFeedback::Scrolling(crate::app::Pane::Files, direction),
            ));
            assert_eq!(files.matches(mark).count(), 1, "file edge feedback");
        }

        let tracks = text_of(render_view(
            &state,
            &layout,
            100,
            24,
            2,
            0,
            Focus::Tracks,
            Some(ui::DragFeedback::Blocked(
                crate::app::Pane::Tracks,
                crate::app::Direction::Down,
            )),
        ));
        let files = text_of(render_file_drag_feedback(
            &state,
            &layout,
            100,
            24,
            0,
            ui::DragFeedback::Blocked(crate::app::Pane::Files, crate::app::Direction::Down),
        ));
        assert_eq!(tracks.matches('×').count(), 2, "blocked track drag");
        assert_eq!(files.matches('×').count(), 1, "blocked file drag");
    }

    /// The golden frames record symbols and discard styling, so this is the only
    /// place the marks' colours can be checked.
    ///
    /// It asks the cell beside each mark rather than naming a colour, and that is
    /// the point of it. The version before this one named `theme.dim()` for the
    /// up-mark, on the belief that the rule under the column captions stays grey
    /// while the border follows focus. The rule follows focus too -- `ui::rule`
    /// has always drawn it in the accent -- so what this test pinned was the bug:
    /// four grey arrowheads in the focused tracks pane's cyan rule, which is what
    /// you saw on scrolling into the tags table. A test that names a colour can
    /// only agree or disagree with one place; comparing against the line makes it
    /// answer the question its own name asks.
    /// Nothing the cursor lands on is faded by the row it lands in.
    ///
    /// `DIM` is a foreground treatment: it is applied last, deliberately, so it
    /// survives every foreground a row has chosen. `REVERSED` makes the
    /// foreground into the background. A cell carrying both is one whose block is
    /// being faded and whose text is the band colour underneath -- white-on-grey
    /// at 4.54:1 becoming grey-on-white at roughly 1.94:1, and only roughly,
    /// because SGR 2 is whatever the terminal decides.
    ///
    /// Which made the cursor cell the hardest thing in the table to see, on
    /// precisely the rows worth visiting: the ones that are not being copied, in
    /// both tables -- a track's cells and a tags row's tick.
    ///
    /// Swept rather than sampled. The pair is illegal everywhere, so the question
    /// "is it anywhere" is the whole question, and a test that checked one row
    /// and one column would have missed the tags table, which is where it was
    /// noticed.
    #[test]
    fn no_state_survives_a_cursor_cell() {
        use ratatui::style::Modifier;

        let mut state = sample_state();

        // Something dropped in each table, since the fade is what collides with
        // the cursor and a sample where everything is kept cannot show it.
        for track in state.tracks.iter_mut() {
            if track.is_tags_row() || track.kind == "audio" {
                track.copy = false;
            }
        }

        let layout = Layout::default();
        let rows = crate::app::rows_of(&state, layout.tags);

        // Every cell the cursor can be on, on every row, with the table focused.
        //
        // Focused only. The cell cursor is drawn behind `view.focus ==
        // Focus::Tracks`, so with the properties pane focused there is no cursor
        // cell anywhere on screen to collide with anything -- measured, not
        // assumed: those renders turned up zero reversed cells in eighty-eight
        // frames. Sweeping them too was half the running time of this test spent
        // confirming that nothing is nothing.
        let columns = [
            crate::layout::Column::Copy,
            crate::layout::Column::Name,
            crate::layout::Column::Language,
            crate::layout::Column::Default,
            crate::layout::Column::Forced,
            crate::layout::Column::Enabled,
            crate::layout::Column::Glyph,
            crate::layout::Column::Detail,
        ];

        let mut marked = 0;

        for row in 0..rows.len() {
            for column in columns {
                let buffer = render_view_with_cell(
                    &state,
                    &layout,
                    100,
                    24,
                    row,
                    Focus::Tracks,
                    Some(column),
                );

                for y in 0..buffer.area.height {
                    for x in 0..buffer.area.width {
                        let cell = &buffer[(x, y)];
                        if !cell.modifier.contains(Modifier::REVERSED) {
                            continue;
                        }
                        marked += 1;

                        assert!(
                            !cell.modifier.contains(Modifier::DIM),
                            "the reversed cell at ({x}, {y}) is also faded, on row {row} \
                             with {column:?} under the cursor"
                        );
                    }
                }
            }
        }

        assert!(
            marked > 0,
            "no cursor cell was drawn, so nothing was tested"
        );
    }

    /// The bitrate ladder's rungs stand in the same columns whichever is marked.
    ///
    /// The marker takes a cell either side of the rung it is on, replacing the
    /// padding an unmarked rung carries rather than adding to it. Widening the
    /// marked rung instead would shuffle its neighbours sideways on every
    /// keypress -- the frame-breathing defect one scale down, and the easiest way
    /// for a control built to answer "the keys feel wrong" to feel wrong itself.
    ///
    /// Measured in cells. The chevrons are three bytes each, so byte offsets say
    /// the columns move when they do not, which is what the first run of this
    /// reported.
    #[test]
    fn the_bitrate_ladder_holds_its_columns() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let layout = Layout::default();
        let state = sample_state();

        let mut seen: std::collections::BTreeSet<Vec<usize>> = Default::default();

        for rung in 0..3 {
            let mut app = encoding_app();

            // Down to the bottom of the ladder, then back up it. No journey to
            // the rate: it belongs to whichever codec is chosen.
            for _ in 0..6 {
                app.key_in_encode(KeyCode::Left, KeyModifiers::NONE);
            }
            for _ in 0..rung {
                app.key_in_encode(KeyCode::Right, KeyModifiers::NONE);
            }

            let text = render_mode_to_text(&state, &layout, 100, 24, app.mode());
            let line = text
                .lines()
                .find(|line| line.contains('\u{2039}'))
                .expect("the ladder is on screen");

            let cells: Vec<char> = line.chars().collect();
            let columns: Vec<usize> = ["192", "288", "384"]
                .iter()
                .map(|rung| {
                    let want: Vec<char> = rung.chars().collect();
                    (0..cells.len())
                        .find(|at| cells[*at..].starts_with(&want[..]))
                        .unwrap_or_else(|| panic!("{rung} is on the ladder: {line}"))
                })
                .collect();

            seen.insert(columns);
        }

        assert_eq!(
            seen.len(),
            1,
            "the rungs moved as the marker travelled along them: {seen:?}"
        );
    }

    /// A box with realistic encoders, opened on the sample's audio track.
    fn encoding_app() -> crate::app::App {
        fn encoder(
            name: &str,
            description: &str,
            lossless: bool,
            common: bool,
        ) -> crate::app::Encoder {
            crate::app::Encoder {
                name: Some(name.to_owned()),
                description: description.to_owned(),
                common,
                lossless,
            }
        }

        let state = sample_state();
        let mut app = crate::app::App::new(state.clone());
        app.learn_encoders(crate::app::Encoders::Ready(vec![
            encoder("libopus", "libopus Opus (codec opus)", false, true),
            encoder("flac", "FLAC (Free Lossless Audio Codec)", true, true),
            encoder("aac", "AAC (Advanced Audio Coding)", false, true),
        ]));

        let rows = app.rows().len();
        let at = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|at| app.state.track(at))
                    .is_some_and(|track| track.kind == "audio")
            })
            .expect("an audio track in the sample");

        app.tracks.move_to(at, rows, rows);
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(6),
            bitrate_bps: Some(448_000),
        });
        app
    }

    /// The footer names a key only where pressing it would do something.
    ///
    /// `a` is the case that survives: it widens the encoder list, and a sidecar
    /// that reported nothing beyond its shortlist has nothing for it to do. The
    /// hint bar keeps the same rule for the panes.
    #[test]
    fn the_box_names_a_key_only_where_it_works() {
        let layout = Layout::default();
        let state = sample_state();

        let footer = |app: &crate::app::App| -> String {
            render_mode_to_text(&state, &layout, 100, 24, app.mode())
                .lines()
                .find(|line| line.contains("arrows choose"))
                .expect("a keys row")
                .to_owned()
        };

        // The fixture's encoders are all on the shortlist, so there is nothing
        // to widen to.
        let shortlist_only = encoding_app();
        assert!(
            !footer(&shortlist_only).contains("all codecs"),
            "the widening key is named with nothing behind it: {}",
            footer(&shortlist_only)
        );

        // And the way out is named wherever you are.
        assert!(
            footer(&shortlist_only).contains("esc cancel"),
            "no way out named: {}",
            footer(&shortlist_only)
        );
    }

    /// The re-encode box is the same size whatever it is showing.
    ///
    /// Its width is worked out from what is in it, which is what stops the
    /// descriptions being cut. The trap is that almost everything in it changes
    /// as it is used: walking onto a lossy codec gives the bitrate a value and
    /// the keys row two more entries, `a` widens the list, and stepping the rate
    /// changes the note beside it. Sized from any of those, the frame breathes
    /// under the arrows -- measured, it went between 49 and 68 columns and slid
    /// nine places left and right while nothing but the cursor moved.
    ///
    /// So the measurement is taken against the widest the box could ever be, and
    /// this walks every state to say so. It is the same rule the box already
    /// keeps for its bitrate field, which is drawn even when it does nothing
    /// because "a field that appears and disappears as the list is walked is one
    /// that moves under the hand".
    #[test]
    fn the_re_encode_box_never_changes_size_under_the_cursor() {
        fn encoder(
            name: &str,
            description: &str,
            lossless: bool,
            common: bool,
        ) -> crate::app::Encoder {
            crate::app::Encoder {
                name: Some(name.to_owned()),
                description: description.to_owned(),
                common,
                lossless,
            }
        }

        // Two fixtures, because the width is the largest of several things and a
        // single fixture only ever exercises whichever one wins. With real ffmpeg
        // strings the descriptions are widest; with short ones the bitrate row is,
        // and sizing from the *current* rate rather than the widest rung was
        // invisible until this second list existed.
        //
        // The recorded golden's encoders are "Opus" and "FLAC", which fit
        // anything -- a test built on those would measure nothing at all.
        let long = crate::app::Encoders::Ready(vec![
            encoder("libopus", "libopus Opus (codec opus)", false, true),
            encoder("flac", "FLAC (Free Lossless Audio Codec)", true, true),
            encoder("aac_at", "aac (AudioToolbox) (codec aac)", false, true),
            encoder(
                "libmp3lame",
                "libmp3lame MP3 (MPEG audio layer 3)",
                false,
                true,
            ),
            // The hidden one is the *longest*, deliberately. With a short
            // encoder behind the shortlist, widening the list cannot change the
            // widest row, and a box sized from the shortlist would hold still
            // here for the wrong reason.
            encoder(
                "libtwolame",
                "libtwolame MP2 (MPEG audio layer 2, as the TwoLAME encoder writes it)",
                false,
                false,
            ),
        ]);

        let short = crate::app::Encoders::Ready(vec![
            encoder("opus", "Opus", false, true),
            encoder("flac", "FLAC", true, true),
            encoder("aac", "AAC", false, true),
            encoder("mp3", "MP3", false, false),
        ]);

        for encoders in [long, short] {
            check_the_box_holds_still(encoders);
        }
    }

    fn check_the_box_holds_still(encoders: crate::app::Encoders) {
        use crossterm::event::{KeyCode, KeyModifiers};

        let opened = || {
            let state = sample_state();
            let mut app = crate::app::App::new(state.clone());
            app.learn_encoders(encoders.clone());

            let rows = app.rows().len();
            let at = app
                .rows()
                .iter()
                .position(|row| {
                    row.track()
                        .and_then(|at| app.state.track(at))
                        .is_some_and(|track| track.kind == "audio")
                })
                .expect("an audio track in the sample");

            app.tracks.move_to(at, rows, rows);
            app.act(crate::app::Action::Encode);
            app.open_encode(crate::app::Source {
                channels: Some(6),
                bitrate_bps: Some(448_000),
            });
            app
        };

        let state = sample_state();
        let layout = Layout::default();
        let mut frames: std::collections::BTreeSet<(usize, usize)> = Default::default();

        for all in [false, true] {
            for step in 0..6 {
                let mut app = opened();
                if all {
                    app.widen_encode();
                }
                for _ in 0..step {
                    app.step_encode(true);
                }

                // Both fields, and several rungs of the rate in the second.
                for tab in 0..4 {
                    if tab > 0 {
                        app.key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
                    }
                    if tab > 1 {
                        app.step_encode(true);
                    }

                    let text = render_mode_to_text(&state, &layout, 100, 24, app.mode());
                    let line = text
                        .lines()
                        .find(|line| line.contains("re-encode"))
                        .expect("the box is on screen");

                    // Its own corners, not the pane's behind it: the title names
                    // where to start looking.
                    let cells: Vec<char> = line.chars().collect();
                    let title = line
                        .find("re-encode")
                        .map(|byte| line[..byte].chars().count())
                        .expect("a title");
                    let left = (0..title)
                        .rev()
                        .find(|at| cells[*at] == '┌')
                        .expect("a left corner");
                    let right = (left..cells.len())
                        .find(|at| cells[*at] == '┐')
                        .expect("a right corner");

                    frames.insert((left, right - left + 1));
                }
            }
        }

        assert_eq!(
            frames.len(),
            1,
            "the box changed size or moved as it was used: {frames:?}"
        );
    }

    /// A pane's side frame is one colour from top to bottom, whatever is cut
    /// into it.
    ///
    /// Three things write into a border after the pane has drawn: the scrollbar,
    /// the overflow marks, and the tee that joins a section heading to the frame.
    /// Each used to work out the border's colour for itself, and each was a copy
    /// of `border_style` that had to be kept in step by hand -- the copy in
    /// `overflow_marks` was not, and put grey arrowheads in a lit rule.
    ///
    /// They now stamp the symbol and leave the styling alone, so this holds by
    /// construction. It is asserted anyway, because the next thing drawn into a
    /// border will be written by someone who has not read `stamp`, and a border
    /// that goes two colours is the one outcome nobody notices in a golden.
    ///
    /// The thumb is the exception, and the only one: it is meant to differ from
    /// the line it sits in, which is what makes it findable.
    #[test]
    fn nothing_cut_into_a_frame_changes_its_colour() {
        let state = sample_state();
        let layout = Layout::default();

        // A cursor on a tags row, so the properties pane carries a heading and
        // its tee; scrolled by one, so what overflows carries marks and a thumb.
        let tagged = state
            .tracks
            .iter()
            .position(|track| track.is_tags_row())
            .expect("the sample has one");
        let row = row_of(&state, tagged, &layout);

        // Two heights, because the interesting cuts do not coexist at one. A
        // roomy terminal has the headings and no scrollbar -- `scrollbar` draws
        // nothing when everything fits -- and a short one has the thumb. Written
        // at 24 only, this test passed happily while the scrollbar painted its
        // track a colour of its own, having never drawn one.
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        for height in [18, 24] {
            for focus in [Focus::Tracks, Focus::Files, Focus::Properties] {
                let buffer = render_view(&state, &layout, 100, height, row, 1, focus, None);
                let panes = layout.split(buffer.area);

                for (name, pane) in [
                    ("files", panes.files),
                    ("tracks", Some(panes.tracks)),
                    ("properties", panes.editor),
                ] {
                    let Some(pane) = pane else { continue };

                    // The sides only. The top border carries the title and the
                    // column captions, which are text in a frame rather than frame,
                    // and are meant to read differently.
                    let sides = [pane.x, pane.x + pane.width - 1];
                    let rows = (pane.y + 1)..(pane.y + pane.height - 1);

                    let mut styles: Vec<(u16, u16, String, ratatui::style::Style)> = Vec::new();
                    for x in sides {
                        for y in rows.clone() {
                            let cell = &buffer[(x, y)];
                            seen.insert(cell.symbol().to_owned());

                            // The thumb, which is deliberately not the frame.
                            if cell.symbol() == "║" {
                                continue;
                            }
                            styles.push((x, y, cell.symbol().to_owned(), cell.style()));
                        }
                    }

                    let Some((_, _, _, first)) = styles.first().cloned() else {
                        continue;
                    };
                    for (x, y, symbol, style) in &styles {
                        assert_eq!(
                        *style, first,
                        "the {symbol:?} at ({x}, {y}) is a different colour from the rest of the {name} pane's frame, \
                         at {height} rows with {focus:?} focused"
                    );
                    }
                }
            }
        }

        // The cuts this is about were actually drawn. Without this the test is
        // an assertion that plain borders are plain, which nothing threatens.
        for cut in ["║", "├"] {
            assert!(
                seen.contains(cut),
                "no {cut} was drawn, so nothing was tested: {seen:?}"
            );
        }
    }

    #[test]
    fn each_overflow_mark_takes_the_colour_of_the_line_it_interrupts() {
        let state = sample_state();
        let layout = Layout::default();

        // Scrolled by one: far enough that rows are hidden above, not so far that
        // none are left below, so one frame carries both marks -- the up on the
        // rule under the captions, the down in the bottom border.
        let buffer = render_scrolled(&state, &layout, 100, 18, 1, 1);

        let mut seen = std::collections::BTreeSet::new();

        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let mark = &buffer[(x, y)];
                if !matches!(mark.symbol(), "⌃" | "⌄") {
                    continue;
                }
                seen.insert(mark.symbol().to_owned());

                // A run of four, centred, with clear line either side -- so the
                // first cell before the run is the line it was stamped into.
                let line = &buffer[(x - 1, y)];
                if matches!(line.symbol(), "⌃" | "⌄") {
                    continue;
                }

                assert_eq!(
                    mark.style(),
                    line.style(),
                    "the {} at ({x}, {y}) does not wear the {:?} it interrupts",
                    mark.symbol(),
                    line.symbol()
                );
            }
        }

        assert_eq!(seen.len(), 2, "one frame should carry both marks: {seen:?}");
    }

    /// The rendered frame as lines of characters, for asking where something is.
    fn characters(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_captions_do_not_move_when_a_scan_starts() {
        // The spinner used to be appended to the size caption's *text*, so it went
        // through the placement pass: "size" grew by two characters when a scan
        // started, every caption on the row shifted to make room, and they shifted
        // back when it ended. A row of headings that moves while you are reading it is
        // worse than no spinner.
        //
        // It sits in the blank after the caption now, so the placement is the same
        // either way. Asserted as "the same", which is the whole claim.
        let state = sample_state();
        let file = state.files.first().expect("a file").id.clone();
        let layout = Layout::default();

        // Wide enough that the size column is on screen: it is the anchor, and below
        // about a hundred and twenty the table drops it and shows no spinner at all --
        // the files pane has its own, per file, which is where a scan is visible then.
        for width in [120u16, 140, 160] {
            let still = characters(&render_view_measuring(
                &state,
                &layout,
                width,
                30,
                0,
                0,
                Focus::Tracks,
                None,
                None,
                Vec::new(),
            ));
            let scanning = characters(&render_view_measuring(
                &state,
                &layout,
                width,
                30,
                0,
                0,
                Focus::Tracks,
                None,
                None,
                vec![file.clone()],
            ));

            let captions = |rows: &[String]| {
                rows.iter()
                    .find(|line| line.contains("codec") && line.contains("lang"))
                    .expect("the captions row")
                    .clone()
            };

            let (before, during) = (captions(&still), captions(&scanning));

            // The spinner is somewhere on the row during a scan and nowhere before it.
            assert_ne!(
                before, during,
                "no spinner appeared at {width} columns, so this proves nothing"
            );

            // And every caption is where it was: the same row with the spinner blanked
            // back out is the row without it.
            let blanked: String = during
                .chars()
                .map(|glyph| if crate::ui::spinner_frame(0).starts_with(glyph) || "\u{283f}\u{287f}\u{28bf}\u{28fb}\u{28fd}\u{28fe}\u{28f7}\u{28ef}\u{28df}\u{287f}".contains(glyph) { ' ' } else { glyph })
                .collect();

            assert_eq!(
                blanked.trim_end(),
                before.trim_end(),
                "the captions moved when a scan started, at {width} columns\n{before}\n{during}"
            );
        }
    }

    #[test]
    fn the_cursor_band_reaches_the_edge_of_its_pane_on_every_kind_of_row() {
        // The band says "this is the row you are on", and one that stops short says it
        // about part of a row. A tags row's band was two cells shy of the border while
        // a track's reached it, because the tags line's fixed width was written down
        // as 12 -- right only while the table above spends six columns on its grip and
        // copy cells, and it spends four.
        //
        // Not catchable by a golden, and that is the point of putting it here:
        // `render_to_text` throws styling away, so a band is invisible to every
        // recorded frame. Two colour regressions reached commits the same way.
        use crate::layout::TagsTreatment;

        let state = sample_state();
        let layout = Layout {
            tags: TagsTreatment::Stacked,
            ..Layout::default()
        };
        let rows = crate::app::rows_of(&state, TagsTreatment::Stacked);

        let kinds = [
            (
                "a track",
                rows.iter()
                    .position(|row| matches!(row, crate::app::Row::Stream(_))),
            ),
            (
                "a tags row",
                rows.iter()
                    .position(|row| matches!(row, crate::app::Row::Tags(_))),
            ),
        ];

        // Tall enough that the tags section is on screen at every width: at
        // twenty-two rows the tags rows are below the fold on a narrow terminal, and
        // a band nobody can see is not the thing being claimed about.
        for width in [80u16, 100, 120] {
            let mut widths = Vec::new();

            for (what, at) in kinds {
                let at = at.unwrap_or_else(|| panic!("the sample should have {what}"));
                let buffer = render_scrolled(&state, &layout, width, 34, at, 0);

                // The band is the one long unbroken run of coloured background.
                let band = (0..buffer.area.height)
                    .filter_map(|y| {
                        let lit: Vec<u16> = (0..buffer.area.width)
                            .filter(|x| {
                                !matches!(
                                    buffer[(*x, y)].style().bg,
                                    Some(ratatui::style::Color::Reset) | None
                                )
                            })
                            .collect();

                        let unbroken = lit.len() >= 40
                            && ((lit[lit.len() - 1] - lit[0]) as usize + 1 == lit.len());
                        unbroken.then_some(lit.len())
                    })
                    .max()
                    .unwrap_or_else(|| panic!("no cursor band on {what} at {width} columns"));

                widths.push((what, band));
            }

            let (_, track) = widths[0];
            let (what, tags) = widths[1];

            assert_eq!(
                tags, track,
                "{what}'s band is {tags} cells where a track's is {track}, at {width} columns"
            );
        }
    }

    #[test]
    fn a_thumb_is_one_run_of_cells_and_never_touches_a_border() {
        // Written to answer a ghost: a stray thumb cell was seen sitting on the
        // bottom border of the tracks pane after scrolling, and the first
        // question is whether we drew it. We do not -- and this is what says so
        // whenever it is asked again, rather than the question being re-derived.
        //
        // Two laws, and each one is a real failure if broken. A thumb outside the
        // rows it measures is a mark on the frame; a thumb in two pieces is two
        // answers to "where am I in this list". The way to get either is a caller
        // passing a row count that is not the pane's own -- the bar's rectangle is
        // built from that number, so it is the one thing `ui::scrollbar` cannot
        // check for itself.
        let state = sample_state();
        let mut seen = 0;

        for tags in [
            TagsTreatment::Rows,
            TagsTreatment::Sub,
            TagsTreatment::Stacked,
        ] {
            for header in [HeaderStyle::Rule, HeaderStyle::Underline, HeaderStyle::Bare] {
                let layout = Layout {
                    tracks_header: header,
                    tags,
                    ..Layout::default()
                };
                let total = crate::app::rows_of(&state, tags).len();

                // Two sizes each, chosen for the shapes they make rather than for
                // coverage by volume: a pane too short to hold its list, and one wide
                // enough for every column. The suite runs on every change.
                for height in [10u16, 20] {
                    for width in [60u16, 130] {
                        for offset in 0..total {
                            let buffer = render_scrolled(
                                &state,
                                &layout,
                                width,
                                height,
                                offset.min(total - 1),
                                offset,
                            );
                            let panes = layout
                                .fitted(&state)
                                .split(ratatui::layout::Rect::new(0, 0, width, height));

                            for (name, area) in
                                [("tracks", Some(panes.tracks)), ("files", panes.files)]
                            {
                                let Some(area) = area else { continue };
                                if area.height < 3 || area.width < 2 {
                                    continue;
                                }

                                let x = area.x + area.width - 1;
                                let thumb: Vec<u16> = (area.y..area.y + area.height)
                                    .filter(|&y| buffer[(x, y)].symbol() == "\u{2551}")
                                    .collect();

                                let (Some(&first), Some(&last)) = (thumb.first(), thumb.last())
                                else {
                                    continue;
                                };
                                seen += 1;

                                let where_ = format!(
                                    "{name} {width}x{height} {header:?} {tags:?} offset {offset}"
                                );
                                assert_eq!(
                                    thumb.len() as u16,
                                    last - first + 1,
                                    "{where_}: the thumb is in pieces at {thumb:?}"
                                );
                                assert!(first > area.y, "{where_}: a thumb cell on the top border");
                                assert!(
                                    last < area.y + area.height - 1,
                                    "{where_}: a thumb cell on the bottom border"
                                );
                            }
                        }
                    }
                }
            }
        }

        assert!(
            seen > 200,
            "only {seen} scrollbars were drawn -- this stopped covering anything"
        );
    }

    /// A state whose one file lives in `directory`, with the open field over it.
    ///
    /// It touches the filesystem because the box does: what it lists is what is
    /// there, which is also why it had no picture until it grew a bug.
    fn opened_over(directory: &std::path::Path) -> (State, crate::app::Opening) {
        opened_knowing(directory, std::collections::HashSet::new())
    }

    /// The same, with the core's answer about what it reads.
    fn opened_knowing(
        directory: &std::path::Path,
        media: std::collections::HashSet<String>,
    ) -> (State, crate::app::Opening) {
        for name in [
            "A.mkv",
            "B.mka",
            "C.srt",
            // A release name, for the elision: longer than any box, and the part
            // that says what it is lives at the end.
            "Show.S01E01.2160p.WEB-DL.DDP5.1.Atmos.HDR.HEVC-GROUP.eng.forced.srt",
        ] {
            std::fs::write(directory.join(name), []).expect("a fixture file");
        }

        let state: State = serde_json::from_str(&format!(
            r#"{{"global":{{}},"files":[{{"id":"f0","fileName":"{}/A.mkv"}}],"tracks":[]}}"#,
            directory.display()
        ))
        .expect("the fixture should parse");

        let mut application = crate::app::App::starting_from(
            state.clone(),
            Some(format!("{}/", directory.display())),
        );
        application.knows_media(media);
        application.act(crate::app::Action::Open);
        let field = application
            .mode()
            .opening()
            .expect("the field should be open")
            .clone();

        (state, field)
    }

    #[test]
    fn the_open_box_ends_on_its_keys_and_not_on_a_blank() {
        // The box counted its height in one place -- `listed + 5` -- and pushed its
        // lines in another, and the two disagreed by one. The frame clipped the
        // last line, which is the footer, so the box ended on the blank above it:
        // an empty row at the bottom, and no keys named anywhere in a box whose
        // whole job is to say what enter will do.
        let directory = std::env::temp_dir().join(format!("mtx-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");

        let (state, listing) = opened_over(&directory);

        // And the same field with nothing to list, typed until it matches nothing.
        let empty = {
            let mut application = crate::app::App::starting_from(
                state.clone(),
                // Root is the one listing with no parent row, so an unmatched
                // prefix still exercises the renderer's genuinely empty shape.
                Some("/".to_owned()),
            );
            application.act(crate::app::Action::Open);
            for character in "zzzz-not-here".chars() {
                application.key_in_opening(
                    crossterm::event::KeyCode::Char(character),
                    crossterm::event::KeyModifiers::NONE,
                );
            }
            application.mode().opening().expect("still open").clone()
        };

        let area = ratatui::layout::Rect::new(0, 0, 80, 24);
        let layout = Layout::default();
        let footers = [("a list", &listing), ("nothing to list", &empty)].map(|(what, field)| {
            let text = characters(&render_opening(
                &state,
                &layout,
                area.width,
                area.height,
                field,
            ));

            let footer = text
                .iter()
                .position(|line| line.contains("esc cancel"))
                .unwrap_or_else(|| {
                    panic!("{what}: the box names no keys at all:\n{}", text.join("\n"))
                });

            // The row under the footer is the frame, which is what says the footer
            // was the last line and not merely present somewhere above the fold.
            let below = &text[footer + 1];
            assert!(
                below.contains('\u{2570}') || below.contains('\u{2518}'),
                "{what}: something sits between the keys and the frame:\n{below}"
            );
            if field.matches().is_empty() {
                let message = text
                    .iter()
                    .position(|line| line.contains("nothing here by that name"))
                    .expect("an empty list message");
                assert_eq!(
                    crate::ui::open::hit(area, layout.borders, field, &state, 40, message as u16),
                    Some(None)
                );
            }
            footer
        });
        assert_eq!(footers[0], footers[1]);

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_open_box_stays_in_place_during_navigation_and_filtering() {
        use crate::app::{Action, App, Opening};
        use crossterm::event::{KeyCode, KeyModifiers};
        use ratatui::layout::Rect;

        let root = tempfile::tempdir().expect("a temporary directory");
        let busy = root.path().join("busy");
        std::fs::create_dir(&busy).expect("a busy directory");
        std::fs::create_dir(root.path().join("empty")).expect("an empty directory");
        for index in 0..30 {
            std::fs::write(busy.join(format!("take-{index:02}.mkv")), []).expect("a fixture file");
        }
        let state = sample_state();
        let mut app =
            App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
        app.act(Action::Open);

        let area = Rect::new(0, 0, 80, 24);
        let layout = Layout::default();
        let directory_name = format!("{}/", root.path().file_name().unwrap().to_string_lossy());
        let positions = |field: &Opening| {
            let text = characters(&render_opening(
                &state,
                &layout,
                area.width,
                area.height,
                field,
            ));
            let row = |text_on_row: &str| {
                text.iter()
                    .position(|line| line.contains(text_on_row))
                    .unwrap_or_else(|| panic!("no {text_on_row:?} in:\n{}", text.join("\n")))
            };
            [
                row(" open "),
                row(&directory_name),
                row("../"),
                row("esc cancel"),
            ]
        };
        let initial = positions(app.opening().expect("the open box"));

        for (directory, matches) in [
            ("busy", 31),
            ("..", 3),
            ("empty", 1),
            ("..", 3),
            ("busy", 31),
        ] {
            let field = app.opening().expect("the open box");
            let index = field
                .matches()
                .iter()
                .position(|entry| entry.directory && entry.name == directory)
                .expect("a directory to enter");
            assert!(app.point_in_opening(index));
            assert!(
                app.key_in_opening(KeyCode::Enter, KeyModifiers::NONE)
                    .is_none()
            );
            let field = app.opening().expect("the open box");
            assert_eq!(field.matches().len(), matches);
            assert_eq!(positions(field), initial, "after entering {directory}");
        }

        app.key_in_opening(KeyCode::Char('z'), KeyModifiers::NONE);
        let filtered = app.opening().expect("the filtered list");
        assert_eq!(filtered.matches().len(), 1, "only the parent entry");
        assert_eq!(positions(filtered), initial);
        assert_eq!(
            crate::ui::open::hit(
                area,
                layout.borders,
                filtered,
                &state,
                40,
                initial[2] as u16 + 1
            ),
            Some(None),
            "a click below the entries lands inside the box"
        );
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        let restored = app.opening().expect("the restored list");
        assert_eq!(restored.matches().len(), 31);
        assert_eq!(positions(restored), initial);
    }

    /// A question is a box, where the thing it is about was.
    ///
    /// It was a row in the status bar -- the row that reports what has already
    /// happened -- and it appeared at the moment the box that raised it closed,
    /// so a question about something not yet done read as a report of something
    /// done. It replaces that box rather than stacking on it: `Mode` holds one
    /// surface at a time.
    #[test]
    fn a_question_is_asked_in_a_box_of_its_own() {
        let state = sample_state();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::write(root.path().join("done.mkv"), "x").expect("an existing output");
        let mut state = state.clone();
        state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::EditDestination);
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(
                crossterm::event::KeyCode::Backspace,
                crossterm::event::KeyModifiers::NONE,
            );
        }
        for c in "done.mkv".chars() {
            app.key_in_saving(
                crossterm::event::KeyCode::Char(c),
                crossterm::event::KeyModifiers::NONE,
            );
        }
        app.key_in_saving(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        let confirm = app.mode().confirming().expect("a question").clone();
        assert!(
            app.mode().saving().is_none(),
            "the box that raised the question is still open under it"
        );

        let text = characters(&render_confirm(
            &state,
            &Layout::default(),
            100,
            26,
            &confirm,
        ));
        let box_line = |wanted: &str| {
            text.iter()
                .find(|line| line.contains(wanted))
                .unwrap_or_else(|| panic!("no {wanted} in:\n{}", text.join("\n")))
                .clone()
        };

        box_line("confirm");
        box_line("already exists");

        // The answers are drawn as buttons that name their keys. Enter is not
        // one of them and deliberately never will be -- the question arrives
        // after an Enter, so binding a second would make replacing a whole
        // configuration one habitual double press.
        let buttons = box_line("[ y  yes ]");
        assert!(buttons.contains("[ n  no ]"), "{buttons}");
        // The box's own rows, not the whole frame: the bar behind it says
        // "enter change" about the table, which is not this box offering one.
        let top = text
            .iter()
            .position(|line| line.contains(" confirm "))
            .expect("the box");
        let inside: Vec<&String> = text[top..]
            .iter()
            .take_while(|line| !line.contains('\u{2514}'))
            .collect();
        assert!(
            !inside.iter().any(|line| line.contains("enter")),
            "the question offers enter:\n{}",
            text.join("\n")
        );

        // And the bar no longer carries it.
        let bar = text.last().expect("a bar");
        assert!(!bar.contains("already exists"), "{bar}");
    }

    #[test]
    fn the_save_box_has_an_explicit_save_action_and_parent_directory() {
        let state = sample_state();
        let mut application = crate::app::App::new(state.clone());
        application.act(crate::app::Action::Save);
        let field = application.mode().saving().expect("save is open");
        let text = characters(&render_saving(&state, &Layout::default(), 80, 24, field));

        assert!(
            text.iter().any(|line| line.contains("save configuration")),
            "the title does not distinguish save from open:\n{}",
            text.join("\n")
        );
        assert!(
            text.iter().any(|line| line.contains(" Save ")),
            "the box has no save action:\n{}",
            text.join("\n")
        );
        assert!(
            text.iter().any(|line| line.contains("../")),
            "the box has no parent directory:\n{}",
            text.join("\n")
        );
        // One activation model. `tab` appears in the footer now, but as movement
        // between the field, the list and the buttons -- it is not a second way
        // to activate, which is the thing this has always been guarding.
        let footer = text
            .iter()
            .find(|line| line.contains("enter activate"))
            .unwrap_or_else(|| panic!("the box names no activation key:\n{}", text.join("\n")));
        assert!(
            footer.contains("arrows, tab move"),
            "tab is offered without saying it only moves:\n{footer}"
        );
    }

    #[test]
    fn saving_buttons_stay_in_place_as_directory_errors_appear_and_clear() {
        use crate::app::{Action, App, Saving};
        use crossterm::event::{KeyCode, KeyModifiers};
        use ratatui::layout::Rect;

        let layout = Layout::default();
        for (action, title, button) in [
            (Action::Save, "save configuration", "[ Save ]"),
            (
                Action::EditDestination,
                " destination ",
                "[ Use destination ]",
            ),
        ] {
            let root = tempfile::tempdir().expect("a temporary directory");
            let empty = root.path().join("empty");
            std::fs::create_dir(&empty).expect("an empty directory");
            for name in ["a.mtxcfg", "b.mtxcfg", "a.mkv", "b.mkv"] {
                std::fs::write(root.path().join(name), []).expect("a fixture file");
            }
            let mut state = sample_state();
            state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();
            let mut app =
                App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
            app.act(action);

            let positions = |field: &Saving| {
                let area = Rect::new(0, 0, 80, 24);
                let text = characters(&render_saving(
                    &state,
                    &layout,
                    area.width,
                    area.height,
                    field,
                ));
                let row = |wanted: &str| {
                    text.iter()
                        .position(|line| line.contains(wanted))
                        .unwrap_or_else(|| panic!("no {wanted:?} in:\n{}", text.join("\n")))
                };
                let button_y = row(button);
                let button_x = column_of(&text[button_y], button).expect("the button column");
                assert_eq!(
                    crate::ui::save::hit(
                        area,
                        layout.borders,
                        field,
                        button_x as u16,
                        button_y as u16
                    ),
                    Some(Some(field.save_at()))
                );
                assert_eq!(
                    text[button_y - 1].contains("directory does not exist"),
                    field.directory_error().is_some()
                );
                [row(title), button_y, row("esc cancel")]
            };
            let initial = positions(app.saving().expect("a save box"));

            assert!(app.point_in_saving(1));
            assert!(
                app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE)
                    .is_none()
            );
            assert_eq!(
                positions(app.saving().expect("the empty directory")),
                initial
            );

            std::fs::remove_dir(&empty).expect("remove the directory being listed");
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
            let field = app.saving().expect("the missing directory");
            assert_eq!(field.directory_error(), Some("directory does not exist"));
            assert_eq!(positions(field), initial);

            std::fs::create_dir(&empty).expect("restore the directory");
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
            let field = app.saving().expect("the restored directory");
            assert_eq!(field.directory_error(), None);
            assert_eq!(positions(field), initial);
        }
    }

    /// Labelled values share one column, taken from the widest label.
    ///
    /// Indenting each value by its own label put the new-directory sub-box's
    /// pair -- `in` and `directory name` -- eleven cells apart, so the directory
    /// you were creating in and the name you were typing did not line up.
    #[test]
    fn the_new_directory_box_lines_its_two_values_up() {
        use crossterm::event::{KeyCode, KeyModifiers};

        // A directory that exists: creating one inside a directory that does not
        // is refused, and the sub-box this is about would never open.
        let root = tempfile::tempdir().expect("a temporary parent");
        let mut state = sample_state();
        state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();

        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::EditDestination);
        app.key_in_saving(KeyCode::F(7), KeyModifiers::NONE);
        for character in "finished".chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }

        let field = app.saving().expect("the new-directory sub-box");
        let text = characters(&render_saving(&state, &Layout::default(), 100, 30, field));

        // Counted in characters throughout: the frame behind the box is full of
        // multi-byte glyphs, so a byte offset into one of these lines is not the
        // column the eye sees.
        let column = |label: &str| {
            let anchor = format!("│ {label}");
            let line = text
                .iter()
                .find(|line| line.contains(&anchor))
                .unwrap_or_else(|| panic!("no {label} row:\n{}", text.join("\n")));
            let cells: Vec<char> = line.chars().collect();
            let after = line
                .char_indices()
                .position(|(at, _)| line[at..].starts_with(&anchor))
                .expect("the label")
                + anchor.chars().count();
            (after..cells.len())
                .find(|at| !cells[*at].is_whitespace())
                .expect("a value after the label")
        };

        assert_eq!(
            column("in"),
            column("directory name"),
            "the two values start in different columns:\n{}",
            text.join("\n")
        );
        assert!(
            !text.iter().any(|line| line.contains("space mark")),
            "saving offered open's multi-file control:\n{}",
            text.join("\n")
        );
    }

    #[test]
    fn a_marked_file_is_ticked_and_counted() {
        // The count is the only place the box says how many enter would take, and
        // the tick is the only place it says which. Both belong to the same
        // keystroke, so they are checked together on a rendered frame.
        let directory = std::env::temp_dir().join(format!("mtx-open-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        for name in ["Show.part1.mkv", "Show.part2.mkv"] {
            std::fs::write(directory.join(name), []).expect("a fixture file");
        }

        let state: State = serde_json::from_str(&format!(
            r#"{{"global":{{}},"files":[{{"id":"f0","fileName":"{}/Show.part1.mkv"}}],"tracks":[]}}"#,
            directory.display()
        ))
        .expect("the fixture should parse");

        let mut application = crate::app::App::starting_from(
            state.clone(),
            Some(format!("{}/", directory.display())),
        );
        application.act(crate::app::Action::Open);

        // Nothing marked: no ticks, and the footer offers the key instead of a
        // count.
        let field = application.mode().opening().expect("open").clone();
        let text = characters(&render_opening(&state, &Layout::default(), 80, 24, &field));
        assert!(
            text.iter().any(|line| line.contains("space mark")),
            "the key is not offered"
        );
        assert!(
            !text.iter().any(|line| line.contains('\u{2713}')),
            "something is ticked already"
        );

        // The parent-directory row is first. Move to the first actual file;
        // space on a directory deliberately does not mark it.
        application.step_opening(true);
        application.key_in_opening(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        );

        let field = application.mode().opening().expect("open").clone();
        let text = characters(&render_opening(&state, &Layout::default(), 80, 24, &field));

        let ticked: Vec<&String> = text
            .iter()
            .filter(|line| line.contains('\u{2713}'))
            .collect();
        assert_eq!(ticked.len(), 1, "expected exactly one tick: {ticked:#?}");
        assert!(
            ticked[0].contains("Show.part1.mkv"),
            "the tick is on the wrong row: {}",
            ticked[0]
        );

        assert!(
            text.iter()
                .any(|line| line.contains("1 marked") && line.contains("esc clear")),
            "the count and what esc now means are not both said:\n{}",
            text.join("\n")
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn what_the_core_cannot_read_is_quieter_but_still_there() {
        // One grey for both a directory and a file the core does not read, and no
        // colour of its own: the box should not become a paintbox, and a directory
        // is told from a text file by its slash rather than by its shade.
        let directory = std::env::temp_dir().join(format!("mtx-open-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        for name in ["Show.mkv", "notes.txt"] {
            std::fs::write(directory.join(name), []).expect("a fixture file");
        }

        let theme = Theme::dark();
        let media: std::collections::HashSet<String> =
            ["mkv"].iter().map(|e| e.to_string()).collect();
        let (state, field) = opened_knowing(&directory, media);
        let buffer = render_opening(&state, &Layout::default(), 80, 24, &field);
        let text = characters(&buffer);

        let colour_of = |needle: &str| -> Option<ratatui::style::Color> {
            let row = text
                .iter()
                .position(|line| line.contains(needle))
                .expect("the entry");
            let at = column_of(&text[row], needle).expect("its name") as u16;

            buffer[(at, row as u16)].style().fg
        };

        // The highlighted entry wears the picker's own "this is what enter takes",
        // so the comparison is between the two that are not chosen. Directories sort
        // first and the field opens on the first entry, so neither of these is it.
        assert_eq!(
            colour_of("Show.mkv"),
            Some(theme.text),
            "a file the core reads should be at full strength"
        );
        assert_eq!(
            colour_of("notes.txt"),
            theme.dim().fg,
            "a file it cannot read should be dimmed"
        );
        assert_ne!(
            colour_of("notes.txt"),
            colour_of("Show.mkv"),
            "the two read alike"
        );

        // Dimmed, not hidden: the mark is a hint and the core is what refuses.
        assert!(
            text.iter().any(|line| line.contains("notes.txt")),
            "it was filtered out rather than dimmed"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_listed_name_keeps_its_extension() {
        // Cut at the end -- which is what this did -- a release name loses the one
        // part of it that says what the file is: `…DDP5.1.Atmos.HDR.HEVC-G` could
        // be the video, its subtitles or a directory of both. Elided in the middle,
        // the answer survives at the width the box actually has.
        let directory = std::env::temp_dir().join(format!("mtx-open-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");

        let (state, field) = opened_over(&directory);
        let text = characters(&render_opening(&state, &Layout::default(), 52, 24, &field));

        let listed = text
            .iter()
            .find(|line| line.contains("Show.S01E01"))
            .expect("the release name");

        assert!(
            listed.contains('\u{2026}'),
            "nothing was elided, so this is no longer the case being tested:\n{listed}"
        );
        assert!(
            listed.contains("forced.srt"),
            "the end went, which is the end that says what it is:\n{listed}"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_tags_row_says_which_file_too() {
        // The tags table is a second renderer, so the mark had to be added twice --
        // and it was missing here while the table above carried it, which is how a
        // tags row could sit under a file it did not come from and say nothing.
        let state = sample_state();
        let text = characters(&render_scrolled(&state, &Layout::default(), 130, 30, 0, 0));

        let tags: Vec<&String> = text.iter().filter(|line| line.contains("global")).collect();
        assert_eq!(tags.len(), 2, "expected two global-tags rows: {tags:#?}");

        // Beside the glyph, in the blank after it, exactly as the rows above carry
        // it -- and only on the row that is not from the first file.
        let after_the_glyph = |line: &str| -> Option<char> {
            let at = line.chars().position(|character| character == '\u{2317}')?;

            line.chars().nth(at + 1)
        };

        assert_eq!(
            after_the_glyph(tags[0]),
            Some(' '),
            "the first file's tags row is marked: {}",
            tags[0]
        );
        assert_eq!(
            after_the_glyph(tags[1]),
            Some('\u{b3}'),
            "the third file's tags row is not: {}",
            tags[1]
        );
    }

    #[test]
    fn a_row_says_which_file_it_came_from_beside_its_type() {
        // The relation, told on every row at once rather than on the row the
        // cursor happens to be on. It replaced a mark in the files pane -- a
        // pointer in its gutter and the name in the accent, then the name in bold
        // -- which was one fact told loudly on a pane you are not working in, and
        // told differently as the cursor moved.
        let state = sample_state();
        let layout = Layout::default();
        let text = characters(&render_scrolled(&state, &layout, 130, 30, 0, 0));

        // The appended part's video comes from the second file and the
        // commentary from the third, and the mark sits immediately right of the
        // type glyph -- in the blank the table already had there, so it costs no
        // column and moves nothing.
        let after_the_glyph = |needle: &str, glyph: char| -> Option<char> {
            let line = text.iter().find(|line| line.contains(needle))?;
            let at = line.chars().position(|character| character == glyph)?;

            line.chars().nth(at + 1)
        };

        assert_eq!(
            after_the_glyph("\u{21b3}video", '\u{25a3}'),
            Some('\u{b2}'),
            "the appended part is the second file"
        );
        assert_eq!(
            after_the_glyph("Director", '\u{266a}'),
            Some('\u{b3}'),
            "the commentary is the third"
        );

        // And a row from the first file leaves that blank alone, which is what
        // keeps the ordinary case -- one file, or every row from the top one --
        // free of marks entirely.
        let first = text
            .iter()
            .find(|line| line.contains("1920x1080") && !line.contains('\u{21b3}'))
            .expect("the first file's video row");
        let at = first
            .chars()
            .position(|character| character == '\u{25a3}')
            .expect("its glyph");
        assert_eq!(
            first.chars().nth(at + 1),
            Some(' '),
            "the first file was marked: {first}"
        );
    }

    #[test]
    fn a_box_keeps_its_keys_on_a_short_terminal() {
        use crate::app::{Encoder, Encoders};

        let encoders = Encoders::Ready(
            (0..6)
                .map(|n| Encoder {
                    name: Some(format!("enc{n}")),
                    description: format!("encoder {n}"),
                    common: true,
                    lossless: false,
                })
                .collect(),
        );

        let mut app = crate::app::App::new(sample_state());
        app.learn_encoders(encoders);
        let rows = app.rows().len();
        let at = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|t| app.state.track(t))
                    .is_some_and(|t| t.kind == "audio")
            })
            .expect("an audio track");
        app.tracks.move_to(at, rows, rows);
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(2),
            bitrate_bps: Some(448_000),
        });

        // A box owns the keyboard while it is open, so the row naming its keys is
        // the one row it cannot afford to lose. It asked for more rows than the
        // screen had, `placed` clamped the frame, and the paragraph clipped its
        // last line -- which is that row. Below eleven rows the re-encode box had
        // no visible way out.
        //
        // The open box learned this and grew a cap that counts the terminal's
        // rows; this one was left out of it, so the cap is in both now.
        for height in [24u16, 14, 12, 11, 10, 9, 8] {
            let (buffer, _) =
                render_in_mode(&sample_state(), &Layout::default(), 90, height, app.mode());
            let text = characters(&buffer);

            assert!(
                text.iter().any(|line| line.contains("esc cancel")),
                "at {height} rows the box does not say how to leave it:\n{}",
                text.join("\n")
            );
        }
    }

    #[test]
    fn a_dragged_thumb_ends_up_under_the_pointer() {
        // The whole gesture, against the picture: read where the renderer says
        // the bar is, drag its thumb to a row, redraw, and find the thumb there.
        // Everything in between -- the mapping to an offset, the window clamping,
        // the cursor being pulled along, the thumb being placed again -- is what
        // this passes through, and any one of them being out by a row shows here.
        let state = sample_state();
        let layout = Layout {
            tags: TagsTreatment::Rows,
            ..Layout::default()
        };

        // Short, so the list really does scroll.
        let (before, drawn) = render_with_spots(&state, &layout, 100, 14);
        let bar = drawn
            .bars
            .iter()
            .find(|bar| bar.pane == crate::app::Pane::Tracks)
            .expect("a tracks scrollbar");

        // The thumb is drawn where the bar says it is.
        let thumb = bar.thumb();
        let cell = |buffer: &ratatui::buffer::Buffer, row: usize| {
            buffer[(bar.area.x, bar.area.y + row as u16)]
                .symbol()
                .to_owned()
        };

        assert_eq!(
            cell(&before, thumb.start),
            "\u{2551}",
            "the thumb is not where the bar says"
        );
        assert_eq!(
            cell(&before, thumb.end),
            "\u{2502}",
            "the thumb runs past what the bar says"
        );

        // Take it by the top and drag it to the bottom of the track.
        let mut app = crate::app::App::new(state.clone());
        app.tags = layout.tags;
        app.set_viewport(bar.rows, 4, 4, 0);

        let bottom = bar.area.y + bar.area.height - 1;
        app.act(crate::app::Action::ScrollTo(
            crate::app::Pane::Tracks,
            bar.offset_at(bottom, 0),
        ));

        let (after, again) = render_scrolled_with_spots(
            &state,
            &layout,
            100,
            14,
            app.tracks.cursor(),
            app.tracks.offset(),
        );
        let moved = again
            .bars
            .iter()
            .find(|bar| bar.pane == crate::app::Pane::Tracks)
            .expect("a tracks scrollbar");

        assert_eq!(
            moved.thumb().end,
            moved.rows,
            "dragged to the bottom, the thumb stopped at {:?} of {}",
            moved.thumb(),
            moved.rows
        );
        assert_eq!(
            after[(moved.area.x, bottom)].symbol(),
            "\u{2551}",
            "the last cell of the track is not the thumb"
        );
    }

    #[test]
    fn a_hint_can_be_pressed_where_it_is_drawn() {
        // The hints read as buttons, so they are ones. What makes this worth a
        // test is that where they land is not a fixed position: the bar wraps at
        // one width and not another, drops what will not fit, and gives the row
        // to a message when there is one. So the renderer says where it put them
        // and the pointer reads that, rather than the arithmetic existing twice.
        for (width, height) in [(130u16, 24u16), (100, 20), (80, 18)] {
            let (buffer, drawn) =
                render_with_spots(&sample_state(), &Layout::default(), width, height);
            let text = characters(&buffer);

            assert!(
                !drawn.hints.is_empty(),
                "{width}: nothing on the frame can be pressed"
            );

            for spot in &drawn.hints {
                let line = &text[spot.area.y as usize];
                let under: String = line
                    .chars()
                    .skip(spot.area.x as usize)
                    .take(spot.area.width as usize)
                    .collect();

                // Whatever is under a spot is a key and its word -- never blank,
                // never the frame. An off-by-one here is a button that acts when
                // you press the space beside it.
                assert!(
                    !under.trim().is_empty(),
                    "{width}: a spot over blank space at {:?}: {line:?}",
                    spot.area
                );
                assert!(
                    !under.contains('\u{2500}'),
                    "{width}: a spot over the frame at {:?}: {line:?}",
                    spot.area
                );
                assert!(
                    !under.starts_with(' ') && !under.ends_with(' '),
                    "{width}: a spot with slack: {under:?}"
                );
            }

            // And each names one action once: two spots for one key would mean
            // one press doing a thing twice.
            let mut actions: Vec<String> = drawn
                .hints
                .iter()
                .map(|spot| format!("{:?}", spot.action))
                .collect();
            actions.sort();
            let count = actions.len();
            actions.dedup();
            assert_eq!(
                actions.len(),
                count,
                "{width}: the same key is pressable twice"
            );
        }
    }

    #[test]
    fn a_message_row_carries_the_buttons_down_with_it() {
        // A message takes the bar's first row and everything already laid out
        // moves down one. The positions were recorded before that happened, so
        // they have to move too -- otherwise every button is one row above where
        // it looks, and pressing "quit" presses whatever wrapped onto the row
        // below instead.
        let said = Some("something happened".to_owned());
        let (buffer, drawn) = said_with_spots(&sample_state(), &Layout::default(), 100, 20, said);
        let text = characters(&buffer);

        assert!(
            text.iter().any(|line| line.contains("something happened")),
            "the fixture said nothing"
        );
        assert!(!drawn.hints.is_empty(), "nothing can be pressed");

        for spot in &drawn.hints {
            let line = &text[spot.area.y as usize];
            let under: String = line
                .chars()
                .skip(spot.area.x as usize)
                .take(spot.area.width as usize)
                .collect();

            assert!(
                !under.contains("something"),
                "a button sits on the message: {under:?}"
            );
            assert!(
                !under.trim().is_empty(),
                "a button sits on blank space: {line:?}"
            );
        }
    }

    #[test]
    fn a_hint_the_bar_did_not_draw_cannot_be_pressed() {
        // The bar drops what will not fit rather than truncating it, and a box
        // takes the whole frame's pointer. Neither may leave a spot behind: a
        // press on nothing that acts is worse than a press that does nothing,
        // because you cannot see what you hit.
        let (_, wide) = render_with_spots(&sample_state(), &Layout::default(), 130, 24);
        let wide = wide.hints;
        let (_, narrow) = render_with_spots(&sample_state(), &Layout::default(), 60, 20);
        let narrow = narrow.hints;

        assert!(
            narrow.len() < wide.len(),
            "a narrow bar offered as many buttons as a wide one"
        );

        // Every spot is inside the frame it was drawn on. The bar shifts its rows
        // down when a message arrives, and a spot that did not shift with them
        // would sit over the message instead of over its key.
        for spot in &narrow {
            assert!(
                spot.area.y < 20,
                "a spot off the bottom of the frame: {:?}",
                spot.area
            );
            assert!(
                spot.area.x + spot.area.width <= 60,
                "a spot off the side: {:?}",
                spot.area
            );
        }
    }

    #[test]
    fn the_open_key_stays_in_the_bar_with_every_other_key() {
        // It was in the files pane's bottom border for a while: free furniture,
        // and columns back for the bar. Taken out again, because the eye does
        // not go to a border for keys -- the bar is where every other one is, and a
        // reader who has not been told looks there and concludes the program cannot
        // open a file. One list, in one place, is the only thing the bar is for.
        let state = sample_state();
        let text = characters(&render_to_buffer(&state, &Layout::default(), 100, 20));

        let bar = text[text.len() - 2..].join(" ");
        assert!(
            bar.contains("o open"),
            "the open key is not in the bar:\n{bar}"
        );

        let files = text
            .iter()
            .position(|line| line.starts_with('\u{2514}'))
            .expect("the files pane's bottom border");
        assert!(
            !text[files].contains("o open"),
            "the open key is in both places:\n{}",
            text[files]
        );
    }

    #[test]
    fn with_no_border_to_draw_it_in_the_open_key_stays_in_the_bar() {
        // The one layout with nowhere else to put it. A key advertised in neither
        // place is a key nobody finds, so the bar keeps it -- which means the
        // pane and the bar must agree about which one is drawing, from one
        // answer rather than two.
        let bare = Layout {
            borders: BorderStyle::None,
            gutter: 1,
            files_height: 4,
            ..Layout::default()
        };
        let text = characters(&render_to_buffer(&sample_state(), &bare, 100, 20));
        let bar = text[text.len() - 2..].join(" ");

        assert!(
            bar.contains("o open"),
            "the open key is nowhere:\n{}",
            text.join("\n")
        );
    }

    #[test]
    fn a_click_in_the_open_box_lands_on_the_name_it_is_over() {
        // The pointer did nothing in a box at all: while one is on screen the
        // panes behind it are not what is under the pointer, so every click was
        // refused. Refusing is right for the table; it is not right for the box,
        // which is a list of names asking to be picked.
        //
        // The join this test is for: the row a name is *drawn* on has to be the
        // row the box's hit test *reads* it from. Both come out of the same
        // geometry -- where the box lands, how tall it is, how many entries fit --
        // and this is what says they still agree.
        let directory = std::env::temp_dir().join(format!("mtx-open-click-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a scratch directory");

        let (state, field) = opened_over(&directory);
        let area = ratatui::layout::Rect::new(0, 0, 80, 24);
        let layout = Layout::default();
        let text = characters(&render_opening(
            &state,
            &layout,
            area.width,
            area.height,
            &field,
        ));

        for wanted in ["../", "A.mkv", "B.mka", "C.srt"] {
            // The last one: `A.mkv` is also the file already open, listed in the
            // pane the box is drawn over.
            let y = text
                .iter()
                .rposition(|line| line.contains(wanted))
                .unwrap_or_else(|| panic!("no row for {wanted}"));
            let x = column_of(&text[y], wanted).expect("the name's column") as u16;

            let landed = crate::ui::open::hit(area, layout.borders, &field, &state, x, y as u16)
                .unwrap_or_else(|| panic!("{wanted} is on a row the box says is outside it"));
            let entry = landed
                .unwrap_or_else(|| panic!("{wanted} is on a row the box says is not an entry"));

            assert_eq!(
                field.matches()[entry].shown(),
                wanted,
                "the click landed on {:?} rather than {wanted}",
                field.matches()[entry].shown()
            );
        }

        // And only those rows. The typed path, the blanks, the footer and the
        // frame are all inside the box and none of them is an entry -- said as a
        // set rather than row by row, so a list that shifted by one would have to
        // shift the names with it to stay passing.
        let names: Vec<u16> = (0..area.height)
            .filter(|y| {
                let line = &text[*y as usize];
                ["../", "A.mkv", "B.mka", "C.srt", "GROUP.eng.forced.srt"]
                    .iter()
                    .any(|name| line.contains(name))
            })
            .filter(|y| *y > 2) // not the files pane above, which lists A.mkv too
            .collect();

        let entries: Vec<u16> = (0..area.height)
            .filter(|y| {
                matches!(
                    crate::ui::open::hit(area, layout.borders, &field, &state, 40, *y),
                    Some(Some(_))
                )
            })
            .collect();

        assert_eq!(
            entries, names,
            "the rows read as entries are not the rows names are drawn on"
        );

        // And outside is outside: a click beside the box is not a click on its
        // first entry, and it is not one on the table behind it either.
        assert_eq!(
            crate::ui::open::hit(area, layout.borders, &field, &state, 0, 0),
            None,
            "the corner of the screen was inside the box"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_click_in_a_scrolled_open_box_counts_from_the_window() {
        let directory = tempfile::tempdir().expect("a temporary directory");
        for index in 0..30 {
            std::fs::write(directory.path().join(format!("take-{index:02}.mkv")), [])
                .expect("a fixture file");
        }

        let state = sample_state();
        let mut application = crate::app::App::starting_from(
            state.clone(),
            Some(format!("{}/", directory.path().display())),
        );
        application.act(crate::app::Action::Open);

        for _ in 0..30 {
            application.step_opening(true);
        }

        let field = application.opening().expect("still open");
        assert_eq!(
            field.chosen().map(|entry| entry.name.as_str()),
            Some("take-29.mkv")
        );

        // The last row of the list is the entry the cursor is on, and a click
        // there has to name *that* entry rather than the one at the same distance
        // from the top of the list.
        let layout = Layout::default();
        let chosen = field.matches()[field.at()].shown();
        for (height, borders, visible) in [
            (30, layout.borders, 18),
            (24, layout.borders, 17),
            (8, layout.borders, 4),
            (8, crate::layout::BorderStyle::None, 5),
        ] {
            let area = ratatui::layout::Rect::new(0, 0, 80, height);
            let layout = Layout {
                borders,
                ..layout.clone()
            };
            let text = characters(&render_opening(
                &state,
                &layout,
                area.width,
                area.height,
                field,
            ));
            assert_eq!(
                text.iter().filter(|line| line.contains("take-")).count(),
                visible,
                "{height} rows, {borders:?}"
            );
            let y = text
                .iter()
                .rposition(|line| line.contains(&chosen))
                .expect("the chosen row") as u16;

            assert_eq!(
                crate::ui::open::hit(area, borders, field, &state, 40, y),
                Some(Some(field.at())),
                "a click on the chosen row named a different entry:\n{}",
                text.join("\n")
            );

            assert_eq!(
                crate::ui::open::hit(area, borders, field, &state, 40, y - 1),
                Some(Some(field.at() - 1))
            );
            assert!(
                text[y as usize + 1].contains("esc cancel"),
                "{height} rows, {borders:?}:\n{}",
                text.join("\n")
            );
        }
    }

    #[test]
    fn the_tick_that_sticks_to_the_top_is_where_a_click_finds_it() {
        // The tags captions take the pane's header once the section has scrolled
        // past them, and they bring their tick: the one that keeps or drops every
        // tags row. It was drawn there and did nothing, because the header is not
        // a row and the hit test had nothing else to say about it.
        //
        // This is the join between the two: the column the tick is *drawn* in has
        // to be the column a click there is *read* as. Both derive from the copy
        // column, and this is what says they still agree.
        let state = sample_state();
        let layout = Layout {
            tags: TagsTreatment::Stacked,
            ..Layout::default()
        };

        let rows = crate::app::rows_of(&state, layout.tags);
        let captions = rows
            .iter()
            .position(|row| *row == crate::app::Row::TagsCaptions)
            .expect("a captions row");

        // Scrolled one past them, which is the least that sticks them.
        let offset = captions + 1;
        assert!(
            crate::app::tags_captions_stuck(&rows, offset),
            "the fixture does not stick the captions"
        );

        // Short enough that the tags section really does scroll: the renderer
        // clamps the offset to what the pane cannot show, so a tall pane shows
        // everything and nothing ever sticks.
        let area = ratatui::layout::Rect::new(0, 0, 130, 12);
        let buffer = render_scrolled(&state, &layout, area.width, area.height, offset, offset);
        let text = characters(&buffer);

        // The header's caption line: the first line inside the pane's frame.
        let body = crate::ui::inner(&layout, layout.split(area).tracks);
        let line = &text[body.y as usize];

        assert!(
            line.contains("for track"),
            "the header is not the tags captions: {line}"
        );

        let tick = line
            .chars()
            .position(|character| character == '\u{2713}')
            .expect("a tick in the header");
        let landed = crate::mouse::hit(
            &layout,
            area,
            crate::mouse::Offsets::default(),
            tick as u16,
            body.y,
        )
        .expect("the pointer is in a pane");

        assert!(
            landed.header,
            "a click on the caption line was not read as the header"
        );
        assert_eq!(landed.row, None, "the header named a row of the list");
        assert_eq!(
            landed.column,
            Some(crate::layout::Column::Copy),
            "the tick is not in the copy column: {line}"
        );
    }

    #[test]
    fn an_attachment_row_says_what_it_is_and_counts_towards_the_output() {
        // The first version of this row was a nameless three megabytes: the core
        // had never sent attachments at all, so nothing that draws a row had ever
        // been given one, and every cell that reads a *stream* came back empty.
        //
        // Its file name goes in the name column -- two fonts are otherwise
        // "attachment" twice -- and its content type in the detail column, where a
        // chapters row puts its count, because the codec cell is given up so the
        // long type word can run into it.
        let state: State = serde_json::from_str(
            r#"{
              "global": {"destination":"/media/archive/Show.mkv"},
              "files": [{"id":"f0","fileName":"/media/incoming/Show.mkv","container":"Matroska","size":4542975,"properties":{}}],
              "tracks": [
                {"id":"t0","type":"audio","codec":"PCM","copy":true,"file":"f0",
                 "properties":{"tag_number_of_bytes":"960000","audio_channels":2}},
                {"id":"t1","type":"attachment","codec":"font/ttf","name":"subs.ttf","copy":true,"file":"f0",
                 "bytes":3000000,"properties":{}}
              ]
            }"#,
        )
        .expect("the fixture should deserialise");

        let text = characters(&render_to_buffer(&state, &Layout::default(), 130, 24));
        let row = text
            .iter()
            .find(|line| line.contains("subs.ttf") || line.contains("@ attachment"))
            .expect("the attachment's row");

        assert!(
            row.contains("subs.ttf"),
            "an attachment with no name is three megabytes of mystery:\n{row}"
        );
        assert!(
            row.contains("font/ttf"),
            "and nothing says what kind of thing it is:\n{row}"
        );

        // The size column, which is the same column the streams above use: those
        // bytes are written into the output like theirs, so they are shown like
        // theirs. 3,000,000 bytes, in the units this program prints.
        assert!(
            row.contains("2.86 MB"),
            "the attachment does not say what it weighs:\n{row}"
        );

        // And the sum beside the destination has counted it. Without it this read
        // `~937.50kB` -- the audio alone, wearing the confident mark, on a file
        // that would be four times that.
        let status = text.last().expect("the status bar");
        assert!(
            status.contains("~3.78MB"),
            "the projection does not include the attachment:\n{status}"
        );
    }

    #[test]
    fn the_file_being_read_says_so_on_its_own_row() {
        // The spinner on the size caption says a scan is running; with three
        // files open it does not say which, and `measuring` is a list of files --
        // so this pane is the only one that can answer, and it did not.
        //
        // Straight after the name, in the lane "≠" and "▲" use: what those say is
        // about the file's bytes, and so is this.
        let mut state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();
        let spinner = crate::ui::spinner_frame(0);

        let buffer = render_view_measuring(
            &state,
            &layout,
            130,
            30,
            0,
            0,
            Focus::Tracks,
            None,
            None,
            vec!["f2".to_owned()],
        );
        let text = characters(&buffer);
        let row = text
            .iter()
            .position(|line| line.contains("commentary.eng.ac3"))
            .expect("the file's row");

        // Exactly where a mark would be, which is the point of putting it there:
        // one lane after the name, so nothing moves as scans come and go.
        let name_end = column_of(&text[row], "commentary.eng.ac3").expect("the name")
            + "commentary.eng.ac3".chars().count();
        let after: String = text[row].chars().skip(name_end).take(2).collect();
        assert_eq!(
            after,
            format!(" {spinner}"),
            "the spinner does not follow the name: {}",
            text[row]
        );

        // In the accent and bold -- what the spinner in the table's header wears,
        // because it is the same scan. Not the alert colours of the marks beside
        // it: nothing is wrong, the file is being read.
        let at = column_of(&text[row], spinner).expect("the spinner") as u16;
        assert_eq!(
            buffer[(at, row as u16)].style().fg,
            Some(theme.accent),
            "in the accent"
        );
        assert!(
            buffer[(at, row as u16)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD),
            "and bold",
        );

        // And no other row spins, including for the one id a front-end cannot
        // avoid seeing: one in `measuring` that names no open file, which is what
        // a state fetched between a file closing and its scan stopping looks like.
        let others = text
            .iter()
            .enumerate()
            .filter(|&(index, line)| (index != row) && line.contains(".mkv"))
            .collect::<Vec<_>>();
        assert!(!others.is_empty(), "expected other file rows to check");
        for (_, line) in others {
            assert!(
                !line.contains(spinner),
                "a file that is not being read spins:\n{line}"
            );
        }

        let unknown = render_view_measuring(
            &state,
            &layout,
            130,
            30,
            0,
            0,
            Focus::Tracks,
            None,
            None,
            vec!["f9".to_owned()],
        );
        for line in characters(&unknown).iter().take(6) {
            assert!(
                !line.contains(spinner),
                "a row spun for a file that is not open:\n{line}"
            );
        }

        // What the lane says about the bytes wins while it has something to say.
        // Both are permanent, red and bold; a warning that blinks out for the few
        // seconds a scan takes is worse than a spinner that waits its turn.
        state.files[2].completeness = "short".to_owned();
        state.files[2].declared_size = Some(4_000_000_000);

        let partial = characters(&render_view_measuring(
            &state,
            &layout,
            130,
            30,
            0,
            0,
            Focus::Tracks,
            None,
            None,
            vec!["f2".to_owned()],
        ));
        let row = partial
            .iter()
            .position(|line| line.contains("commentary.eng.ac3"))
            .expect("the file's row");

        assert!(
            partial[row].contains('\u{25b2}'),
            "the incomplete mark gave up its lane:\n{}",
            partial[row]
        );
        assert!(
            !partial[row].contains(spinner),
            "two things in one lane:\n{}",
            partial[row]
        );
    }

    #[test]
    fn the_file_a_row_came_from_is_marked_in_the_files_pane() {
        // A tags row is the case this exists for. It says which track it is for,
        // and its file only as much of the name as the column holds -- so which
        // of three files carries it was a question the row could not answer.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        // The second global-tags row: the one from the commentary file, which is
        // neither the file the cursor's pane starts on nor the appended one.
        let row = row_for_track(&state, 9, &layout).expect("the global-tags row");
        let text = characters(&render_scrolled(&state, &layout, 130, 30, row, 0));

        let marked = text
            .iter()
            .position(|line| line.contains("commentary.eng.ac3"))
            .expect("its file");
        let other = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("another file");

        assert!(
            text[marked].contains('\u{25b8}'),
            "the file the row came from is unmarked:\n{}",
            text[marked]
        );
        assert!(
            !text[other].contains('\u{25b8}'),
            "a file the row did not come from is marked:\n{}",
            text[other]
        );

        // In the accent, which is what "this is the one you are looking at" is
        // drawn in everywhere else on screen.
        let at = column_of(&text[marked], "\u{25b8}").expect("the mark") as u16;
        let buffer = render_scrolled(&state, &layout, 130, 30, row, 0);
        assert_eq!(buffer[(at, marked as u16)].style().fg, Some(theme.accent));

        // And the mark has a lane of its own, so the names do not move when it
        // arrives -- the reason it is not simply put in front of the name.
        let name_of = |line: &String, name: &str| column_of(line, name);
        assert_eq!(
            name_of(&text[marked], "commentary.eng.ac3"),
            name_of(&text[other], "Show.S01E01.part1.mkv"),
            "a marked name starts in a different column from an unmarked one:\n{}\n{}",
            text[marked],
            text[other],
        );
    }

    #[test]
    fn a_band_and_a_mark_on_one_row_do_not_argue() {
        // The file cursor is on the file the tracks cursor's row came from, which
        // is two statements about one row: "you are here" and "that row came from
        // here". The band is the louder of the two and keeps the name -- two
        // full-strength marks on one row is two answers to "where am I" -- and the
        // relation is still drawn, by the glyph.
        let state = sample_state();
        let theme = Theme::dark();
        let buffer = render_focused(&state, &Layout::default(), 130, 30, Focus::Files);
        let text = characters(&buffer);

        let row = text
            .iter()
            .position(|line| line.contains("part1.mkv"))
            .expect("the file's row");
        assert!(
            text[row].contains('\u{25b8}'),
            "the mark left with the band:\n{}",
            text[row]
        );

        let at = column_of(&text[row], "Show.S01E01.part1.mkv").expect("the name") as u16;
        let style = buffer[(at, row as u16)].style();
        assert_eq!(
            style.bg,
            theme.row(crate::theme::CursorState::Focused).bg,
            "the band is not under the name"
        );
        assert_ne!(
            style.fg,
            Some(theme.accent),
            "the mark's hue is fighting the band for the name"
        );
    }

    #[test]
    fn one_file_needs_no_mark() {
        // With a single file every row in the table came from it, so the mark
        // would be on screen permanently and would distinguish nothing. Same rule
        // as the properties pane's "Source file" row, which appears only when
        // there is more than one file.
        let state: State = serde_json::from_str(
            r#"{"global":{"destination":"/tmp/out.mkv"},
                "files":[{"id":"f0","fileName":"/tmp/only.mkv","container":"Matroska","size":1048576,"properties":{}}],
                "tracks":[{"id":"t0","type":"audio","codec":"AC-3","copy":true,"file":"f0","properties":{}}]}"#,
        )
        .expect("the fixture should parse");

        let text = render_to_text(&state, &Layout::default(), 100, 20);

        assert!(
            text.contains("only.mkv"),
            "the file is not even listed:\n{text}"
        );
        assert!(
            !text.contains('\u{25b8}'),
            "a mark with nothing to distinguish:\n{text}"
        );
    }

    #[test]
    fn two_tag_rows_from_two_files_are_told_apart() {
        // The situation this exists for: tags rows have no codec, no name and no
        // properties of their own, so two of them were the same row twice and
        // excluding "the right one" was a guess.
        let text = render_to_text(&sample_state(), &Layout::default(), 130, 30);

        // Chapters keep their entry count where a codec would be: they are still
        // listed among the streams, being something the file plays.
        assert!(text.contains("12 entries"), "chapters are counted:\n{text}");

        // The two global-tags rows are in the tags section now, each naming the
        // file it came from -- which is the only thing that separates them.
        let tag_rows: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("global"))
            .collect();
        assert_eq!(
            tag_rows.len(),
            2,
            "expected two global-tags rows, got {tag_rows:#?}"
        );
        assert_ne!(
            tag_rows[0], tag_rows[1],
            "two global-tags rows still look identical:\n{tag_rows:#?}"
        );

        // And what separates them is the file each came from, said the way every
        // other row says it: a superscript beside the glyph. It used to be the
        // file's name elided into this row -- fifteen columns to say what one
        // says, and two parts of one release are told apart by the last digit of
        // that elision either way.
        //
        // The first file's rows carry no mark at all, which is what keeps the
        // ordinary case of one file clean, so this pair is "unmarked" against
        // "marked" rather than two different marks.
        let marks: Vec<bool> = tag_rows.iter().map(|row| row.contains('\u{b3}')).collect();
        assert_eq!(
            marks,
            vec![false, true],
            "the two rows are not told apart by their file:\n{tag_rows:#?}"
        );
    }

    #[test]
    fn the_cursor_row_stays_marked_when_its_pane_is_not_focused() {
        // The properties pane describes whichever row the cursor is on, so
        // reading that pane while the row it describes is invisible is reading
        // an answer with the question missing.
        use ratatui::style::{Color, Modifier, Style};

        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let row_style = |focus: Focus| -> Style {
            let buffer = render_focused(&state, &layout, 100, 24, focus);
            // Found by the grip, which only the table draws. Looking for the
            // type glyph finds the properties pane first -- it shows one too.
            let y = (0..buffer.area.height)
                .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "⋮"))
                .expect("a row with a grip");
            // Sampled in the type column, which is plain text. The columns to
            // its left are toggles, and a toggle paints its own lane -- so
            // reading the row's band there reads the cell's colour instead.
            let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
            let shown = layout.fitted(&state).columns_for(body.width);
            let starts = crate::layout::starts_of(&shown);
            let x = body.x
                + starts[shown
                    .iter()
                    .position(|(column, _)| *column == crate::layout::Column::Kind)
                    .expect("a type column")];

            buffer[(x, y)].style()
        };

        // A band in both states, differing only in how loud it is. Reversing
        // was tried and rejected: it turned the row's text into the background
        // colour, so the one row you are working on was the one row written in
        // a different colour from every other.
        let looking_at_it = row_style(Focus::Tracks);
        assert_eq!(
            looking_at_it.bg,
            theme.row(CursorState::Focused).bg,
            "the focused cursor is a band"
        );
        assert_eq!(
            looking_at_it.fg,
            theme.row(CursorState::Focused).fg,
            "with the foreground paired to that band"
        );
        assert!(
            !looking_at_it.add_modifier.contains(Modifier::REVERSED),
            "and never a reverse"
        );

        let looking_elsewhere = row_style(Focus::Properties);
        assert_eq!(
            looking_elsewhere.bg,
            theme.row(CursorState::Idle).bg,
            "still a band when the focus is elsewhere: the row must not vanish"
        );
        assert_eq!(
            looking_elsewhere.fg,
            theme.row(CursorState::Idle).fg,
            "and keeps the idle band's checked foreground"
        );
        assert_ne!(
            theme.row(CursorState::Focused).bg,
            theme.row(CursorState::Idle).bg,
            "and the two are told apart by shade"
        );

        // And the band does not flatten what it sits under. Scanning a list for
        // "the audio tracks" by hue should not stop working on one row because
        // the details pane happens to be describing it.
        let buffer = render_focused(&state, &layout, 100, 24, Focus::Properties);
        let cursor_row = (0..buffer.area.height)
            .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "⋮"))
            .expect("a row with a grip");
        let glyph_x = (0..buffer.area.width)
            .find(|&x| buffer[(x, cursor_row)].symbol() == "▣")
            .expect("the cursor row's type glyph");

        assert_eq!(
            buffer[(glyph_x, cursor_row)].fg,
            Color::Magenta,
            "the glyph keeps its type's colour on the band"
        );
        assert_eq!(
            buffer[(glyph_x, cursor_row)].style().bg,
            theme.row(CursorState::Idle).bg,
            "and still sits on it"
        );
    }

    #[test]
    fn the_type_glyph_carries_its_types_colour() {
        // Golden frames compare symbols only, so this is the one test that would
        // notice the colour going away -- as it did when the glyph stopped
        // having a column of its own and inherited the read-only grey.
        use ratatui::style::Color;

        let state = sample_state();
        let layout = Layout::default();

        // Blue comes from the theme rather than from the sixteen: navy vanishes
        // on a dark ground and the bright one comes out violet in several
        // profiles, so it is the one glyph hue that differs per theme.
        let theme = Theme::dark();
        let expected_for = |kind: &str| match kind {
            "video" => Color::Magenta,
            "audio" => Color::Cyan,
            "subtitles" => Color::Yellow,
            _ => theme.glyph_blue,
        };

        // The pane, once per track. Checked separately from the table because an
        // earlier version searched the whole frame and took the first match, so
        // a pane that had stopped colouring anything passed on the table's
        // evidence -- which is the bug that prompted this.
        for (index, track) in state.tracks.iter().enumerate() {
            let buffer =
                render_scrolled(&state, &layout, 120, 30, row_of(&state, index, &layout), 0);
            let pane_left = properties_pane_left(&buffer);
            let glyph = track.glyph();

            let in_pane = (0..buffer.area.height)
                .flat_map(|y| (pane_left..buffer.area.width).map(move |x| (x, y)))
                .find(|&(x, y)| buffer[(x, y)].symbol() == glyph)
                .map(|(x, y)| buffer[(x, y)].fg);

            assert_eq!(
                in_pane,
                Some(expected_for(&track.kind)),
                "the pane's {glyph} for a {} track",
                track.kind
            );
        }

        // The table, with the cursor parked on the first track. Its own row is
        // drawn as a single span so that the highlight wins over the cell
        // colours, which is why one occurrence is allowed to be Reset.
        //
        // A dropped track's glyph keeps its hue: the row is faded with the
        // terminal's own faint rather than recoloured, so "which type is this"
        // survives "this one is not going into the output".
        let buffer = render_scrolled(&state, &layout, 120, 30, 0, 0);
        let pane_left = properties_pane_left(&buffer);

        for glyph in ["▣", "♪", "¶", "§", "⌗"] {
            let expected = expected_for(match glyph {
                "▣" => "video",
                "♪" => "audio",
                "¶" => "subtitles",
                _ => "tags",
            });

            let found: Vec<Color> = (0..buffer.area.height)
                .flat_map(|y| (0..pane_left).map(move |x| (x, y)))
                .filter(|&(x, y)| buffer[(x, y)].symbol() == glyph)
                .map(|(x, y)| buffer[(x, y)].fg)
                .collect();

            assert!(!found.is_empty(), "no {glyph} in the table at all");
            assert!(
                found
                    .iter()
                    .all(|colour| { (*colour == expected) || (*colour == Color::Reset) }),
                "the table's {glyph} is not {expected:?} everywhere: {found:?}"
            );
            assert!(
                !found.contains(&Color::DarkGray),
                "{glyph} was greyed out -- the read-only patch reached it: {found:?}"
            );
        }
    }

    /// Where the properties pane starts, found by its title.
    fn properties_pane_left(buffer: &ratatui::buffer::Buffer) -> u16 {
        let title: Vec<char> = "Properties".chars().collect();

        (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .find(|&(x, y)| {
                x + title.len() as u16 <= buffer.area.width
                    && title
                        .iter()
                        .enumerate()
                        .all(|(i, c)| buffer[(x + i as u16, y)].symbol() == c.to_string())
            })
            .map(|(x, _)| x)
            .expect("a properties pane")
    }

    #[test]
    fn a_frame_is_exactly_the_size_asked_for() {
        let text = render_to_text(&sample_state(), &Layout::default(), 100, 24);
        assert_eq!(text.lines().count(), 24);
        assert!(text.lines().all(|l| l.chars().count() <= 100));
    }

    proptest! {
        /// Resizing crosses nearly every arithmetic path in the renderer. A
        /// frame may become sparse at an impractically small size, but it must
        /// remain a valid frame and must never panic while the terminal is in
        /// the middle of a resize.
        #[test]
        fn every_layout_variant_renders_at_every_terminal_size(
            width in 1u16..241,
            height in 1u16..81,
            editor in 0u8..3,
            borders in 0u8..3,
            tracks_header in 0u8..3,
            header in 0u8..3,
            tags in 0u8..3,
        ) {
            let layout = Layout {
                editor_position: [EditorPosition::Right, EditorPosition::Bottom, EditorPosition::Hidden][editor as usize],
                borders: [BorderStyle::Plain, BorderStyle::Rounded, BorderStyle::None][borders as usize],
                tracks_header: [HeaderStyle::Underline, HeaderStyle::Rule, HeaderStyle::Bare][tracks_header as usize],
                header: [HeaderStyle::Underline, HeaderStyle::Rule, HeaderStyle::Bare][header as usize],
                tags: [TagsTreatment::Rows, TagsTreatment::Sub, TagsTreatment::Stacked][tags as usize],
                ..Layout::default()
            };

            let buffer = render_to_buffer(&sample_state(), &layout, width, height);
            prop_assert_eq!(buffer.area, ratatui::layout::Rect::new(0, 0, width, height));
        }

        /// Whatever is being scanned, the names stay where they are.
        ///
        /// The reason the spinner is in the gutter rather than in front of the
        /// name, and the failure it exists to prevent: a mark that takes room on
        /// the row shifts every name it appears beside, so a list of files
        /// twitches sideways as scans start and finish. The lane is always there,
        /// so nothing in it can move anything.
        ///
        /// Over subsets rather than one case, because the interesting inputs are
        /// combinations -- a scan on the file the cursor points at, on two at
        /// once, on none, and on an id that names no open file, which is what a
        /// state fetched between a file closing and its scan stopping looks like.
        #[test]
        fn a_scan_never_moves_a_file_name(
            scanning in proptest::collection::vec(proptest::sample::select(vec!["f0", "f1", "f2", "f9"]), 0..5),
        ) {
            let state = sample_state();
            let layout = Layout::default();
            let scanning = scanning.iter().map(|id| (*id).to_owned()).collect();

            let still = characters(&render_to_buffer(&state, &layout, 130, 30));
            let scanned = characters(&render_view_measuring(&state, &layout, 130, 30, 0, 0, Focus::Tracks, None, None, scanning));

            for name in ["Show.S01E01.part1.mkv", "Show.S01E01.part2.mkv", "commentary.eng.ac3"] {
                let at = |text: &[String]| text.iter().find_map(|line| column_of(line, name));

                prop_assert_eq!(at(&scanned), at(&still), "{} moved", name);
            }
        }
    }

    #[test]
    fn rendering_is_deterministic() {
        // Relied on by every snapshot: the same inputs must give the same
        // picture, or a diff means nothing.
        let state = sample_state();
        let layout = Layout::default();
        assert_eq!(
            render_to_text(&state, &layout, 100, 30),
            render_to_text(&state, &layout, 100, 30)
        );
    }

    #[test]
    fn the_detail_column_distinguishes_the_two_audio_tracks() {
        // The reason the core sends identification properties at all. If this
        // ever stops holding, the table has become a list of identical rows.
        let text = render_to_text(&sample_state(), &Layout::default(), 120, 30);
        assert!(
            text.contains("5.1"),
            "expected the surround track's detail:\n{text}"
        );
        assert!(
            text.contains("stereo"),
            "expected the stereo track's detail:\n{text}"
        );
    }

    #[test]
    fn an_appended_track_is_visibly_under_its_parent() {
        let text = render_to_text(&sample_state(), &Layout::default(), 120, 30);
        assert!(
            text.contains("↳video"),
            "an appended track should be indented:\n{text}"
        );
    }

    #[test]
    fn the_way_out_survives_every_width() {
        // "I cannot get out" is the one thing a terminal program must never be,
        // so quit is the hint whose room is reserved before the others are laid
        // out -- by asking which is essential rather than taking whichever
        // happens to be last, which was quit only because the keymap ended with
        // it until the bar was reordered.
        //
        // Tested as the requirement rather than as the mechanism: at any width,
        // the bar says how to leave.
        for (width, height) in [(44, 10), (60, 10), (80, 24), (120, 40), (200, 60)] {
            let text = render_to_text(&sample_state(), &Layout::default(), width, height);
            assert!(
                text.contains("quit"),
                "no way out at {width}x{height}:\n{text}"
            );
        }

        // And it is not vacuous: at the narrowest of those, quit is nearly the
        // only hint that fits, so the drop path is what this walks through.
        let narrow = render_to_text(&sample_state(), &Layout::default(), 44, 10);
        assert!(
            !narrow.contains("undo"),
            "44 columns fit more than expected; the drop path is untested"
        );
    }

    #[test]
    fn the_grip_marks_only_rows_that_can_be_reordered() {
        // The affordance: "you can move this" should be visible without pressing
        // anything, and absent where pressing would do nothing. Chapters have no
        // position in the track order.
        let text = render_to_text(&sample_state(), &Layout::default(), 110, 24);

        // The pane border is the first character, so strip it before looking at
        // the gutter.
        // Either character: the focused pane's left edge is a rail rather than
        // a line.
        let gutter = |line: &str| line.trim_start_matches(['│', '▌', ' ']).starts_with('⋮');

        let chapters = text
            .lines()
            .find(|line| line.contains("chapters"))
            .expect("a chapters row");
        let audio = text
            .lines()
            .find(|line| line.contains("audio"))
            .expect("an audio row");

        assert!(
            gutter(audio),
            "an audio track should be grippable: {audio:?}"
        );
        assert!(
            !gutter(chapters),
            "a chapters track should not be: {chapters:?}"
        );
    }

    #[test]
    fn the_bar_between_two_flags_is_white_even_under_the_cursor() {
        // The bar is drawn on the flag cell's own lane rather than in a column
        // of its own, so it is the cell's style with a white foreground. Under
        // the cell cursor that is not enough: the cursor reverses the cell, and
        // reversing a white foreground makes a white *block* -- the bar stops
        // being a bar. So it drops the reverse for its one column.
        //
        // A golden frame sees a "┃" either way; only the buffer sees which.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let buffer = render_view_with_cell(
            &state,
            &layout,
            130,
            24,
            0,
            Focus::Tracks,
            Some(crate::layout::Column::Default),
        );

        let bars: Vec<(u16, u16)> = (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| buffer[(x, y)].symbol() == "┃")
            .collect();

        assert!(!bars.is_empty(), "the flag cells should be barred");

        for (x, y) in bars {
            let style = buffer[(x, y)].style();
            assert_eq!(
                style.fg,
                Some(theme.divider),
                "the bar at ({x},{y}) should be white"
            );
            assert!(
                !style
                    .add_modifier
                    .contains(ratatui::style::Modifier::REVERSED),
                "the bar at ({x},{y}) should not be reversed, or its white becomes a block"
            );
        }
    }

    #[test]
    fn every_caption_is_the_same_weight() {
        // The editable captions were bold once, to say which columns you can change.
        // The row already says it twice -- the seam runs between those cells and the
        // cursor stops on them -- and a header in two weights read as two headers.
        //
        // A golden frame cannot see this either way: TestBackend records symbols and
        // throws the styling away, which is why the weight needs a test of its own.
        let state = sample_state();
        let layout = Layout::default();
        let buffer = render_to_buffer(&state, &layout, 130, 24);

        let y = (0..buffer.area.height)
            .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "⋮"))
            .expect("a row with a grip")
            - 2;

        let symbols: Vec<String> = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_owned())
            .collect();

        // Found by its own text rather than by its column's position: a caption
        // leans and is pushed, so the column's first screen cell is as likely to
        // hold the tail of the caption before it.
        //
        // Matched cell by cell rather than with `str::find`, which answers in
        // bytes: the rules between the flag cells are three bytes each, so every
        // byte offset past them names the wrong column.
        let weight_of = |caption: &str| {
            let wanted: Vec<String> = caption
                .chars()
                .map(|character| character.to_string())
                .collect();
            let at = symbols
                .windows(wanted.len())
                .position(|window| window == wanted.as_slice())
                .unwrap_or_else(|| panic!("{caption:?} in {}", symbols.concat()));

            buffer[(at as u16, y)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        };

        // Sabotaged by making the editable ones bold again: exactly this test fails,
        // and the golden frames do not notice.
        for caption in [
            "cp", "type", "codec", "detail", "size", "tag", "def", "frc", "lang", "name",
        ] {
            assert!(
                !weight_of(caption),
                "{caption} is a caption, and no caption is bold"
            );
        }
    }

    #[test]
    fn the_pane_says_the_name_too() {
        // It is in the table as well, in the column that takes whatever width is
        // left after every other column has had its share -- which on a narrow
        // terminal is a dozen characters of a name that is forty long. Here it
        // has the pane's width and wraps rather than eliding.
        let state = sample_state();
        let layout = Layout::default();

        let named = state
            .tracks
            .iter()
            .position(|track| {
                track
                    .stream()
                    .is_some_and(|stream| stream.name() == "Surround")
            })
            .expect("a named track");
        let buffer = render_scrolled(&state, &layout, 120, 30, row_of(&state, named, &layout), 0);

        // From the pane's border rather than one in from it: the labels start at
        // the first column inside it.
        let pane_left = properties_pane_left(&buffer).saturating_sub(1);
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (pane_left..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();

        let line = text
            .iter()
            .find(|line| line.contains("Name"))
            .unwrap_or_else(|| panic!("a name row:\n{}", text.join("\n")));
        assert!(line.contains("Surround"), "with the name beside it: {line}");

        // And nothing for a track that has none: a label against a blank is a
        // row saying only that there was nothing to say.
        let unnamed = state
            .tracks
            .iter()
            .position(|track| {
                track
                    .stream()
                    .is_some_and(|stream| stream.name().is_empty())
            })
            .expect("an unnamed track");
        let buffer = render_scrolled(
            &state,
            &layout,
            120,
            30,
            row_of(&state, unnamed, &layout),
            0,
        );

        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (pane_left..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();
        assert!(
            !text.iter().any(|line| line.contains("Name")),
            "no name, no row:\n{}",
            text.join("\n")
        );

        // And it comes before the codec: a name is what tells two tracks of the
        // same type and codec apart, and the codec is what they have in common.
        let buffer = render_scrolled(&state, &layout, 120, 30, row_of(&state, named, &layout), 0);
        let text: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (pane_left..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect();

        let at = |needle: &str| {
            text.iter()
                .position(|line| line.contains(needle))
                .unwrap_or_else(|| panic!("a {needle} row"))
        };
        assert!(
            at("Name") < at("Codec"),
            "the name comes first:\n{}",
            text.join("\n")
        );
    }

    #[test]
    fn a_long_type_word_spills_into_an_empty_codec_cell() {
        // "chapters" is three columns longer than any word a stream carries.
        // Sizing the column for it spends those three on every row to spell out
        // the one row that says it -- and that row's codec cell is empty, so the
        // space is there to borrow.
        let json = r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                       "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"},
                                 {"id":"c0","type":"chapters","file":"f0","entries":34}]}"#;
        let state: State = serde_json::from_str(json).expect("a state");
        let layout = Layout::default();

        assert_eq!(
            layout.fitted(&state).columns.kind,
            5,
            "sized for the words a stream carries"
        );

        let buffer = render_to_buffer(&state, &layout, 120, 20);
        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let starts = crate::layout::starts_of(&shown);

        // Sliced to the table's own width, so the properties pane beside it
        // cannot answer for it.
        let table: Vec<(u16, String)> = (0..buffer.area.height)
            .map(|y| {
                (
                    y,
                    (body.x..body.x + body.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect::<String>(),
                )
            })
            .collect();

        let audio = table
            .iter()
            .find(|(_, line)| line.contains("AC-3"))
            .expect("an audio row");
        let chapters = table
            .iter()
            .find(|(_, line)| line.contains("34 entries"))
            .expect("a chapters row");

        assert!(
            audio.1.contains("audio AC-3"),
            "a stream keeps its spacer: {}",
            audio.1
        );
        assert!(
            chapters.1.contains("chapters"),
            "and the long word is not elided: {}",
            chapters.1
        );

        // The two cells still total what they did, so what follows them is in
        // the same column on both rows.
        let detail = starts[shown
            .iter()
            .position(|(column, _)| *column == crate::layout::Column::Detail)
            .expect("a detail column")] as usize;
        assert_eq!(
            chapters.1.chars().skip(detail).take(10).collect::<String>(),
            "34 entries",
            "the detail column is where it is on every other row: {}",
            chapters.1
        );
    }

    #[test]
    fn the_tags_table_stands_in_the_same_columns_as_the_table_above() {
        // Two renderers, one geometry. The tags table used to step a fixed number of
        // spaces past its tick, on a comment explaining what the table above spends
        // before its glyph -- so the moment a gap up there was removed, every column
        // down here sat two places right of the one it belongs under, superscript
        // included. Nothing noticed, because the only alignment under test was the
        // tick's.
        //
        // Asked of `starts_of`, which is where that arithmetic lives, so this cannot
        // drift with it: if the columns move, both tables and this test move together.
        let state = sample_state();
        let layout = Layout {
            tags: crate::layout::TagsTreatment::Stacked,
            ..Layout::default()
        };
        let buffer = render_to_buffer(&state, &layout, 130, 30);
        let text = characters(&buffer);

        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let starts = crate::layout::starts_of(&shown);
        let at = |wanted: crate::layout::Column| {
            body.x as usize
                + starts[shown
                    .iter()
                    .position(|(column, _)| *column == wanted)
                    .expect("the column")] as usize
        };

        let row = |needle: &str| {
            text.iter()
                .find(|line| line.contains(needle))
                .expect("a row")
                .clone()
        };
        let column_of_char =
            |line: &str, wanted: char| line.chars().position(|character| character == wanted);

        // The type glyph, in the glyph column.
        let tags = row("\u{2317}");
        assert_eq!(
            column_of_char(&tags, '\u{2317}'),
            Some(at(crate::layout::Column::Glyph)),
            "the tags glyph is not in the glyph column:\n{tags}"
        );

        // The word after it, in the type column -- one place further right than the
        // glyph, because the blank between them is where the file mark goes.
        let kind = at(crate::layout::Column::Kind);
        assert!(
            tags.chars()
                .skip(kind)
                .collect::<String>()
                .starts_with("global")
                || tags
                    .chars()
                    .skip(kind)
                    .collect::<String>()
                    .starts_with("tags"),
            "the tags row's type word does not start in the type column:\n{tags}"
        );

        // And its captions over the same column as the table's own.
        let captions = row("for track");
        assert!(
            captions
                .chars()
                .skip(kind)
                .collect::<String>()
                .starts_with("type"),
            "the tags captions do not stand over the type column:\n{captions}"
        );
    }

    #[test]
    fn the_tags_table_tints_its_tick_like_the_table_above() {
        // The tags table has one editable thing per row -- whether those tags go
        // into the output -- and it is the same control as the copy tick above
        // it, in the same column. The lane is what says a cell can be acted on,
        // so leaving it off here made the one editable thing in this table the
        // only one not saying so.
        let state = sample_state();
        let layout = Layout {
            tags: crate::layout::TagsTreatment::Stacked,
            ..Layout::default()
        };
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let at = body.x
            + crate::layout::starts_of(&shown)[shown
                .iter()
                .position(|(column, _)| *column == crate::layout::Column::Copy)
                .expect("a copy column")];

        let row_of = |needle: &str| {
            (0..buffer.area.height)
                .find(|&y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .contains(needle)
                })
                .unwrap_or_else(|| panic!("a row containing {needle:?}"))
        };

        // Its captions carry the tick that keeps or drops every one of them.
        for (what, y) in [
            ("the captions", row_of("for track")),
            ("a tags row", row_of("⌗")),
        ] {
            for offset in 0..3 {
                assert_eq!(
                    buffer[(at + offset, y)].style().bg,
                    theme.editable_cell(CursorState::None).bg,
                    "{what}: column {offset} of the tick cell should be on the lane"
                );
            }
        }
    }

    #[test]
    fn a_running_scan_says_so_in_the_column_it_is_filling() {
        // One spinner, in the header, on the caption for the column a scan
        // produces -- not one per row: the scan is per file, and a spinner
        // beside fifty rows is one fact fifty times.
        //
        // In the accent colour and bold, as a span of its own. The caption
        // beside it is furniture; the spinner is the one thing on that row
        // currently happening, and drawn in the caption's grey it read as a
        // speck of punctuation.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let idle = render_to_buffer(&state, &layout, 130, 24);
        let scanning = render_view_measuring(
            &state,
            &layout,
            130,
            24,
            0,
            0,
            Focus::Tracks,
            None,
            None,
            vec!["f0".to_owned()],
        );

        let spinner = crate::ui::spinner_frame(0);
        let all = |buffer: &ratatui::buffer::Buffer| {
            (0..buffer.area.height)
                .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
                .filter(|&(x, y)| buffer[(x, y)].symbol() == spinner)
                .collect::<Vec<_>>()
        };
        let line = |buffer: &ratatui::buffer::Buffer, y: u16| {
            (0..buffer.area.width)
                .map(|column| buffer[(column, y)].symbol().to_owned())
                .collect::<String>()
        };

        assert!(
            all(&idle).is_empty(),
            "nothing spins when nothing is being scanned"
        );

        // Two, and only two: the header's, and one on the row of the file being
        // read -- which the header cannot answer for, since it says a scan is
        // running and not which of three files it is running on. Not one per
        // track row, which is the same fact fifty times.
        let spinning = all(&scanning);
        assert_eq!(
            spinning.len(),
            2,
            "expected the header's and the file's, got {spinning:?}"
        );

        let (x, y) = spinning
            .iter()
            .copied()
            .find(|&(_, y)| line(&scanning, y).contains("size"))
            .expect("one on the size caption's row, which is what the scan is filling in");
        let style = scanning[(x, y)].style();

        assert_eq!(style.fg, Some(theme.accent), "in the accent colour");
        assert!(
            style.add_modifier.contains(ratatui::style::Modifier::BOLD),
            "and bold"
        );

        // The other one is the file's own, after its name. See
        // `the_file_being_read_says_so_on_its_own_row`.
        let (_, other) = spinning
            .iter()
            .copied()
            .find(|&(_, at)| at != y)
            .expect("the file's own");
        assert!(
            line(&scanning, other).contains("part1.mkv"),
            "on the scanned file's row: {}",
            line(&scanning, other)
        );
    }

    #[test]
    fn the_pane_you_are_in_is_the_only_coloured_one() {
        // Two louder marks were tried and reverted: dashing the idle frames,
        // which made the quiet panes noisy rather than the live one plain, and
        // filling the focused pane's left border, which read as a block with a
        // hole in it. The filled-block idea survives in the scrollbar, where it
        // has a job -- see `scrollbar`.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();

        let frames = |focus: Focus| {
            let buffer = render_focused(&state, &layout, 110, 24, focus);
            let text: Vec<String> = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect()
                })
                .collect();

            // Each pane's own left border, one row below its title: reading the
            // whole line finds the properties pane sharing it.
            let at = |needle: &str| {
                let y = text
                    .iter()
                    .position(|line| line.contains(needle))
                    .unwrap_or_else(|| panic!("a {needle} pane"))
                    + 1;
                (
                    buffer[(0, y as u16)].symbol().to_owned(),
                    buffer[(0, y as u16)].style().fg,
                )
            };

            (at("Files ("), at("Tracks ("))
        };

        let live = ("│".to_owned(), Some(theme.accent));
        let quiet = ("│".to_owned(), Some(theme.border_idle));

        assert_eq!(
            frames(Focus::Tracks),
            (quiet.clone(), live.clone()),
            "the table is the coloured one and the files pane recedes"
        );
        assert_eq!(
            frames(Focus::Files),
            (live, quiet),
            "and the other way round"
        );

        // Quieter than anything carrying words, which is the point: holding a
        // border to the ratio meant for text made every idle frame as loud as
        // its own captions.
        assert_ne!(
            theme.border_idle, theme.secondary,
            "a border is not a caption"
        );
    }

    #[test]
    fn a_counted_row_says_its_count_in_the_detail_column() {
        // A chapters row has no resolution and no channel count, so the column
        // that holds those holds what it does have. It was in the codec column,
        // because the table has one column per fact and mkvtoolnix does the
        // same -- but a count is not a codec.
        let state = sample_state();
        let layout = Layout::default();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let starts = crate::layout::starts_of(&shown);

        // By the count rather than by the word: the pane's own title says
        // "1 chapter" and comes first.
        let y = (0..buffer.area.height)
            .find(|&y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains("12 entries")
            })
            .expect("a chapters row");

        let cell = |wanted: crate::layout::Column| {
            let index = shown
                .iter()
                .position(|(column, _)| *column == wanted)
                .expect("a shown column");
            (0..shown[index].1)
                .map(|offset| buffer[(body.x + starts[index] + offset, y)].symbol())
                .collect::<String>()
        };

        assert!(
            cell(crate::layout::Column::Detail).starts_with("12 entries"),
            "the count is a detail: {:?}",
            cell(crate::layout::Column::Detail)
        );
        assert_eq!(
            cell(crate::layout::Column::Codec).trim(),
            "",
            "and not a codec: {:?}",
            cell(crate::layout::Column::Codec)
        );
    }

    #[test]
    fn a_row_with_nothing_to_edit_wears_no_lane() {
        // The lane says "you can act here". A chapters row can be kept or
        // dropped and nothing else -- no language, no name, no flags -- so
        // tinting those cells offers something mkvmerge would never read.
        //
        // The same predicate the cursor uses, so a cell cannot be tinted but
        // unreachable, or reachable but plain.
        let state = sample_state();
        let layout = Layout::default();
        let theme = Theme::dark();
        let buffer = render_to_buffer(&state, &layout, 130, 30);

        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let starts = crate::layout::starts_of(&shown);

        let row_of = |needle: &str| {
            (0..buffer.area.height)
                .find(|&y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .contains(needle)
                })
                .unwrap_or_else(|| panic!("a row containing {needle:?}"))
        };

        let ground = |y: u16, wanted: crate::layout::Column| {
            let index = shown
                .iter()
                .position(|(column, _)| *column == wanted)
                .expect("a shown column");
            buffer[(body.x + starts[index], y)].style().bg
        };

        use crate::layout::Column;

        let stream = row_of("Surround");
        assert_eq!(
            ground(stream, Column::Language),
            theme.editable_cell(CursorState::None).bg,
            "a track's language can be edited"
        );
        assert_eq!(
            ground(stream, Column::Copy),
            theme.editable_cell(CursorState::None).bg,
            "and so can whether it is copied"
        );

        let chapters = row_of("12 entries");
        assert_eq!(
            ground(chapters, Column::Copy),
            theme.editable_cell(CursorState::None).bg,
            "a chapters row keeps its one bit"
        );
        assert_ne!(
            ground(chapters, Column::Language),
            theme.editable_cell(CursorState::None).bg,
            "but has no language to offer"
        );

        // And no bars either: the bar is the seam between two cells you can act
        // on, so on a row that offers neither it separates two blanks.
        //
        // Asked of a subtitles row, which is the one that has two flag cells to
        // separate: forced is offered where it means something, so an audio row's
        // `def` is the last of its group and has nothing to be barred from.
        let line = |y: u16| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        let subtitles = row_of("Forced");
        assert!(
            line(subtitles).contains('┃'),
            "a track's flags are barred: {}",
            line(subtitles)
        );
        assert!(
            !line(chapters).contains('┃'),
            "a chapters row's are not: {}",
            line(chapters)
        );
    }

    #[test]
    fn the_destination_is_drawn_in_its_own_box() {
        let mut state = sample_state();
        // Distinctive, and non-empty: `contains("")` is true of everything, so
        // an empty destination would make this pass by accident in one direction
        // and fail by accident in the other.
        // Short enough that its tail fits a name column: the cell windows
        // around the caret, so a long path would appear only in part and an
        // assertion on the whole string would pass while the bug was present.
        state.global.destination = "/x/ZZZQ.mkv".to_owned();

        let layout = Layout::default();

        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::EditDestination);

        let field = app.saving().expect("a destination box");
        assert!(field.is_destination());
        let text = characters(&render_saving(&state, &layout, 100, 24, field));
        assert!(text.iter().any(|line| line.contains("destination")));
        assert!(text.iter().any(|line| line.contains("ZZZQ.mkv")));
    }

    /// A caret is the text it sits on, inverted -- not an inversion of its own.
    ///
    /// `REVERSED` swaps foreground and background at the terminal, so what it
    /// produces depends entirely on what it is applied to. Applied to the field's
    /// style it gives that field's two colours the other way round; applied to
    /// `Style::default()` it gives the terminal's, whatever those are.
    ///
    /// The status bar did the second. The output path is drawn in `destination`,
    /// and the one character under the caret was not -- it changed colour as the
    /// caret arrived and changed back as it left, in a field whose whole job is
    /// showing you what you are typing. The table's caret, three files away, had
    /// always done the first.
    ///
    /// Asserted as "same colours as its neighbours, plus the modifier" rather
    /// than as a named colour, so it keeps meaning this if the palette moves.
    #[test]
    fn a_caret_wears_the_colours_of_the_text_it_sits_in() {
        let mut state = sample_state();
        state.global.destination = "/x/ZZZQ.mkv".to_owned();

        let layout = Layout::default();

        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(crate::app::Action::EditDestination);

        // Into the middle, so the caret is on a character rather than the blank
        // past the end -- which is the case that cannot show the bug.
        for _ in 0..4 {
            app.key_in_saving(
                crossterm::event::KeyCode::Left,
                crossterm::event::KeyModifiers::NONE,
            );
        }
        let field = app.saving().expect("a destination box");
        let buffer = render_saving(&state, &layout, 100, 24, field);

        // The row carrying the path -- the cursor cell in the table above is
        // reversed too, and searching the whole frame finds that one first.
        let text = characters(&buffer);
        let row = text
            .iter()
            .position(|line| line.contains("ZZZQ"))
            .expect("the path is on screen") as u16;

        let at = (0..buffer.area.width)
            .find(|&x| {
                buffer[(x, row)]
                    .modifier
                    .contains(ratatui::style::Modifier::REVERSED)
            })
            .expect("a caret in it");

        let caret = &buffer[(at, row)];
        assert_ne!(caret.symbol(), " ", "the caret should be on a character");

        // Its neighbours are the same field, so they are what it has to match.
        for beside in [at - 1, at + 1] {
            let text = &buffer[(beside, row)];
            assert_eq!(
                (caret.fg, caret.bg),
                (text.fg, text.bg),
                "the caret at ({at}, {row}) is a different colour from the {:?} beside it",
                text.symbol()
            );
        }
    }

    #[test]
    fn a_name_is_typed_in_its_own_cell_and_the_caret_stays_visible() {
        // In place, which means the column it is typed into is whatever width is
        // left over -- and a name is longer than that more often than not. So the
        // window follows the caret rather than the caret walking off the end.
        let state = sample_state();
        let layout = Layout::default();

        let mut app = crate::app::App::new(state.clone());
        app.set_viewport(20, 20, 20, 20);
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        let named = crate::app::rows_of(&state, layout.tags)
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|at| state.track(at))
                    .is_some_and(|t| t.stream().is_some_and(|s| s.name() == "Surround"))
            })
            .expect("a named track");

        for _ in 0..named {
            app.act(crate::app::Action::MoveCursor(crate::app::Direction::Down));
        }
        app.act(crate::app::Action::Edit);

        // Sliced to the table's own width: the properties pane shares these
        // rows and answers for the wrong thing otherwise.
        let line = |app: &crate::app::App| {
            let prompt = app.prompt().expect("a prompt");
            let buffer = render_prompt(&state, &layout, 100, 24, named, prompt);
            let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);

            (0..buffer.area.height)
                .map(|y| {
                    (body.x..body.x + body.width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect::<String>()
                })
                // By its codec and its name rather than by a bar. The audio row
                // has no bar now: forced is offered where it means something, so
                // `def` is the last cell of its group and has no seam to draw.
                // By what does not change while a name is being typed: the codec
                // and the detail. It used to be the bar, and the audio row has
                // none now -- forced is offered where it means something, so
                // `def` is the last cell of its group and has no seam to draw.
                // The name itself is no good either: it windows around the caret,
                // so by the second render neither the old name nor the new one is
                // necessarily on screen.
                .find(|row| row.contains("AC-3") && row.contains("5.1 48k"))
                .expect("the track's row")
        };

        assert!(
            line(&app).contains("Surround"),
            "it opens on what is there: {}",
            line(&app)
        );

        // Typed past the end of the column: the tail stays in view, because the
        // caret is what you are looking at.
        let field = app.prompt_mut().expect("a prompt");
        for character in " remastered in a very long name".chars() {
            field.insert(character);
        }

        let shown = line(&app);

        // The tail, not a fixed number of characters of it: how much fits depends on
        // what the name column was left, and this is a claim about the window
        // following the caret rather than about the width. It said "long name" and
        // broke when a gap was added before the flags, which is the assertion being
        // about the wrong thing.
        assert!(
            shown.contains("name"),
            "the window follows the caret: {shown}"
        );
        assert!(
            !shown.contains("Surround"),
            "and the start has scrolled off: {shown}"
        );

        // Back to the beginning and the window follows there too.
        app.prompt_mut().expect("a prompt").jump(false);
        let shown = line(&app);
        assert!(shown.contains("Surround"), "home brings it back: {shown}");
    }

    #[test]
    fn the_match_list_is_drawn_above_the_cell_it_answers() {
        // Above by preference, whatever is under the row. The arrows are why:
        // up walks into the list, down leaves the cell for the next track's
        // language, and a list that appeared below on some rows would swap those
        // two exactly where the eye had stopped expecting it.
        //
        // It used to be pinned below, which left it undrawn on the last row of
        // the table; then it took the roomier side, which is this.
        //
        // Asserted against the geometry rather than a frame: whether the last row
        // of a *list* is also the last row of its *pane* depends on how many
        // tracks the fixture has, so a frame test proves it only by accident.
        use crate::ui::tracks::hint_placement;

        // Room both ways: above anyway.
        assert_eq!(hint_placement(10, 8, 6), (6, false));
        assert_eq!(
            hint_placement(10, 3, 6),
            (3, false),
            "as much of it as fits above"
        );

        // Nothing under it at all, which is what pinning it below could not
        // survive.
        assert_eq!(hint_placement(0, 8, 6), (6, false));

        // Nothing over it -- a bare header, on the first row -- so below is the
        // only place left.
        assert_eq!(hint_placement(4, 0, 6), (4, true));

        // Nowhere at all, rather than drawing over the frame.
        assert_eq!(hint_placement(0, 0, 6).0, 0);
    }

    #[test]
    fn the_language_cell_gives_up_its_leading_blank_first() {
        // Four columns of content at its narrowest, so a two-letter tag sits in air.
        // A three-letter one no longer fits with both blanks, and the one it gives up
        // is the leading one.
        //
        // Five wide in all, because this is the last cell of the editable run and the
        // seam that separates it from the name takes a column of its own. It used to
        // take the tag's last column instead, which turned `pt-BR` into `pt-B`.
        let state = sample_state();
        let layout = Layout::default();
        let buffer = render_to_buffer(&state, &layout, 130, 24);

        let body = crate::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let index = shown
            .iter()
            .position(|(column, _)| *column == crate::layout::Column::Language)
            .expect("a language column");
        let start = body.x + crate::layout::starts_of(&shown)[index];
        let width = shown[index].1;

        assert_eq!(
            width, 5,
            "the narrowest the column goes: four of content and the seam"
        );

        // What the tag itself gets, which is the part the assertions below are about.
        let content = width - 1;

        let cell = |needle: &str| {
            let y = (0..buffer.area.height)
                .find(|&y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .contains(needle)
                })
                .unwrap_or_else(|| panic!("a row containing {needle:?}"));

            (0..content)
                .map(|offset| buffer[(start + offset, y)].symbol())
                .collect::<String>()
        };

        assert_eq!(cell("Surround"), " en ", "two letters keep both blanks");
        assert_eq!(cell("↳video"), "und ", "three give up the leading one");

        // And a tag that fills its content keeps every character, with the seam beside
        // it rather than on top of it.
        let long: crate::model::State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"subtitles","file":"f0","codec":"SubRip/SRT","language":"pt-BR","name":"Legendas"}]}"#,
        )
        .expect("a state");

        let text = render_to_text(&long, &layout, 130, 14);
        let row = text
            .lines()
            .find(|line| line.contains("SubRip") && line.contains('\u{22ee}'))
            .expect("the track's row");

        assert!(
            row.contains("pt-BR"),
            "the seam took a letter of the tag:\n{row}"
        );
    }

    #[test]
    fn a_toggle_is_a_padded_cell_and_a_flag_names_itself() {
        // Two things the flag columns have to get right.
        //
        // The cell is wider than the character in it, because the cursor stops
        // on these and lights the cell up: a highlight one column across reads
        // as a stray mark rather than as a control.
        //
        // And the character is a letter, not a tick. Two adjacent ticks are
        // told apart only by which column they are in, so reading a row means
        // going back up to the header; `D` and `F` say it where they stand.
        let text = render_to_text(&sample_state(), &Layout::default(), 130, 24);

        // Each flag keeps a caption of its own. They are allowed to shorten --
        // "force" over three columns pushes the language caption off its cell --
        // but they are not merged into one word covering both.
        assert!(
            text.contains("def frc"),
            "each flag keeps its own caption:\n{text}"
        );

        let row = |name: &str| {
            text.lines()
                .find(|line| line.contains(name))
                .unwrap_or_else(|| panic!("a {name} row:\n{text}"))
                .to_owned()
        };

        assert!(
            row("Surround").contains(" ✓ "),
            "copy is a tick with a blank each side:\n{text}"
        );
        // The bar takes the cell's last column, so two adjacent flag cells read
        // "┃ F ┃" -- on a subtitles row, where forced is one of them. On the audio row
        // above there is no seam to draw: `def` is the last cell of its group, because
        // forced is offered where it means something.
        //
        assert!(
            row("Forced").contains("\u{2503} F\u{2503}"),
            "a forced track says so, barred:\n{text}"
        );

        // And the bar is a seam between two cells you can act on, so the audio
        // row has none: forced is not offered beside its `def`.
        assert!(
            row("Surround").contains(" D  "),
            "the audio row bars a cell nobody can stop on:\n{text}"
        );
        assert!(
            !row("Surround").contains('F'),
            "forced is drawn on a row that cannot set it:\n{text}"
        );
        assert!(
            !row("Stereo").contains('D'),
            "a track that is neither says nothing:\n{text}"
        );
    }

    #[test]
    fn a_hidden_editor_gives_its_width_to_the_table() {
        let state = sample_state();
        let wide = Layout {
            editor_position: EditorPosition::Hidden,
            ..Layout::default()
        };
        let text = render_to_text(&state, &wide, 100, 24);

        assert!(
            !text.contains("Properties"),
            "the editor should be gone:\n{text}"
        );

        // The table now reaches the full width. That is the whole claim: the
        // space the editor was using goes to the table rather than being left
        // blank.
        let table_row = text
            .lines()
            .find(|line| line.contains("audio"))
            .expect("a track row");

        assert!(
            table_row.chars().count() >= 98,
            "the table should span the terminal, got {} columns:\n{text}",
            table_row.chars().count()
        );
    }
}
