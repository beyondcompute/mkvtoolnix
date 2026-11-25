//! Interactive action dispatch and inline language-cell handling.

use std::path::Path;

use crate::core::client::Client;
use crate::session::{apply, languages};
use crate::{app, wire};

use super::external::{externalize, hand_to_the_desktop};

/// Handles a keystroke on the language cell, querying the core when the search narrows or widens.
pub fn language_key(
    client: &mut Client,
    encoder: &mut Option<Client>,
    application: &mut app::App,
    key: crossterm::event::KeyEvent,
    reordering: &mut Option<wire::MoveCheckpoint>,
) -> bool {
    use app::{Intent, Next};

    let intent = Intent::of(key, application.typing().is_some());

    let (store, spent) = match application.follow(intent) {
        Next::Ask(query) => {
            match languages(client, &query) {
                Some(matches) if !matches.is_empty() => {
                    application.type_into_cell(query, matches);
                }
                _ => {}
            }

            (None, true)
        }

        Next::Spent(store) => (store, true),
        Next::PassedOn(store) => (store, false),
    };

    if let Some(request) = store {
        apply(client, encoder, application, request, reordering);
    }

    spent
}

/// Dispatches interactive actions through external editors, desktop viewers, and state updates,
/// settling any open surface afterward.
pub fn dispatch_actions<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    client: &mut Client,
    encoder: &mut Option<Client>,
    scratch: &Path,
    application: &mut app::App,
    reordering: &mut Option<wire::MoveCheckpoint>,
    actions: impl IntoIterator<Item = app::Action>,
) {
    for action in actions {
        if let Some(request) = application.settle_before(action) {
            apply(client, encoder, application, request, reordering);
        }

        if !application.is_available(action) {
            continue;
        }

        if matches!(
            action,
            app::Action::ActivateCell(_, crate::layout::Column::Language)
        ) {
            application.act(action);
            if application.cell_takes_text() {
                language_key(
                    client,
                    encoder,
                    application,
                    crossterm::event::KeyEvent::new(
                        crossterm::event::KeyCode::Enter,
                        crossterm::event::KeyModifiers::NONE,
                    ),
                    reordering,
                );
            }
            continue;
        }

        let Some(request) = application.act(action) else {
            continue;
        };

        let Some(request) = externalize(terminal, client, scratch, application, request) else {
            continue;
        };

        let Some(request) = hand_to_the_desktop(client, application, request) else {
            continue;
        };

        apply(client, encoder, application, request, reordering);
    }

    if let Some(request) = application.settle_the_surface() {
        apply(client, encoder, application, request, reordering);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview;

    #[test]
    fn dispatch_local_actions_without_reaching_a_terminal_or_core() {
        let mut application = app::App::new(preview::sample_state());
        assert_eq!(application.focus(), app::Focus::Tracks);

        // Local focus change executes cleanly through `act` and updates state without RPCs.
        assert!(application.is_available(app::Action::Focus(app::Pane::Files)));
        assert_eq!(application.act(app::Action::Focus(app::Pane::Files)), None);
        assert_eq!(application.focus(), app::Focus::Files);
    }

    #[test]
    fn language_key_consumes_drop_intent_when_typing_inline() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut application = app::App::new(
            serde_json::from_str(
                r#"{"files":[{"id":"f0","fileName":"/tmp/a.mka"}],
                    "tracks":[{"id":"t0","type":"audio","language":"und","file":"f0"}]}"#,
            )
            .expect("a state"),
        );
        application.type_into_cell(
            "en".to_owned(),
            vec![crate::model::Language {
                tag: "eng".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
        );
        assert!(application.typing().is_some());

        let intent = app::Intent::of(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), true);
        assert_eq!(application.follow(intent), app::Next::Spent(None));
        assert!(application.typing().is_none());
    }
}
