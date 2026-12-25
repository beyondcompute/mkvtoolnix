use super::opening::{OPENING_KEYS, opening_label};
use super::saving::{SAVING_KEYS, SavingPurpose, SavingTarget, Spot, saving_label};
use super::*;
use proptest::prelude::*;
use unicode_segmentation::UnicodeSegmentation;

    fn app_with(files: usize, tracks: &[&str]) -> App {
        let files: Vec<String> = (0..files)
            .map(|i| format!(r#"{{"id":"f{i}","fileName":"/f{i}.mkv"}}"#))
            .collect();
        let tracks: Vec<String> = tracks
            .iter()
            .enumerate()
            .map(|(i, kind)| {
                format!(r#"{{"id":"t{i}","type":"{kind}","copy":true,"enabled":true,"file":"f0"}}"#)
            })
            .collect();

        let json = format!(
            r#"{{"global":{{}},"files":[{}],"tracks":[{}]}}"#,
            files.join(","),
            tracks.join(",")
        );

        App::new(serde_json::from_str(&json).expect("the fixture should parse"))
    }

    fn app_with_destination(destination: &str) -> App {
        App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0", "codec": "AC-3"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        )
    }

    fn type_saving(app: &mut App, text: &str) {
        use crossterm::event::{KeyCode, KeyModifiers};
        for character in text.chars() {
            app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
        }
    }

    fn type_opening(app: &mut App, text: &str) {
        use crossterm::event::{KeyCode, KeyModifiers};
        for character in text.chars() {
            app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }
    }

    #[test]
    fn a_viewport_cannot_be_put_into_a_state_the_screen_could_not_draw() {
        // What the properties used to assert, now asserted of the type that holds it -- and there is no other way in: cursor and offset are private, and every method that moves either ends by settling both.
        let mut view = Viewport::default();

        // Past the end of the list is not reachable, however it is asked for.
        view.move_to(99, 5, 3);
        assert_eq!(view.cursor(), 4, "clamped to the last row");
        assert!(
            view.cursor() >= view.offset() && view.cursor() < view.offset() + 3,
            "and on screen"
        );

        // A list that shrinks under the cursor takes it with it.
        view.follow(2, 3);
        assert!(view.cursor() < 2);
        assert_eq!(
            view.offset(),
            0,
            "with nothing scrolled off a list that fits"
        );

        // An empty list has nowhere to point.
        view.follow(0, 3);
        assert_eq!((view.cursor(), view.offset()), (0, 0));

        // Scrolled deep, then given a taller window: no blank rows below while there is content above.
        let mut deep = Viewport::default();
        deep.move_to(40, 50, 5);
        deep.follow(50, 30);
        assert_eq!(
            deep.offset(),
            20,
            "the window sits against the end of the list"
        );
    }

    #[test]
    fn walking_a_long_list_moves_the_window_only_when_it_has_to() {
        // Reported as the scrollbar jiggling: it moved on keypresses where nothing on screen should have.
        const ROWS: usize = 6;
        let mut app = app_with(1, &["audio"; 40]);

        // One frame, as the loop draws it: the height arrives, then the window settles, then the screen is drawn from what it settled on.
        let frame = |app: &mut App| {
            app.set_viewport(ROWS, 3, 10, 10);
            (app.tracks.cursor(), app.tracks.offset())
        };

        // Down to the fold and one past it.
        for _ in 0..ROWS - 1 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            frame(&mut app),
            (ROWS - 1, 0),
            "the window moved before it had to"
        );

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            frame(&mut app),
            (ROWS, 1),
            "the window did not follow the cursor off the bottom"
        );

        // Deeper in, and then back up.
        for _ in 0..6 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        let (cursor, offset) = frame(&mut app);
        assert_eq!((cursor, offset), (12, 7));

        for step in 1..ROWS {
            app.act(Action::MoveCursor(Direction::Up));
            assert_eq!(
                frame(&mut app),
                (cursor - step, offset),
                "the window moved while the cursor was still inside it, {step} rows up"
            );
        }

        // Only when the cursor reaches the top row does the window come with it.
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            frame(&mut app),
            (offset - 1, offset - 1),
            "the window did not follow off the top"
        );
    }

    #[test]
    fn adopting_a_state_is_not_a_reason_to_scroll() {
        // Every edit adopts a state, so a window that re-derived itself on adopt moved the list under the hand of whoever was editing.
        const ROWS: usize = 6;
        let mut app = app_with(1, &["audio"; 40]);
        app.tracks.move_to(20, app.rows().len(), ROWS);
        app.set_viewport(ROWS, 3, 10, 10);

        let before = (app.tracks.cursor(), app.tracks.offset());

        let same = app.state.clone();
        app.adopt(same);
        app.set_viewport(ROWS, 3, 10, 10);

        assert_eq!(
            (app.tracks.cursor(), app.tracks.offset()),
            before,
            "the same state scrolled the list"
        );
    }

    #[test]
    fn down_walks_back_to_the_cell_and_then_out_of_it() {
        // The list is drawn above the cell, so up goes into it and down comes back.
        let mut app = app_with(1, &["audio", "audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Language]);
        app.set_viewport(6, 4, 4, 0);

        let matches: Vec<crate::model::Language> = ["fin", "fij", "fil"]
            .iter()
            .map(|tag| crate::model::Language {
                tag: (*tag).to_owned(),
                name: (*tag).to_owned(),
                common: false,
            })
            .collect();

        assert!(
            app.type_into_cell("fi".to_owned(), matches),
            "the field did not open"
        );
        assert_eq!(
            app.typing().map(|field| field.at()),
            Some(0),
            "it opens on the match beside the cell"
        );

        // Up, into the list.
        app.step_match(true);
        app.step_match(true);
        assert_eq!(app.typing().map(|field| field.at()), Some(2));

        // Down, back towards it, twice -- and the cell is still open both times.
        let at_the_start = app.tracks.cursor();
        assert_eq!(app.down_in_matches(), None, "stepping back is not a commit");
        assert_eq!(app.down_in_matches(), None);
        assert_eq!(
            app.typing().map(|field| field.at()),
            Some(0),
            "it should be back at the nearest match"
        );
        assert_eq!(
            app.tracks.cursor(),
            at_the_start,
            "walking the list moved the table"
        );

        // And once more: out of the cell, onto the next track, with the choice stored on the way.
        let leaving = app.down_in_matches();

        assert!(
            matches!(leaving, Some(Request::SetTrack { .. })),
            "leaving did not store the choice: {leaving:?}"
        );
        assert!(app.typing().is_none(), "the field is still open");
        assert_eq!(
            app.tracks.cursor(),
            at_the_start + 1,
            "it did not move to the next track"
        );
    }

    #[test]
    fn a_click_in_the_open_box_chooses_without_opening() {
        // Selecting, not opening.
        let directory = tempfile::tempdir().expect("a scratch directory");
        for name in ["one.mkv", "two.mkv", "three.mkv"] {
            std::fs::write(directory.path().join(name), []).expect("a fixture file");
        }

        let state: State = serde_json::from_str(&format!(
            r#"{{"global":{{}},"files":[{{"id":"f0","fileName":"{}/one.mkv"}}],"tracks":[]}}"#,
            directory.path().display()
        ))
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.act(Action::Open);
        assert_eq!(app.mode().opening().expect("open").at(), 0);

        assert!(app.point_in_opening(2), "the click did not choose");
        assert_eq!(
            app.mode().opening().expect("still open").at(),
            2,
            "the box's cursor did not move"
        );
        assert!(app.mode().covers_the_panes(), "choosing closed the box");

        // Clamped rather than trusted: the geometry works the entry out, and the list can be relisted underneath it by the next keystroke.
        assert!(app.point_in_opening(99));
        let field = app.mode().opening().expect("still open");
        assert_eq!(
            field.at(),
            field.matches().len() - 1,
            "a click past the end went past the end"
        );
    }

    #[test]
    fn dragging_a_scrollbar_moves_the_window_and_takes_the_cursor_along() {
        // The window leads, which is the opposite of everywhere else: the cursor normally moves and the window catches up.
        let mut app = app_with(1, &["video", "audio", "subtitles", "buttons", "chapters"]);
        app.set_viewport(2, 2, 2, 0);

        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.tracks.offset(), 0);

        // Dragged down the list. The cursor was at the top and cannot stay there.
        app.act(Action::ScrollTo(Pane::Tracks, 3));

        assert_eq!(app.tracks.offset(), 3, "the window did not move");
        assert!(
            app.tracks.cursor() >= 3,
            "the cursor was left off the top of the screen"
        );
        assert!(
            app.tracks.cursor() < 3 + 2,
            "the cursor was left off the bottom"
        );

        // Dragged back to where the cursor already is: it stays put, because it is still on screen.
        let resting = app.tracks.cursor();
        app.act(Action::ScrollTo(Pane::Tracks, resting.saturating_sub(1)));
        assert_eq!(
            app.tracks.cursor(),
            resting,
            "the cursor moved when it did not have to"
        );

        // Past the end: the list stops with its last row at the bottom rather than scrolling into blank space.
        app.act(Action::ScrollTo(Pane::Tracks, 99));
        assert_eq!(
            app.tracks.offset(),
            app.rows().len() - 2,
            "it scrolled past the end"
        );

        // And a drag that would change nothing is refused, so a gesture that moves the pointer inside one cell does not report a scroll of zero.
        assert_eq!(
            app.effect_of(Action::ScrollTo(Pane::Tracks, 99)),
            Effect::Nothing
        );
        assert_eq!(
            app.effect_of(Action::ScrollTo(Pane::Tracks, 0)),
            Effect::Local
        );
    }

    #[test]
    fn each_pane_scrolls_on_its_own_bar() {
        let mut app = app_with(6, &["video", "audio"]);
        app.set_viewport(2, 2, 2, 0);

        app.act(Action::ScrollTo(Pane::Files, 3));

        assert_eq!(app.files.offset(), 3, "the files pane did not scroll");
        assert_eq!(app.tracks.offset(), 0, "the tracks pane scrolled with it");
    }

    #[test]
    fn pressing_the_stuck_captions_does_not_scroll_the_list_to_them() {
        // The point of the sticky header: the control stays put.
        let mut app = tagged_app();

        // Scrolled past them, with the cursor down among the tags rows.
        let last = app.rows().len() - 1;
        app.tracks.move_to(last, app.rows().len(), 3);
        app.set_viewport(3, 3, 3, 3);

        let offset = app.tracks.offset();
        let cursor = app.tracks.cursor();
        assert!(
            tags_captions_stuck(&app.rows(), offset),
            "the fixture does not stick the captions"
        );

        // What a click on the tick in the header produces, from `mouse::actions`.
        let effect = app.effect_of(Action::ToggleAllTags);
        assert!(
            matches!(effect, Effect::Ask(Request::SetCopy { .. })),
            "the tick did nothing: {effect:?}"
        );

        assert_eq!(app.tracks.offset(), offset, "asking moved the list");
        assert_eq!(app.tracks.cursor(), cursor, "asking moved the cursor");
    }

    #[test]
    fn an_extent_cannot_scroll_past_what_it_measures() {
        let mut extent = Extent::default();
        extent.measured(4, 10);
        assert_eq!(extent.limit(), 6);

        extent.scroll_by(100);
        assert_eq!(extent.scroll(), 6, "clamped to the lines that do not fit");

        extent.scroll_by(-100);
        assert_eq!(extent.scroll(), 0, "and never above the first line");

        // A wider terminal wraps less, so the same text needs fewer lines and the old scroll no longer exists.
        extent.scroll_to(6);
        extent.measured(4, 5);
        assert_eq!(extent.scroll(), 1, "re-clamped by what it now measures");

        // Nothing to scroll at all.
        extent.measured(10, 3);
        assert_eq!((extent.scroll(), extent.limit()), (0, 0));
    }

    #[test]
    fn pressing_u_and_shift_u_reaches_undo_and_redo() {
        // End to end through the keymap, because the test that existed asserted only that `Action::Redo` produces a redo request -- which was true while the key that should have produced the action did not.
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let with = |undo: bool, redo: bool| {
            let json = format!(
                r#"{{"files":[],"tracks":[],"undo":{{"can":{undo},"label":"copy"}},"redo":{{"can":{redo},"label":"copy"}}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        let keymap = crate::keys::default_keymap();
        let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| -> Option<Request> {
            let action = crate::keys::action_for(&keymap, KeyEvent::new(code, modifiers))?;
            app.is_available(action).then(|| app.act(action)).flatten()
        };

        for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
            let mut app = with(false, true);
            assert_eq!(
                press(&mut app, KeyCode::Char('U'), modifiers),
                Some(Request::Redo),
                "shift+U should redo whether or not the terminal reports the shift ({modifiers:?})"
            );
        }

        let mut app = with(true, false);
        assert_eq!(
            press(&mut app, KeyCode::Char('u'), KeyModifiers::NONE),
            Some(Request::Undo)
        );

        // And neither fires when the core says there is nothing to do, so the key is not merely quiet -- it is unavailable, which is what dims it.
        let mut app = with(false, false);
        assert_eq!(
            press(&mut app, KeyCode::Char('u'), KeyModifiers::NONE),
            None
        );
        assert_eq!(
            press(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT),
            None
        );
    }

    #[test]
    fn a_shadowed_key_is_dimmed() {
        use crate::keys;

        let keymap = keys::default_keymap();

        // Lower-case letters are letters while a cell takes text, so every hint bound to one has to stop advertising itself.
        for open in [false, true] {
            assert!(
                keys::shadowed_by_typing(&keymap, "q", open),
                "q is a letter there"
            );
            assert!(
                keys::shadowed_by_typing(&keymap, "x", open),
                "and so is the row editor"
            );
            assert!(
                keys::shadowed_by_typing(&keymap, "u", open),
                "and undo"
            );

            // These are not: tab, uppercase, control chords, or symbols.
            assert!(!keys::shadowed_by_typing(&keymap, "arrows", open));
            assert!(!keys::shadowed_by_typing(&keymap, "f/t/p/d", open));
            assert!(
                !keys::shadowed_by_typing(&keymap, "< >", open),
                "reordering must survive a field"
            );
            assert!(
                !keys::shadowed_by_typing(&keymap, "U", open),
                "and so must the capital ones"
            );
            // A modifier makes ctrl+u a command rather than text.
            assert!(
                !keys::shadowed_by_typing(&keymap, "ctrl+u", open),
                "ctrl+u is not a u"
            );
        }

        // Space toggles copy when resting on `lang`, and types inside an open query.
        assert!(!keys::shadowed_by_typing(&keymap, "space", false));
        assert!(keys::shadowed_by_typing(&keymap, "space", true));
    }

    #[test]
    fn muxing_is_offered_only_when_there_is_something_to_mux() {
        // A key that reports a refusal is a key that should have been dim.
        let with = |destination: &str, copy: bool, muxing: bool| {
            let json = format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                     "tracks":[{{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":{copy}}}],
                     "global":{{"destination":"{destination}"}},
                     "muxing":{muxing}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        assert_eq!(
            with("", true, false).effect_of(Action::Mux),
            Effect::Nothing,
            "nowhere to put it"
        );
        assert_eq!(
            with("/x/out.mkv", false, false).effect_of(Action::Mux),
            Effect::Nothing,
            "nothing to put there"
        );
        assert_eq!(
            with("/x/out.mkv", true, false).effect_of(Action::Mux),
            Effect::Ask(Request::Mux {
                overwrite: false,
                allow_incomplete: false,
            })
        );

        // While one runs, the same key stops it: it is the only thing that key could mean then, and a second mux is what the core refuses anyway.
        assert_eq!(
            with("/x/out.mkv", true, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );

        // Even with nothing to mux -- what is running is running regardless of what the configuration says now.
        assert_eq!(
            with("", false, true).effect_of(Action::Mux),
            Effect::Ask(Request::Abort)
        );
    }

    #[test]
    fn overwriting_is_asked_about_first() {
        // mkvmerge overwrites without comment, and the destination is usually derived from an input file's name -- so the file about to be replaced is often one you meant to keep.
        let with = |exists: bool| {
            let json = format!(
                r#"{{"files":[{{"id":"f0","fileName":"/x/a.mkv"}}],
                     "tracks":[{{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true}}],
                     "global":{{"destination":"/x/out.mkv","destinationExists":{exists}}}}}"#
            );
            App::new(serde_json::from_str(&json).expect("a state"))
        };

        // Nothing there: straight to it.
        assert_eq!(
            with(false).effect_of(Action::Mux),
            Effect::Ask(Request::Mux {
                overwrite: false,
                allow_incomplete: false,
            })
        );

        // Something there: a question, and no request until it is answered.
        let mut app = with(true);
        assert_eq!(app.effect_of(Action::Mux), Effect::Local);
        assert!(app.act(Action::Mux).is_none(), "asking must not also do it");

        let question = app
            .mode()
            .confirming()
            .expect("a question")
            .question()
            .to_owned();
        assert!(
            question.contains("out.mkv"),
            "it should name the file: {question:?}"
        );

        // No is no, and asks for nothing.
        assert!(app.answer(false).is_none());
        assert_eq!(
            app.mode(),
            &Mode::Browsing,
            "and the question is gone either way"
        );

        // Yes is the request that was being confirmed -- carried by the question rather than worked out again afterwards.
        app.act(Action::Mux);
        assert_eq!(
            app.answer(true),
            Some(Request::Mux {
                overwrite: true,
                allow_incomplete: false,
            })
        );
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn backtab_navigates_or_is_ignored_cleanly_in_every_modal() {
        use crossterm::event::{KeyCode, KeyModifiers};

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            // Confirm dialog: BackTab chooses left button (No).
            let mut app = App::new(State::default());
            app.confirm_incomplete_mux(false, None);
            assert_eq!(app.key_in_modal(KeyCode::BackTab, modifiers), None);
            assert_eq!(
                app.mode().confirming().expect("a question").chosen(),
                Some(false),
                "BackTab with {modifiers:?} must choose left button (No)"
            );

            // Save dialog: BackTab cycles backwards from Name to Directory, then Button(0).
            let directory = tempfile::tempdir().expect("a temporary parent");
            let mut app = App::starting_from(
                crate::preview::sample_state(),
                Some(format!("{}/", directory.path().display())),
            );
            assert_eq!(app.act(Action::Save), None);
            assert_eq!(app.saving().expect("a save dialog").spot, Spot::Name);
            assert_eq!(app.key_in_modal(KeyCode::BackTab, modifiers), None);
            assert_eq!(
                app.saving().expect("a save dialog").spot,
                Spot::Directory,
                "BackTab with {modifiers:?} must cycle backwards from Name to Directory"
            );
            assert_eq!(app.key_in_modal(KeyCode::BackTab, modifiers), None);
            assert_eq!(
                app.saving().expect("a save dialog").spot,
                Spot::Button(0),
                "BackTab with {modifiers:?} must cycle backwards from Directory to Button(0)"
            );

            // Open dialog: BackTab leaves dialog open cleanly.
            let mut app = App::new(crate::preview::sample_state());
            assert_eq!(app.act(Action::Open), None);
            assert_eq!(app.key_in_modal(KeyCode::BackTab, modifiers), None);
            assert!(app.mode().opening().is_some());
        }
    }

    #[test]
    fn repeat_key_events_in_app_and_intent() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            let key = KeyEvent::new_with_kind(KeyCode::Char('d'), KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, false), Intent::Narrow('d'));

            let key = KeyEvent::new_with_kind(KeyCode::Up, KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, true), Intent::Deeper);

            let key = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, kind);
            assert_eq!(Intent::of(key, true), Intent::Back);

            for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
                let key = KeyEvent::new_with_kind(KeyCode::BackTab, modifiers, kind);
                assert_eq!(Intent::of(key, true), Intent::Leave);
            }
        }
    }

    #[test]
    fn recovery_confirmation_preserves_overwrite_consent() {
        let mut app = App::new(State::default());

        app.confirm_incomplete_mux(false, None);
        assert!(app.answer(false).is_none());
        assert_eq!(app.mode(), &Mode::Browsing);

        for overwrite in [false, true] {
            app.confirm_incomplete_mux(overwrite, None);
            assert_eq!(
                app.answer(true),
                Some(Request::Mux {
                    overwrite,
                    allow_incomplete: true,
                })
            );
        }
    }

    #[test]
    fn only_one_thing_has_the_keyboard() {
        // Three options held this: a language field, a prompt, and neither.
        use crate::model::Language;

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Surround"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        assert_eq!(app.mode(), &Mode::Browsing, "nothing has it to begin with");

        // A language field, then a prompt: the field is gone, not hidden.
        app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
        );
        assert!(app.typing().is_some());

        app.act(Action::EditDestination);
        assert!(app.typing().is_none(), "opening the box closes the field");
        assert!(
            app.saving().is_some_and(Saving::is_destination),
            "the destination box did not open"
        );

        // And the other way, including between the two kinds of prompt.
        app.act(Action::Edit);
        assert_eq!(
            app.prompt().map(Prompt::what),
            Some(Editing::Name),
            "one prompt replaces the other"
        );

        app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
        );
        assert!(
            app.prompt().is_none(),
            "opening the field closes the prompt"
        );

        // Leaving one leaves nothing open.
        app.stop_typing();
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn destination_commands_are_handled_in_the_testable_state_machine() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app_with_destination("/tmp/out.mkv");
        app.set_viewport(10, 10, 10, 10);
        app.act(Action::EditDestination);

        // The filename opens with caret at the end of the stem (`out|.mkv`), so backspacing the stem
        // and typing `new` produces `new.mkv` without touching `.mkv`.
        for _ in 0.."out".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        type_saving(&mut app, "new");

        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::SetGlobal {
                key: "destination".to_owned(),
                value: "/tmp/new.mkv".to_owned(),
            })
        );
        assert_eq!(app.mode(), &Mode::Browsing);
    }

    #[test]
    fn destination_can_create_and_enter_a_directory_without_losing_its_filename() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        // The right-hand button and F7 enter the same contained substate.
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.saving().and_then(Saving::creating_directory).is_some());

        // Escape leaves the sub-box and not the surface under it.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            app.saving().is_some(),
            "escape closed the whole destination box"
        );
        assert!(app.saving().and_then(Saving::creating_directory).is_none());
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // A second F7 must not throw away a half-typed name.
        type_saving(&mut app, "fin");
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(
            app.saving()
                .and_then(Saving::creating_directory)
                .map(DirectoryName::value),
            Some("fin"),
            "F7 restarted a sub-box that was already open"
        );
        for _ in 0..3 {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }

        type_saving(&mut app, "finished");
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);

        let field = app.saving().expect("the destination box remains open");
        assert!(field.creating_directory().is_none());
        assert_eq!(field.name(), "out.mkv");
        assert!(field.directory().ends_with("finished/"));
        assert!(root.path().join("finished").is_dir());
    }

    #[test]
    fn the_output_dialog_separates_the_typing_from_directory_navigation() {
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3"}],
                    "global":{"destination":"/tmp/out.mkv"}}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);

        // Always offered: there is always an output, and it is the one thing you check before pressing the key that writes a file.
        assert!(app.is_available(Action::EditDestination));
        assert!(
            app.act(Action::EditDestination).is_none(),
            "opening it asks the core for nothing"
        );

        let field = app.saving().expect("a destination box");
        assert!(field.is_destination());
        assert_eq!(field.directory(), "/tmp/");
        assert_eq!(field.name(), "out.mkv");
        assert!(field.on_name());
        assert_eq!(field.caret(), "out".graphemes(true).count());
    }

    /// The sub-box owns the surface while it is open.
    #[test]
    fn the_new_directory_sub_box_takes_the_surface_with_it() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("inner")).expect("a directory to be tempted by");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // Neither the arrows nor a click can put the selection on the listing, so Enter cannot mean "create" while something else looks selected.
        for _ in 0..6 {
            app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
            app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        }
        app.point_in_saving(0);
        app.point_in_saving(1);

        let field = app.saving().expect("still creating");
        assert!(field.creating_directory().is_some());
        assert!(
            (0..field.save_at()).all(|row| !field.is_chosen(row)),
            "the listing under the sub-box took the selection"
        );
        assert!(
            !matches!(field.spot, Spot::Row(_)),
            "the selection is on a listing row the sub-box has taken over"
        );

        // Whatever the arrows did, Enter still acts on the sub-box and only on the sub-box -- which is the guarantee the `_` arm used to fake.
        assert_eq!(field.target(), SavingTarget::CreateDirectory);

        // And Esc returns to the surface rather than closing the box.
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        let field = app.saving().expect("esc closed the destination box");
        assert!(field.creating_directory().is_none());
        assert!(!root.path().join("inner").join("inner").exists());
    }

    /// The footer names the keys the box actually answers to, in the state it is
    /// actually in.
    #[test]
    fn the_footer_names_only_keys_that_are_live() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );

        // Every hint in the row belongs to a binding that is live right now, and every live hinted binding is in the row.
        let agrees = |field: &Saving| {
            let row = saving_keys_row(field);
            for binding in SAVING_KEYS {
                let Some(keys) = binding.hint else { continue };

                // Key *and* wording: `ctrl+u` is two bindings with two meanings, and the whole point is that the footer shows the one that is live rather than merely mentioning the chord.
                let label = saving_label(binding.action, field);
                let named = label.is_some_and(|label| row.contains(&format!("{keys} {label}")));
                let live = binding.action.available(field) && label.is_some();
                assert_eq!(
                    named,
                    live,
                    "{keys:?} ({:?}) is {} the footer but {} live:\n{row}",
                    label.unwrap_or("no wording"),
                    if named { "in" } else { "missing from" },
                    if live { "is" } else { "is not" },
                );
            }
            row
        };

        app.act(Action::EditDestination);
        let row = agrees(app.saving().expect("a destination box"));
        assert!(row.contains("enter use"), "{row}");
        assert!(row.contains("ctrl+u up"), "{row}");
        assert!(row.contains("ctrl+n new dir"), "{row}");
        assert!(row.contains("tab move"), "{row}");
        assert!(!row.contains("clear"), "{row}");
        assert!(row.ends_with("esc cancel"), "{row}");

        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        let row = agrees(app.saving().expect("directory field focused"));
        assert!(row.contains("enter open dir"), "{row}");

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let row = agrees(app.saving().expect("the sub-box"));
        assert!(row.contains("ctrl+u clear"), "{row}");
        assert!(row.contains("enter create"), "{row}");
        assert!(row.contains("esc back"), "{row}");
        assert!(row.ends_with("esc back"), "{row}");
        assert!(
            !row.contains("ctrl+n"),
            "the sub-box offers a key it has taken over:\n{row}"
        );

        // Save configuration shares the same controls, including New directory (`ctrl+n`).
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        let row = agrees(app.saving().expect("a save box"));
        assert!(row.contains("enter save"), "{row}");
        assert!(row.contains("ctrl+n new dir"), "{row}");
        assert!(row.ends_with("esc cancel"), "{row}");
    }

    #[test]
    fn saving_relist_filters_before_truncating() {
        let dir = crate::paths::create_private_temp_dir("saving-relist-test").expect("temp dir");
        for i in 0..250 {
            std::fs::write(dir.join(format!("ignore_{i:03}.txt")), b"").expect("file");
        }
        std::fs::write(dir.join("final_movie.mkv"), b"").expect("movie");

        let mut field = Saving {
            purpose: SavingPurpose::Destination,
            dir_field: TextField::with_value(crate::paths::with_separator(&dir)),
            name_field: TextField::with_value(""),
            matches: Vec::new(),
            directory_error: None,
            validation_error: None,
            creating: None,
            spot: Spot::Name,
        };
        field.relist();

        let found = field.matches.iter().any(|e| e.name == "final_movie.mkv");
        assert!(
            found,
            "final_movie.mkv should be found even with >200 ignored files in directory"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirm_footer_shows_imperative_confirm_only_when_chosen() {
        assert_eq!(
            confirm_keys_row(true),
            "arrows choose  enter confirm  esc cancel"
        );
        assert_eq!(confirm_keys_row(false), "arrows choose  esc cancel");
    }

    /// The row fits the box it is drawn in.
    #[test]
    fn the_footer_fits_the_box_it_is_drawn_in() {
        use crossterm::event::{KeyCode, KeyModifiers};

        // On an 80-column terminal the path box is 72 wide, leaving 70 inner cells.
        const ROOM: usize = 70;

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );

        // The leading space the renderer adds is part of what has to fit.
        let measure = |field: &Saving, what: &str| {
            let row = format!(" {}", saving_keys_row(field));
            let width = crate::ui::display_width(&row);
            assert!(
                width <= ROOM,
                "the {what} footer is {width} cells and the box holds {ROOM}:\n{row}"
            );
        };

        app.act(Action::EditDestination);
        measure(app.saving().expect("a destination box"), "destination");

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        measure(app.saving().expect("the sub-box"), "new-directory");

        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::Save);
        measure(app.saving().expect("a save box"), "save-configuration");
    }

    /// A question opens with neither answer chosen, so a second Enter cannot
    /// answer it -- and the arrows can still reach both.
    #[test]
    fn a_question_needs_an_arrow_before_enter_means_anything() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let scratch = tempfile::tempdir().expect("a temporary directory");
        let existing = scratch.path().join("taken.mtxcfg");
        std::fs::write(&existing, "{}").expect("a configuration to replace");

        let opened = || {
            let mut app = App::starting_from(
                serde_json::from_value(serde_json::json!({
                    "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                    "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                    "global": {"destination": "/tmp/out.mkv"},
                }))
                .expect("a state"),
                Some(format!("{}/", scratch.path().display())),
            );
            app.set_viewport(20, 20, 20, 20);
            app.act(Action::Save);
            app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
            let len = app.saving().expect("saving").name().chars().count();
            for _ in 0..len {
                app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
            }
            type_saving(&mut app, "taken.mtxcfg");
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
            app
        };

        // The question is up, and nothing is chosen.
        let mut app = opened();
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            None,
            "the box opened with an answer under the finger"
        );

        // A second Enter -- buffered, or leant on -- does nothing at all.
        for _ in 0..3 {
            assert_eq!(app.key_in_confirm(KeyCode::Enter, KeyModifiers::NONE), None);
            assert!(
                app.mode().confirming().is_some(),
                "a repeated Enter answered the question it raised"
            );
        }

        // Rightwards from nothing reaches the first answer, and the arrows then walk between the two and stop at each end.
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(true)
        );
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false)
        );
        app.key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false),
            "right ran off the end"
        );
        app.key_in_confirm(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(true)
        );

        // And now Enter takes the one that was reached.
        assert!(
            app.key_in_confirm(KeyCode::Enter, KeyModifiers::NONE)
                .is_some(),
            "enter did nothing after an arrow had chosen"
        );
        assert!(app.mode().confirming().is_none());

        // Leftwards from nothing reaches the other end, as a form with nothing focused does.
        let mut app = opened();
        app.key_in_confirm(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(
            app.mode().confirming().and_then(Confirm::chosen),
            Some(false)
        );

        // `y` and `n` go on answering outright, with or without a selection.
        let mut app = opened();
        assert!(app
            .key_in_confirm(KeyCode::Char('y'), KeyModifiers::NONE)
            .is_some());
        assert!(app.mode().confirming().is_none());
    }

    /// `alt+backspace` shaves words in destination/save while walking up a directory in open.
    #[test]
    fn alt_backspace_shaves_words_in_saving_and_drops_components_in_open() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let inner = root.path().join("inner");
        std::fs::create_dir(&inner).expect("a directory to start in");

        let state = || {
            serde_json::from_value::<State>(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": inner.join("out.mkv").to_string_lossy()},
            }))
            .expect("a state")
        };

        // The destination box starts at end of stem (`out|.mkv`): Alt+Backspace shaves `out`
        // without crossing into the separate directory field.
        let mut app = App::new(state());
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::ALT);

        let inner_dir = format!("{}/", inner.display());
        let field = app.saving().expect("still open");
        assert_eq!(field.directory(), inner_dir, "first alt+backspace left inner/");
        assert_eq!(field.name(), ".mkv");

        // In the separate directory field, Alt+Backspace drops the last directory component.
        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        assert!(app.saving().expect("still open").on_directory());
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::ALT);
        let field = app.saving().expect("still open");
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "alt+backspace in directory field did not drop last component"
        );
        assert_eq!(field.name(), ".mkv");

        // And the open box still drops the last path component.
        let mut app = App::new(state());
        app.act(Action::Open);
        app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
        type_opening(&mut app, &inner.to_string_lossy());
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::ALT);

        assert_eq!(
            app.opening().expect("still open").query(),
            format!("{}/", root.path().display()),
            "alt+backspace did not drop the last component"
        );

        // Plain backspace still removes one character.
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            !app.opening().expect("still open").query().ends_with('/'),
            "plain backspace was taken for the modified one"
        );
    }

    #[test]
    fn word_navigation_and_delete_work_in_text_field_saving_new_dir_and_prompts() {
        use crossterm::event::{KeyCode, KeyModifiers};
        use super::text::TextField;

        // 1. TextField boundaries: media filenames, delimiters, punctuation-only, and combining graphemes.
        let mut field = TextField::with_value("Tears of Steel (1).mkv");
        field.step_word_left();
        assert_eq!(field.caret(), "Tears of Steel (1).".len());
        field.step_word_left();
        assert_eq!(field.caret(), "Tears of Steel (".len());
        field.step_word_left();
        assert_eq!(field.caret(), "Tears of ".len());
        field.step_word_right();
        assert_eq!(field.caret(), "Tears of Steel".len());
        field.delete_word_backward();
        assert_eq!(field.as_str(), "Tears of  (1).mkv");

        let mut snake = TextField::with_value("my_movie_1080p.mkv");
        assert!(snake.apply_edit_key(KeyCode::Char('b'), KeyModifiers::ALT));
        assert_eq!(snake.caret(), "my_movie_1080p.".len());
        assert!(snake.apply_edit_key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(snake.as_str(), "my_movie_mkv");
        assert!(snake.apply_edit_key(KeyCode::Char('f'), KeyModifiers::ALT));
        assert_eq!(snake.caret(), "my_movie_mkv".len());

        let mut punct = TextField::with_value("  --..  ");
        punct.step_word_left();
        assert_eq!(punct.caret(), 0);
        punct.step_word_right();
        assert_eq!(punct.caret(), 8);
        punct.delete_word_backward();
        assert_eq!(punct.as_str(), "");

        // Combining grapheme counts as one cluster for caret position.
        let mut combined = TextField::with_value("cafe\u{0301} bar");
        combined.step_word_left();
        assert_eq!(combined.caret(), 5);
        combined.step_word_left();
        assert_eq!(combined.caret(), 0);
        combined.step_word_right();
        assert_eq!(combined.caret(), 4);
        assert!(combined.apply_edit_key(KeyCode::Backspace, KeyModifiers::ALT));
        assert_eq!(combined.as_str(), " bar");
        assert_eq!(combined.caret(), 0);

        // 2. Saving (`d` and `s` and `new dir`), including returning focus from list rows.
        let root = tempfile::tempdir().expect("temp dir");
        let dir = root.path().join("movies");
        std::fs::create_dir(&dir).expect("dir");
        let dest = dir.join("Tears of Steel (1).mkv").to_string_lossy().into_owned();
        let mut app = app_with_destination(&dest);
        app.act(Action::EditDestination);
        // Move focus into the directory list (`../`), then Alt+Left returns to Spot::Name.
        // Caret starts at end of stem (`Tears of Steel (1)|.mkv`).
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert!(!app.saving().unwrap().on_field());
        app.key_in_saving(KeyCode::Left, KeyModifiers::ALT);
        assert!(app.saving().unwrap().on_name());
        assert_eq!(app.saving().unwrap().name(), "Tears of Steel (1).mkv");
        // After stepping left over `1`, Alt+b steps over `Steel`, Alt+Backspace deletes `of `.
        app.key_in_saving(KeyCode::Char('b'), KeyModifiers::ALT);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(app.saving().unwrap().name(), "Tears Steel (1).mkv");
        app.key_in_saving(KeyCode::Char('f'), KeyModifiers::ALT);
        app.key_in_saving(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(app.saving().unwrap().name(), "Tears  (1).mkv");
        // Ctrl+U still goes up a directory in Saving.
        app.key_in_saving(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(app.saving().unwrap().directory(), format!("{}/", root.path().display()));

        // `new dir` sub-box inside Saving supports word step & word delete.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        type_saving(&mut app, "season one");
        app.key_in_saving(KeyCode::Left, KeyModifiers::ALT);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(
            app.saving().unwrap().creating_directory().map(DirectoryName::value),
            Some("one")
        );

        // `s` (Save Configuration) shaves words in filename without altering directory.
        let mut save_app = app_with_destination(&dest);
        save_app.act(Action::Save);
        let save_dir = save_app.saving().unwrap().directory().to_owned();
        type_saving(&mut save_app, " my_project");
        save_app.key_in_saving(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(save_app.saving().unwrap().directory(), save_dir);
        assert!(save_app.saving().unwrap().name().ends_with("my_.mtxcfg"));

        // 3. Inline Prompt (`Name` and `Properties` value prompt).
        let mut prompt_app = app_with(1, &["video"]);
        prompt_app.learn_schema(options_schema());
        on_property(&mut prompt_app, "delay");
        assert!(prompt_app.act(Action::Edit).is_none());
        for ch in "100ms, 200ms".chars() {
            prompt_app.key_in_prompt(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        prompt_app.key_in_prompt(KeyCode::Left, KeyModifiers::ALT);
        prompt_app.key_in_prompt(KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(prompt_app.prompt().map(Prompt::value), Some("200ms"));
        prompt_app.key_in_prompt(KeyCode::Right, KeyModifiers::ALT);
        prompt_app.key_in_prompt(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(prompt_app.prompt().map(Prompt::value), Some(""));
    }

    /// `ctrl+u` walks up a directory here as it does in the open box, and never
    /// empties the path on the way.
    #[test]
    fn ctrl_u_goes_up_a_directory_and_keeps_the_file_name() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let inner = root.path().join("inner");
        std::fs::create_dir(&inner).expect("a directory to start in");
        let destination = inner.join("out.mkv").to_string_lossy().into_owned();
        let mut app = app_with_destination(&destination);
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('u'), KeyModifiers::CONTROL);

        let field = app.saving().expect("still open");
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "ctrl+u did not go up a directory"
        );
        assert_eq!(field.name(), "out.mkv", "going up erased the file name");
        assert_eq!(
            field.name_caret(),
            "out".graphemes(true).count(),
            "going up shifted the filename caret"
        );

        // And the directory just left is the highlighted row, so the way back is one Enter.
        assert_eq!(
            field.matches().get(field.list_at().saturating_sub(1)),
            field.matches().iter().find(|entry| entry.name == "inner"),
            "the directory just left was not selected"
        );

        // Inside the sub-box the same chord clears, because there is nothing there to walk up from.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        type_saving(&mut app, "half-typed");
        app.key_in_saving(KeyCode::Char('u'), KeyModifiers::CONTROL);

        let field = app.saving().expect("still open");
        assert_eq!(
            field.creating_directory().map(DirectoryName::value),
            Some(""),
            "ctrl+u did not clear the directory name"
        );
        assert_eq!(
            field.directory(),
            format!("{}/", root.path().display()),
            "ctrl+u walked the listing out from under the sub-box"
        );
    }

    /// The open box's footer is generated too, and says the same kind of thing
    /// the save box's does.
    #[test]
    fn the_open_footer_is_built_from_its_key_table() {
        let root = tempfile::tempdir().expect("a temporary parent");
        let directory = root.path();
        std::fs::write(directory.join("one.mkv"), "a").expect("a file");
        std::fs::write(directory.join("two.mkv"), "b").expect("another");

        let mut app = App::new(serde_json::from_str(r#"{"files":[],"tracks":[]}"#).expect("state"));
        app.opened_in = Some(format!("{}/", directory.display()));
        app.act(Action::Open);

        let agrees = |field: &Opening| {
            let row = opening_keys_row(field);
            for binding in OPENING_KEYS {
                let Some(keys) = binding.hint else { continue };
                let label = opening_label(binding.action, field);
                let named = label.is_some_and(|label| row.contains(&format!("{keys} {label}")));
                assert_eq!(
                    named,
                    label.is_some(),
                    "{keys:?} disagrees with the row:\n{row}"
                );
            }
            row
        };

        // Browsing a listing: starts on `..`, then steps onto a media file.
        let parent_row = agrees(app.opening().expect("an open box"));
        assert_eq!(
            parent_row,
            "enter go up  ctrl+u up  tab complete  esc cancel"
        );
        app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(
            row,
            "enter open  space mark  ctrl+u up  tab complete  esc cancel"
        );

        // Marking changes what enter, space and esc are called, and drops the browsing keys the row no longer has room to be about.
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        // Cursor stepped onto unmarked `two.mkv`, so `space` marks it.
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(row, "1 media  enter open it  space mark  esc clear");

        // Stepping back onto marked `one.mkv` switches the hint to `unmark`.
        app.key_in_opening(KeyCode::Up, KeyModifiers::NONE);
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(row, "1 media  enter open it  space unmark  esc clear");

        // Stepping down onto `two.mkv` and marking it leaves the cursor on marked `two.mkv` (last entry).
        app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
        app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
        let row = agrees(app.opening().expect("an open box"));
        assert_eq!(row, "2 media  enter open them  space unmark  esc clear");

        // And a typed path with no completion under it opens what is typed.
        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        type_opening(&mut app, "zzz-no-such-thing");
        let field = app.opening().expect("an open box");
        assert!(field.chosen().is_none(), "the fixture found a completion");
        assert_eq!(agrees(field), "enter open what is typed  esc cancel");
    }

    /// Leaving a column a row cannot hold retreats to the nearest stop on its
    /// left, not to the first column.
    #[test]
    fn a_column_a_row_cannot_hold_falls_back_to_the_one_before_it() {
        use crate::layout::Column;

        let state: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[
                    {"id":"t0","type":"subtitles","file":"f0","codec":"SubRip"},
                    {"id":"t1","type":"video","file":"f0","codec":"AVC"}
                ],
                "global":{"destination":"/tmp/out.mkv"}}"#,
        )
        .expect("a state");

        // Display order, with `forced` between `default` and `language`.
        let columns = vec![
            Column::Copy,
            Column::Default,
            Column::Forced,
            Column::Language,
            Column::Name,
        ];

        let mut app = App::new(state);
        app.set_viewport(40, 40, 40, 40);
        app.act(Action::Focus(Pane::Tracks));

        let at = |app: &mut App, row: usize| {
            app.act(Action::Point(Pane::Tracks, Some(row)));
            app.set_editable_columns(columns.clone());
        };

        // Walk to `forced` on the subtitle row, which is the only kind that has one.
        at(&mut app, 0);
        while app.cell().map(Cell::column) != Some(Column::Forced) {
            app.act(Action::CrossPane(Side::Right));
            app.set_editable_columns(columns.clone());
        }

        // Down onto video, which has no forced flag: back one column, to `default`, rather than all the way to `copy`.
        at(&mut app, 1);
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Column::Default),
            "leaving `forced` threw the cursor back to the first column"
        );

        // And back up gives the column that was asked for.
        at(&mut app, 0);
        assert_eq!(app.cell().map(Cell::column), Some(Column::Forced));
    }

    /// The facts always describe the state they sit beside.
    #[test]
    fn the_facts_never_drift_from_the_state_they_describe() {
        let states = [
            r#"{"files":[],"tracks":[],"global":{}}"#,
            r#"{"files":[],"tracks":[],"global":{"destination":"/left/over.mkv"}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[],"global":{}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":true}],
                "global":{"destination":"/out.mkv","destinationExists":true}}"#,
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":false}],
                "global":{"destination":"/out.mkv"}}"#,
        ];

        let overwrite_state: State = serde_json::from_str(states[3]).expect("overwrite state");
        assert!(
            Facts::of(&overwrite_state).overwrites(),
            "states[3] must exercise the overwrites() branch"
        );

        // Fresh, and then adopted in every order, because a stale cache shows up as "right when built, wrong after a change".
        let mut app = App::new(serde_json::from_str(states[0]).expect("a state"));
        for text in states.iter().cycle().take(states.len() * 3) {
            let state: State = serde_json::from_str(text).expect("a state");
            app.adopt(state.clone());
            assert_eq!(
                app.facts(),
                &Facts::of(&state),
                "the facts stopped describing the state after adopting {text}"
            );
        }

        // And a fresh application agrees with an adopted one on the same state.
        for text in states {
            let state: State = serde_json::from_str(text).expect("a state");
            let fresh = App::new(state.clone());
            app.adopt(state);
            assert_eq!(fresh.facts(), app.facts(), "new and adopt disagree: {text}");
        }
    }

    /// Closing the last file leaves nothing that still refers to an output.
    #[test]
    fn closing_the_last_file_leaves_no_output_anywhere() {
        let open: State = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                "tracks":[{"id":"t0","type":"audio","file":"f0","copy":true}],
                "global":{"destination":"/media/archive/gone.mkv"}}"#,
        )
        .expect("a state");

        let mut app = App::new(open.clone());
        app.set_viewport(20, 20, 20, 20);
        app.act(Action::FocusDestination);
        assert_eq!(app.focus(), Focus::Destination);
        assert!(app.facts().destination().is_some());

        // What the core really sends once the last file is closed: the files are gone and the derived path is not.
        let closed: State = serde_json::from_str(
            r#"{"files":[],"tracks":[],
                "global":{"destination":"/media/archive/gone.mkv"}}"#,
        )
        .expect("a state");
        assert!(
            !closed.global.destination.is_empty(),
            "this fixture only tests anything while the stale path is still there"
        );
        app.adopt(closed);

        assert!(
            app.facts().destination().is_none(),
            "a session with nothing open still claims an output"
        );
        assert_ne!(
            app.focus(),
            Focus::Destination,
            "the focus stayed on an output that is no longer there"
        );
        assert!(!app.is_available(Action::FocusDestination));
        assert!(!app.is_available(Action::EditDestination));
        assert!(
            !app.is_available(Action::Mux),
            "muxing was offered with nothing open"
        );

        // And opening something puts it back rather than leaving it off.
        app.adopt(open);
        assert!(app.facts().destination().is_some());
        assert!(app.is_available(Action::FocusDestination));
    }

    /// The caret is counted in graphemes, so typing a combining mark never puts
    /// it past the end of the text.
    #[test]
    fn a_typed_combining_mark_leaves_the_caret_inside_the_text() {
        let mut field = TextField::new();

        for character in "e\u{301}f".chars() {
            field.insert(character);
            assert!(
                field.caret() <= field.len(),
                "the caret ran past the end at {:?}: {}",
                field.as_str(),
                field.caret()
            );
        }

        assert_eq!(field.as_str(), "e\u{301}f");
        assert_eq!(field.caret(), 2, "two graphemes were typed, not three");

        // And each backspace now removes exactly one of them.
        field.backspace();
        assert_eq!((field.as_str(), field.caret()), ("e\u{301}", 1));
        field.backspace();
        assert_eq!((field.as_str(), field.caret()), ("", 0));

        // A stale caret is clamped rather than treated as byte zero.
        let mut stale = TextField {
            value: "keep".to_owned(),
            caret: 99,
        };
        stale.backspace();
        assert_eq!((stale.as_str(), stale.caret()), ("kee", 3));
    }

    /// Backspace removes one keypress' worth of text in both path boxes.
    #[test]
    fn backspace_removes_a_whole_grapheme_in_both_path_boxes() {
        // `e` + U+0301, which is one cluster and two scalars.
        const COMBINED: &str = "e\u{301}";

        let mut app = app_with_destination("/tmp/out.mkv");

        app.act(Action::Open);
        let before = app.opening().expect("an open box").query().to_owned();
        type_opening(&mut app, COMBINED);
        app.key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(
            app.opening().expect("an open box").query(),
            before,
            "one backspace left half of a cluster behind"
        );

        app.key_in_opening(KeyCode::Esc, KeyModifiers::NONE);
        app.act(Action::EditDestination);
        let before = app.saving().expect("a destination box").value();
        type_saving(&mut app, COMBINED);
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("a destination box").value(), before);
    }

    /// Closing a box never leaves the next one with a blank path.
    #[test]
    fn an_emptied_directory_is_not_remembered_as_where_to_start() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app_with_destination("/tmp/out.mkv");

        // Clear the directory field completely and cancel with Esc.
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        for _ in 0.."/tmp/".chars().count() {
            app.key_in_saving(KeyCode::Home, KeyModifiers::NONE);
            app.key_in_saving(KeyCode::Delete, KeyModifiers::NONE);
        }
        assert_eq!(app.saving().expect("open").directory(), "");
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        // Both boxes that resume from it come up somewhere real.
        app.act(Action::Save);
        assert!(
            !app.saving().expect("a save box").directory().is_empty(),
            "the save box resumed on a blank directory"
        );
        app.key_in_saving(KeyCode::Esc, KeyModifiers::NONE);

        app.act(Action::Open);
        assert!(
            !app.opening().expect("an open box").query().is_empty(),
            "the open box resumed on a blank path"
        );
    }

    /// Typing selects the thing being typed into, in the sub-box as on the
    /// surface below it.
    #[test]
    fn typing_in_the_sub_box_selects_the_name_being_typed() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = app_with_destination(&destination);
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);

        // Onto Create, then type. Every edit brings the selection back.
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("open").spot, Spot::Button(0));

        type_saving(&mut app, "wanted");
        assert!(
            app.saving().expect("open").on_field(),
            "typing left the selection on a button"
        );

        // So Enter creates what was typed rather than cancelling it.
        app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            root.path().join("wanted").is_dir(),
            "enter after typing did not create the directory"
        );

        // Backspace brings it back too.
        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        type_saving(&mut app, "abc");
        app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.saving().expect("open").spot, Spot::Button(0));
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(
            app.saving().expect("open").on_field(),
            "backspace left the selection on a button"
        );
    }

    /// The buttons are one stop for the vertical arrows and two for the
    /// horizontal ones, because that is how they are drawn.
    #[test]
    fn down_does_not_walk_along_the_buttons_and_up_returns_to_the_listing() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("archive")).expect("a directory");
        std::fs::create_dir(root.path().join("backup")).expect("another");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        let spot = |app: &App| app.saving().expect("still open").spot;
        let down = |app: &mut App| app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        let up = |app: &mut App| app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);

        // Name field, then every listing row, then the buttons -- and there it stops.
        assert_eq!(spot(&app), Spot::Name);
        let rows = app.saving().expect("still open").list_rows();
        for row in 0..rows {
            down(&mut app);
            assert_eq!(spot(&app), Spot::Row(row));
        }
        down(&mut app);
        assert_eq!(
            spot(&app),
            Spot::Button(0),
            "down did not reach the buttons"
        );

        // However long it is held, it never walks along them.
        for _ in 0..5 {
            down(&mut app);
            assert_eq!(
                spot(&app),
                Spot::Button(0),
                "down walked along the button row"
            );
        }

        // Right does, and left comes back.
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(1));
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(1), "right ran off the end");
        app.key_in_saving(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(spot(&app), Spot::Button(0));

        // Up off the buttons returns to the listing, at the row drawn directly above them -- the last one, not the first.
        app.key_in_saving(KeyCode::Right, KeyModifiers::NONE);
        up(&mut app);
        assert_eq!(
            spot(&app),
            Spot::Row(rows - 1),
            "up from a button did not return to the listing"
        );

        // And back out of the listing to Name, then Directory, and there it stops.
        for _ in 0..rows {
            up(&mut app);
        }
        assert_eq!(spot(&app), Spot::Name);
        up(&mut app);
        assert_eq!(spot(&app), Spot::Directory);
        up(&mut app);
        assert_eq!(spot(&app), Spot::Directory, "up ran off the top");
    }

    /// Every refusal in this box says why. They were silent: an empty name, an
    /// unreadable directory and a dimmed button all did exactly nothing, which
    /// is what a broken key looks like.
    #[test]
    fn the_destination_box_says_why_it_will_not_act() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app_with_destination("/tmp/out.mkv");

        // An emptied name: still no request, but now with a reason.
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        assert_eq!(
            app.saving().map(|field| field.name().to_owned()),
            Some(String::new())
        );
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        assert!(app.saving().is_some(), "a refusal closed the box");
        assert!(
            app.saving().and_then(Saving::validation_error).is_some(),
            "an empty destination was refused in silence"
        );

        // A directory that does not exist: the box says so and offers no sub-box to create a directory inside a directory that is not there.
        app.act(Action::EditDestination);
        app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        type_saving(&mut app, "/nowhere-at-all-38f1/out.mkv");
        let field = app.saving().expect("still open");
        assert!(field.directory_error().is_some());
        assert!(!field.can_save());

        app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(
            app.saving().and_then(Saving::creating_directory).is_none(),
            "a new directory was offered inside a directory that does not exist"
        );
        assert!(
            app.saving().and_then(Saving::validation_error).is_some(),
            "F7 refused in silence"
        );
    }

    /// Choosing an existing output warns inline instead of asking twice (once here and again at mux time).
    /// Picking an existing file row fills `file name` and returns focus to the field so the target is visible before committing.
    #[test]
    fn an_existing_destination_warns_inline_and_commits_without_double_confirm() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::write(root.path().join("done.mkv"), "a finished mux").expect("an existing output");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let existing = root.path().join("done.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        // The listing offers outputs worth replacing, so `done.mkv` is in it.
        let field = app.saving().expect("a destination box");
        assert!(
            field.matches().iter().any(|entry| entry.name == "done.mkv"),
            "the destination list dropped an existing output"
        );
        assert!(field.warning().is_none(), "non-existing out.mkv should not warn");

        // Enter on `done.mkv` fills `file name` and focuses Name without committing yet.
        app.key_in_saving(KeyCode::Tab, KeyModifiers::NONE);
        let at = app
            .saving()
            .expect("a destination box")
            .matches()
            .iter()
            .position(|entry| entry.name == "done.mkv")
            .expect("the existing output");
        for _ in 0..=at {
            app.key_in_saving(KeyCode::Down, KeyModifiers::NONE);
        }
        assert_eq!(app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE), None);
        let field = app.saving().expect("still open after picking file name");
        assert!(field.on_name());
        assert_eq!(field.name(), "done.mkv");
        assert!(
            field
                .warning()
                .is_some_and(|w| w.contains("done.mkv") && w.contains("mux will ask")),
            "expected inline warning for existing destination, got {:?}",
            field.warning()
        );

        // Committing sets the destination directly without an intermediate confirm modal
        // (muxing still asks once when actual outputs are known).
        assert_eq!(
            app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE),
            Some(Request::SetGlobal {
                key: "destination".to_owned(),
                value: existing,
            })
        );
        assert!(app.mode().confirming().is_none());
    }

    /// The listing keeps showing all directories and matching outputs in the
    /// directory while editing the filename, so existing files stay visible as reference.
    #[test]
    fn the_destination_list_stays_full_while_the_name_is_edited() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let root = tempfile::tempdir().expect("a temporary parent");
        std::fs::create_dir(root.path().join("archive")).expect("a directory");
        std::fs::write(root.path().join("alpha.mkv"), "one").expect("a file");
        std::fs::write(root.path().join("beta.mkv"), "two").expect("another");
        std::fs::write(root.path().join("notes.txt"), "not an output").expect("a stray file");
        let destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app = App::new(
            serde_json::from_value(serde_json::json!({
                "files": [{"id": "f0", "fileName": "/x/a.mkv"}],
                "tracks": [{"id": "t0", "type": "audio", "file": "f0"}],
                "global": {"destination": destination},
            }))
            .expect("a state"),
        );
        app.act(Action::EditDestination);

        let names = |app: &App| -> Vec<String> {
            app.saving()
                .expect("a destination box")
                .matches()
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        };

        assert_eq!(names(&app), vec!["archive", "alpha.mkv", "beta.mkv"]);

        // Typing or editing the filename keeps existing output files visible (no prefix filtering).
        for _ in 0.."out.mkv".chars().count() {
            app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        }
        type_saving(&mut app, "al");
        assert_eq!(names(&app), vec!["archive", "alpha.mkv", "beta.mkv"]);
        assert_eq!(
            app.saving().expect("a destination box").directory(),
            format!("{}/", root.path().display()),
            "editing the name moved the directory"
        );
    }

    #[test]
    fn a_name_is_edited_on_a_line_of_its_own() {
        // Not in the cell: free text wants a caret, home and end, and more width than a column that is whatever is left over.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Surround"}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Name,
        ]);

        // Onto the name cell, then open it.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(crate::layout::Column::Name)
        );

        assert!(
            app.act(Action::Edit).is_none(),
            "opening a prompt asks the core for nothing"
        );

        // It opens with what is there: renaming is usually amending, and a blank box turns changing a word into retyping the lot.
        let prompt = app.prompt().expect("a prompt");
        assert_eq!(prompt.value(), "Surround");
        assert_eq!(prompt.caret(), 8, "the caret is at the end");

        // Editing, with the caret respected.
        let field = app.prompt_mut().expect("a prompt");
        field.jump(false);
        field.insert('4');
        field.insert('.');
        field.insert('0');
        field.insert(' ');
        assert_eq!(field.value(), "4.0 Surround");

        let Some(Request::SetTrack {
            tracks,
            property,
            value,
        }) = app.commit_prompt()
        else {
            panic!("committing should ask the core to set a name")
        };
        assert_eq!(
            (tracks.as_slice(), property.as_str(), value.as_str()),
            (["t0".to_owned()].as_slice(), "name", Some("4.0 Surround"))
        );
        assert!(app.prompt().is_none(), "and it closes");

        // Emptying it is one keystroke, and empty is a legitimate value: a release name in that column is noise more often than information.
        app.act(Action::Edit);
        app.prompt_mut().expect("a prompt").clear();
        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("clearing is an edit")
        };
        assert_eq!(value.as_str(), Some(""));

        // Committing what was already there is not.
        app.act(Action::Edit);
        assert!(
            app.commit_prompt().is_none(),
            "an unchanged name asks nothing"
        );

        // Trimmed at the ends: a leading or trailing space is a typo every time, it is invisible in the cell it came from, and nothing downstream trims it.
        app.adopt(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","name":"Old"}]}"#,
            )
            .expect("a state"),
        );
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.act(Action::Edit);

        let field = app.prompt_mut().expect("a prompt");
        field.clear();
        for character in "  Two  words  ".chars() {
            field.insert(character);
        }

        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("an edit")
        };
        assert_eq!(
            value.as_str(),
            Some("Two  words"),
            "ends trimmed, the middle left alone"
        );

        // And a name of nothing but spaces is a name of nothing.
        app.act(Action::Edit);
        let field = app.prompt_mut().expect("a prompt");
        field.clear();
        field.insert(' ');
        let Some(Request::SetTrack { value, .. }) = app.commit_prompt() else {
            panic!("clearing is an edit")
        };
        assert_eq!(value.as_str(), Some(""));

        // And cancelling changes nothing at all.
        app.act(Action::Edit);
        app.prompt_mut().expect("a prompt").clear();
        app.cancel_prompt();
        assert!(app.prompt().is_none());
    }

    /// A track on English, cursor on its language cell, and a field open on a
    /// German match -- so anything stored is a change and shows up as a request.
    fn choosing_german() -> App {
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"},
                              {"id":"t1","type":"audio","file":"f0","codec":"AC-3","language":"en"}]}"#,
            )
            .expect("a state"),
        );

        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        app.act(Action::CrossPane(Side::Right));
        assert!(
            app.cell_takes_text(),
            "the fixture is not on a language cell"
        );

        let german = vec![crate::model::Language {
            tag: "de".to_owned(),
            name: "German".to_owned(),
            common: false,
        }];
        assert!(
            app.type_into_cell("de".to_owned(), german),
            "the field did not open"
        );

        app
    }

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn pressed(key: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE)
    }

    #[test]
    fn every_surface_stores_on_the_row_it_was_opened_for() {
        // R1: a verb's object is named by the cursor when the verb *begins*, captured then, and never read again at the end.
        let with = |column: crate::layout::Column| {
            let mut app = App::new(
                serde_json::from_str(
                    r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                        "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"first"},
                                  {"id":"t1","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"second"}]}"#,
                )
                .expect("a state"),
            );
            app.set_viewport(10, 10, 10, 10);
            // `set_editable_columns` places the cell itself, so there is nothing to walk: one editable column means the cursor is already on it.
            app.set_editable_columns(vec![column]);
            app
        };

        // The rows a request must name, whichever surface produced it.
        let names_the_first = |request: &Option<Request>, surface: &str| match request {
            Some(Request::SetTrack { tracks, .. }) | Some(Request::SetCopy { tracks, .. }) => {
                assert_eq!(
                    tracks.as_slice(),
                    ["t0".to_owned()],
                    "{surface} stored on the row the cursor ended on"
                );
            }
            other => panic!("{surface} produced nothing to check: {other:?}"),
        };

        // The name prompt. Open it on the first row, click the second, commit.
        let mut app = with(crate::layout::Column::Name);
        app.act(Action::Edit);
        assert!(app.prompt().is_some(), "the name prompt did not open");

        if let Some(prompt) = app.prompt_mut() {
            prompt.insert('!');
        }

        app.act(Action::Point(Pane::Tracks, Some(1)));
        assert_eq!(
            app.tracks.cursor(),
            1,
            "the click did not move the cursor, so this proves nothing"
        );

        names_the_first(&app.commit_prompt(), "the name prompt");

        // And again through the settling the event loop does every turn, which is the only route the pointer ever takes.
        let mut app = with(crate::layout::Column::Name);
        app.act(Action::Edit);
        if let Some(prompt) = app.prompt_mut() {
            prompt.insert('!');
        }
        app.act(Action::Point(Pane::Tracks, Some(1)));

        names_the_first(&app.settle_the_surface(), "the name prompt, settled");
        assert!(
            app.prompt().is_none(),
            "the prompt stayed open over a row it is not about"
        );

        // The language overlay, which had this bug and was fixed.
        let mut app = with(crate::layout::Column::Language);
        assert!(
            app.cell_takes_text(),
            "the fixture is not on a language cell"
        );
        app.type_into_cell(
            "de".to_owned(),
            vec![crate::model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }],
        );

        app.act(Action::Point(Pane::Tracks, Some(1)));
        names_the_first(&app.settle_the_surface(), "the language overlay");

        // The encode box, which captures its track when it opens.
        let mut app = with(crate::layout::Column::Copy);
        app.learn_encoders(Encoders::Ready(vec![Encoder::codec(
            "libopus", "Opus", true, false, None,
        )]));
        app.open_encode(Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..Source::default()
        });
        assert!(app.encoding().is_some(), "the encode box did not open");

        app.act(Action::Point(Pane::Tracks, Some(1)));

        match app.commit_encode() {
            Some(Request::Encode { track, .. }) => {
                assert_eq!(
                    track, "t0",
                    "the encode box ran on the row the cursor ended on"
                );
            }
            other => panic!("the encode box produced nothing to check: {other:?}"),
        }
    }

    #[test]
    fn a_click_where_a_language_cannot_go_does_not_strand_the_list() {
        // The other half, and the worse one to be left in: the cursor lands somewhere `cell_takes_text` is false, so `language_key` is never called again -- no key reaches the field, and esc is not in the keymap.
        let mut app = choosing_german();

        app.act(Action::Point(Pane::Files, Some(0)));
        assert!(
            !app.cell_takes_text(),
            "the fixture is still on a language cell, so this tests nothing"
        );

        let stored = app.settle_the_surface();

        assert!(
            matches!(stored, Some(Request::SetTrack { .. })),
            "the choice was dropped: {stored:?}"
        );
        assert!(
            app.typing().is_none(),
            "the list survived with no key able to reach it"
        );
    }

    #[test]
    fn walking_the_matches_does_not_end_the_field() {
        // `settle_the_surface` runs every turn of the loop, so it has to be able to tell "the cursor left" from "the list is being read".
        let mut app = choosing_german();

        app.step_match(true);
        assert_eq!(app.settle_the_surface(), None, "reading the list ended it");
        assert!(
            app.typing().is_some(),
            "the field closed while it was being used"
        );

        // And an ordinary redraw with nothing happening at all.
        assert_eq!(app.settle_the_surface(), None);
        assert!(app.typing().is_some());
    }

    #[test]
    fn the_language_cell_only_takes_characters_a_language_search_can_use() {
        // The cell shadows letters on purpose, and that bargain is why the keys that must work everywhere avoid them.
        for letter in ['d', 'e', '2', '-', '(', ')', ','] {
            assert_eq!(
                Intent::of(pressed(letter), false),
                Intent::Narrow(letter),
                "{letter:?} appears in a language and should narrow the search"
            );
        }

        // Plain Space toggles copy while resting on the cell, and narrows only once the popup is open.
        assert_eq!(
            Intent::of(pressed(' '), false),
            Intent::Unrelated,
            "plain Space while resting on `lang` should fall through to ToggleCopy"
        );
        assert_eq!(
            Intent::of(pressed(' '), true),
            Intent::Narrow(' '),
            "Space inside an open popup narrows multi-word language names"
        );

        let shortlist = vec![crate::model::Language {
            tag: "de".to_owned(),
            name: "German".to_owned(),
            common: true,
        }];
        let mut app = choosing_german();
        assert!(app.type_into_cell(String::new(), shortlist.clone()));
        assert_eq!(
            app.follow(Intent::Narrow(' ')),
            Next::Spent(None),
            "leading Space in an empty open shortlist must be ignored safely"
        );
        assert!(app.typing().is_some());

        assert!(app.type_into_cell("old".to_owned(), shortlist));
        assert_eq!(
            app.follow(Intent::Narrow(' ')),
            Next::Ask("old ".to_owned()),
            "internal Space in a non-empty query continues searching"
        );

        for letter in ['<', '>', '/', '=', '*', '#'] {
            assert_eq!(
                Intent::of(pressed(letter), false),
                Intent::Unrelated,
                "{letter:?} cannot narrow a language search, so the cell has no claim on it"
            );
        }

        // Which is what keeps reorder alive there, and the hint honest about it.
        let keymap = crate::keys::default_keymap();
        assert_eq!(
            crate::keys::action_for(&keymap, pressed('<')),
            Some(Action::Reorder(Direction::Up)),
            "the reorder key is not bound where this claims"
        );
        assert!(
            !crate::keys::shadowed_by_typing(&keymap, "< >", false)
                && !crate::keys::shadowed_by_typing(&keymap, "< >", true),
            "reordering was shadowed by the language cell"
        );
    }

    #[test]
    fn enter_and_space_are_the_same_gesture_on_the_tags_captions() {
        // The tick under the cursor on that row *is* the keep-or-drop-all one, so a key that toggles a tick and a key that acts on the cell mean the same thing there.
        let mut app = app_with(1, &["audio", "tags"]);
        app.set_editable_columns(vec![crate::layout::Column::Copy]);

        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::TagsCaptions))
            .expect("the fixture should have a captions row");
        app.tracks.move_to(at, 9, 9);

        for key in [Action::ToggleCopy, Action::Edit] {
            assert_eq!(
                app.delegation_of(key),
                Some(Action::ToggleAllTags),
                "{key:?} does not reach the keep-or-drop-all tick"
            );
            assert!(
                app.is_available(key),
                "{key:?} is dark on the row it works on"
            );
        }

        // ctrl+u too, but only while there is something to get rid of -- which is the rule it already follows on a cell: offered when there is a value to clear, dim when the cell is empty.
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            Some(Action::ToggleAllTags),
            "ctrl+u does not reach the tick while the tags are still copied"
        );

        // Drop them, and it stops being offered rather than putting them back.
        for track in &mut app.state.tracks {
            track.copy = false;
        }

        assert_eq!(
            app.delegation_of(Action::ClearCell),
            None,
            "ctrl+u would have ticked them all back on"
        );
        assert_eq!(
            app.delegation_of(Action::ToggleCopy),
            Some(Action::ToggleAllTags),
            "space is a toggle and should still turn them back on"
        );

        // And none of them delegates anywhere else, or every enter in the table would be toggling every tags row.
        app.tracks.move_to(0, 9, 9);
        assert_eq!(
            app.delegation_of(Action::Edit),
            None,
            "enter delegates away from the captions row"
        );
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            None,
            "ctrl+u delegates away from the captions row"
        );
    }

    #[test]
    fn a_key_that_is_not_about_the_cell_stores_nothing() {
        // The defect this pair of types exists for.
        for key in ['U', 'K', 'J', 'Q', 'M', 'X'] {
            let mut app = choosing_german();

            assert_eq!(
                Intent::of(pressed(key), true),
                Intent::Unrelated,
                "{key} was read as being about the cell"
            );
            assert_eq!(
                app.follow(Intent::of(pressed(key), true)),
                Next::PassedOn(None),
                "{key} stored a language"
            );
            assert!(
                app.typing().is_none(),
                "{key} left the list open over a row it is not about"
            );
        }

        // And the keys that are not letters at all.
        for code in [
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::F(2),
            KeyCode::Null,
        ] {
            let mut app = choosing_german();
            let key = KeyEvent::new(code, KeyModifiers::NONE);

            assert_eq!(
                app.follow(Intent::of(key, true)),
                Next::PassedOn(None),
                "{code:?} stored a language"
            );
        }
    }

    #[test]
    fn a_step_out_of_the_cell_stores_what_was_chosen() {
        // The other half of the same claim, and the reason the catch-all was there: leaving really does store, which is what makes "down, fi, right, ja" a sentence rather than four keystrokes and two confirmations.
        for code in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Tab,
            KeyCode::BackTab,
        ] {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                let mut app = choosing_german();
                let key = KeyEvent::new(code, modifiers);

                let stored = app.follow(Intent::of(key, true));

                assert!(
                    matches!(stored, Next::PassedOn(Some(Request::SetTrack { .. }))),
                    "{code:?} with {modifiers:?} did not store the choice on the way out: {stored:?}"
                );
                assert!(
                    app.typing().is_none(),
                    "{code:?} with {modifiers:?} left the field open behind it"
                );
            }
        }
    }

    #[test]
    fn reordering_takes_the_field_with_the_track() {
        // shift+up moves the row out from under the list.
        let mut app = choosing_german();
        let key = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);

        assert_eq!(
            app.follow(Intent::of(key, true)),
            Next::PassedOn(None),
            "reordering stored a language"
        );
        assert!(
            app.typing().is_none(),
            "the list is still open over a moved row"
        );
    }

    #[test]
    fn with_no_field_open_only_the_two_keys_that_open_one_mean_anything() {
        // The same key means different things depending on whether the list is up, and that is the only thing `open` changes.
        assert_eq!(
            Intent::of(pressed('d'), false),
            Intent::Narrow('d'),
            "a letter opens the field on itself"
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), false),
            Intent::Open,
            "enter opens it on the whole list"
        );

        for code in [
            KeyCode::Esc,
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Backspace,
            KeyCode::Left,
        ] {
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            assert_eq!(
                Intent::of(key, false),
                Intent::Unrelated,
                "{code:?} belongs to the keymap when no field is open"
            );
        }

        // ctrl+u empties the field while one is open, and clears the cell to `und` when none is -- two different keys as far as this is concerned.
        let kill = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(Intent::of(kill, true), Intent::Drop);
        assert_eq!(Intent::of(kill, false), Intent::Unrelated);
    }

    #[test]
    fn closing_the_field_closes_only_the_field() {
        // `Intent::Unrelated` closes it, and `Unrelated` is now every key nobody has thought about -- so this is called on keys that have nothing to do with any of this.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true}],
                    "global":{"destination":"/x/out.mkv","destinationExists":true}}"#,
            )
            .expect("a state"),
        );

        app.act(Action::Mux);
        assert!(
            app.mode().confirming().is_some(),
            "the fixture has no question up"
        );

        app.stop_typing();
        assert!(
            app.mode().confirming().is_some(),
            "a stray key dismissed the question about overwriting a file"
        );
    }

    #[test]
    fn backspacing_the_last_character_closes_the_field() {
        // Rather than sitting there matching everything, so the next keystroke is a command again.
        let german = || {
            vec![crate::model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }]
        };

        let mut app = choosing_german();
        app.type_into_cell("d".to_owned(), german());

        assert_eq!(
            app.follow(Intent::Widen),
            Next::Spent(None),
            "emptying the field is not an edit"
        );
        assert!(
            app.typing().is_none(),
            "an empty field stayed open, matching every language there is"
        );

        let mut app = choosing_german();
        app.type_into_cell("deu".to_owned(), german());

        assert_eq!(
            app.follow(Intent::Widen),
            Next::Ask("de".to_owned()),
            "one character back, and ask again"
        );
        assert!(
            app.typing().is_some(),
            "the field closed with something still in it"
        );
    }

    #[test]
    fn the_language_field_is_a_search_box_and_the_cell_holds_the_answer() {
        use crate::model::Language;

        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        app.act(Action::CrossPane(Side::Right));

        assert!(app.cell_takes_text(), "the language cell takes letters");

        let german = || {
            vec![Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: false,
            }]
        };

        // What is typed need not be a tag: "german" matches by name, and what is stored is the tag of the entry chosen.
        assert!(app.type_into_cell("german".to_owned(), german()));
        assert_eq!(app.typing().map(|f| f.query()), Some("german"));

        let Some(Request::SetTrack {
            tracks,
            property,
            value,
        }) = app.commit_typing()
        else {
            panic!("committing should ask the core to set a language")
        };
        assert_eq!(
            (tracks.as_slice(), property.as_str(), value.as_str()),
            (["t0".to_owned()].as_slice(), "language", Some("de"))
        );
        assert!(app.typing().is_none(), "and the field closes");

        // A keystroke that matches nothing is refused, and the field keeps what it had.
        assert!(app.type_into_cell("g".to_owned(), german()));
        assert!(
            !app.type_into_cell("gxq".to_owned(), Vec::new()),
            "nothing is named that"
        );
        assert_eq!(
            app.typing().map(|f| f.query()),
            Some("g"),
            "so the field is unchanged"
        );

        // Setting what is already set is not an edit.
        app.stop_typing();
        assert!(app.type_into_cell(
            "en".to_owned(),
            vec![Language {
                tag: "en".to_owned(),
                name: "English".to_owned(),
                common: true
            }]
        ));
        assert!(
            app.commit_typing().is_none(),
            "the track is already English"
        );

        // And the cell only takes text where a language can go.
        app.set_editable_columns(vec![crate::layout::Column::Copy]);
        assert!(
            !app.cell_takes_text(),
            "the copy cell is a toggle, not a field"
        );
    }

    #[test]
    fn a_row_with_one_bit_holds_the_cursor_to_it() {
        use crate::layout::Column::*;

        // A chapters row is one bit -- whether it goes into the output -- and mkvmerge has nothing else to say about it: the id joins enabledTrackIds and the option builder returns early.
        let mut app = App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en","name":"Main"},
                              {"id":"c0","type":"chapters","file":"f0","entries":12}]}"#,
            )
            .expect("a state"),
        );
        app.set_viewport(10, 10, 10, 10);

        let all = vec![Copy, Default, Forced, Language, Name];

        // On the audio track: every column the layout offers.
        app.set_editable_columns(all.clone());
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Default),
            "the audio row steps across its cells"
        );
        // Down onto the chapters row: only the copy cell survives.
        app.act(Action::MoveCursor(Direction::Down));
        app.set_editable_columns(all.clone());
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Copy),
            "the chapters row holds the cursor to its one bit"
        );
        // And with one cell there is nowhere to step, so the arrow does what it does at the end of any row: leaves the table.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "one cell means the arrow crosses instead of stepping"
        );
        app.act(Action::CrossPane(Side::Left));

        // Back up, and the column you were on is returned rather than forgotten.
        app.act(Action::MoveCursor(Direction::Up));
        app.set_editable_columns(all);
        assert_eq!(
            app.cell().map(Cell::column),
            Some(Default),
            "the column comes back with the row that can hold it"
        );
    }

    /// Two files, each with one appended child. Enough shape for the band rule:
    /// four rows, two bands, and an edge in the middle of the list.
    fn two_parents_with_children() -> App {
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/A.mkv"},
                 {"id":"f1","fileName":"/media/A.part2.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/B.mkv"},
                 {"id":"f3","fileName":"/media/B.part2.mkv","appended":true,"appendedTo":"f2"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);
        app
    }

    #[test]
    fn a_file_moves_within_its_own_band_and_no_further() {
        // The core's mover would carry an appended file off the end of its parent's list and re-parent it onto the neighbour.
        let mut app = two_parents_with_children();

        // The first top-level file: nothing above it in its own band.
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "moved above the top of its band"
        );
        // Down swaps it with the other top-level file -- its child travels with it, which is the core's business rather than ours.
        let request = app.act(Action::Reorder(Direction::Down));
        assert_eq!(
            request,
            Some(Request::MoveFiles {
                files: vec!["f0".to_owned()],
                up: false
            })
        );

        // The appended file under it: alone in its band, so neither direction is offered even though there are rows above and below it on screen.
        app.files.move_to(1, 4, 6);
        for direction in [Direction::Up, Direction::Down] {
            assert!(
                !app.is_available(Action::Reorder(direction)),
                "an only child was offered a move {direction:?}, which would re-parent it"
            );
        }

        // And the last row: the other parent's child, equally alone.
        app.files.move_to(3, 4, 6);
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "the last row was offered a move out of its band"
        );
    }

    #[test]
    fn siblings_move_past_each_other() {
        // The case the band rule must not forbid: two files appended to the same parent swap places, which changes nothing about what they belong to.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/A.mkv"},
                 {"id":"f1","fileName":"/media/A.part2.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/A.part3.mkv","appended":true,"appendedTo":"f0"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        app.files.move_to(1, 3, 6);
        assert_eq!(
            app.act(Action::Reorder(Direction::Down)),
            Some(Request::MoveFiles {
                files: vec!["f1".to_owned()],
                up: false
            }),
            "two files under one parent should swap"
        );

        app.files.move_to(2, 3, 6);
        assert_eq!(
            app.act(Action::Reorder(Direction::Up)),
            Some(Request::MoveFiles {
                files: vec!["f2".to_owned()],
                up: true
            })
        );
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "the last sibling has nowhere below to go"
        );
    }

    #[test]
    fn a_file_stands_on_its_own_only_if_it_is_appended_now() {
        // One key, both directions.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/Show.part1.mkv"},
                 {"id":"f1","fileName":"/media/Show.part2.mkv","appended":true,"appendedTo":"f0"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // On the top-level file: nothing.
        assert!(
            app.state.has_appended(&app.state.files[0]),
            "the fixture's first file has a child"
        );
        assert!(
            !app.is_available(Action::ToggleAppended),
            "offered on a file whose children it would drop"
        );

        // On the appended one: the file named by id, and nothing else.
        app.files.move_to(1, 2, 6);
        assert!(
            app.is_available(Action::ToggleAppended),
            "not offered on an appended file"
        );

        let request = app.act(Action::ToggleAppended);
        let Some(Request::Detach { file }) = request else {
            panic!("expected a detach, got {request:?}")
        };
        assert_eq!(file, "f1");

        // And not from the tracks pane, where "the file this track came from" is an inference -- the same rule `a` follows.
        app.look_at(Focus::Tracks);
        assert_eq!(
            app.focus(),
            Focus::Tracks,
            "the tracks pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::ToggleAppended),
            "reachable from a pane that names no file"
        );
    }

    #[test]
    fn a_drag_in_the_files_pane_counts_in_bands_not_rows() {
        // A file moves among its own siblings and carries what is appended to it, so a step can cross two rows.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/m/A.mkv"},
                 {"id":"f1","fileName":"/m/B.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/m/C.mkv"}],
               "tracks":[]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // Dragging the last file, whose band is the two top-level ones.
        app.files.move_to(2, 3, 6);

        assert_eq!(
            app.band_position(0),
            Some(0),
            "the first file is the first of its band"
        );
        assert_eq!(
            app.band_position(1),
            Some(0),
            "an appended row counts as the parent it sits under"
        );
        assert_eq!(
            app.band_position(2),
            Some(1),
            "and the file after it is the second"
        );

        // Which is the point: pointing at the row between them asks for the place the file above holds, not for a place of its own.
        assert_eq!(app.band_position(1), app.band_position(0));
    }

    #[test]
    fn a_file_is_appended_onto_the_one_above_it() {
        // The other direction of the same key: a top-level file joins the nearest top-level file above it.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/one.mkv"},
                 {"id":"f1","fileName":"/media/two.mkv","appended":true,"appendedTo":"f0"},
                 {"id":"f2","fileName":"/media/three.mkv"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);

        // The third file, which has the second one above it -- appended, so not a target -- and the first, which is.
        app.files.move_to(2, 3, 6);

        let request = app.act(Action::ToggleAppended);
        let Some(Request::Reappend { file, target }) = request else {
            panic!("expected an append, got {request:?}")
        };

        assert_eq!(file, "f2");
        assert_eq!(
            target, "f0",
            "it should join the nearest top-level file above, not the appended one"
        );

        // Nothing above: the first file has nowhere to go.
        app.files.move_to(0, 3, 6);
        assert!(
            !app.is_available(Action::ToggleAppended),
            "the first file was offered somewhere to join"
        );
    }

    /// A schema shaped like the core's, small enough to read.
    fn a_schema() -> Vec<crate::wire::Property> {
        serde_json::from_str(
            r#"[{"key":"name","label":"Name","kind":"string","appliesTo":["audio","video","subtitles","attachment"]},
                {"key":"language","label":"Language","kind":"language","appliesTo":["audio","video","subtitles"]},
                {"key":"characterSet","label":"Character set","kind":"string","appliesTo":["subtitles","chapters"]}]"#,
        )
        .expect("the fixture schema should parse")
    }

    fn options_schema() -> Vec<crate::wire::Property> {
        serde_json::from_str(
            r#"[{"key":"delay","label":"Delay (ms)","kind":"string","appliesTo":["audio","video","subtitles"]},
                {"key":"commentary","label":"Commentary","kind":"bool","appliesTo":["audio","video","subtitles"]},
                {"key":"compression","label":"Compression","kind":"enum","choices":["default","none","zlib"],
                 "appliesTo":["audio","video","subtitles"]}]"#,
        )
        .expect("the options fixture schema should parse")
    }

    fn on_property(app: &mut App, key: &str) {
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 1);
        app.set_property_lines(vec![Some(key.to_owned())]);
        app.act(Action::Focus(Pane::Properties));
    }

    #[test]
    fn enter_changes_each_kind_of_option_in_the_properties_pane() {
        let mut flag = app_with(1, &["video"]);
        on_property(&mut flag, "commentary");
        assert_eq!(
            flag.act(Action::Edit),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "commentary".to_owned(),
                value: serde_json::Value::Bool(true),
            })
        );

        let mut choice = app_with(1, &["video"]);
        on_property(&mut choice, "compression");
        assert_eq!(
            choice.act(Action::Edit),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "compression".to_owned(),
                value: serde_json::Value::String("default".to_owned()),
            })
        );

        let mut text = app_with(1, &["video"]);
        on_property(&mut text, "delay");
        assert!(text.act(Action::Edit).is_none());
        assert_eq!(text.prompt().map(Prompt::what), Some(Editing::Property));
        text.key_in_prompt(KeyCode::Char('5'), KeyModifiers::NONE);
        let Some(Request::SetTrack {
            property, value, ..
        }) = text.commit_prompt()
        else {
            panic!("the delay prompt did not produce a track edit")
        };
        assert_eq!(property, "delay");
        assert_eq!(value, serde_json::Value::String("5".to_owned()));
    }

    #[test]
    fn alt_and_super_do_not_insert_characters_in_prompts() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        on_property(&mut app, "delay");
        assert!(app.act(Action::Edit).is_none());
        assert_eq!(app.prompt().map(Prompt::what), Some(Editing::Property));
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::ALT);
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.prompt().map(Prompt::value), Some(""));

        app.key_in_prompt(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.prompt().map(Prompt::value), Some("a"));
    }

    #[test]
    fn the_properties_cursor_skips_everything_that_is_not_a_value() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 5);
        app.set_property_lines(vec![
            None,
            Some("delay".to_owned()),
            None,
            Some("commentary".to_owned()),
            None,
        ]);

        app.act(Action::Focus(Pane::Properties));
        assert_eq!(app.property_cursor(), 1, "focus lands on the first value");
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.property_cursor(),
            3,
            "the label/reference line is skipped"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 1);
    }

    #[test]
    fn returning_from_the_track_table_restores_the_properties_field() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 6, 5);
        app.set_property_lines(vec![
            None,
            Some("delay".to_owned()),
            None,
            Some("commentary".to_owned()),
            None,
        ]);

        app.act(Action::Focus(Pane::Properties));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 3);

        app.act(Action::CrossPane(Side::Left));
        assert_eq!(app.focus(), Focus::Tracks);
        app.act(Action::CrossPane(Side::Right));

        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            app.property_cursor(),
            3,
            "returning to the pane forgot its field"
        );
    }

    #[test]
    fn returning_to_properties_does_not_reset_its_independent_scroll() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 20);
        let mut lines = vec![None; 20];
        lines[1] = Some("delay".to_owned());
        app.set_property_lines(lines);

        app.act(Action::Focus(Pane::Properties));
        app.act(Action::ScrollPage(Direction::Down));
        assert_eq!((app.property_cursor(), app.properties.scroll()), (1, 3));

        app.act(Action::CrossPane(Side::Left));
        app.act(Action::CrossPane(Side::Right));

        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            (app.property_cursor(), app.properties.scroll()),
            (1, 3),
            "returning to the pane coupled its field cursor and text viewport"
        );
    }

    #[test]
    fn arrows_scroll_past_the_first_and_last_properties_fields() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 12);
        let mut lines = vec![None; 12];
        lines[2] = Some("delay".to_owned());
        lines[5] = Some("commentary".to_owned());
        app.set_property_lines(lines);
        app.act(Action::Focus(Pane::Properties));

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 5);
        let before = app.properties.scroll();
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.property_cursor(), 5, "the last field lost selection");
        assert_eq!(app.properties.scroll(), before + 1);

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 2);
        app.act(Action::ScrollPage(Direction::Down));
        let before = app.properties.scroll();
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.property_cursor(), 2, "the first field lost selection");
        assert_eq!(app.properties.scroll(), before - 1);
        assert_eq!(app.focus(), Focus::Properties, "an arrow escaped the pane");
    }

    #[test]
    fn paging_scrolls_reference_text_without_moving_the_field_cursor() {
        let mut app = app_with(1, &["video"]);
        app.learn_schema(options_schema());
        app.set_viewport(6, 6, 3, 20);
        let mut lines = vec![None; 20];
        lines[1] = Some("delay".to_owned());
        app.set_property_lines(lines);
        app.act(Action::Focus(Pane::Properties));

        app.act(Action::ScrollPage(Direction::Down));
        assert_eq!(app.properties.scroll(), 3);
        assert_eq!(app.property_cursor(), 1, "paging moved the field cursor");
        assert!(
            !app.is_available(Action::Edit),
            "a hidden field stayed active"
        );

        app.act(Action::ScrollPage(Direction::Up));
        assert_eq!(app.properties.scroll(), 0);
        assert!(app.is_available(Action::Edit));
    }

    #[test]
    fn ctrl_u_clears_the_value_in_the_properties_pane() {
        let mut text = app_with(1, &["video"]);
        text.state.tracks[0].settings.delay = "150".to_owned();
        on_property(&mut text, "delay");
        assert_eq!(
            text.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "delay".to_owned(),
                value: serde_json::Value::String(String::new()),
            })
        );

        let mut flag = app_with(1, &["video"]);
        flag.state.tracks[0].settings.commentary = true;
        on_property(&mut flag, "commentary");
        assert_eq!(
            flag.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "commentary".to_owned(),
                value: serde_json::Value::Bool(false),
            })
        );

        let mut choice = app_with(1, &["video"]);
        choice.state.tracks[0].settings.compression = "zlib".to_owned();
        on_property(&mut choice, "compression");
        assert_eq!(
            choice.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "compression".to_owned(),
                value: serde_json::Value::String("default".to_owned()),
            })
        );
    }

    #[test]
    fn a_row_goes_to_the_editor_only_where_there_is_something_to_edit() {
        use crate::command::Target;

        let mut app = app_with(1, &["audio", "chapters", "attachment"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        // A stream: everything the schema says it can carry.
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalize(Target::Row("t0".to_owned()))),
            "a stream row was not offered"
        );

        // A chapters row goes to the chapters, not to the three properties the schema happens to list for one.
        app.tracks.move_to(1, 3, 6);
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalize(Target::Chapters("t1".to_owned()))),
            "a chapters row did not reach its chapters"
        );

        // An older core omits originalName and offers attachment preview only.
        app.tracks.move_to(3, 4, 6);
        assert!(
            !app.is_available(Action::EditRow),
            "an attachment from an older core was offered a name editor"
        );

        // A tags row goes to its tags, by the row -- a file has one set of chapters and several sets of tags, and which row was pressed is the whole question.
        let mut app = app_with(1, &["audio", "tags"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Tags(_)))
            .expect("a tags row");
        app.tracks.move_to(at, 9, 9);

        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalize(Target::Tags("t1".to_owned()))),
            "a tags row did not reach its tags"
        );
    }

    #[test]
    fn attachment_names_are_editable_and_clear_to_the_original() {
        use crate::command::Target;
        use crate::layout::Column::{Copy, Name};

        let state = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                {"id":"t0","type":"attachment","file":"f0","name":"Poster.png","originalName":"cover.png"},
                {"id":"added","type":"attachment","name":"notes.txt","originalName":"notes.txt"},
                {"id":"small-cover-t0","type":"attachment","name":"small_Poster.png","properties":{"generatedCover":true}}
            ]}"#,
        )
        .expect("attachment state");
        let mut app = App::new(state);
        app.learn_schema(a_schema());
        app.set_viewport(6, 6, 6, 6);
        app.set_editable_columns(vec![Copy, Name]);
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.cell().map(Cell::column), Some(Name));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["t0".to_owned()],
                property: "name".to_owned(),
                value: "".into(),
            })
        );
        app.act(Action::Edit);
        assert_eq!(
            app.prompt().expect("an embedded name prompt").value(),
            "Poster.png"
        );
        assert!(app.commit_prompt().is_none());

        app.act(Action::MoveCursor(Direction::Down));
        assert!(!app.is_available(Action::ClearCell));
        app.act(Action::Edit);
        let prompt = app.prompt_mut().expect("an added attachment name prompt");
        assert_eq!(prompt.value(), "notes.txt");
        prompt.jump(false);
        prompt.insert('m');
        assert_eq!(
            app.commit_prompt(),
            Some(Request::SetTrack {
                tracks: vec!["added".to_owned()],
                property: "name".to_owned(),
                value: "mnotes.txt".into(),
            })
        );
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalize(Target::Row("added".to_owned())))
        );
        assert_eq!(app.rows_for("name").len(), 2);

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.current_track().map(|track| track.id.as_str()),
            Some("small-cover-t0")
        );
        assert!(!app.is_available(Action::Edit));
        assert!(!app.is_available(Action::EditRow));
    }

    #[test]
    fn ctrl_u_removes_external_attachments_without_clobbering_name_reset_or_embedded_rows() {
        use crate::layout::Column::{Copy, Name};

        let state = serde_json::from_str(
            r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                {"id":"t0","type":"attachment","file":"f0","name":"embedded.png","originalName":"embedded.png","copy":true},
                {"id":"a0","type":"attachment","name":"renamed.heic","originalName":"photo.heic","copy":true,"path":"/photos/photo.heic"}
            ]}"#,
        )
        .expect("attachment state");
        let mut app = App::new(state);
        app.learn_schema(a_schema());
        app.set_viewport(6, 6, 6, 6);
        app.set_editable_columns(vec![Copy, Name]);

        // Embedded attachment: ctrl+u on Copy unticks copy rather than removing.
        assert_eq!(app.delegation_of(Action::ClearCell), None);
        assert_eq!(app.reads_as(Action::ClearCell), ("clear", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetCopy {
                tracks: vec!["t0".to_owned()],
                copy: false,
            })
        );

        // External attachment on Copy: ctrl+u delegates to RemoveAttachment and reads "remove".
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.cell().map(Cell::column), Some(Copy));
        assert_eq!(
            app.delegation_of(Action::ClearCell),
            Some(Action::RemoveAttachment)
        );
        assert_eq!(app.reads_as(Action::ClearCell), ("remove", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::RemoveAttachments {
                attachments: vec!["a0".to_owned()],
            })
        );

        // External attachment on Name: ctrl+u still restores the original filename rather than removing.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.cell().map(Cell::column), Some(Name));
        assert_eq!(app.delegation_of(Action::ClearCell), None);
        assert_eq!(app.reads_as(Action::ClearCell), ("clear", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::SetTrack {
                tracks: vec!["a0".to_owned()],
                property: "name".to_owned(),
                value: "".into(),
            })
        );
    }

    #[test]
    fn only_an_attachment_is_offered_to_the_desktop() {
        let mut app = app_with(1, &["audio", "chapters", "attachment", "tags"]);
        app.learn_desktop(true);

        // A stream is not an attachment.
        assert!(
            !app.is_available(Action::View),
            "a stream was offered to the desktop"
        );

        app.tracks.move_to(1, 3, 6);
        assert!(
            !app.is_available(Action::View),
            "a chapters row was offered to the desktop"
        );

        app.tracks.move_to(3, 4, 6);
        assert_eq!(
            app.act(Action::View),
            Some(Request::View {
                track: "t2".to_owned()
            }),
            "an attachment was not offered"
        );

        // And a tags row is *not* offered, which it was for an hour: `x` edits those now, so a key that only shows them would be a second key for less.
        let at = app
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Tags(_)))
            .expect("the fixture should have a tags row");
        app.tracks.move_to(at, 9, 9);

        assert!(
            !app.is_available(Action::View),
            "a tags row is edited with x, not viewed with v"
        );
    }

    #[test]
    fn with_no_desktop_the_view_key_is_dark_rather_than_silent() {
        // The launcher opens the file on the machine running this program, which over SSH is a screen nobody is watching: it would succeed, report success, and show nothing.
        let mut app = app_with(1, &["attachment"]);

        assert!(
            !app.is_available(Action::View),
            "the key was lit before anybody said there was a desktop"
        );

        app.learn_desktop(true);
        assert!(
            app.is_available(Action::View),
            "learning about the desktop did not light it"
        );

        app.learn_desktop(false);
        assert!(
            !app.is_available(Action::View),
            "it stayed lit with nowhere to open anything"
        );
    }

    #[test]
    fn neither_editor_key_reaches_out_of_the_track_table() {
        // Both are about a row or a column *of the table*.
        let mut app = app_with(1, &["audio"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.set_viewport(6, 6, 6, 6);

        assert!(
            app.is_available(Action::EditRow),
            "the fixture should offer them in the table"
        );
        assert!(app.is_available(Action::EditColumn));

        app.look_at(Focus::Files);
        assert_eq!(
            app.focus(),
            Focus::Files,
            "the files pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered from the files pane"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered from the files pane"
        );

        app.look_at(Focus::Properties);
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "the properties pane should have taken the cursor"
        );
        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered from the properties pane"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered from the properties pane"
        );
    }

    #[test]
    fn without_a_schema_neither_editor_key_is_offered() {
        // The schema decides what a file may contain and what it may say.
        let mut app = app_with(1, &["audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Name]);

        assert!(
            !app.is_available(Action::EditRow),
            "a row was offered without a schema"
        );
        assert!(
            !app.is_available(Action::EditColumn),
            "a column was offered without a schema"
        );
    }

    #[test]
    fn a_column_goes_to_the_editor_by_the_cell_the_cursor_is_in() {
        use crate::command::Target;

        let mut app = app_with(1, &["audio", "subtitles"]);
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Name,
        ]);

        // Aimed by the cursor, so there is nothing to pick.
        assert_eq!(
            app.act(Action::EditColumn),
            Some(Request::Externalize(Target::Column("copy".to_owned()))),
            "the copy column was not offered"
        );

        app.act(Action::CrossPane(Side::Right));
        assert_eq!(
            app.cell().map(Cell::column),
            Some(crate::layout::Column::Name),
            "the fixture did not reach name"
        );
        assert_eq!(
            app.act(Action::EditColumn),
            Some(Request::Externalize(Target::Column("name".to_owned()))),
            "the name column was not offered"
        );
    }

    #[test]
    fn a_file_with_children_is_not_appended_anywhere() {
        // Only one level of appending exists, so a file that became appended would have nowhere to put the files appended to it.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[
                 {"id":"f0","fileName":"/media/one.mkv"},
                 {"id":"f1","fileName":"/media/two.mkv"},
                 {"id":"f2","fileName":"/media/three.mkv","appended":true,"appendedTo":"f1"}],
               "tracks":[{"id":"t0","type":"video","copy":true,"file":"f0"}]}"#,
        )
        .expect("the fixture should parse");

        let mut app = App::new(state);
        app.look_at(Focus::Files);
        app.set_viewport(6, 6, 6, 6);
        app.files.move_to(1, 3, 6);

        assert!(
            app.state.has_appended(&app.state.files[1]),
            "the fixture's middle file has a child"
        );
        assert_eq!(
            app.effect_of(Action::ToggleAppended),
            Effect::Nothing,
            "it offered to drop the child"
        );
    }

    #[test]
    fn the_output_key_waits_for_something_to_write() {
        // It was unconditional, on the reasoning that there is always an output path.
        let mut empty = app_with(0, &[]);
        assert!(
            !empty.is_available(Action::EditDestination),
            "offered with nothing open"
        );
        assert_eq!(
            empty.act(Action::EditDestination),
            None,
            "and it sends nothing"
        );
        assert!(empty.saving().is_none(), "and opens nothing");

        // And the moment there is a file, it is back.
        let mut opened = app_with(1, &["audio"]);
        assert!(
            opened.is_available(Action::EditDestination),
            "not offered with a file open"
        );
        opened.act(Action::EditDestination);
        assert!(opened.saving().is_some_and(Saving::is_destination));
    }

    #[test]
    fn open_attachments_requires_open_media_files_and_not_webm() {
        let empty = app_with(0, &[]);
        assert!(
            !empty.is_available(Action::OpenAttachments),
            "open attachments offered with nothing open"
        );
        let mut empty_mut = app_with(0, &[]);
        assert_eq!(
            empty_mut.act(Action::OpenAttachments),
            None,
            "and it performs no transition"
        );
        assert!(empty_mut.opening().is_none(), "and opens nothing");

        let mut opened = app_with(1, &["audio"]);
        assert!(
            opened.is_available(Action::OpenAttachments),
            "open attachments not offered with a media file open"
        );
        opened.act(Action::OpenAttachments);
        assert_eq!(
            opened.opening().map(Opening::what),
            Some(&Opens::Attachments),
            "expected opening attachments picker"
        );

        // Still blocked in WebM mode.
        let mut webm_app = app_with(1, &["video"]);
        let mut state = webm_app.state.clone();
        state.global.webm = true;
        webm_app.adopt(state);
        assert!(
            !webm_app.is_available(Action::OpenAttachments),
            "open attachments offered in webm mode"
        );
        assert_eq!(
            webm_app.act(Action::OpenAttachments),
            None,
            "and webm mode performs no transition"
        );

        // Filename-selected WebM (`effectiveWebm: true` even with `webm: false`) also blocks attachments and cover art.
        let mkv_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": { "destination": "/tmp/out.mkv", "webm": false, "effectiveWebm": false },
            "files": [{ "id": "f0", "fileName": "/tmp/movie.mkv" }],
            "tracks": [{ "id": "a0", "type": "attachment", "file": "f0", "codec": "image/jpeg", "name": "cover.jpg", "copy": true }]
        }))
        .expect("mkv cover state");
        let mut eff_webm = App::new(mkv_state);
        eff_webm.focus = Focus::Tracks;
        assert!(
            eff_webm.is_available(Action::OpenAttachments),
            "open attachments should be available for .mkv output"
        );
        assert!(
            eff_webm.is_available(Action::CoverArt),
            "cover art should be available for .mkv output with embedded cover image"
        );

        let webm_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": { "destination": "/tmp/out.webm", "webm": false, "effectiveWebm": true },
            "files": [{ "id": "f0", "fileName": "/tmp/movie.mkv" }],
            "tracks": [{ "id": "a0", "type": "attachment", "file": "f0", "codec": "image/jpeg", "name": "cover.jpg", "copy": true }]
        }))
        .expect("effective webm cover state");
        eff_webm.adopt(webm_state);
        assert!(
            !eff_webm.is_available(Action::OpenAttachments),
            "open attachments offered when effectiveWebm is true"
        );
        assert!(
            !eff_webm.is_available(Action::CoverArt),
            "cover art offered when effectiveWebm is true"
        );
        assert_eq!(eff_webm.act(Action::OpenAttachments), None);
        assert_eq!(eff_webm.act(Action::CoverArt), None);
    }

    #[test]
    fn d_focuses_output_and_enter_edits_it() {
        let mut app = app_with(1, &["video"]);

        // Through `adopt`, because that is the only way a state arrives and therefore the only place the facts derived from it are worked out.
        let mut state = app.state.clone();
        state.global.destination = "/media/out.mkv".to_owned();
        app.adopt(state);

        app.act(Action::FocusDestination);
        assert_eq!(app.focus(), Focus::Destination);
        assert!(app.prompt().is_none(), "focusing started an edit");

        app.act(Action::Edit);
        let field = app
            .saving()
            .expect("enter did not open the destination box");
        assert!(field.is_destination());
        assert_eq!((field.directory(), field.name()), ("/media/", "out.mkv"));
    }

    #[test]
    fn the_keyboard_never_lands_in_a_pane_with_nothing_in_it() {
        // The properties pane describes whichever track the table's cursor is on, so with no tracks it has nothing to describe -- and seven places used to set focus, each with its own `if` in front.
        let mut empty = App::new(State::default());
        for pane in [Pane::Files, Pane::Tracks, Pane::Properties] {
            empty.act(Action::Focus(pane));
        }
        empty.act(Action::CrossPane(Side::Right));
        assert!(empty.current_track().is_none());

        // A file with no tracks: the files pane is reachable, the other two are not, whichever key asks.
        let mut files_only = App::new(
            serde_json::from_str(
                r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[]}"#,
            )
            .expect("the fixture should parse"),
        );
        assert_eq!(
            files_only.focus(),
            Focus::Files,
            "it opens where there is something to see"
        );

        for action in [
            Action::Focus(Pane::Tracks),
            Action::Focus(Pane::Properties),
            Action::CrossPane(Side::Right),
        ] {
            files_only.act(action);
            assert_eq!(
                files_only.focus(),
                Focus::Files,
                "{action:?} should have been refused"
            );
        }
    }

    fn columns() -> Vec<crate::layout::Column> {
        use crate::layout::Column::*;
        vec![Copy, Language, Default, Forced, Name]
    }

    #[test]
    fn the_arrows_walk_the_cells_before_they_leave_the_row() {
        use crate::layout::Column::*;

        // Subtitles, because this is about walking every editable cell and they are the row that has every one: forced is offered where it means something, so an audio row is one cell shorter.
        let mut app = app_with(1, &["subtitles", "audio"]);
        app.set_editable_columns(columns());
        app.set_viewport(6, 4, 4, 0);

        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Copy),
            "it starts on the first"
        );

        for expected in [Language, Default, Forced, Name] {
            app.act(Action::CrossPane(Side::Right));
            assert_eq!(app.cell().map(|cell| cell.column()), Some(expected));
            assert_eq!(app.focus(), Focus::Tracks, "still in the table");
        }

        // Out of cells: the next press leaves the row.
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);
        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Name),
            "and the cell is where you left it"
        );

        // Back, and then leftwards through the cells.
        app.act(Action::CrossPane(Side::Left));
        assert_eq!(app.focus(), Focus::Tracks);

        for expected in [Forced, Default, Language, Copy] {
            app.act(Action::CrossPane(Side::Left));
            assert_eq!(app.cell().map(|cell| cell.column()), Some(expected));
        }

        // The left edge of the table is a dead end, not a way out.
        assert_eq!(
            app.effect_of(Action::CrossPane(Side::Left)),
            Effect::Nothing
        );
    }

    #[test]
    fn a_pointer_can_name_an_editable_cell_directly() {
        use crate::layout::Column::*;

        let mut app = app_with(1, &["subtitles", "chapters"]);
        app.set_editable_columns(columns());

        app.act(Action::PointCell(0, Name));
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.cell().map(Cell::column), Some(Name));

        // Chapters only expose their copy tick; a click in a visually adjacent table column must not create a cell that row cannot edit.
        assert_eq!(app.effect_of(Action::PointCell(1, Name)), Effect::Nothing);
        app.act(Action::PointCell(1, Copy));
        assert_eq!(app.tracks.cursor(), 1);
        assert_eq!(app.cell().map(Cell::column), Some(Copy));
    }

    #[test]
    fn a_pointer_click_uses_enters_action_on_the_exact_cell() {
        use crate::layout::Column::*;

        let columns = vec![Copy, Language, Default, Forced, Enabled, Name];
        let mut app = app_with(1, &["subtitles", "subtitles", "chapters"]);
        app.set_editable_columns(columns);

        assert_eq!(
            app.act(Action::ActivateCell(1, Copy)),
            Some(Request::SetCopy {
                tracks: vec!["t1".to_owned()],
                copy: false,
            })
        );

        for (column, property, value) in [
            (Default, "default", true),
            (Forced, "forced", true),
            (Enabled, "enabled", false),
        ] {
            assert_eq!(
                app.act(Action::ActivateCell(1, column)),
                Some(Request::SetTrack {
                    tracks: vec!["t1".to_owned()],
                    property: property.to_owned(),
                    value: serde_json::Value::Bool(value),
                }),
                "{column:?} did not toggle the clicked track"
            );
        }

        assert_eq!(app.act(Action::ActivateCell(1, Name)), None);
        let prompt = app.prompt().expect("clicking Name should open its prompt");
        assert_eq!(prompt.what(), Editing::Name);
        assert_eq!(prompt.tracks, ["t1".to_owned()]);

        app.cancel_prompt();
        assert_eq!(app.act(Action::ActivateCell(0, Language)), None);
        assert!(app.cell_takes_text(), "Language should take inline typing");

        // A chapters row has no Name cell.
        assert_eq!(app.act(Action::ActivateCell(2, Name)), None);
        assert!(app.prompt().is_none());
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.cell().map(Cell::column), Some(Language));
    }

    #[test]
    fn a_narrower_terminal_does_not_strand_the_cell() {
        // Which columns are shown depends on the width, so the cell is stored as a column rather than a position: a position would mean a different column after a resize, and the cursor would appear to jump sideways because the window changed.
        use crate::layout::Column::*;

        // Subtitles: the row with every editable cell, since forced is offered only where it means something.
        let mut app = app_with(1, &["subtitles"]);
        app.set_editable_columns(columns());
        for _ in 0..4 {
            app.act(Action::CrossPane(Side::Right));
        }
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Name));

        // The name column survives every width, so the cell stays put even though its position among the shown columns changed.
        app.set_editable_columns(vec![Copy, Name]);
        assert_eq!(
            app.cell().map(|cell| cell.column()),
            Some(Name),
            "same column, new position"
        );

        // A width that drops the column the cursor was on: it falls back rather than pointing at something that is not drawn.
        app.set_editable_columns(vec![Copy, Language]);
        assert_eq!(app.cell().map(|cell| cell.column()), Some(Copy));

        // And a table with no editable columns at all has no cell.
        app.set_editable_columns(vec![]);
        assert_eq!(app.cell(), None);
        assert_eq!(
            app.effect_of(Action::CrossPane(Side::Left)),
            Effect::Nothing
        );
    }

    #[test]
    fn the_cursor_crosses_into_the_next_pane_at_an_edge() {
        // The behaviour asked for: arrows navigate freely, including out of a pane, rather than stopping dead and needing a different key.
        let mut app = app_with(2, &["video", "audio"]);
        assert_eq!(app.focus(), Focus::Tracks);

        app.act(Action::MoveCursor(Direction::Up)); // at the top of the tracks
        assert_eq!(
            app.focus(),
            Focus::Files,
            "should have crossed into the files"
        );
        assert_eq!(
            app.files.cursor(),
            1,
            "and landed on the nearest row, the last one"
        );

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.focus(), Focus::Tracks, "and back again");
        assert_eq!(
            app.tracks.cursor(),
            0,
            "landing on the nearest row, the first"
        );
    }

    #[test]
    fn properties_up_crosses_to_files_only_after_reaching_the_top() {
        let mut app = app_with(2, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        app.set_viewport(4, 4, 3, 9);
        app.properties.scroll_to(2);
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 1),
            "the pane must consume its remaining scroll first"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 0)
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Files, 1));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Properties,
            "the remembered right lane was lost"
        );
    }

    #[test]
    fn read_only_properties_scroll_then_cross_at_both_edges() {
        let mut app = app_with(1, &["video"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(4, 4, 3, 9);

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 1),
            "down scrolls"
        );

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 0),
            "and up scrolls back"
        );

        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(
            app.focus(),
            Focus::Files,
            "up did not leave at the true top"
        );
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.focus(), Focus::Properties);

        app.properties.scroll_to(app.properties_limit());
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "down did not leave at the true bottom"
        );
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.focus(), Focus::Properties, "up forgot the right lane");
        assert_eq!(app.properties.scroll(), app.properties_limit());
    }

    fn tagged_app() -> App {
        App::new(
            serde_json::from_str(
                r#"{"global":{},"files":[{"id":"f0","fileName":"/x/a.mkv"}],"tracks":[
                     {"id":"t0","type":"video","file":"f0","trackId":0,"copy":true,"properties":{"tag_encoder":"x264"}},
                     {"id":"t1","type":"audio","file":"f0","trackId":1,"copy":true,"properties":{}},
                     {"id":"t2","type":"subtitles","file":"f0","trackId":2,"copy":true,"properties":{"tag_encoder":"ssa"}},
                     {"id":"g0","type":"global-tags","file":"f0","entries":4,"copy":true,"properties":{}},
                     {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":1,"copy":true,"properties":{}},
                     {"id":"x2","type":"tags","file":"f0","trackId":2,"entries":1,"copy":true,"properties":{}}]}"#,
            )
            .expect("the fixture should parse"),
        )
    }

    #[test]
    fn the_captions_row_is_a_stop_whose_tick_is_the_one_that_drops_them_all() {
        // It is a stop because the tick it carries has to be reachable the way every other tick is: move onto it, press space.
        let mut app = tagged_app();
        app.set_viewport(20, 4, 4, 0);

        let captions = app
            .rows()
            .iter()
            .position(|row| *row == Row::TagsCaptions)
            .expect("a captions row");
        assert_eq!(captions, 3, "which is where this fixture puts it");

        for _ in 0..3 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            app.tracks.cursor(),
            captions,
            "three steps from the top lands on it"
        );
        assert!(app.current_track().is_none(), "and it is not a track");

        // Space there means what the tick under the cursor means.
        assert_eq!(
            app.effect_of(Action::ToggleCopy),
            app.effect_of(Action::ToggleAllTags)
        );
        assert!(matches!(
            app.effect_of(Action::ToggleCopy),
            Effect::Ask(Request::SetCopy { .. })
        ));

        // The actions that genuinely need a track still decline.
        assert_eq!(
            app.effect_of(Action::Reorder(Direction::Down)),
            Effect::Nothing
        );
    }

    #[test]
    fn the_tags_caption_has_a_control_but_no_details() {
        let mut app = tagged_app();
        let captions = app
            .rows()
            .iter()
            .position(|row| *row == Row::TagsCaptions)
            .expect("a captions row");
        app.tracks.place(captions, app.rows().len());
        app.set_editable_columns(vec![crate::layout::Column::Copy]);

        // It is a real table stop because its copy tick toggles every tags row.
        assert!(app.is_available(Action::ToggleCopy));

        // It is not a track, though, so the pane whose sole job is describing a track has nothing to focus and every route to it agrees.
        for action in [
            Action::CrossPane(Side::Right),
            Action::Focus(Pane::Properties),
            Action::Point(Pane::Properties, None),
        ] {
            assert!(
                !app.is_available(action),
                "{action:?} should not open track details from a caption"
            );
        }

        app.act(Action::CyclePane(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "Tab skips empty details but keeps the output stop"
        );

        // The tick belongs to the table, not to whichever pane happens to have focus while the table retains its cursor.
        assert_eq!(app.effect_of(Action::ToggleCopy), Effect::Nothing);
    }

    #[test]
    fn wheeling_the_table_cannot_leave_focus_in_details_for_no_track() {
        let mut app = tagged_app();
        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        // In this fixture one wheel notch lands exactly on TagsCaptions.
        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.rows().get(app.tracks.cursor()),
            Some(&Row::TagsCaptions)
        );
        assert_eq!(app.focus(), Focus::Tracks);
    }

    #[test]
    fn keeping_or_dropping_all_tags_covers_every_tags_row() {
        let mut app = tagged_app();

        // Everything is copied, so the first press drops the lot -- global tags included, since they carry the same one bit.
        let Effect::Ask(Request::SetCopy { tracks, copy }) =
            app.effect_of(Action::ToggleAllTags)
        else {
            panic!("should ask the core to change all of them");
        };
        assert_eq!(
            tracks,
            vec!["g0".to_owned(), "x0".to_owned(), "x2".to_owned()]
        );
        assert!(!copy, "all copied, so the press drops them");

        // From a mixed state it drops rather than restores: the direction is decided by what is there rather than by a remembered toggle, and "get rid of these" is what the key is for -- a mixed state usually got that way by dropping some already.
        app.state.tracks[4].copy = false;
        let Effect::Ask(Request::SetCopy { tracks, copy }) =
            app.effect_of(Action::ToggleAllTags)
        else {
            panic!("still something to do");
        };
        assert!(!copy, "some still kept, so the press drops the rest");
        assert_eq!(
            tracks.len(),
            3,
            "including the ones already dropped, so one press settles it"
        );

        // Only once nothing is left does it put them all back.
        for track in app
            .state
            .tracks
            .iter_mut()
            .filter(|track| track.is_tags_row())
        {
            track.copy = false;
        }
        let Effect::Ask(Request::SetCopy { copy, .. }) = app.effect_of(Action::ToggleAllTags)
        else {
            panic!("there is always something to do while tags exist");
        };
        assert!(copy, "none kept, so the press restores");

        // A file with one tags row uses the same array-shaped SetCopy request.
        let single_tag: State = serde_json::from_value(serde_json::json!({
            "files": [{"id": "f0", "fileName": "/tmp/a.mkv"}],
            "tracks": [
                {"id": "t0", "type": "audio", "file": "f0", "trackId": 0, "copy": true},
                {"id": "g0", "type": "global-tags", "file": "f0", "copy": true}
            ]
        }))
        .expect("single tag state");
        let single_app = App::new(single_tag);
        assert_eq!(
            single_app.effect_of(Action::ToggleAllTags),
            Effect::Ask(Request::SetCopy {
                tracks: vec!["g0".to_owned()],
                copy: false,
            })
        );

        // A file with no tags has nothing to toggle, and the hint bar dims.
        let bare = app_with(1, &["video"]);
        assert_eq!(bare.effect_of(Action::ToggleAllTags), Effect::Nothing);
    }

    #[test]
    fn a_click_puts_the_cursor_where_it_landed() {
        let mut app = app_with(2, &["video", "audio", "subtitles"]);

        app.act(Action::Point(Pane::Tracks, Some(2)));
        assert_eq!((app.focus(), app.tracks.cursor()), (Focus::Tracks, 2));

        app.act(Action::Point(Pane::Files, Some(1)));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Files, 1));
        assert_eq!(
            app.tracks.cursor(),
            2,
            "the other pane keeps its own cursor"
        );

        // A pane named without a row -- its border, its header, the blank under a short list -- says "work here" and leaves the cursor alone.
        app.act(Action::Point(Pane::Tracks, None));
        assert_eq!((app.focus(), app.tracks.cursor()), (Focus::Tracks, 2));

        // And a row the list does not have is the same thing, rather than a click that drags the cursor to the end.
        app.act(Action::Point(Pane::Tracks, Some(99)));
        assert_eq!(app.tracks.cursor(), 2);

        // Clicking where the cursor already is changes nothing, so the hint bar and the click agree about it.
        assert_eq!(
            app.effect_of(Action::Point(Pane::Tracks, Some(2))),
            Effect::Nothing
        );
    }

    #[test]
    fn attachments_rule_is_inserted_only_between_streams_and_attachments() {
        // Both streams and attachments present -> divider inserted between them.
        let with_both = app_with(1, &["video", "attachment"]);
        let rows = with_both.rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], Row::Stream(_)));
        assert_eq!(rows[1], Row::AttachmentsRule);
        assert!(matches!(rows[2], Row::Stream(_)));

        // Chapters count as stream-level rows above the divider.
        let with_chapters = app_with(1, &["chapters", "attachment"]);
        let rows = with_chapters.rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], Row::Stream(_)));
        assert_eq!(rows[1], Row::AttachmentsRule);
        assert!(matches!(rows[2], Row::Stream(_)));

        // Only streams/chapters -> no attachments rule.
        let only_streams = app_with(1, &["video", "audio", "chapters"]);
        assert!(!only_streams.rows().contains(&Row::AttachmentsRule));

        // Only attachments -> no attachments rule.
        let only_attachments = app_with(1, &["attachment"]);
        assert!(!only_attachments.rows().contains(&Row::AttachmentsRule));

        // Neither -> no attachments rule.
        let empty = app_with(0, &[]);
        assert!(!empty.rows().contains(&Row::AttachmentsRule));
    }

    #[test]
    fn attachments_rule_is_skipped_by_navigation_and_ignores_clicks() {
        let mut app = app_with(1, &["video", "attachment", "tags"]);
        // Rows: 0: video, 1: AttachmentsRule, 2: attachment, 3: TagsCaptions, 4: Tags
        assert_eq!(app.rows()[1], Row::AttachmentsRule);
        assert_eq!(app.tracks.cursor(), 0);

        // Moving Down skips the hairline rule directly to the attachment.
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 2);
        assert_eq!(app.current_track().map(|t| t.kind.as_str()), Some("attachment"));

        // Moving Up skips back to the video stream.
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.current_track().map(|t| t.kind.as_str()), Some("video"));

        // Clicks on the AttachmentsRule are ignored.
        assert_eq!(app.effect_of(Action::Point(Pane::Tracks, Some(1))), Effect::Nothing);
        assert_eq!(app.act(Action::Point(Pane::Tracks, Some(1))), None);
        assert_eq!(app.tracks.cursor(), 0);

        // PointCell and ActivateCell on the AttachmentsRule return None.
        assert_eq!(app.effect_of(Action::PointCell(1, crate::layout::Column::Name)), Effect::Nothing);
        assert_eq!(app.act(Action::PointCell(1, crate::layout::Column::Name)), None);
        assert_eq!(app.act(Action::ActivateCell(1, crate::layout::Column::Name)), None);
        assert_eq!(app.tracks.cursor(), 0);

        // settle_focus never leaves cursor on AttachmentsRule.
        app.tracks.place(1, app.rows().len());
        assert_eq!(app.tracks.cursor(), 1);
        app.settle_focus();
        assert_ne!(app.tracks.cursor(), 1);
        assert!(app.rows()[app.tracks.cursor()].is_selectable());
    }

    #[test]
    fn the_wheel_scrolls_a_pane_without_leaving_it() {
        // Three rows a notch, and no crossing at the edge: a wheel that jumped panes would scroll one list and continue into another.
        let mut app = app_with(2, &["video", "audio", "subtitles", "chapters", "tags"]);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(app.tracks.cursor(), 3);

        app.act(Action::Wheel(Pane::Tracks, Direction::Down));
        assert_eq!(
            app.tracks.cursor(),
            app.rows().len() - 1,
            "and it stops at the last row rather than overshooting"
        );

        app.act(Action::Wheel(Pane::Tracks, Direction::Up));
        app.act(Action::Wheel(Pane::Tracks, Direction::Up));
        assert_eq!(
            (app.focus(), app.tracks.cursor()),
            (Focus::Tracks, 0),
            "the top is where it stops"
        );
        assert_eq!(
            app.effect_of(Action::Wheel(Pane::Tracks, Direction::Up)),
            Effect::Nothing
        );

        // Over another pane it moves that pane's cursor and leaves the focus alone: turning the wheel is a statement about what you are looking at, not about where you are working.
        app.act(Action::Wheel(Pane::Files, Direction::Down));
        assert_eq!((app.focus(), app.files.cursor()), (Focus::Tracks, 1));
    }

    #[test]
    fn the_wheel_over_the_properties_pane_scrolls_its_text() {
        let mut app = app_with(1, &["video"]);
        app.set_viewport(4, 4, 3, 20);

        app.act(Action::Wheel(Pane::Properties, Direction::Down));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Tracks, 3),
            "three lines, and the focus stays put"
        );

        app.act(Action::Wheel(Pane::Properties, Direction::Up));
        assert_eq!(app.properties.scroll(), 0);

        // Clicking into it keeps what was scrolled: the pane is describing the same track, and throwing the position away would undo the reader.
        app.act(Action::Wheel(Pane::Properties, Direction::Down));
        app.act(Action::Point(Pane::Properties, None));
        assert_eq!(
            (app.focus(), app.properties.scroll()),
            (Focus::Properties, 3)
        );
    }

    #[test]
    fn the_outer_edges_are_dead_ends_rather_than_wrapping() {
        // The output is below the lower panes; it is the bottom edge and does not wrap back to the first file.
        let mut app = app_with(1, &["video", "audio"]);
        app.tracks.place(1, app.rows().len());

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1, "the bottom should stay put");
        assert_eq!(app.focus(), Focus::Destination);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "the bottom should stay put"
        );

        app.focus = Focus::Files;
        app.files.place(0, app.state.files.len());
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.focus(), Focus::Files, "the top should stay put");
    }

    #[test]
    fn reordering_is_offered_only_for_tracks_that_have_a_position() {
        // Chapters have no place in the track order.
        let mut app = app_with(0, &["video", "audio", "chapters"]);

        app.tracks.place(0, app.rows().len());
        assert!(!app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            app.is_available(Action::Reorder(Direction::Down)),
            "the audio track is below the video in the track order"
        );

        app.tracks.place(1, app.rows().len());
        assert!(app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "chapters below the last stream are not room to reorder into"
        );

        app.tracks.place(2, app.rows().len());
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "a chapters track cannot"
        );
        assert!(!app.is_available(Action::Reorder(Direction::Down)));
    }

    #[test]
    fn a_tags_section_is_a_hard_edge_of_the_track_order() {
        let mut app = app_with(0, &["video", "audio", "tags"]);
        let audio = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|at| app.state.track(at))
                    .is_some_and(|track| track.id == "t1")
            })
            .expect("the audio row");
        app.tracks.place(audio, app.rows().len());

        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "offered a move from the last stream into tags"
        );
        assert_eq!(app.act(Action::Reorder(Direction::Down)), None);
    }

    #[test]
    fn toggling_copy_asks_the_core_rather_than_deciding() {
        // Whether a track can be copied depends on its parent, which is a rule the core owns -- so this produces a request, not a mutation.
        let mut app = app_with(0, &["audio"]);

        let request = app.act(Action::ToggleCopy).expect("should ask the core");
        assert_eq!(
            request,
            Request::SetCopy {
                tracks: vec!["t0".to_owned()],
                copy: false
            }
        );
        assert!(
            app.state.tracks[0].copy,
            "the local copy must not change until the core answers"
        );
    }

    #[test]
    fn adopting_state_keeps_the_cursor_on_the_same_track_after_a_reorder() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.tracks.place(2, app.rows().len()); // on t2

        // The core reports the same tracks in a different order.
        let reordered = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[
                 {"id":"t2","type":"subtitles","copy":true,"enabled":true},
                 {"id":"t0","type":"video","copy":true,"enabled":true},
                 {"id":"t1","type":"audio","copy":true,"enabled":true}]}"#,
        )
        .unwrap();

        app.adopt(reordered);
        assert_eq!(
            app.tracks.cursor(),
            0,
            "the cursor should follow t2 to its new row"
        );
        assert_eq!(app.current_track().unwrap().id, "t2");
    }

    #[test]
    fn adopting_a_shorter_state_pulls_the_cursor_back_into_range() {
        let mut app = app_with(0, &["video", "audio", "subtitles"]);
        app.tracks.place(2, app.rows().len());

        let fewer = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[{"id":"t9","type":"video"}]}"#,
        )
        .unwrap();
        app.adopt(fewer);

        assert_eq!(
            app.tracks.cursor(),
            0,
            "a stale index would point past the end"
        );
    }

    #[test]
    fn a_reorder_hint_stays_live_at_the_top_of_the_list() {
        // The reported bug: the first video track is perfectly reorderable -- downwards -- but the hint greyed out because availability was read from the up direction alone.
        let mut app = app_with(0, &["video", "audio", "subtitles"]);

        app.tracks.place(0, app.rows().len());
        assert!(
            !app.is_available(Action::Reorder(Direction::Up)),
            "nothing above the first row"
        );
        assert!(
            app.is_available(Action::Reorder(Direction::Down)),
            "but it can still go down"
        );

        app.tracks.place(2, app.rows().len());
        assert!(app.is_available(Action::Reorder(Direction::Up)));
        assert!(
            !app.is_available(Action::Reorder(Direction::Down)),
            "nothing below the last row"
        );

        // Only a single reorderable track has neither direction available.
        let alone = app_with(0, &["video"]);
        assert!(!alone.is_available(Action::Reorder(Direction::Up)));
        assert!(!alone.is_available(Action::Reorder(Direction::Down)));
    }

    // ---- properties ------------------------------------------------------  Navigation is a state machine over a list of rows, so the interesting claims are about *every* sequence of keys rather than the handful anyone thinks to write down.

    /// Where the cursor visibly is: the focused pane and that pane's index. The
    /// other pane's index is deliberately excluded -- crossing panes overwrites
    /// it, and it is not what the user is looking at.
    fn position(app: &App) -> (Focus, usize) {
        match app.focus {
            Focus::Tracks => (Focus::Tracks, app.tracks.cursor()),
            Focus::Files => (Focus::Files, app.files.cursor()),
            Focus::Properties if app.property_lines.iter().any(Option::is_some) => {
                (Focus::Properties, app.properties.cursor())
            }
            Focus::Properties => (Focus::Properties, app.properties.scroll()),
            Focus::Destination => (Focus::Destination, 0),
        }
    }

    /// Everything an action could observably change, minus the status message.
    fn observable(app: &App) -> (Focus, usize, usize, bool, bool) {
        // The prompt counts: enter on a name opens one, and a key whose only effect was invisible here is how the exemption below came to exist.
        (
            app.focus(),
            app.tracks.cursor(),
            app.files.cursor(),
            app.running,
            app.mode().owns_the_keyboard(),
        )
    }

    fn any_kind() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            Just("video"),
            Just("audio"),
            Just("subtitles"),
            // The types with no place in the track order, which is what makes reordering conditional.
            Just("chapters"),
            Just("tags"),
            Just("attachment"),
        ]
    }

    fn any_direction() -> impl Strategy<Value = Direction> {
        prop_oneof![Just(Direction::Up), Just(Direction::Down)]
    }

    /// Quit is left out on purpose: it ends the session, and a sequence after it
    /// says nothing interesting. It has its own example above.
    fn any_action() -> impl Strategy<Value = Action> {
        prop_oneof![
            4 => any_direction().prop_map(Action::MoveCursor),
            2 => any_direction().prop_map(Action::Reorder),
            2 => any_direction().prop_map(Action::CyclePane),
            2 => prop_oneof![
                Just(Action::Focus(Pane::Files)),
                Just(Action::Focus(Pane::Tracks)),
                Just(Action::Focus(Pane::Properties)),
                Just(Action::FocusDestination),
            ],
            2 => prop_oneof![Just(Action::CrossPane(Side::Left)), Just(Action::CrossPane(Side::Right))],
            1 => Just(Action::ToggleCopy),
            1 => Just(Action::Edit),
            // The pointer's two.
            2 => (any_pane(), proptest::option::of(0usize..8)).prop_map(|(pane, row)| Action::Point(pane, row)),
            2 => (any_pane(), any_direction()).prop_map(|(pane, direction)| Action::Wheel(pane, direction)),
        ]
    }

    fn any_pane() -> impl Strategy<Value = Pane> {
        prop_oneof![
            Just(Pane::Files),
            Just(Pane::Tracks),
            Just(Pane::Properties)
        ]
    }

    fn any_app() -> impl Strategy<Value = App> {
        (0usize..4, proptest::collection::vec(any_kind(), 0..5))
            .prop_map(|(files, kinds)| app_with(files, &kinds))
    }

    proptest! {
        /// Prompt editing is a small state machine fed arbitrary Unicode. Every
        /// operation must leave its caret on a grapheme boundary and within the
        /// value, even when an inserted scalar joins a neighbouring grapheme.
        #[test]
        fn prompt_command_sequences_keep_the_caret_valid(
            actions in proptest::collection::vec((0u8..7, any::<char>()), 0..80),
        ) {
            let mut prompt = Prompt::default();

            for (action, character) in actions {
                match action {
                    0 => prompt.insert(character),
                    1 => prompt.backspace(),
                    2 => prompt.step(false),
                    3 => prompt.step(true),
                    4 => prompt.jump(false),
                    5 => prompt.jump(true),
                    _ => prompt.clear(),
                }

                let graphemes = prompt.value().graphemes(true).count();
                prop_assert!(prompt.caret() <= graphemes, "caret {} past {graphemes} graphemes in {:?}", prompt.caret(), prompt.value());
                let boundary = prompt.value().grapheme_indices(true).nth(prompt.caret()).map_or(prompt.value().len(), |(at, _)| at);
                prop_assert_eq!(prompt.byte_at(prompt.caret()), boundary);
            }
        }

        /// However the list is arranged, it holds every track once. Arranging is
        /// a permutation with at most one row added, and anything else means a
        /// track you cannot reach or one that answers twice.
        #[test]
        fn arranging_the_rows_keeps_every_track(app in any_app()) {
            let rows = app.rows();

            let mut seen: Vec<usize> = rows.iter().filter_map(|row| row.track()).map(|at| at.0).collect();
            let listed = seen.len();
            seen.sort_unstable();
            seen.dedup();

            prop_assert_eq!(seen.len(), listed, "a track is listed twice");
            prop_assert_eq!(seen.len(), app.state.tracks.len(), "a track is not listed at all");
        }

        /// The details pane is a projection of the current track, never a
        /// freestanding empty destination. This spans direct jumps, Tab,
        /// pointer focus and the less obvious case where a wheel changes the
        /// table cursor without normally changing focus.
        #[test]
        fn focused_details_always_describe_a_track(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..30),
        ) {
            app.set_viewport(6, 4, 4, 12);

            for action in actions {
                app.act(action);
                app.set_viewport(6, 4, 4, 12);

                prop_assert!(app.focus != Focus::Properties || app.current_track().is_some(),
                             "Properties focused on {:?} at row {}", app.rows().get(app.tracks.cursor()), app.tracks.cursor());
            }
        }

        /// The hint bar dims on `is_available`, so a dimmed key that does
        /// something -- or a lit key that does nothing -- is the bar lying.
        #[test]
        fn a_key_does_something_exactly_when_the_hint_says_it_will(mut app in any_app(), actions in proptest::collection::vec(any_action(), 0..30)) {
            for action in actions {
                let available = app.is_available(action);
                let before = observable(&app);
                let message_before = app.notice().cloned();
                let request = app.act(action);

                if available {
                    let changed = observable(&app) != before || request.is_some() || app.notice() != message_before.as_ref();
                    prop_assert!(changed, "{action:?}: the hint was lit and the key did nothing");
                } else if !available {
                    prop_assert_eq!(observable(&app), before, "{:?}: the hint was dimmed and the key acted", action);
                    prop_assert!(request.is_none(), "{action:?}: a dimmed key asked the core");
                }
            }
        }

        /// Asking what a key would do must not do it. `is_available` is called
        /// once per hint on every frame.
        #[test]
        fn asking_what_a_key_would_do_changes_nothing(app in any_app(), action in any_action()) {
            let before = observable(&app);
            let _ = app.effect_of(action);
            let _ = app.is_available(action);
            prop_assert_eq!(observable(&app), before);
        }

        /// A move that worked is undone by the opposite move. This is what makes
        /// the arrows feel like a position rather than a sequence of jumps, and
        /// it has to survive crossing a pane boundary -- the case where up and
        /// down are implemented by different branches.
        #[test]
        fn a_move_is_undone_by_the_opposite_move(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..20),
            direction in any_direction(),
            pane_lines in 0usize..20,
        ) {
            // A real extent, or the properties pane could never scroll and this would pass without ever entering it.
            app.set_viewport(4, 4, 4, pane_lines);

            for action in actions {
                app.act(action);
                app.set_viewport(4, 4, 4, pane_lines);
            }

            let before = position(&app);
            if app.is_available(Action::MoveCursor(direction)) {
                app.act(Action::MoveCursor(direction));
                app.act(Action::MoveCursor(match direction {
                    Direction::Up => Direction::Down,
                    Direction::Down => Direction::Up,
                }));
                prop_assert_eq!(position(&app), before, "moving {:?} and back did not return", direction);
            }
        }

        /// The cursor stays in range and on screen after every keypress, at every window size.
        #[test]
        fn the_cursor_is_never_scrolled_off_screen(
            mut app in any_app(),
            actions in proptest::collection::vec(any_action(), 0..30),
            rows in 1usize..6,
            pane_lines in 0usize..20,
        ) {
            for action in actions {
                app.act(action);
                let track_rows = app.rows().len();
                prop_assert!(
                    app.tracks.cursor() < track_rows || track_rows == 0,
                    "track cursor {} against {} rows", app.tracks.cursor(), track_rows
                );
                prop_assert!(
                    app.files.cursor() < app.state.files.len() || app.state.files.is_empty(),
                    "file cursor {} against {} files", app.files.cursor(), app.state.files.len()
                );

                app.set_viewport(rows, rows, rows, pane_lines);
                let track_rows = app.rows().len();
                prop_assert!(
                    app.tracks.cursor() < track_rows || track_rows == 0,
                    "track cursor {} against {} rows after viewport", app.tracks.cursor(), track_rows
                );

                // The properties pane is wrapped text rather than rows, but the same rule holds: never scrolled past what there is to show.
                prop_assert!(
                    app.properties.scroll() <= pane_lines.saturating_sub(rows),
                    "properties scrolled to {} with {pane_lines} lines in {rows} rows",
                    app.properties.scroll()
                );

                if !app.rows().is_empty() {
                    let visible = app.tracks.offset()..app.tracks.offset() + rows;
                    prop_assert!(visible.contains(&app.tracks.cursor()),
                                 "track cursor {} outside {:?}", app.tracks.cursor(), visible);
                }

                if !app.state.files.is_empty() {
                    let visible = app.files.offset()..app.files.offset() + rows;
                    prop_assert!(visible.contains(&app.files.cursor()),
                                 "file cursor {} outside {:?}", app.files.cursor(), visible);
                }

                // And never scrolled past what there is to show: blank rows below a list that continues above reads as the list ending.
                prop_assert!(app.tracks.offset() == 0 || app.tracks.offset() + rows <= track_rows,
                             "{} blank rows at the bottom of the tracks", app.tracks.offset() + rows - track_rows);
                prop_assert!(app.files.offset() == 0 || app.files.offset() + rows <= app.state.files.len(),
                             "blank rows at the bottom of the files");
            }
        }

        /// From the top, pressing down reaches every row exactly once and then
        /// stops. One property covering three rules at once: nothing wraps,
        /// nothing is skipped, and no row is unreachable -- including the ones
        /// in the pane you did not start in.
        #[test]
        fn pressing_down_from_the_top_visits_every_row_once(mut app in any_app()) {
            let rows = app.state.files.len()
                + app.rows().iter().filter(|r| r.is_selectable()).count()
                + usize::from(!app.state.files.is_empty());
            prop_assume!(rows > 0);

            let mut guard = 0;
            while app.is_available(Action::MoveCursor(Direction::Up)) {
                app.act(Action::MoveCursor(Direction::Up));
                guard += 1;
                prop_assert!(guard <= rows, "going up did not terminate");
            }

            let mut visited = vec![position(&app)];
            while app.is_available(Action::MoveCursor(Direction::Down)) {
                app.act(Action::MoveCursor(Direction::Down));
                visited.push(position(&app));
                prop_assert!(visited.len() <= rows, "going down did not terminate: {visited:?}");
            }

            let repeated = visited.iter().enumerate().any(|(index, row)| visited[..index].contains(row));
            prop_assert!(!repeated, "a row was visited twice: {visited:?}");
            prop_assert_eq!(visited.len(), rows, "not every row was reachable: {:?}", visited);
        }
    }

    #[test]
    fn the_details_pane_is_reached_sideways_and_left_the_same_way() {
        let mut app = app_with(1, &["video", "audio"]);
        assert_eq!(app.focus(), Focus::Tracks);

        app.act(Action::CrossPane(Side::Right));
        assert_eq!(app.focus(), Focus::Properties);

        app.act(Action::CrossPane(Side::Left));
        assert_eq!(
            app.focus(),
            Focus::Tracks,
            "and back to the table, not to the files"
        );

        // Not from the file list: the pane describes a track, and stepping into it from there would describe something you were not looking at.
        app.focus = Focus::Files;
        assert!(!app.is_available(Action::CrossPane(Side::Right)));
    }

    #[test]
    fn there_is_nothing_to_detail_without_a_track() {
        let mut app = app_with(2, &[]);

        for action in [
            Action::CrossPane(Side::Right),
            Action::Focus(Pane::Properties),
        ] {
            assert!(
                !app.is_available(action),
                "{action:?} should be unavailable with no tracks"
            );
        }

        // And Tab skips it rather than landing somewhere empty.
        app.act(Action::CyclePane(Direction::Down));
        assert_eq!(
            app.focus(),
            Focus::Destination,
            "details are skipped, but output remains a focus stop"
        );
    }

    #[test]
    fn tab_walks_all_focus_stops_in_screen_order() {
        let mut app = app_with(1, &["video"]);
        app.focus = Focus::Files;

        for expected in [
            Focus::Tracks,
            Focus::Properties,
            Focus::Destination,
            Focus::Files,
        ] {
            app.act(Action::CyclePane(Direction::Down));
            assert_eq!(app.focus(), expected);
        }
    }

    #[test]
    fn arrows_scroll_read_only_details_without_moving_between_tracks() {
        let mut app = app_with(0, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(10, 0, 4, 9); // nine lines of text in four rows

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.properties.scroll(), 1);
        assert_eq!(
            app.tracks.cursor(),
            0,
            "the track under the cursor must not change"
        );

        for _ in 0..10 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(
            app.properties.scroll(),
            5,
            "stops with the last line at the bottom"
        );
        assert!(!app.is_available(Action::MoveCursor(Direction::Down)));
    }

    #[test]
    fn moving_to_another_track_starts_its_details_from_the_top() {
        // A scroll position measured against one track's text means nothing against another's.
        let mut app = app_with(0, &["video", "audio"]);
        app.act(Action::CrossPane(Side::Right));
        app.set_viewport(10, 0, 2, 20);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.properties.scroll(), 1);

        app.act(Action::CrossPane(Side::Left));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1);
        assert_eq!(
            app.properties.scroll(),
            0,
            "the new track's details start at the top"
        );
    }

    #[test]
    fn quitting_stops_the_loop() {
        let mut app = app_with(0, &["video"]);
        assert!(app.running);
        app.act(Action::Quit);
        assert!(!app.running);
    }

    #[test]
    fn encoded_preserves_cursor_while_editing_inline() {
        let mut app = app_with(1, &["audio", "audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.set_viewport(6, 4, 4, 0);

        // Start inline Name editing on track 0.
        app.act(Action::ActivateCell(0, crate::layout::Column::Name));
        assert!(app.mode.entering().is_some(), "expected inline Name edit");

        // Background encode completion must not hijack the cursor away from track 0.
        app.encoded("t1".to_owned(), "t0".to_owned());
        assert_eq!(app.tracks.cursor(), 0);
        assert!(app.mode.entering().is_some());
    }

    #[test]
    fn scroll_to_snaps_off_attachments_rule_and_resets_properties() {
        let json = r#"{
            "global": {},
            "files": [{"id": "f0", "fileName": "/f0.mkv"}],
            "tracks": [
                {"id": "t0", "type": "video", "copy": true, "enabled": true, "file": "f0"},
                {"id": "t1", "type": "audio", "copy": true, "enabled": true, "file": "f0"},
                {"id": "a0", "type": "attachment", "codec": "image/jpeg", "name": "cover.jpg", "copy": true, "bytes": 100}
            ]
        }"#;
        let mut app = App::new(serde_json::from_str(json).expect("fixture"));
        app.set_viewport(1, 3, 2, 20);
        app.act(Action::CrossPane(Side::Right));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.properties.scroll(), 1);

        // Row 2 is Row::AttachmentsRule; scrolling to offset 2 must snap off the divider
        // onto a selectable row and reset the details scroll.
        assert!(
            matches!(app.rows().get(2), Some(Row::AttachmentsRule)),
            "precondition: row 2 must be Row::AttachmentsRule, got {:?}",
            app.rows()
        );
        app.act(Action::ScrollTo(Pane::Tracks, 2));
        assert!(
            !matches!(app.rows().get(app.tracks.cursor()), Some(Row::AttachmentsRule)),
            "ScrollTo must not leave cursor on Row::AttachmentsRule"
        );
        assert_eq!(app.properties.scroll(), 0);
    }

    #[test]
    fn adopt_clears_row_anchored_mode_when_track_disappears() {
        let mut app = app_with(1, &["audio", "audio"]);
        app.set_editable_columns(vec![crate::layout::Column::Name]);
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.tracks.cursor(), 1);
        app.act(Action::ActivateCell(1, crate::layout::Column::Name));
        assert!(app.mode.entering().is_some());

        // Adopt a state where `t1` no longer exists.
        let smaller = app_with(1, &["audio"]).state;
        app.adopt(smaller);
        assert!(
            app.mode.entering().is_none(),
            "stale inline edit must close when its track disappears"
        );
    }

    #[test]
    fn settle_before_commits_language_choice_before_same_row_activate_and_cancels_before_undo() {
        let mut app = app_with(1, &["audio"]);
        app.set_editable_columns(vec![
            crate::layout::Column::Language,
            crate::layout::Column::Name,
        ]);
        let matches = vec![crate::model::Language {
            tag: "fra".to_owned(),
            name: "French".to_owned(),
            common: true,
        }];

        assert!(app.type_into_cell("fr".to_owned(), matches.clone()));
        let committed = app.settle_before(Action::ActivateCell(0, crate::layout::Column::Name));
        assert!(
            matches!(&committed, Some(Request::SetTrack { property, value, .. }) if property == "language" && *value == serde_json::json!("fra")),
            "expected same-row ActivateCell to commit pending language choice, got {committed:?}"
        );
        assert!(app.typing().is_none());

        // Undo cancels Choosing cleanly instead of committing onto a changing state.
        assert!(app.type_into_cell("fr".to_owned(), matches));
        assert_eq!(app.settle_before(Action::Undo), None);
        assert!(app.typing().is_none());
    }

    #[test]
    fn intent_of_rejects_alt_super_and_modified_navigation_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::ALT), true),
            Intent::Unrelated
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::SUPER), true),
            Intent::Unrelated
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL), true),
            Intent::Unrelated
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), true),
            Intent::Unrelated
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Esc, KeyModifiers::CONTROL), true),
            Intent::Unrelated
        );
        assert_eq!(
            Intent::of(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), true),
            Intent::Store
        );
    }

    #[test]
    fn track_step_and_drag_rank_respect_appended_hierarchy_and_chapters() {
        let json = r#"{
            "global": {},
            "files": [
                {"id": "f0", "fileName": "/a.mkv"},
                {"id": "f1", "fileName": "/b.mkv", "appended": true}
            ],
            "tracks": [
                {"id": "v0", "type": "video", "copy": true, "enabled": true, "file": "f0"},
                {"id": "a0", "type": "audio", "copy": true, "enabled": true, "file": "f0"},
                {"id": "a0_app", "type": "audio", "copy": true, "enabled": true, "file": "f1", "appended": true},
                {"id": "c0", "type": "chapters", "copy": true, "file": "f0"},
                {"id": "s0", "type": "subtitles", "copy": true, "enabled": true, "file": "f0"}
            ]
        }"#;
        let mut app = App::new(serde_json::from_str(json).expect("fixture"));
        // On appended `a0_app` (row 2): there is no other audio parent above or below,
        // so both Up and Down reorder must be unavailable (no false-positive `< >`).
        app.tracks.place(2, app.rows().len());
        assert!(!app.is_available(Action::Reorder(Direction::Up)));
        assert!(!app.is_available(Action::Reorder(Direction::Down)));

        // On top-level `v0` (row 0): dragging across appended `a0_app` and chapters `c0`
        // to `s0` (row 4) maps to top-level rank 2 (v0=0, a0=1, s0=2), not visual row 4.
        app.tracks.place(0, app.rows().len());
        assert_eq!(app.track_drag_position(0), Some(0));
        assert_eq!(app.track_drag_position(4), Some(2));
    }

    #[test]
    fn text_field_insert_advances_past_merged_grapheme_cluster() {
        let mut field = TextField::with_value("\u{0301}");
        field.home();
        field.insert('e');
        assert_eq!(field.as_str(), "e\u{0301}");
        assert_eq!(
            field.caret(),
            1,
            "caret should move past the merged grapheme cluster"
        );
        field.insert('x');
        assert_eq!(field.as_str(), "e\u{0301}x");
    }

    #[test]
    fn action_view_requires_tracks_focus_and_confirming_covers_panes() {
        let json = r#"{
            "global": {"destination": "/tmp/out.mkv"},
            "files": [{"id": "f0", "fileName": "/a.mkv"}],
            "tracks": [{"id": "att0", "type": "attachment", "copy": true, "file": "f0"}]
        }"#;
        let mut app = App::new(serde_json::from_str(json).expect("fixture"));
        app.learn_desktop(true);
        assert_eq!(app.focus(), Focus::Tracks);
        assert!(app.is_available(Action::View));

        app.focus = Focus::Files;
        assert!(
            !app.is_available(Action::View),
            "Action::View must be gated to Focus::Tracks"
        );

        app.mode = Mode::Confirming(Confirm {
            question: "Overwrite?".to_owned(),
            then: Request::Mux {
                overwrite: true,
                allow_incomplete: false,
            },
            chosen: None,
            on_cancel: None,
        });
        assert!(
            app.mode().covers_the_panes(),
            "Mode::Confirming must cover the background panes"
        );
    }

    #[test]
    fn hidden_panes_cannot_receive_or_keep_focus_and_opening_accepts_space_without_match() {
        let json = r#"{
            "global": {"destination": "/tmp/out.mkv"},
            "files": [{"id": "f0", "fileName": "/a.mkv"}],
            "tracks": [{"id": "t0", "type": "audio", "copy": true, "file": "f0"}]
        }"#;
        let mut app = App::new(serde_json::from_str(json).expect("fixture"));
        app.set_pane_visibility(false, false);

        assert!(!app.is_available(Action::Focus(Pane::Files)));
        assert!(!app.is_available(Action::Focus(Pane::Properties)));
        assert_eq!(app.focus(), Focus::Tracks);
        // Pressing Up at row 0 must not jump focus into hidden Files pane.
        assert!(!app.is_available(Action::MoveCursor(Direction::Up)));

        // If Files was focused and then disappears on resize, focus returns to Tracks.
        app.set_pane_visibility(true, true);
        app.act(Action::Focus(Pane::Files));
        assert_eq!(app.focus(), Focus::Files);
        app.set_pane_visibility(false, true);
        assert_eq!(app.focus(), Focus::Tracks);

        // Opening allows typing spaces when no completion row is chosen.
        app.act(Action::Open);
        for ch in "/nonexistent_dir_xyz/My Movie".chars() {
            app.key_in_opening(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        let field = app.opening().expect("opening");
        assert!(
            field.query().ends_with("My Movie"),
            "space was swallowed while typing unmatched path: {:?}",
            field.query()
        );
    }

    #[test]
    fn standalone_chapters_row_uses_remove_for_clear_skips_copy_and_routes_edit_by_id() {
        let json = r#"{
            "files": [{"id": "f0", "fileName": "/a.mkv"}],
            "tracks": [
                {"id": "t0", "type": "audio", "copy": true, "file": "f0"},
                {
                    "id": "chapters",
                    "type": "chapters",
                    "copy": true,
                    "entries": 8,
                    "path": "/tmp/ex2.xml",
                    "name": "ex2.xml",
                    "properties": {}
                }
            ]
        }"#;
        let mut app = App::new(serde_json::from_str(json).expect("fixture"));
        app.learn_schema(a_schema());
        app.set_editable_columns(vec![crate::layout::Column::Copy, crate::layout::Column::Name]);

        assert_eq!(
            app.rows_for_column("copy")
                .into_iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["t0"]
        );

        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(app.current_track().map(|t| t.id.as_str()), Some("chapters"));
        assert!(!app.is_available(Action::ToggleCopy));
        assert_eq!(app.reads_as(Action::ClearCell), ("remove", true));
        assert_eq!(
            app.act(Action::ClearCell),
            Some(Request::ReplaceMetadata {
                track: "chapters".to_owned(),
                path: String::new(),
            })
        );
        assert_eq!(
            app.act(Action::EditRow),
            Some(Request::Externalize(Target::Chapters("chapters".to_owned())))
        );
    }

    #[test]
    fn track_movement_autoscrolls_unfocused_files_pane_to_source_file_only_when_offscreen() {
        let files: Vec<serde_json::Value> = (0..6)
            .map(|i| serde_json::json!({"id": format!("f{i}"), "fileName": format!("/dir/file_{i}.mkv")}))
            .collect();
        let tracks: Vec<serde_json::Value> = (0..6)
            .map(|i| serde_json::json!({"id": format!("t{i}"), "type": "video", "copy": true, "file": format!("f{i}")}))
            .collect();
        let state = serde_json::from_value(serde_json::json!({
            "global": {"destination": "/tmp/out.mkv"},
            "files": files,
            "tracks": tracks,
        }))
        .expect("fixture");

        let mut app = App::new(state);
        app.set_pane_visibility(true, true);
        app.set_viewport(10, 3, 10, 0);
        assert_eq!(app.focus(), Focus::Tracks);
        assert_eq!(app.files.offset(), 0);

        // Moving to track 4 (owned by file #4, offscreen below 0..3) scrolls Files just enough to show 2..5.
        for _ in 0..4 {
            app.act(Action::MoveCursor(Direction::Down));
        }
        assert_eq!(app.tracks.cursor(), 4);
        assert_eq!(app.files.offset(), 2);

        // Moving to track 3 (owned by file #3, already visible in 2..5) does not move Files.
        app.act(Action::MoveCursor(Direction::Up));
        assert_eq!(app.tracks.cursor(), 3);
        assert_eq!(app.files.offset(), 2);

        // Moving back up to track 0 (owned by file #0, offscreen above 2..5) scrolls Files to 0.
        for _ in 0..3 {
            app.act(Action::MoveCursor(Direction::Up));
        }
        assert_eq!(app.tracks.cursor(), 0);
        assert_eq!(app.files.offset(), 0);

        // Manually scrolling Files while Tracks stays on track 0 does not snap back on re-layout.
        app.act(Action::ScrollTo(Pane::Files, 3));
        assert_eq!(app.files.offset(), 3);
        app.set_viewport(10, 3, 10, 0);
        assert_eq!(app.files.offset(), 3);
    }

    #[test]
    fn leaving_files_or_returning_from_properties_restores_source_file_in_files_pane() {
        let make_app = || {
            let files: Vec<serde_json::Value> = (0..6)
                .map(|i| {
                    serde_json::json!({"id": format!("f{i}"), "fileName": format!("/dir/file_{i}.mkv")})
                })
                .collect();
            let tracks: Vec<serde_json::Value> = (0..6)
                .map(|i| {
                    serde_json::json!({"id": format!("t{i}"), "type": "video", "copy": true, "file": format!("f{i}")})
                })
                .collect();
            let state = serde_json::from_value(serde_json::json!({
                "global": {"destination": "/tmp/out.mkv"},
                "files": files,
                "tracks": tracks,
            }))
            .expect("fixture");

            let mut app = App::new(state);
            app.set_pane_visibility(true, true);
            app.set_viewport(10, 3, 10, 1);
            app.set_property_lines(vec![Some("name".to_owned())]);
            app.set_editable_columns(vec![crate::layout::Column::Copy]);
            app
        };

        // 1. Properties -> Up into Files -> Down back to Properties -> Left to Tracks.
        let mut app = make_app();
        app.act(Action::Focus(Pane::Properties));
        app.act(Action::MoveCursor(Direction::Up));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!((app.focus(), app.files.offset()), (Focus::Files, 3));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!((app.focus(), app.files.offset()), (Focus::Properties, 0));
        app.act(Action::CrossPane(Side::Left));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!((app.focus(), app.files.offset()), (Focus::Tracks, 0));

        // 2. Same-track bounce: Up into Files, frame renders, Down back to Track 0.
        let mut app = make_app();
        app.act(Action::MoveCursor(Direction::Up));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!((app.focus(), app.files.offset()), (Focus::Files, 3));
        app.act(Action::MoveCursor(Direction::Down));
        assert_eq!(
            (app.focus(), app.tracks.cursor(), app.files.offset()),
            (Focus::Tracks, 0, 0)
        );
        app.set_viewport(10, 3, 10, 1);
        assert_eq!(app.files.offset(), 0);

        // 3. Same-frame bounce: Up then Down on Track 0 before any intermediate viewport update.
        let mut app = make_app();
        app.act(Action::MoveCursor(Direction::Up));
        app.act(Action::MoveCursor(Direction::Down));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!(
            (app.focus(), app.tracks.cursor(), app.files.offset()),
            (Focus::Tracks, 0, 0)
        );

        // 4. Leaving Files via `t` (`Focus(Tracks)`) and clicking a cell on Track 0.
        let mut app = make_app();
        app.act(Action::MoveCursor(Direction::Up));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!(app.files.offset(), 3);
        app.act(Action::Focus(Pane::Tracks));
        assert_eq!((app.focus(), app.files.offset()), (Focus::Tracks, 0));

        let mut app = make_app();
        app.act(Action::MoveCursor(Direction::Up));
        app.set_viewport(10, 3, 10, 1);
        assert_eq!(app.files.offset(), 3);
        app.act(Action::PointCell(0, crate::layout::Column::Copy));
        assert_eq!((app.focus(), app.files.offset()), (Focus::Tracks, 0));

        // 5. Returning from Properties via Left after manual scroll in Files restores `▸`.
        let mut app = make_app();
        app.act(Action::Focus(Pane::Properties));
        app.act(Action::ScrollTo(Pane::Files, 3));
        assert_eq!(app.files.offset(), 3);
        app.act(Action::CrossPane(Side::Left));
        assert_eq!((app.focus(), app.files.offset()), (Focus::Tracks, 0));
    }
