//! Interactive action dispatch and inline language-cell handling.

use crate::command::Request;
use crate::{app, wire};

/// Environment seam for driving [`super::Stage`] against either live child
/// processes or in-memory test hosts.
pub trait Host {
    fn apply(
        &mut self,
        application: &mut app::App,
        request: Request,
        reordering: &mut Option<wire::MoveCheckpoint>,
    );

    fn languages(&mut self, query: &str) -> Result<Vec<crate::model::Language>, String>;

    fn externalize(
        &mut self,
        _application: &mut app::App,
        request: Request,
    ) -> Option<Request> {
        Some(request)
    }

    fn view(
        &mut self,
        _application: &mut app::App,
        request: Request,
    ) -> Option<Request> {
        Some(request)
    }

    fn drain(&mut self, _application: &mut app::App) -> bool {
        false
    }

    /// Invokes `draw` against a live terminal frame if this host owns one,
    /// allowing one immediate paint before a blocking RPC.
    fn draw(&mut self, _draw: &mut dyn FnMut(&mut ratatui::Frame)) {}
}

/// Handles a keystroke on the language cell using a [`Host`].
pub fn language_key_with<H: Host>(
    host: &mut H,
    application: &mut app::App,
    key: crossterm::event::KeyEvent,
    reordering: &mut Option<wire::MoveCheckpoint>,
) -> bool {
    use app::{Intent, Next};

    let intent = Intent::of(key, application.typing().is_some());

    let (store, spent) = match application.follow(intent) {
        Next::Ask(query) => {
            match host.languages(&query) {
                Ok(matches) if !matches.is_empty() => {
                    application.type_into_cell(query, matches);
                }
                Ok(_) => {}
                Err(error) => application.set_error(error),
            }

            (None, true)
        }

        Next::Spent(store) => (store, true),
        Next::PassedOn(store) => (store, false),
    };

    if let Some(request) = store {
        host.apply(application, request, reordering);
    }

    spent
}

/// Dispatches interactive actions against a [`Host`], settling any open surface afterward.
pub fn dispatch_actions_with<H: Host>(
    host: &mut H,
    application: &mut app::App,
    reordering: &mut Option<wire::MoveCheckpoint>,
    actions: impl IntoIterator<Item = app::Action>,
) {
    for action in actions {
        if let Some(request) = application.settle_before(action) {
            host.apply(application, request, reordering);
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
                language_key_with(
                    host,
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

        let Some(request) = host.externalize(application, request) else {
            continue;
        };

        let Some(request) = host.view(application, request) else {
            continue;
        };

        host.apply(application, request, reordering);
    }

    if let Some(request) = application.settle_the_surface() {
        host.apply(application, request, reordering);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview;

    #[derive(Default)]
    struct RecordingHost {
        applied: Vec<Request>,
        language_queries: Vec<String>,
        matches: Vec<crate::model::Language>,
    }

    impl Host for RecordingHost {
        fn apply(
            &mut self,
            _application: &mut app::App,
            request: Request,
            _reordering: &mut Option<wire::MoveCheckpoint>,
        ) {
            self.applied.push(request);
        }

        fn languages(&mut self, query: &str) -> Result<Vec<crate::model::Language>, String> {
            self.language_queries.push(query.to_owned());
            Ok(self.matches.clone())
        }
    }

    #[test]
    fn dispatch_local_actions_without_reaching_a_terminal_or_core() {
        let mut application = app::App::new(preview::sample_state());
        let mut host = RecordingHost::default();
        let mut reordering = None;
        assert_eq!(application.focus(), app::Focus::Tracks);

        // Local focus changes execute cleanly through `dispatch_actions_with` without RPCs.
        dispatch_actions_with(
            &mut host,
            &mut application,
            &mut reordering,
            [app::Action::Focus(app::Pane::Files)],
        );
        assert_eq!(application.focus(), app::Focus::Files);
        assert!(host.applied.is_empty());

        // Switching back and toggling copy emits the expected core Request through Host.
        dispatch_actions_with(
            &mut host,
            &mut application,
            &mut reordering,
            [
                app::Action::Focus(app::Pane::Tracks),
                app::Action::ToggleCopy,
            ],
        );
        assert_eq!(application.focus(), app::Focus::Tracks);
        assert_eq!(host.applied.len(), 1);
        assert!(matches!(host.applied[0], Request::SetCopy { .. }));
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
        let mut host = RecordingHost {
            matches: vec![crate::model::Language {
                tag: "eng".to_owned(),
                name: "English".to_owned(),
                common: true,
            }],
            ..RecordingHost::default()
        };
        let mut reordering = None;

        let spent_query = language_key_with(
            &mut host,
            &mut application,
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
            &mut reordering,
        );
        assert!(spent_query);
        assert_eq!(host.language_queries, vec!["e"]);
        assert!(application.typing().is_some());
        assert!(host.applied.is_empty());

        let spent_drop = language_key_with(
            &mut host,
            &mut application,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &mut reordering,
        );
        assert!(spent_drop);
        assert!(application.typing().is_none());
        assert!(host.applied.is_empty());
    }
}
