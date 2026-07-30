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

/// Up or down. Modelled as data rather than as two unrelated variants, because
/// almost everything here comes in a pair and the pairing is a fact about the
/// domain, not a coincidence of naming.
///
/// The version with `MoveUp` and `MoveDown` as separate variants let a hint
/// label one of them and silently ignore the other, and that is exactly what
/// happened: "reorder" greyed out on the first track because availability was
/// read from the up direction alone. With the direction inside the action there
/// is no first direction to accidentally privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    /// +1 or -1, for arithmetic on an index.
    pub fn delta(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
        }
    }

    pub const BOTH: [Direction; 2] = [Direction::Up, Direction::Down];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Files,
    Tracks,
}

/// Everything the keyboard can ask for.
///
/// A closed list, so the keymap and the hint bar are both derived from one place
/// rather than kept in step by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Move the cursor, crossing into the neighbouring pane at an edge.
    MoveCursor(Direction),
    /// Move the *track* under the cursor.
    ReorderTrack(Direction),
    /// Step to the next or previous pane.
    CyclePane(Direction),
    /// Jump straight to a named pane.
    Focus(Pane),
    ToggleCopy,
    Edit,
    Quit,
}

impl Action {
    /// What the hint bar calls it. Directional actions share a label, which is
    /// what makes one hint able to cover both.
    pub fn label(self) -> &'static str {
        match self {
            Self::MoveCursor(_) => "move",
            Self::ReorderTrack(_) => "reorder",
            Self::CyclePane(_) => "cycle",
            Self::Focus(Pane::Files) => "files",
            Self::Focus(Pane::Tracks) => "tracks",
            Self::ToggleCopy => "copy",
            Self::Edit => "edit",
            Self::Quit => "quit",
        }
    }

    /// The same action in the other direction, if it has one.
    ///
    /// This is what a hint uses to cover its pair without needing to know which
    /// actions are pairs -- the action itself says.
    pub fn counterpart(self) -> Option<Action> {
        let flip = |direction: Direction| match direction {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        };

        match self {
            Self::MoveCursor(d) => Some(Self::MoveCursor(flip(d))),
            Self::ReorderTrack(d) => Some(Self::ReorderTrack(flip(d))),
            Self::CyclePane(d) => Some(Self::CyclePane(flip(d))),
            Self::Focus(Pane::Files) => Some(Self::Focus(Pane::Tracks)),
            Self::Focus(Pane::Tracks) => Some(Self::Focus(Pane::Files)),
            Self::ToggleCopy | Self::Edit | Self::Quit => None,
        }
    }
}

/// A request the core has to answer. Returned rather than performed, so that
/// navigation stays pure and testable and every RPC happens in one place.
///
/// `must_use` because dropping one silently means the user pressed a key and
/// nothing happened.
#[must_use]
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

/// What an action would do, worked out without doing it.
///
/// This exists so that "is this key available" and "what does this key do" are
/// the *same computation*. They used to be two functions that could disagree,
/// and they did: a hint dimmed while the key it described worked fine. Anything
/// derived from `Effect::Nothing` is now correct by construction rather than by
/// two implementations agreeing.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// The action would change nothing. The hint bar dims on exactly this.
    Nothing,
    /// Purely local: move the cursor, change focus.
    Local,
    /// The core has to be told, and its answer adopted.
    Ask(Request),
    /// Stop.
    Stop,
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

    /// Whether an action would do anything right now.
    ///
    /// Derived from [`Self::effect_of`] rather than computed separately, which is
    /// the point: a hint cannot claim something the key will not do.
    pub fn is_available(&self, action: Action) -> bool {
        self.effect_of(action) != Effect::Nothing
    }

    /// Reordering only means something for tracks that have a position in the
    /// track order. Chapters, tags and attachments do not.
    ///
    /// This is the one place a track *type* is interpreted on this side, and it
    /// is a presentation decision -- whether to offer the key -- not a merge
    /// rule. The core is still the authority: it declines the move regardless of
    /// what the hint bar showed.
    fn track_has_a_position(&self) -> bool {
        self.current_track()
            .is_some_and(|track| matches!(track.kind.as_str(), "video" | "audio" | "subtitles" | "buttons"))
    }

    /// Where the cursor would land, or nothing if it cannot move.
    fn cursor_destination(&self, direction: Direction) -> Option<(Focus, usize)> {
        match (self.focus, direction) {
            // Up from the first track crosses into the files, landing on the
            // nearest row -- the last one.
            (Focus::Tracks, Direction::Up) if self.track_cursor == 0 => {
                (!self.state.files.is_empty()).then(|| (Focus::Files, self.state.files.len() - 1))
            }
            (Focus::Tracks, Direction::Up) => Some((Focus::Tracks, self.track_cursor - 1)),

            (Focus::Tracks, Direction::Down) => (self.track_cursor + 1 < self.state.tracks.len())
                .then(|| (Focus::Tracks, self.track_cursor + 1)),

            // Down from the last file crosses into the tracks, landing first.
            (Focus::Files, Direction::Down) if self.file_cursor + 1 >= self.state.files.len() => {
                (!self.state.tracks.is_empty()).then_some((Focus::Tracks, 0))
            }
            (Focus::Files, Direction::Down) => Some((Focus::Files, self.file_cursor + 1)),

            (Focus::Files, Direction::Up) => {
                (self.file_cursor > 0).then(|| (Focus::Files, self.file_cursor - 1))
            }
        }
    }

    /// What `action` would do. Pure.
    pub fn effect_of(&self, action: Action) -> Effect {
        match action {
            Action::Quit => Effect::Stop,

            Action::CyclePane(_) => Effect::Local,

            Action::Focus(Pane::Files) => {
                if self.state.files.is_empty() { Effect::Nothing } else { Effect::Local }
            }
            Action::Focus(Pane::Tracks) => {
                if self.state.tracks.is_empty() { Effect::Nothing } else { Effect::Local }
            }

            Action::MoveCursor(direction) => match self.cursor_destination(direction) {
                Some(_) => Effect::Local,
                None => Effect::Nothing,
            },

            Action::ToggleCopy => match (self.focus, self.current_track()) {
                (Focus::Tracks, Some(track)) => Effect::Ask(Request::SetCopy {
                    track: track.id.clone(),
                    copy: !track.copy,
                }),
                _ => Effect::Nothing,
            },

            Action::Edit => {
                if self.focus == Focus::Tracks && self.current_track().is_some() {
                    Effect::Local
                } else {
                    Effect::Nothing
                }
            }

            Action::ReorderTrack(direction) => {
                if self.focus != Focus::Tracks || !self.track_has_a_position() {
                    return Effect::Nothing;
                }

                let room = match direction {
                    Direction::Up => self.track_cursor > 0,
                    Direction::Down => self.track_cursor + 1 < self.state.tracks.len(),
                };

                match (room, self.current_track()) {
                    (true, Some(track)) => Effect::Ask(Request::MoveTracks {
                        tracks: vec![track.id.clone()],
                        up: direction == Direction::Up,
                    }),
                    _ => Effect::Nothing,
                }
            }
        }
    }

    /// Applies an action. Returns a request when the core has to be told.
    pub fn act(&mut self, action: Action) -> Option<Request> {
        self.message = None;

        match self.effect_of(action) {
            Effect::Nothing => None,

            Effect::Stop => {
                self.running = false;
                None
            }

            Effect::Ask(request) => Some(request),

            Effect::Local => {
                match action {
                    Action::MoveCursor(direction) => {
                        if let Some((focus, index)) = self.cursor_destination(direction) {
                            self.focus = focus;
                            match focus {
                                Focus::Tracks => self.track_cursor = index,
                                Focus::Files => self.file_cursor = index,
                            }
                        }
                    }

                    Action::CyclePane(_) => {
                        self.focus = if self.focus == Focus::Tracks { Focus::Files } else { Focus::Tracks };
                    }

                    Action::Focus(Pane::Files) => self.focus = Focus::Files,
                    Action::Focus(Pane::Tracks) => self.focus = Focus::Tracks,

                    Action::Edit => self.message = Some("editing arrives with M2".to_owned()),

                    _ => {}
                }
                None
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

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.track_cursor, 1);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.track_cursor, 2);
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.track_cursor, 1);
    }

    #[test]
    fn the_cursor_crosses_into_the_next_pane_at_an_edge() {
        // The behaviour asked for: arrows navigate freely, including out of a
        // pane, rather than stopping dead and needing a different key.
        let mut app = app_with(2, &["video", "audio"]);
        assert_eq!(app.focus, Focus::Tracks);

        app.act(Action::MoveCursor(Direction::Up)); // at the top of the tracks
        assert_eq!(app.focus, Focus::Files, "should have crossed into the files");
        assert_eq!(app.file_cursor, 1, "and landed on the nearest row, the last one");

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.focus, Focus::Tracks, "and back again");
        assert_eq!(app.track_cursor, 0, "landing on the nearest row, the first");
    }

    #[test]
    fn the_outer_edges_are_dead_ends_rather_than_wrapping() {
        // Wrapping from the last track to the first file would make holding an
        // arrow key cycle forever, which hides where the list ends.
        let mut app = app_with(1, &["video", "audio"]);
        app.track_cursor = 1;

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.track_cursor, 1, "the bottom should stay put");
        assert_eq!(app.focus, Focus::Tracks);

        app.focus = Focus::Files;
        app.file_cursor = 0;
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.focus, Focus::Files, "the top should stay put");
    }

    #[test]
    fn hints_are_unavailable_exactly_when_the_action_would_do_nothing() {
        let mut app = app_with(0, &["video", "audio"]);

        // No files, so there is nowhere above the first track.
        assert!(!app.is_available(Action::MoveCursor(Direction::Up)), "up should be dimmed with no files above");
        assert!(app.is_available(Action::MoveCursor(Direction::Down)));

        app.track_cursor = 1;
        assert!(app.is_available(Action::MoveCursor(Direction::Up)));
        assert!(!app.is_available(Action::MoveCursor(Direction::Down)), "down should be dimmed at the last track");
    }

    #[test]
    fn reordering_is_offered_only_for_tracks_that_have_a_position() {
        // Chapters have no place in the track order, so offering the key would
        // be offering something that does nothing.
        let mut app = app_with(0, &["video", "chapters"]);

        app.track_cursor = 0;
        assert!(app.is_available(Action::ReorderTrack(Direction::Down)), "a video track can be reordered");

        app.track_cursor = 1;
        assert!(!app.is_available(Action::ReorderTrack(Direction::Up)), "a chapters track cannot");
        assert!(!app.is_available(Action::ReorderTrack(Direction::Down)));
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
        assert!(!app.is_available(Action::ReorderTrack(Direction::Up)), "nothing above the first row");
        assert!(app.is_available(Action::ReorderTrack(Direction::Down)), "but it can still go down");

        app.track_cursor = 2;
        assert!(app.is_available(Action::ReorderTrack(Direction::Up)));
        assert!(!app.is_available(Action::ReorderTrack(Direction::Down)), "nothing below the last row");

        // Only a single reorderable track has neither direction available.
        let alone = app_with(0, &["video"]);
        assert!(!alone.is_available(Action::ReorderTrack(Direction::Up)));
        assert!(!alone.is_available(Action::ReorderTrack(Direction::Down)));
    }

    #[test]
    fn quitting_stops_the_loop() {
        let mut app = app_with(0, &["video"]);
        assert!(app.running);
        app.act(Action::Quit);
        assert!(!app.running);
    }
}
