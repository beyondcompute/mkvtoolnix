//! Keys to actions, as a table.
//!
//! Data rather than a match arm per key, so the same table drives the hint bar
//! and (from M5) a remapping screen. A binding that exists only inside a `match`
//! cannot be listed, dimmed, or changed.
//!
//! On modifiers: crossterm reports them as flags, but whether a *terminal*
//! distinguishes alt+up from shift+alt+up varies -- it depends on whether the
//! terminal speaks the newer key protocols. Rather than guess, `--keys` prints
//! what actually arrives, so a binding can be chosen against evidence from the
//! terminal it will run in.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::Action;

/// One binding. `hint` is what the status bar shows.
pub struct Binding {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
    pub action: Action,
    pub hint: Option<&'static str>,
}

const fn plain(code: KeyCode, action: Action, hint: Option<&'static str>) -> Binding {
    Binding { code, modifiers: KeyModifiers::NONE, action, hint }
}

const fn with(modifiers: KeyModifiers, code: KeyCode, action: Action, hint: Option<&'static str>) -> Binding {
    Binding { code, modifiers, action, hint }
}

/// The default keymap.
///
/// Arrows move and cross between panes; alt+arrow reorders. Alt rather than
/// ctrl for reordering even though the Qt GUI uses ctrl+arrow: macOS terminals
/// hand ctrl+arrow to Mission Control, so the GUI's binding is simply dead
/// there. Tab remains the explicit way to change pane for anyone who prefers it.
pub fn default_keymap() -> Vec<Binding> {
    vec![
        plain(KeyCode::Up, Action::Up, Some("↑↓")),
        plain(KeyCode::Down, Action::Down, None),
        plain(KeyCode::Char('k'), Action::Up, None),
        plain(KeyCode::Char('j'), Action::Down, None),

        plain(KeyCode::Tab, Action::NextPane, Some("tab")),
        plain(KeyCode::BackTab, Action::PreviousPane, None),

        with(KeyModifiers::ALT, KeyCode::Up, Action::MoveUp, Some("alt+↑↓")),
        with(KeyModifiers::ALT, KeyCode::Down, Action::MoveDown, None),

        // Sideways for panes. Arrows already cross at an edge, so this is for
        // jumping without walking there -- and it leaves alt+↑↓ free to mean
        // reorder, which is the binding people will use most.
        with(KeyModifiers::ALT, KeyCode::Left, Action::PaneUp, None),
        with(KeyModifiers::ALT, KeyCode::Right, Action::PaneDown, None),

        plain(KeyCode::Char(' '), Action::ToggleCopy, Some("space")),
        plain(KeyCode::Enter, Action::Edit, Some("enter")),
        plain(KeyCode::Char('q'), Action::Quit, Some("q")),
        plain(KeyCode::Esc, Action::Quit, None),
    ]
}

/// The action a key event means, if any.
///
/// Modifiers are compared exactly. A loose comparison would make shift+alt+up
/// silently do what alt+up does, which is the opposite of useful while deciding
/// whether this terminal tells them apart.
pub fn action_for(keymap: &[Binding], event: KeyEvent) -> Option<Action> {
    keymap
        .iter()
        .find(|binding| binding.code == event.code && binding.modifiers == event.modifiers)
        .map(|binding| binding.action)
}

/// The bindings worth showing, in order, each with the action it triggers so the
/// bar can dim the ones that would do nothing.
pub fn hints(keymap: &[Binding]) -> Vec<(&'static str, Action)> {
    keymap
        .iter()
        .filter_map(|binding| binding.hint.map(|hint| (hint, binding.action)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_arrow_moves_and_alt_arrow_reorders() {
        let keymap = default_keymap();

        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Some(Action::Up)
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)),
            Some(Action::MoveUp)
        );
    }

    #[test]
    fn modifiers_are_matched_exactly() {
        // shift+alt+up must not fall through to alt+up: while deciding whether a
        // terminal distinguishes them, a loose match would hide the answer.
        let keymap = default_keymap();
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;

        assert_eq!(action_for(&keymap, KeyEvent::new(KeyCode::Up, both)), None);
    }

    #[test]
    fn an_unbound_key_is_ignored_rather_than_guessed_at() {
        let keymap = default_keymap();
        assert_eq!(action_for(&keymap, KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)), None);
    }

    #[test]
    fn every_hint_names_an_action_the_app_knows() {
        // The bar is generated from the keymap, so a hint cannot describe a key
        // that does nothing.
        let keymap = default_keymap();
        let hints = hints(&keymap);

        assert!(hints.iter().any(|(_, action)| *action == Action::Quit), "quit must be listed");
        assert!(hints.len() >= 5, "expected the common actions to be hinted, got {hints:?}");
    }
}
