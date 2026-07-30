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
/// Arrows move and cross between panes at an edge; f and t jump straight to a
/// pane. The reorder binding is open -- see the comment where it would go.
pub fn default_keymap() -> Vec<Binding> {
    vec![
        plain(KeyCode::Up, Action::Up, Some("↑↓")),
        plain(KeyCode::Down, Action::Down, None),
        plain(KeyCode::Tab, Action::NextPane, Some("tab")),
        plain(KeyCode::BackTab, Action::PreviousPane, None),

        // Reorder. No modifier-plus-arrow binding, because measurement on a
        // macOS terminal showed all three are unusable there:
        //
        //   shift+up  arrives as a plain Up -- the modifier is stripped, so it
        //             cannot be told apart from moving the cursor
        //   alt+up    arrives as a bare Esc followed by Up, because Option is
        //             configured as Meta and sends an ESC prefix
        //   ctrl+up   never arrives; macOS takes it for Mission Control
        //
        // So the binding has to be a key the terminal passes through untouched.
        // Left unbound here pending that choice rather than pointing at a key
        // that cannot work: the hint bar is generated from this table, and a
        // hint for a dead key is worse than no hint.
        //
        // Kept as an alias for terminals that do forward alt+arrow intact.
        with(KeyModifiers::ALT, KeyCode::Up, Action::MoveUp, None),
        with(KeyModifiers::ALT, KeyCode::Down, Action::MoveDown, None),

        // Jump straight to a pane. Stepping there with arrows already works, so
        // these are for going directly, and a letter cannot be intercepted.
        plain(KeyCode::Char('f'), Action::FocusFiles, Some("f/t")),
        plain(KeyCode::Char('t'), Action::FocusTracks, None),

        plain(KeyCode::Char(' '), Action::ToggleCopy, Some("space")),
        plain(KeyCode::Enter, Action::Edit, Some("enter")),
        plain(KeyCode::Char('q'), Action::Quit, Some("q")),

        // Esc is deliberately NOT bound to quit.
        //
        // With "Option as Meta" enabled -- common on macOS -- alt+up is sent as
        // ESC followed by ESC[A, and a decoder has to guess on a timeout whether
        // that first ESC is an Escape keypress or an Alt prefix. When it guesses
        // wrong, an Esc-quits binding exits the application mid-keystroke, which
        // looks from the outside like the terminal swallowing alt+arrow.
        //
        // Esc belongs to cancelling a prompt or an edit, where it means "back
        // out of this", not "discard the session".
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
    fn a_plain_arrow_only_ever_moves_the_cursor() {
        // Measured: some terminals strip shift from an arrow entirely, so a
        // shift+arrow binding would fire on every plain arrow press. Nothing may
        // depend on the modifier surviving.
        let keymap = default_keymap();

        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Some(Action::Up)
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)),
            None,
            "nothing should be bound to shift+arrow: the modifier does not survive everywhere"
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
    fn escape_does_not_quit() {
        // An alt+key sequence can arrive as a bare Esc when the terminal sends
        // Meta as an ESC prefix, so quitting on Esc means quitting by accident.
        let keymap = default_keymap();
        assert_eq!(action_for(&keymap, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), None);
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
