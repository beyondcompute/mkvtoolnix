//! Status-bar hint resolution and availability aging.

use crate::{app, keys, ui};

/// Builds status-bar hints from `keymap` and tracks how long each has been available in `since`.
pub fn bar_hints(
    application: &app::App,
    keymap: &[keys::Binding],
    since: &mut std::collections::HashMap<&'static str, u128>,
    now: u128,
) -> Vec<ui::Hint> {
    keys::hints(keymap)
        .into_iter()
        .filter_map(|(hint, actions)| {
            if hint == "f/t/p/d" && application.cell_takes_text() {
                since.remove(hint);
                return None;
            }

            let (label, available) = hint_state(application, keymap, hint, &actions);

            let scope = actions
                .first()
                .map(|action| action.scope())
                .unwrap_or(app::Scope::Global);
            let rank = actions
                .first()
                .map(|action| action.rank())
                .unwrap_or(app::Rank::Working);

            let age_ms = match available {
                true => now.saturating_sub(*since.entry(hint).or_insert(now)),
                false => {
                    since.remove(hint);
                    0
                }
            };

            let opens_surface = actions.len() == 1
                && actions[0].opens_a_surface()
                && !(actions[0] == app::Action::Encode
                    && matches!(
                        application.activity(),
                        app::Activity::Encoding | app::Activity::Extracting
                    ));

            Some(ui::Hint {
                key: hint,
                label,
                available,
                age_ms,
                scope,
                rank,
                handover: opens_surface,
                action: (actions.len() == 1).then(|| actions[0]),
            })
        })
        .collect()
}

/// Resolves the label and availability of a status-bar hint in the current keyboard mode.
pub fn hint_state(
    application: &app::App,
    keymap: &[keys::Binding],
    hint: &'static str,
    actions: &[app::Action],
) -> (&'static str, bool) {
    use app::{Action, Direction};

    let label = actions[0].label();

    if application.mode().owns_the_keyboard() {
        return (label, false);
    }

    if application.cell_takes_text()
        && keys::shadowed_by_typing(keymap, hint, application.typing().is_some())
    {
        return (label, false);
    }

    if let Some(&action) = actions.first().filter(|_| actions.len() == 1) {
        let (label, available) = application.reads_as(action);

        if label != action.label() {
            return (label, available);
        }
    }

    if application.cell_takes_text() && actions.contains(&Action::Edit) {
        return (
            if application.typing().is_some() {
                "choose"
            } else {
                label
            },
            true,
        );
    }

    if let Some(field) = application.typing() {
        if actions
            .iter()
            .any(|action| matches!(action, Action::MoveCursor(_)))
        {
            // Match list grows upward above the cell: Up walks deeper (`at + 1`),
            // Down walks back toward `0` and leaves onto the next row when at `0`.
            let available = actions.iter().any(|action| match action {
                Action::MoveCursor(Direction::Up) => field.at() + 1 < field.matches().len(),
                Action::MoveCursor(Direction::Down) => {
                    field.at() > 0 || application.is_available(Action::MoveCursor(Direction::Down))
                }
                _ => false,
            });
            return ("choose", available);
        }

        if actions.contains(&Action::ClearCell) {
            return ("cancel", true);
        }
    }

    (
        label,
        actions
            .iter()
            .any(|action| application.is_available(*action)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{layout, model, preview};

    #[test]
    fn the_focus_hint_answers_for_tab_and_names_the_letters() {
        let application = app::App::new(
            serde_json::from_str(r#"{"files":[],"tracks":[{"id":"t0","type":"video"}]}"#)
                .expect("a state"),
        );
        let keymap = keys::default_keymap();
        let (hint, actions) = keys::hints(&keymap)
            .into_iter()
            .find(|(hint, _)| *hint == "f/t/p/d")
            .expect("the focus hint");

        assert!(
            !application.is_available(app::Action::Focus(app::Pane::Files)),
            "there are no files to go to"
        );
        assert!(application.is_available(app::Action::Focus(app::Pane::Properties)));

        let lit = application.is_available(app::Action::CyclePane(app::Direction::Down))
            || application.is_available(app::Action::CyclePane(app::Direction::Up));
        assert_eq!(
            hint_state(&application, &keymap, hint, &actions),
            ("focus", lit),
            "the entry answers for tab"
        );
    }

    #[test]
    fn append_is_contextual_to_the_files_pane() {
        let mut application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let append = |application: &app::App| {
            bar_hints(
                application,
                &keymap,
                &mut std::collections::HashMap::new(),
                0,
            )
            .into_iter()
            .find(|hint| hint.action == Some(app::Action::Append))
            .expect("the append hint")
        };

        let hint = append(&application);
        assert_eq!(hint.scope, app::Scope::Contextual);
        assert!(
            !hint.available,
            "append was offered while the tracks pane had focus"
        );

        application.act(app::Action::Focus(app::Pane::Files));
        assert!(
            append(&application).available,
            "append disappeared from the files pane"
        );

        application.act(app::Action::Focus(app::Pane::Properties));
        assert!(
            !append(&application).available,
            "append was offered while the properties pane had focus"
        );
    }

    #[test]
    fn a_hint_that_comes_back_arrives_again() {
        let application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let mut since = std::collections::HashMap::new();

        let age_of = |hints: &[ui::Hint], key: &str| {
            hints
                .iter()
                .find(|hint| hint.key == key)
                .map(|hint| (hint.available, hint.age_ms))
        };

        let hints = bar_hints(&application, &keymap, &mut since, 1_000);
        assert_eq!(age_of(&hints, "q"), Some((true, 0)));

        let hints = bar_hints(&application, &keymap, &mut since, 1_250);
        assert_eq!(age_of(&hints, "q"), Some((true, 250)));

        let empty = app::App::new(
            serde_json::from_str(r#"{"global":{},"files":[],"tracks":[]}"#).expect("a state"),
        );
        let hints = bar_hints(&empty, &keymap, &mut since, 9_000);
        assert_eq!(age_of(&hints, "s"), Some((false, 0)));

        let hints = bar_hints(&application, &keymap, &mut since, 9_100);
        assert_eq!(age_of(&hints, "s"), Some((true, 0)));
    }

    #[test]
    fn a_hint_that_names_a_pair_still_carries_its_rank() {
        let application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let hints = bar_hints(
            &application,
            &keymap,
            &mut std::collections::HashMap::new(),
            0,
        );

        for (key, actions) in keys::hints(&keymap) {
            let hint = hints
                .iter()
                .find(|hint| hint.key == key)
                .expect("every hint is built");

            assert_eq!(
                hint.rank,
                actions[0].rank(),
                "{key} does not carry the rank of {:?}",
                actions[0]
            );
        }

        let named = |wanted| {
            hints
                .iter()
                .find(|hint| hint.key == wanted)
                .expect("a named hint")
        };

        for pair in ["arrows", "f/t/p/d"] {
            assert!(
                named(pair).action.is_none(),
                "{pair} names one action, so it is not the case this is about"
            );
            assert_eq!(
                named(pair).rank,
                app::Rank::Spellable,
                "{pair} outranks the keys that act on a row"
            );
        }
    }

    #[test]
    fn a_key_that_means_something_else_here_is_labelled_by_what_it_would_do() {
        use app::Action;

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true},
                              {"id":"t1","type":"tags","file":"f0","for":"t0","copy":true}]}"#,
            )
            .expect("a state"),
        );
        application.set_viewport(10, 10, 10, 10);
        let keymap = keys::default_keymap();
        let hints = keys::hints(&keymap);
        let named = |wanted| {
            hints
                .iter()
                .find(|(hint, _)| *hint == wanted)
                .expect("a named hint")
        };

        application.act(Action::Focus(app::Pane::Files));
        assert_eq!(
            application.delegation_of(Action::ClearCell),
            Some(Action::CloseFile),
            "the fixture does not delegate, so this proves nothing"
        );

        let (clear, clearing) = named("ctrl+u");
        assert_eq!(
            hint_state(&application, &keymap, clear, clearing).0,
            "close",
            "ctrl+u is labelled for the wrong pane"
        );

        application.act(Action::Focus(app::Pane::Tracks));
        assert_eq!(
            application.delegation_of(Action::ClearCell),
            None,
            "it should not delegate in the table"
        );
        assert_eq!(
            hint_state(&application, &keymap, clear, clearing).0,
            "clear"
        );

        let captions = application
            .rows()
            .iter()
            .position(|row| matches!(row, app::Row::TagsCaptions))
            .expect("the fixture should have a captions row");
        application.tracks.move_to(captions, 10, 10);

        assert_eq!(
            application.delegation_of(Action::ToggleCopy),
            Some(Action::ToggleAllTags),
            "the cursor is not on the captions row, so this proves nothing"
        );

        let (space, copying) = named("space");
        assert_eq!(
            hint_state(&application, &keymap, space, copying).0,
            "all tags",
            "space is labelled for one row"
        );

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","name":"x","language":"en"},
                              {"id":"t1","type":"chapters","file":"f0"}]}"#,
            )
            .expect("a state"),
        );
        application.set_viewport(10, 10, 10, 10);
        application.set_editable_columns(vec![layout::Column::Name]);
        application.learn_schema(vec![]);

        let (edit, editing) = named("x");
        assert_eq!(
            hint_state(&application, &keymap, edit, editing).0,
            "edit track",
            "x is not labelled for a track"
        );

        application.tracks.move_to(1, 10, 10);
        assert_eq!(
            hint_state(&application, &keymap, edit, editing).0,
            "edit chapters",
            "x opens the chapters on a chapters row and should say so"
        );
    }

    #[test]
    fn language_and_modal_modes_report_the_keys_that_really_receive_events() {
        use app::{Action, Direction};

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mka"}],
                    "tracks":[{"id":"t0","type":"audio","language":"und","file":"f0"}]}"#,
            )
            .expect("a state"),
        );
        application.set_editable_columns(vec![layout::Column::Language]);
        let keymap = keys::default_keymap();
        let hints = keys::hints(&keymap);
        let named = |wanted| {
            hints
                .iter()
                .find(|(hint, _)| *hint == wanted)
                .expect("a named hint")
        };

        let (enter, edit) = named("enter");
        assert!(
            !application.is_available(Action::Edit),
            "App itself does not query the language vocabulary"
        );
        assert_eq!(
            hint_state(&application, &keymap, enter, edit),
            ("change", true),
            "the event loop does"
        );

        application.type_into_cell(
            String::new(),
            vec![
                model::Language {
                    tag: "en".to_owned(),
                    name: "English".to_owned(),
                    common: true,
                },
                model::Language {
                    tag: "fi".to_owned(),
                    name: "Finnish".to_owned(),
                    common: true,
                },
            ],
        );
        let (arrows, movement) = named("arrows");
        assert!(movement.contains(&Action::MoveCursor(Direction::Down)));
        assert_eq!(
            hint_state(&application, &keymap, arrows, movement),
            ("choose", true)
        );
        assert_eq!(
            hint_state(&application, &keymap, enter, edit),
            ("choose", true)
        );

        application.stop_typing();

        let fresh = || {
            let mut application = app::App::new(
                serde_json::from_str(
                    r#"{"files":[{"id":"f0","fileName":"/tmp/a.mka"}],
                        "tracks":[{"id":"t0","type":"audio","language":"und","file":"f0","copy":true}],
                        "global":{"destination":"/tmp/out.mkv","destinationExists":true}}"#,
                )
                .expect("a state"),
            );
            application.set_editable_columns(vec![layout::Column::Language]);
            application.learn_encoders(app::Encoders::Ready {
                encoders: vec![app::Encoder {
                    name: Some("libopus".to_owned()),
                    description: "Opus".to_owned(),
                    common: true,
                    lossless: false,
                }],
                stream_identity: true,
            });
            application
        };

        type Opener = fn(&mut app::App);

        let openers: [(&str, Opener); 6] = [
            ("the destination box", |application| {
                application.act(Action::EditDestination);
            }),
            ("the open box", |application| {
                application.act(Action::Open);
            }),
            ("the save box", |application| {
                application.act(Action::Save);
            }),
            ("the re-encode box", |application| {
                application.open_encode(app::Source {
                    channels: Some(6),
                    bitrate_bps: Some(448_000),
                });
            }),
            ("the overwrite question", |application| {
                application.act(Action::Mux);
            }),
            ("the help overlay", |application| {
                application.act(Action::Help);
            }),
        ];

        for (surface, open) in openers {
            let mut application = fresh();
            open(&mut application);

            assert!(
                application.mode().owns_the_keyboard(),
                "{surface} did not open, so this proves nothing"
            );

            for (hint, actions) in &hints {
                assert!(
                    !hint_state(&application, &keymap, hint, actions).1,
                    "{hint} is lit over {surface}"
                );
            }
        }

        let application = fresh();
        assert!(
            !application.mode().owns_the_keyboard(),
            "browsing is not a surface"
        );
        assert!(
            hints
                .iter()
                .any(|(hint, actions)| hint_state(&application, &keymap, hint, actions).1),
            "nothing is lit while merely browsing"
        );
    }

    #[test]
    fn language_typing_arrows_hint_uses_up_deeper_and_down_back() {
        let mut application = app::App::new(preview::sample_state());
        let keymap = keys::default_keymap();
        let (hint, actions) = keys::hints(&keymap)
            .into_iter()
            .find(|(h, _)| h.contains("arrows"))
            .expect("arrows hint");

        // Single match at index 0 with tracks below: Down can still leave the cell, so arrows stays lit.
        application.type_into_cell(
            "fr".to_owned(),
            vec![model::Language {
                tag: "fre".to_owned(),
                name: "French".to_owned(),
                common: true,
            }],
        );
        assert_eq!(hint_state(&application, &keymap, hint, &actions), ("choose", true));

        // Multiple matches on the last track at index 0: Up walks deeper (`at + 1 < len`), so arrows is lit.
        let mut single_track = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/a.mkv"}],
                    "tracks":[{"id":"t0","type":"audio","file":"f0","language":"und"}]}"#,
            )
            .expect("state"),
        );
        single_track.type_into_cell(
            "f".to_owned(),
            vec![
                model::Language {
                    tag: "fre".to_owned(),
                    name: "French".to_owned(),
                    common: true,
                },
                model::Language {
                    tag: "fin".to_owned(),
                    name: "Finnish".to_owned(),
                    common: false,
                },
            ],
        );
        assert_eq!(hint_state(&single_track, &keymap, hint, &actions), ("choose", true));
    }

    #[test]
    fn idle_language_cell_keeps_space_lit_while_open_popup_shadows_it() {
        let mut application = app::App::new(preview::sample_state());
        application.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        let keymap = keys::default_keymap();
        let bar_entry = |app: &app::App, target_key: &str| {
            bar_hints(app, &keymap, &mut std::collections::HashMap::new(), 0)
                .into_iter()
                .find(|h| h.key == target_key)
                .map(|h| (h.label, h.available))
        };

        // Resting on `lang` without an open popup: `space copy` stays available while
        // shadowed single letters like `q` dim.
        application.select_cell(crate::layout::Column::Language);
        assert!(application.cell_takes_text());
        assert_eq!(bar_entry(&application, "space"), Some(("copy", true)));
        assert_eq!(bar_entry(&application, "q"), Some(("quit", false)));

        // Once the popup is open, `space` types into the query so its hint dims/hides.
        application.type_into_cell(
            String::new(),
            vec![model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: true,
            }],
        );
        assert_eq!(bar_entry(&application, "space"), Some(("copy", false)));
    }

    #[test]
    fn language_cell_hides_focus_hint() {
        let mut application = app::App::new(preview::sample_state());
        application.set_editable_columns(vec![
            crate::layout::Column::Copy,
            crate::layout::Column::Language,
        ]);
        let keymap = keys::default_keymap();
        let bar_entry = |app: &app::App, target_key: &str| {
            bar_hints(app, &keymap, &mut std::collections::HashMap::new(), 0)
                .into_iter()
                .find(|h| h.key == target_key)
                .map(|h| (h.label, h.available))
        };

        // Outside the `lang` cell: `f/t/p/d focus` is shown.
        assert_eq!(bar_entry(&application, "f/t/p/d"), Some(("focus", true)));
        assert_eq!(bar_entry(&application, "tab"), None);

        // Idle on `lang`: hide `f/t/p/d` rather than showing a false key or swapping to `tab`.
        application.select_cell(crate::layout::Column::Language);
        assert!(application.cell_takes_text());
        assert_eq!(bar_entry(&application, "f/t/p/d"), None);
        assert_eq!(bar_entry(&application, "tab"), None);

        // Popup open on `lang`: the focus hint stays hidden.
        application.type_into_cell(
            String::new(),
            vec![model::Language {
                tag: "de".to_owned(),
                name: "German".to_owned(),
                common: true,
            }],
        );
        assert_eq!(bar_entry(&application, "f/t/p/d"), None);
        assert_eq!(bar_entry(&application, "tab"), None);
    }
}
