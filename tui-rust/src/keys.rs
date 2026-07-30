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
/// Arrows move and cross between panes at an edge; `<` and `>` reorder; f and t
/// jump straight to a pane. Every binding here avoids modifiers, because
/// measurement showed a terminal can strip, steal or mangle each of them -- see
/// the comment on the reorder binding.
pub fn default_keymap() -> Vec<Binding> {
    vec![
        plain(KeyCode::Up, Action::Up, Some("↑↓")),
        plain(KeyCode::Down, Action::Down, None),
        plain(KeyCode::Tab, Action::NextPane, Some("tab")),
        plain(KeyCode::BackTab, Action::PreviousPane, None),

        // Reorder, on unmodified punctuation.
        //
        // Every modifier-plus-arrow combination was measured on a macOS terminal
        // with --keys and none of them works:
        //
        //   shift+up      the modifier is stripped; arrives as a plain Up and so
        //                 cannot be told apart from moving the cursor
        //   ctrl+up       never arrives; macOS takes it
        //   alt+up        Option is configured as Meta, so it sends an ESC
        //                 prefix. crossterm emits the lone Esc, loses sync, and
        //                 hands the rest over as literal characters -- one press
        //                 arriving as Esc, then '[', then 'A'
        //   ctrl+alt+up   the same, with more bytes: Esc, '[', '1', ';', '5', 'A'
        //
        // That last behaviour is why the binding is '<' and '>' rather than the
        // more conventional '[' and ']'. A press of alt+up emits a phantom '['
        // on this terminal, so a bracket binding would reorder a track by
        // accident, from a malformed escape sequence. The characters that appear
        // in those sequences -- '[', 'O', 'A' to 'D', ';', '~', digits -- are all
        // unsafe for the same reason.
        //
        // The alt+arrow alias that used to sit here is gone: it could not fire,
        // and the same press produced characters that could.
        //
        // Angle brackets need shift, but shift on punctuation is delivered
        // normally; it is only shift+arrow that gets stripped. This is a default
        // rather than a decision -- the table is data, and the keymap becomes
        // configurable with the layout config.
        // Unbound. Angle brackets were wrong: horizontal glyphs for vertical
        // motion. See the note above -- the arrows are the right keys, and what
        // is actually missing is a way to say "move the row, not the cursor".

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
    fn nothing_is_bound_to_a_character_that_escape_sequences_contain() {
        // A malformed alt+arrow arrives as Esc followed by the literal characters
        // of its own escape sequence, so a binding on any of them fires by
        // accident. Measured, not theoretical: alt+up produced Esc, '[', 'A'.
        let keymap = default_keymap();

        for character in ['[', ']', 'O', 'A', 'B', 'C', 'D', ';', '~', '0', '1', '5'] {
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
                None,
                "{character:?} can arrive as a phantom keypress from a mangled sequence"
            );
        }
    }

    #[test]
    fn reordering_is_not_bound_to_a_horizontal_glyph() {
        let keymap = default_keymap();

        // Nothing yet: the binding is an open question, and a wrong one in
        // place is worse than none.
        assert_eq!(action_for(&keymap, KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE)), None);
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
