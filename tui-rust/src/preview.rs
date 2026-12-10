//! Off-screen frame rendering backed by the live [`Stage`] driver for CLI diagnostics and snapshot tests.

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use crate::app::{self, Action, App, Pane};
use crate::layout::{Column, Layout};
use crate::model::State;
use crate::runtime::Stage;
use crate::theme::Theme;
use crate::ui::{self, Focus};

/// Output of one off-screen [`Preview::render`] pass.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub buffer: ratatui::buffer::Buffer,
    pub drawn: ui::Drawn,
}

impl Rendered {
    /// Newline-joined text of the frame with trailing blanks trimmed per row.
    pub fn text(&self) -> String {
        buffer_to_text(&self.buffer)
    }

    /// Full-width rows indexed 1:1 with `self.buffer` terminal coordinates.
    pub fn lines(&self) -> Vec<String> {
        (0..self.buffer.area.height)
            .map(|y| {
                (0..self.buffer.area.width)
                    .map(|x| self.buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }
}

/// Configurable off-screen [`Stage`] fixture driving the real layout, hints, and `ui::render` path.
pub struct Preview {
    stage: Stage,
}

impl Preview {
    /// Starts a preview over `state` using the default layout and dark theme.
    pub fn new(state: State) -> Self {
        Self::from_app(App::new(state))
    }

    /// Starts a preview over an existing configured [`App`].
    pub fn from_app(app: App) -> Self {
        Self {
            stage: Stage::new(app, Theme::dark()),
        }
    }

    pub fn app(&self) -> &App {
        &self.stage.app
    }

    pub fn app_mut(&mut self) -> &mut App {
        &mut self.stage.app
    }

    pub fn stage_mut(&mut self) -> &mut Stage {
        &mut self.stage
    }

    pub fn layout(mut self, layout: Layout) -> Self {
        self.stage.base_layout = layout;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.stage.theme = theme;
        self
    }

    pub fn schema(mut self, schema: Vec<crate::wire::Property>) -> Self {
        self.stage.app.learn_schema(schema);
        self
    }

    pub fn focus(mut self, focus: Focus) -> Self {
        let _ = match focus {
            Focus::Files => self.stage.app.act(Action::Focus(Pane::Files)),
            Focus::Tracks => self.stage.app.act(Action::Focus(Pane::Tracks)),
            Focus::Properties => self.stage.app.act(Action::Focus(Pane::Properties)),
            Focus::Destination => self.stage.app.act(Action::FocusDestination),
        };
        self
    }

    pub fn row(mut self, cursor: usize) -> Self {
        let len = self.stage.app.rows().len();
        self.stage.app.tracks.place(cursor, len);
        self
    }

    pub fn scroll(mut self, cursor: usize, offset: usize) -> Self {
        let len = self.stage.app.rows().len();
        self.stage.app.tracks.place_scrolled(cursor, offset, len);
        self
    }

    pub fn file_row(mut self, cursor: usize) -> Self {
        let len = self.stage.app.state.files.len();
        self.stage.app.files.place(cursor, len);
        self
    }

    pub fn cell(mut self, column: Column) -> Self {
        self.stage.app.select_cell(column);
        self
    }

    pub fn dragging(mut self, pane: Pane, edge: Option<app::Direction>) -> Self {
        self.stage.pointer.hold(pane, edge);
        self
    }

    pub fn measuring(mut self, files: Vec<String>) -> Self {
        self.stage.app.mark_measuring(files);
        self
    }

    pub fn notice(mut self, text: impl Into<String>) -> Self {
        self.stage.app.set_notice(text.into());
        self
    }

    pub fn elapsed_ms(mut self, ms: u128) -> Self {
        self.stage.elapsed_ms = ms;
        self
    }

    /// Advances the elapsed timer by `delta` milliseconds (for handover arrival checks).
    pub fn advance_ms(&mut self, delta: u128) {
        self.stage.elapsed_ms = self.stage.elapsed_ms.saturating_add(delta);
    }

    /// Synchronizes viewports, runs [`Stage::render`], and returns the buffer paired with [`ui::Drawn`].
    pub fn render(&mut self, width: u16, height: u16) -> Rendered {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("the test backend cannot fail");
        self.stage
            .render(&mut terminal)
            .expect("off-screen stage render cannot fail");
        Rendered {
            buffer: terminal.backend().buffer().clone(),
            drawn: self.stage.drawn.clone(),
        }
    }
}

fn buffer_to_text(buffer: &ratatui::buffer::Buffer) -> String {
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

/// Renders one frame of `state` and returns it as newline-joined rows with trailing blanks trimmed.
pub fn render_to_text(state: &State, layout: &Layout, width: u16, height: u16) -> String {
    Preview::new(state.clone())
        .layout(layout.clone())
        .render(width, height)
        .text()
}

/// Renders one frame of `state` with the track cursor at `cursor`.
pub fn render_state(
    state: &State,
    layout: &Layout,
    width: u16,
    height: u16,
    cursor: usize,
) -> String {
    render_state_with_schema(state, &[], layout, width, height, cursor)
}

/// Renders one frame of `state` using track schema `schema` and track cursor `cursor`.
pub fn render_state_with_schema(
    state: &State,
    schema: &[crate::wire::Property],
    layout: &Layout,
    width: u16,
    height: u16,
    cursor: usize,
) -> String {
    Preview::new(state.clone())
        .schema(schema.to_vec())
        .layout(layout.clone())
        .row(cursor)
        .render(width, height)
        .text()
}

/// Renders the full frame and every track's unclipped properties for `--inspect`.
pub fn inspect(state: &State, layout: &Layout, width: u16, mode: crate::theme::Mode) -> String {
    inspect_with_schema(state, &[], layout, width, mode)
}

/// Renders the full frame and every track's unclipped properties using `schema` for `--inspect`.
pub fn inspect_with_schema(
    state: &State,
    schema: &[crate::wire::Property],
    layout: &Layout,
    width: u16,
    mode: crate::theme::Mode,
) -> String {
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
        .saturating_add(app::rows_of(state).len() as u16)
        .saturating_add(2);
    let top = Preview::new(state.clone())
        .schema(schema.to_vec())
        .layout(frame_layout)
        .theme(theme)
        .render(width, frame_height)
        .text();
    let mut out = vec![top];

    for (index, track) in state.tracks.iter().enumerate() {
        let heading = format!("── {index}: {} ", state.describe_track(track));
        out.push(format!(
            "\n{heading}{}",
            "─".repeat((pane as usize).saturating_sub(ui::display_width(&heading)))
        ));

        for line in
            ui::editor::lines_for(state, schema, layout, &theme, Some(track), 1, pane, false).lines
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
    app::rows_of(state)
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
            {"id":"t5","type":"subtitles","codec":"SubRip/SRT","language":"en","name":"","copy":true,"enabled":true,"default":false,"forced":false,"appended":false,"extractableExtension":"srt","properties":{}},
            {"id":"t6","type":"subtitles","codec":"SubRip/SRT","language":"de","name":"Forced","copy":true,"enabled":false,"default":false,"forced":true,"appended":false,"extractableExtension":"srt","properties":{}},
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
    use super::*;

    #[test]
    fn cli_diagnostic_helpers_render_sample_and_inspect_all_themes() {
        let state = sample_state();
        let layout = Layout::default();

        let text = render_to_text(&state, &layout, 100, 24);
        assert!(text.contains("Tracks (7 · 1 chapter · 2 tags)"));
        assert!(text.contains("Show.S01E01.part1.mkv"));

        let row = row_for_track(&state, 2).expect("track 2 row");
        let focused = render_state(&state, &layout, 100, 24, row);
        assert!(focused.contains("Surround 5.1"));

        for mode in [
            crate::theme::Mode::Dark,
            crate::theme::Mode::Light,
            crate::theme::Mode::Plain,
        ] {
            let inspected = inspect(&state, &layout, 100, mode);
            assert!(inspected.contains("── 0: video"));
            assert!(inspected.contains("Surround"));
        }
    }
}
