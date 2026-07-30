//! What the keyboard does, and where the cursor is.
//!
//! Kept apart from drawing and from the terminal so that navigation is testable
//! as arithmetic: [`App::act`] takes an [`Action`] and mutates state, and nothing
//! in here knows what a key is. The keymap turns keys into actions; this decides
//! what an action means.
//!
//! No merge rules live here either. Toggling copy on a track sends
//! `merge.setCopy` and adopts whatever comes back, because whether a track *can*
//! be copied depends on its parent — a rule the core owns.

use crate::model::State;
use crate::ui::Focus;

/// Everything the keyboard can ask for. A closed list, so the keymap and the
/// hint bar are both derived from one place rather than kept in step by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    /// Jump straight to a pane by name, rather than stepping towards it.
    FocusFiles,
    FocusTracks,
    NextPane,
    PreviousPane,
    /// Reorder the track under the cursor.
    MoveUp,
    MoveDown,
    ToggleCopy,
    Edit,
    Quit,
}

impl Action {
    /// What the hint bar calls it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Up | Self::Down => "move",
            Self::FocusFiles => "files",
            Self::FocusTracks => "tracks",
            Self::NextPane | Self::PreviousPane => "cycle",
            Self::MoveUp | Self::MoveDown => "reorder",
            Self::ToggleCopy => "copy",
            Self::Edit => "edit",
            Self::Quit => "quit",
        }
    }
}

/// A request the core has to answer. Returned rather than performed, so that
/// navigation stays pure and testable and every RPC happens in one place.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetCopy { track: String, copy: bool },
    MoveTracks { tracks: Vec<String>, up: bool },
}

pub struct App {
    pub state: State,
    pub focus: Focus,
    pub track_cursor: usize,
    pub file_cursor: usize,
    pub message: Option<String>,
    pub running: bool,
}

impl App {
    pub fn new(state: State) -> Self {
        Self {
            state,
            // Tracks, not files: it is the pane you work in, and starting there
            // saves a keypress on every session.
            focus: Focus::Tracks,
            track_cursor: 0,
            file_cursor: 0,
            message: None,
            running: true,
        }
    }

    /// The track the cursor is on, if any.
    pub fn current_track(&self) -> Option<&crate::model::Track> {
        self.state.tracks.get(self.track_cursor)
    }

    /// Whether an action would do anything right now. The hint bar dims what it
    /// cannot do, so the keys on offer are always the keys that work — a hint
    /// that silently does nothing is worse than no hint.
    pub fn is_available(&self, action: Action) -> bool {
        match action {
            Action::Quit | Action::NextPane | Action::PreviousPane => true,

            Action::FocusFiles => !self.state.files.is_empty(),
            Action::FocusTracks => !self.state.tracks.is_empty(),

            Action::Up => match self.focus {
                // Never a dead end: at the top of the tracks the cursor crosses
                // into the file list.
                Focus::Tracks => self.track_cursor > 0 || !self.state.files.is_empty(),
                Focus::Files => self.file_cursor > 0,
            },

            Action::Down => match self.focus {
                Focus::Files => !self.state.files.is_empty() || !self.state.tracks.is_empty(),
                Focus::Tracks => self.track_cursor + 1 < self.state.tracks.len(),
            },

            Action::ToggleCopy | Action::Edit => self.focus == Focus::Tracks && self.current_track().is_some(),

            Action::MoveUp => self.can_reorder() && self.track_cursor > 0,
            Action::MoveDown => self.can_reorder() && self.track_cursor + 1 < self.state.tracks.len(),
        }
    }

    /// Reordering only means something for tracks that have a position in the
    /// track order. Chapters, tags and attachments do not.
    ///
    /// This is the one place a track *type* is interpreted on this side, and it
    /// is a presentation decision — whether to offer the key — not a merge rule.
    /// The core is still the authority: it declines the move regardless of what
    /// the hint bar showed.
    fn can_reorder(&self) -> bool {
        self.focus == Focus::Tracks
            && self
                .current_track()
                .is_some_and(|track| matches!(track.kind.as_str(), "video" | "audio" | "subtitles" | "buttons"))
    }

    /// Applies an action. Returns a request when the core has to be told.
    pub fn act(&mut self, action: Action) -> Option<Request> {
        self.message = None;

        match action {
            Action::Quit => {
                self.running = false;
                None
            }

            Action::NextPane => {
                self.focus = if self.focus == Focus::Tracks { Focus::Files } else { Focus::Tracks };
                None
            }
            Action::PreviousPane => {
                self.focus = if self.focus == Focus::Files { Focus::Tracks } else { Focus::Files };
                None
            }

            Action::FocusFiles => {
                if !self.state.files.is_empty() {
                    self.focus = Focus::Files;
                }
                None
            }
            Action::FocusTracks => {
                if !self.state.tracks.is_empty() {
                    self.focus = Focus::Tracks;
                }
                None
            }

            Action::Up => {
                self.move_cursor(-1);
                None
            }
            Action::Down => {
                self.move_cursor(1);
                None
            }

            Action::ToggleCopy => self.current_track().map(|track| Request::SetCopy {
                track: track.id.clone(),
                copy: !track.copy,
            }),

            Action::MoveUp | Action::MoveDown => {
                let up = action == Action::MoveUp;
                self.current_track().map(|track| Request::MoveTracks {
                    tracks: vec![track.id.clone()],
                    up,
                })
            }

            Action::Edit => {
                self.message = Some("editing arrives with M2".to_owned());
                None
            }
        }
    }

    /// Moves the cursor, crossing into the neighbouring pane at an edge.
    ///
    /// Crossing rather than stopping: a cursor that sticks at the top of a list
    /// makes you reach for a different key to get out of it, and the arrow key
    /// you are already holding is the obvious way. Coming *into* a pane the
    /// cursor lands on the nearest row -- the last when arriving from below,
    /// the first when arriving from above -- so movement stays continuous.
    fn move_cursor(&mut self, delta: i32) {
        match self.focus {
            Focus::Tracks => {
                let last = self.state.tracks.len().saturating_sub(1);

                if delta < 0 && self.track_cursor == 0 {
                    if !self.state.files.is_empty() {
                        self.focus = Focus::Files;
                        self.file_cursor = self.state.files.len() - 1;
                    }
                    return;
                }

                if delta > 0 && self.track_cursor >= last {
                    return; // the bottom of the last pane: nowhere to go
                }

                self.track_cursor = (self.track_cursor as i32 + delta).clamp(0, last as i32) as usize;
            }

            Focus::Files => {
                let last = self.state.files.len().saturating_sub(1);

                if delta > 0 && self.file_cursor >= last {
                    if !self.state.tracks.is_empty() {
                        self.focus = Focus::Tracks;
                        self.track_cursor = 0;
                    }
                    return;
                }

                if delta < 0 && self.file_cursor == 0 {
                    return; // the top of the first pane
                }

                self.file_cursor = (self.file_cursor as i32 + delta).clamp(0, last as i32) as usize;
            }
        }
    }

    /// Replaces the mirrored state, keeping the cursor pointing at the same
    /// track where possible.
    ///
    /// Replaced rather than patched: every mutating call returns the new state,
    /// and patching locally would mean knowing rules the core owns.
    pub fn adopt(&mut self, state: State) {
        // Follow the id, not the index -- a reorder moves rows around, and an
        // index would leave the cursor on whatever slid into that slot.
        let was_on = self.current_track().map(|track| track.id.clone());

        self.state = state;

        if let Some(id) = was_on {
            if let Some(index) = self.state.tracks.iter().position(|track| track.id == id) {
                self.track_cursor = index;
            }
        }

        self.track_cursor = self.track_cursor.min(self.state.tracks.len().saturating_sub(1));
        self.file_cursor = self.file_cursor.min(self.state.files.len().saturating_sub(1));
    }

    /// The ids an edit applies to. One track for now; M2 adds multi-select.
    pub fn selected(&self) -> Vec<String> {
        self.current_track().map(|track| vec![track.id.clone()]).into_iter().flatten().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with(files: usize, tracks: &[&str]) -> App {
        let files: Vec<String> = (0..files)
            .map(|i| format!(r#"{{"id":"f{i}","fileName":"/f{i}.mkv"}}"#))
            .collect();
        let tracks: Vec<String> = tracks
            .iter()
            .enumerate()
            .map(|(i, kind)| format!(r#"{{"id":"t{i}","type":"{kind}","copy":true,"enabled":true}}"#))
            .collect();

        let json = format!(
            r#"{{"global":{{}},"files":[{}],"tracks":[{}]}}"#,
            files.join(","),
            tracks.join(",")
        );

        App::new(serde_json::from_str(&json).expect("the fixture should parse"))
    }

    #[test]
    fn arrows_move_within_the_track_list() {
        let mut app = app_with(1, &["video", "audio", "subtitles"]);

        app.act(Action::Down);
        assert_eq!(app.track_cursor, 1);
        app.act(Action::Down);
        assert_eq!(app.track_cursor, 2);
        app.act(Action::Up);
        assert_eq!(app.track_cursor, 1);
    }

    #[test]
    fn the_cursor_crosses_into_the_next_pane_at_an_edge() {
        // The behaviour asked for: arrows navigate freely, including out of a
        // pane, rather than stopping dead and needing a different key.
        let mut app = app_with(2, &["video", "audio"]);
        assert_eq!(app.focus, Focus::Tracks);

        app.act(Action::Up); // at the top of the tracks
        assert_eq!(app.focus, Focus::Files, "should have crossed into the files");
        assert_eq!(app.file_cursor, 1, "and landed on the nearest row, the last one");

        app.act(Action::Down);
        assert_eq!(app.focus, Focus::Tracks, "and back again");
        assert_eq!(app.track_cursor, 0, "landing on the nearest row, the first");
    }

    #[test]
    fn the_outer_edges_are_dead_ends_rather_than_wrapping() {
        // Wrapping from the last track to the first file would make holding an
        // arrow key cycle forever, which hides where the list ends.
        let mut app = app_with(1, &["video", "audio"]);
        app.track_cursor = 1;

        app.act(Action::Down);
        assert_eq!(app.track_cursor, 1, "the bottom should stay put");
        assert_eq!(app.focus, Focus::Tracks);

        app.focus = Focus::Files;
        app.file_cursor = 0;
        app.act(Action::Up);
        assert_eq!(app.focus, Focus::Files, "the top should stay put");
    }

    #[test]
    fn hints_are_unavailable_exactly_when_the_action_would_do_nothing() {
        let mut app = app_with(0, &["video", "audio"]);

        // No files, so there is nowhere above the first track.
        assert!(!app.is_available(Action::Up), "up should be dimmed with no files above");
        assert!(app.is_available(Action::Down));

        app.track_cursor = 1;
        assert!(app.is_available(Action::Up));
        assert!(!app.is_available(Action::Down), "down should be dimmed at the last track");
    }

    #[test]
    fn reordering_is_offered_only_for_tracks_that_have_a_position() {
        // Chapters have no place in the track order, so offering the key would
        // be offering something that does nothing.
        let mut app = app_with(0, &["video", "chapters"]);

        app.track_cursor = 0;
        assert!(app.is_available(Action::MoveDown), "a video track can be reordered");

        app.track_cursor = 1;
        assert!(!app.is_available(Action::MoveUp), "a chapters track cannot");
        assert!(!app.is_available(Action::MoveDown));
    }

    #[test]
    fn toggling_copy_asks_the_core_rather_than_deciding() {
        // Whether a track can be copied depends on its parent, which is a rule
        // the core owns -- so this produces a request, not a mutation.
        let mut app = app_with(0, &["audio"]);

        let request = app.act(Action::ToggleCopy).expect("should ask the core");
        assert_eq!(request, Request::SetCopy { track: "t0".to_owned(), copy: false });
        assert!(app.state.tracks[0].copy, "the local copy must not change until the core answers");
    }

    #[test]
    fn adopting_state_keeps_the_cursor_on_the_same_track_after_a_reorder() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.track_cursor = 2; // on t2

        // The core reports the same tracks in a different order.
        let reordered = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[
                 {"id":"t2","type":"subtitles","copy":true,"enabled":true},
                 {"id":"t0","type":"video","copy":true,"enabled":true},
                 {"id":"t1","type":"audio","copy":true,"enabled":true}]}"#,
        )
        .unwrap();

        app.adopt(reordered);
        assert_eq!(app.track_cursor, 0, "the cursor should follow t2 to its new row");
        assert_eq!(app.current_track().unwrap().id, "t2");
    }

    #[test]
    fn adopting_a_shorter_state_pulls_the_cursor_back_into_range() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.track_cursor = 2;

        let fewer = serde_json::from_str(r#"{"global":{},"files":[],"tracks":[{"id":"t9","type":"video"}]}"#).unwrap();
        app.adopt(fewer);

        assert_eq!(app.track_cursor, 0, "a stale index would point past the end");
    }

    #[test]
    fn a_reorder_hint_stays_live_at_the_top_of_the_list() {
        // The reported bug: the first video track is perfectly reorderable --
        // downwards -- but the hint greyed out because availability was read
        // from the up direction alone.
        let mut app = app_with(0, &["video", "audio", "subtitles"]);

        app.track_cursor = 0;
        assert!(!app.is_available(Action::MoveUp), "nothing above the first row");
        assert!(app.is_available(Action::MoveDown), "but it can still go down");

        app.track_cursor = 2;
        assert!(app.is_available(Action::MoveUp));
        assert!(!app.is_available(Action::MoveDown), "nothing below the last row");

        // Only a single reorderable track has neither direction available.
        let alone = app_with(0, &["video"]);
        assert!(!alone.is_available(Action::MoveUp));
        assert!(!alone.is_available(Action::MoveDown));
    }

    #[test]
    fn quitting_stops_the_loop() {
        let mut app = app_with(0, &["video"]);
        assert!(app.running);
        app.act(Action::Quit);
        assert!(!app.running);
    }
}
