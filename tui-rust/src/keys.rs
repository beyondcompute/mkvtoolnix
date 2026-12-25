//! Key bindings as data, driving both input dispatch and the status bar hints.
//!
//! # Keymap rules
//!
//! - **R1. Anchor at start:** A verb's target object is captured from the cursor when
//!   the surface opens (`app::Mode::anchor`) and never re-read from the live cursor.
//! - **R2. Mnemonic letters:** A letter key begins a word of its status-bar label, or
//!   is explicitly listed in `DEPARTURES` with a reason.
//! - **R3. Case is inversion:** Uppercase/lowercase pairs are strict inverses (`u`/`U`,
//!   via `Action::inverse`). Directional pairs use `Action::counterpart`.
//! - **R4. `ctrl`+letter is a variation:** A control binding varies its plain letter's
//!   verb (`a`/`ctrl+a`, `x`/`ctrl+x`, via `Action::varies_from`), except `ctrl+u`
//!   (readline kill-to-start). `ctrl+i` and `ctrl+m` are forbidden (indistinguishable
//!   from Tab/Enter in legacy terminals).
//! - **R5. Handover taxonomy:** External handovers are classified by reader (waited child
//!   vs. detached desktop viewer) and what returns (values, file for mux, or nothing).
//! - **R6. One verb, one key:** Where the target differs by pane or row kind, the action
//!   delegates (`App::delegation_of`) and the hint bar reflects the delegated action.
//! - **R7. Ranked hint budget:** Status bar hints survive narrow widths by `Action::rank`,
//!   never by declaration order in this file.
//! - **R8. Cursor-named objects only:** Keys in `default_keymap` act on what the cursor
//!   already names; operations requiring paths or choices open a modal surface.
//!
//! # Modal surface rules
//!
//! - **S1.** When a list's cursor *is* the selection, `up`/`down` stay within the list
//!   and row parameters (like bitrate) are adjusted in place with `left`/`right`.
//! - **S2.** A key means one thing within a surface (`enter` commits/starts).
//! - **S3.** Horizontal ladders are stepped with `left`/`right`.
//! - **S4.** `Esc` backs out of a modal surface; `q` quits from normal navigation.
//! - **S5.** Modal surface bindings live in tables (`app::ENCODE_KEYS`, prompt/confirm
//!   tables) rather than ad-hoc `match` arms.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{Action, Direction, Pane, Side};

/// One key binding and its optional status-bar hint label.
pub struct Binding {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
    pub action: Action,
    pub hint: Option<&'static str>,
}

const fn plain(code: KeyCode, action: Action, hint: Option<&'static str>) -> Binding {
    Binding {
        code,
        modifiers: KeyModifiers::NONE,
        action,
        hint,
    }
}

const fn with(
    modifiers: KeyModifiers,
    code: KeyCode,
    action: Action,
    hint: Option<&'static str>,
) -> Binding {
    Binding {
        code,
        modifiers,
        action,
        hint,
    }
}

/// The default keymap for pane navigation and actions.
pub fn default_keymap() -> Vec<Binding> {
    vec![
        plain(
            KeyCode::Up,
            Action::MoveCursor(Direction::Up),
            Some("arrows"),
        ),
        plain(KeyCode::Down, Action::MoveCursor(Direction::Down), None),
        plain(
            KeyCode::PageUp,
            Action::ScrollPage(Direction::Up),
            Some("pgup/dn"),
        ),
        plain(KeyCode::PageDown, Action::ScrollPage(Direction::Down), None),
        // Advertised as `"f/t/p/d"` (on `Tab` for `CyclePane` grouping and availability);
        // `hints::bar_hints` hides it while `cell_takes_text()` is true so `f`/`t`/`p`/`d`
        // are not advertised while those letters type into a language query.
        plain(
            KeyCode::Tab,
            Action::CyclePane(Direction::Down),
            Some("f/t/p/d"),
        ),
        plain(KeyCode::BackTab, Action::CyclePane(Direction::Up), None),
        // `<` and `>` avoid modifier+arrow combinations and `[`/`]` (which collide with
        // broken Alt+arrow CSI escape sequences on macOS Terminal.app).
        plain(
            KeyCode::Char('<'),
            Action::Reorder(Direction::Up),
            Some("< >"),
        ),
        plain(KeyCode::Char('>'), Action::Reorder(Direction::Down), None),
        plain(KeyCode::Char('f'), Action::Focus(Pane::Files), None),
        plain(KeyCode::Char('t'), Action::Focus(Pane::Tracks), None),
        plain(KeyCode::Char('p'), Action::Focus(Pane::Properties), None),
        plain(KeyCode::Char('d'), Action::FocusDestination, None),
        plain(KeyCode::Char('u'), Action::Undo, Some("u")),
        plain(KeyCode::Char('U'), Action::Redo, Some("U")),
        plain(KeyCode::Right, Action::CrossPane(Side::Right), None),
        plain(KeyCode::Left, Action::CrossPane(Side::Left), None),
        plain(KeyCode::Char(' '), Action::ToggleCopy, Some("space")),
        plain(KeyCode::Enter, Action::Edit, Some("enter")),
        plain(KeyCode::Char('o'), Action::Open, Some("o")),
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('o'),
            Action::OpenAttachments,
            Some("ctrl+o"),
        ),
        plain(KeyCode::Char('s'), Action::Save, Some("s")),
        plain(KeyCode::Char('a'), Action::Append, Some("a")),
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('a'),
            Action::ToggleAppended,
            Some("ctrl+a"),
        ),
        plain(KeyCode::Char('x'), Action::EditRow, Some("x")),
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('x'),
            Action::EditColumn,
            Some("ctrl+x"),
        ),
        plain(KeyCode::Char('v'), Action::View, Some("v")),
        plain(KeyCode::Char('c'), Action::CoverArt, Some("c")),
        plain(KeyCode::Char('m'), Action::Mux, Some("m")),
        plain(KeyCode::Char('r'), Action::Encode, Some("r")),
        plain(KeyCode::Char('e'), Action::Extract, Some("e")),
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('u'),
            Action::ClearCell,
            Some("ctrl+u"),
        ),
        plain(KeyCode::Char('q'), Action::Quit, Some("q")),
        plain(KeyCode::Char('?'), Action::Help, Some("?")),
        plain(KeyCode::Char('l'), Action::CycleLog, Some("l")),
    ]
}

// Crossterm decodes CSI Z as BackTab with SHIFT. BackTab already encodes Shift+Tab,
// so bindings omit SHIFT for that code and still match any other modifiers exactly.
pub(crate) fn without_backtab_shift(code: KeyCode, modifiers: KeyModifiers) -> KeyModifiers {
    if code == KeyCode::BackTab {
        modifiers.difference(KeyModifiers::SHIFT)
    } else {
        modifiers
    }
}

static ENHANCEMENT_PUSHED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Kitty keyboard enhancement flags shared by the terminal event loop and `$EDITOR` handoff.
///
/// `REPORT_ALTERNATE_KEYS` is required alongside `REPORT_EVENT_TYPES` so Kitty-protocol
/// key repeats of shifted keys (e.g., holding `Shift+U` for Redo or `<`/`>` for reorder)
/// deliver the shifted character rather than lowercase `u` + `SHIFT`.
pub fn push_keyboard_enhancement() -> bool {
    use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering;

    static SUPPORTS: OnceLock<bool> = OnceLock::new();
    let supported = *SUPPORTS
        .get_or_init(|| crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false));
    if !supported {
        return false;
    }

    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS;

    let ok = crossterm::execute!(std::io::stdout(), PushKeyboardEnhancementFlags(flags)).is_ok();
    ENHANCEMENT_PUSHED.store(ok, Ordering::SeqCst);
    ok
}

/// Restores the terminal's previous keyboard enhancement stack entry.
pub fn pop_keyboard_enhancement() {
    use std::sync::atomic::Ordering;

    if ENHANCEMENT_PUSHED.swap(false, Ordering::SeqCst) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
}

/// Enables mouse clicks, wheel, and button-held drag reporting with SGR coordinates.
///
/// Deliberately omits `?1003h` (all-motion hover tracking), which `mkvtui` never
/// handles and which floods stdin with `35;col;rowM` reports on pointer movement.
pub fn enable_mouse_capture<W: std::io::Write>(out: &mut W) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        out.write_all(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h")?;
        out.flush()
    }
    #[cfg(not(unix))]
    {
        crossterm::execute!(out, crossterm::event::EnableMouseCapture)
    }
}

/// Disables all mouse tracking modes (`?1006`, `?1015`, `?1003`, `?1002`, `?1000`).
pub fn disable_mouse_capture<W: std::io::Write>(out: &mut W) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        out.write_all(b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l")?;
        out.flush()
    }
    #[cfg(not(unix))]
    {
        crossterm::execute!(out, crossterm::event::DisableMouseCapture)
    }
}

/// Returns whether `(code, modifiers)` matches `(binding_code, binding_modifiers)`.
///
/// Ignores `SHIFT` only on non-control, non-space, non-lowercase `KeyCode::Char(_)`
/// bindings (such as `'U'`, `'<'`, `'>'`, `'?'`, where terminals and Kitty alternate-key
/// decoding differ on whether `SHIFT` remains set) and on `KeyCode::BackTab`.
/// Preserves `SHIFT` on `Ctrl+Shift+*`, `Shift+Space`, and lowercase `Char` + `SHIFT`
/// so `Ctrl+Shift+U` never fires `Ctrl+U` and shifted repeats never trigger `Undo`.
pub(crate) fn matches_binding(
    binding_code: KeyCode,
    binding_modifiers: KeyModifiers,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> bool {
    let modifiers = without_backtab_shift(code, modifiers);
    let has_ctrl = binding_modifiers.contains(KeyModifiers::CONTROL)
        || modifiers.contains(KeyModifiers::CONTROL);
    let ignore_shift = !has_ctrl
        && matches!(
            binding_code,
            KeyCode::Char(c) if c != ' ' && !c.is_lowercase()
        );
    let without_shift = |modifiers: KeyModifiers| {
        if ignore_shift {
            modifiers.difference(KeyModifiers::SHIFT)
        } else {
            modifiers
        }
    };

    binding_code == code && without_shift(binding_modifiers) == without_shift(modifiers)
}

/// Resolves a `KeyEvent` against `keymap`.
pub fn action_for(keymap: &[Binding], event: KeyEvent) -> Option<Action> {
    keymap
        .iter()
        .find(|binding| {
            matches_binding(binding.code, binding.modifiers, event.code, event.modifiers)
        })
        .map(|binding| binding.action)
}

/// Groups hinted bindings in declaration order, including each action's directional
/// `counterpart()`, so paired hints stay lit when either direction is available.
pub fn hints(keymap: &[Binding]) -> Vec<(&'static str, Vec<Action>)> {
    let mut grouped: Vec<(&'static str, Vec<Action>)> = Vec::new();

    for binding in keymap {
        let Some(hint) = binding.hint else { continue };
        let index = grouped
            .iter()
            .position(|(shown, _)| *shown == hint)
            .unwrap_or_else(|| {
                grouped.push((hint, Vec::new()));
                grouped.len() - 1
            });

        for action in std::iter::once(binding.action).chain(binding.action.counterpart()) {
            if !grouped[index].1.contains(&action) {
                grouped[index].1.push(action);
            }
        }
    }

    grouped
}

/// Returns the display hint for the default binding of `action`, if any.
pub fn key_for(action: Action) -> Option<&'static str> {
    let keymap = default_keymap();
    hints(&keymap)
        .into_iter()
        .find(|(_, actions)| actions.contains(&action))
        .map(|(key, _)| key)
}

/// Whether `hint` is bound to a key consumed as query text (`Intent::Narrow`) on an inline
/// language cell (`open` indicates whether the match popup is already open).
pub fn shadowed_by_typing(keymap: &[Binding], hint: &str, open: bool) -> bool {
    keymap
        .iter()
        .filter(|binding| binding.hint == Some(hint))
        .any(|binding| {
            matches!(
                crate::app::Intent::of(KeyEvent::new(binding.code, binding.modifiers), open),
                crate::app::Intent::Narrow(_)
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Documented exceptions to R2/R3/R4.
    const DEPARTURES: &[(&str, &str)] = &[
        (
            "U",
            "the inverse of `u`, so case names it rather than the word: R3 says an \
             inverse is the capital of its letter, and \"redo\" has no `U` in it",
        ),
        (
            "x",
            "no word to be the first letter of. `e` is extract and `r` is \
             re-encode; `x` was taken because it is free, short and confusable \
             with nothing -- see the binding",
        ),
        (
            "ctrl+u",
            "readline's kill-to-start, which is not a variation of undo. Every shell \
             binds it and nobody reads it as `u` with a modifier",
        ),
    ];

    fn departure(key: &str) -> bool {
        DEPARTURES
            .iter()
            .any(|(named, reason)| (*named == key) && !reason.is_empty())
    }

    fn bare(keymap: &[Binding], character: char) -> Option<Action> {
        keymap
            .iter()
            .find(|binding| {
                (binding.code == KeyCode::Char(character)) && binding.modifiers.is_empty()
            })
            .map(|binding| binding.action)
    }

    #[test]
    fn a_control_binding_is_a_variation_of_its_own_letter() {
        let keymap = default_keymap();

        for binding in &keymap {
            if !binding.modifiers.contains(KeyModifiers::CONTROL) {
                continue;
            }

            let KeyCode::Char(character) = binding.code else {
                continue;
            };
            let named = format!("ctrl+{character}");

            if departure(&named) {
                continue;
            }

            let varies = binding.action.varies_from().unwrap_or_else(|| {
                panic!(
                    "{named} varies from nothing and is not in DEPARTURES: {:?}",
                    binding.action
                )
            });

            assert_eq!(
                bare(&keymap, character),
                Some(varies),
                "{named} varies from {varies:?}, which is not what bare `{character}` is bound to"
            );
        }
    }

    #[test]
    fn an_inverse_is_the_capital_of_its_own_letter() {
        let keymap = default_keymap();

        for binding in &keymap {
            let Some(inverse) = binding.action.inverse() else {
                continue;
            };
            let KeyCode::Char(character) = binding.code else {
                panic!(
                    "{:?} has an inverse but is not bound to a character",
                    binding.action
                );
            };

            assert!(
                !binding.modifiers.contains(KeyModifiers::CONTROL),
                "{:?} is reached through a modifier, and a modifier is not inversion",
                binding.action
            );

            let other = if character.is_uppercase() {
                character.to_ascii_lowercase()
            } else {
                character.to_ascii_uppercase()
            };

            let bound: Vec<KeyCode> = keymap
                .iter()
                .filter(|candidate| candidate.action == inverse)
                .map(|candidate| candidate.code)
                .collect();

            assert_eq!(
                bound,
                vec![KeyCode::Char(other)],
                "{inverse:?} is the inverse of {:?}, so it belongs on `{other}` and nowhere else",
                binding.action
            );
        }
    }

    #[test]
    fn a_hinted_letter_is_the_first_letter_of_what_the_bar_calls_it() {
        let keymap = default_keymap();

        for binding in &keymap {
            let Some(hint) = binding.hint else { continue };
            let KeyCode::Char(character) = binding.code else {
                continue;
            };

            if binding.modifiers.contains(KeyModifiers::CONTROL) || !character.is_alphabetic() {
                continue;
            }

            if departure(hint) {
                continue;
            }

            let label = binding.action.label();
            assert!(
                label
                    .split(|divider: char| !divider.is_alphanumeric())
                    .any(|word| word
                        .chars()
                        .next()
                        .is_some_and(|first| first.eq_ignore_ascii_case(&character))),
                "`{character}` is labelled {label:?}, no word of which starts with it, and it is not in DEPARTURES"
            );
        }
    }

    #[test]
    fn nothing_is_bound_to_a_control_key_the_terminal_cannot_send() {
        let keymap = default_keymap();

        for character in ['i', 'm'] {
            let bound = keymap.iter().any(|binding| {
                (binding.code == KeyCode::Char(character))
                    && binding.modifiers.contains(KeyModifiers::CONTROL)
            });

            assert!(
                !bound,
                "ctrl+{character} arrives as Tab or Enter, so the binding would never fire"
            );
        }
    }

    #[test]
    fn a_capital_works_whether_or_not_the_terminal_reports_the_shift() {
        let keymap = default_keymap();

        for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('U'), modifiers)),
                Some(Action::Redo),
                "redo, {modifiers:?}"
            );
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('<'), modifiers)),
                Some(Action::Reorder(Direction::Up)),
                "reorder, {modifiers:?}"
            );
        }

        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE)
            ),
            Some(Action::Undo)
        );
        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
            ),
            Some(Action::ClearCell)
        );
    }

    #[test]
    fn shift_tab_cycles_panes_backwards() {
        use crossterm::event::KeyEventKind;

        let keymap = default_keymap();

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::BackTab, modifiers)),
                Some(Action::CyclePane(Direction::Up))
            );
            assert_eq!(
                action_for(
                    &keymap,
                    KeyEvent::new_with_kind(KeyCode::BackTab, modifiers, KeyEventKind::Repeat)
                ),
                Some(Action::CyclePane(Direction::Up)),
                "BackTab with {modifiers:?} and KeyEventKind::Repeat must cycle panes backwards"
            );
        }
        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT | KeyModifiers::ALT),
            ),
            None
        );
    }

    #[test]
    fn repeat_key_events_resolve_identically_to_press() {
        use crossterm::event::KeyEventKind;

        let keymap = default_keymap();

        for code in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Char('k'),
            KeyCode::Char('j'),
            KeyCode::PageUp,
            KeyCode::PageDown,
        ] {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                let press = KeyEvent::new_with_kind(code, modifiers, KeyEventKind::Press);
                let repeat = KeyEvent::new_with_kind(code, modifiers, KeyEventKind::Repeat);

                assert_eq!(
                    action_for(&keymap, repeat),
                    action_for(&keymap, press),
                    "KeyEventKind::Repeat differed from Press for {code:?} with {modifiers:?}"
                );
            }
        }
    }

    #[test]
    fn backtab_matches_binding_with_shift_and_none() {
        assert!(matches_binding(
            KeyCode::BackTab,
            KeyModifiers::NONE,
            KeyCode::BackTab,
            KeyModifiers::SHIFT,
        ));
        assert!(matches_binding(
            KeyCode::BackTab,
            KeyModifiers::NONE,
            KeyCode::BackTab,
            KeyModifiers::NONE,
        ));
        assert!(!matches_binding(
            KeyCode::BackTab,
            KeyModifiers::NONE,
            KeyCode::BackTab,
            KeyModifiers::CONTROL,
        ));
    }

    #[test]
    fn a_plain_arrow_only_ever_moves_the_cursor() {
        let keymap = default_keymap();

        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Some(Action::MoveCursor(Direction::Up))
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)),
            None,
            "nothing should be bound to shift+arrow: the modifier does not survive everywhere"
        );
    }

    #[test]
    fn nothing_is_bound_to_a_character_that_escape_sequences_contain() {
        let keymap = default_keymap();

        for character in ['[', ']', 'O', 'A', 'B', 'C', 'D', ';', '~', '0', '1', '5'] {
            assert_eq!(
                action_for(
                    &keymap,
                    KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)
                ),
                None,
                "{character:?} can arrive as a phantom keypress from a mangled sequence"
            );
        }
    }

    #[test]
    fn reordering_works_whether_or_not_shift_is_reported() {
        let keymap = default_keymap();

        for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('<'), modifiers)),
                Some(Action::Reorder(Direction::Up)),
                "`<` should reorder upwards with modifiers {modifiers:?}"
            );
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('>'), modifiers)),
                Some(Action::Reorder(Direction::Down))
            );
        }
    }

    #[test]
    fn lowercase_j_and_k_do_nothing() {
        let keymap = default_keymap();

        for character in ['h', 'j', 'k', 'J', 'K'] {
            assert_eq!(
                action_for(
                    &keymap,
                    KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)
                ),
                None
            );
        }
    }

    #[test]
    fn modifiers_are_matched_exactly() {
        let keymap = default_keymap();
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;

        assert_eq!(action_for(&keymap, KeyEvent::new(KeyCode::Up, both)), None);
    }

    #[test]
    fn escape_does_not_quit() {
        let keymap = default_keymap();
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            None
        );
    }

    #[test]
    fn an_unbound_key_is_ignored_rather_than_guessed_at() {
        let keymap = default_keymap();
        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)
            ),
            None
        );
    }

    #[test]
    fn every_hint_names_an_action_the_app_knows() {
        let keymap = default_keymap();
        let hints = hints(&keymap);

        assert!(
            hints
                .iter()
                .any(|(_, actions)| actions.contains(&Action::Quit)),
            "quit must be listed"
        );
        assert!(
            hints.len() >= 5,
            "expected the common actions to be hinted, got {hints:?}"
        );
    }

    #[test]
    fn a_hint_covers_both_directions_it_names() {
        let hints = hints(&default_keymap());

        let reorder = hints
            .iter()
            .find(|(hint, _)| hint.contains('<'))
            .expect("a reorder hint");
        assert!(
            reorder.1.contains(&Action::Reorder(Direction::Up))
                && reorder.1.contains(&Action::Reorder(Direction::Down))
        );

        let movement = hints
            .iter()
            .find(|(hint, _)| hint.contains("arrows"))
            .expect("a movement hint");
        assert!(
            movement.1.contains(&Action::MoveCursor(Direction::Up))
                && movement.1.contains(&Action::MoveCursor(Direction::Down))
        );
    }

    #[test]
    fn one_hint_stands_for_every_way_of_changing_focus() {
        let keymap = default_keymap();
        let hints = hints(&keymap);
        let panes: Vec<_> = hints
            .iter()
            .filter(|(hint, _)| *hint == "f/t/p/d")
            .collect();

        assert_eq!(panes.len(), 1, "one grouped hint, not one copy per binding");
        assert!(
            panes[0].1.contains(&Action::CyclePane(Direction::Down)),
            "the hint omitted tab"
        );
        assert!(
            panes[0].1.contains(&Action::CyclePane(Direction::Up)),
            "the hint omitted shift+tab"
        );
        assert!(
            !shadowed_by_typing(&keymap, "f/t/p/d", false)
                && !shadowed_by_typing(&keymap, "f/t/p/d", true),
            "it must survive a cell taking text, because tab does"
        );

        for pane in [Pane::Files, Pane::Tracks, Pane::Properties] {
            assert!(
                keymap
                    .iter()
                    .any(|binding| binding.action == Action::Focus(pane) && binding.hint.is_none()),
                "{pane:?} should be bound and carry no hint of its own"
            );
        }
        assert!(keymap.iter().any(|binding| {
            binding.action == Action::FocusDestination && binding.hint.is_none()
        }));
    }

    #[test]
    fn shift_is_preserved_on_ctrl_space_and_lowercase_bindings() {
        let keymap = default_keymap();

        // Ctrl+Shift+<letter> must not trigger Ctrl+<letter> (e.g. Ctrl+Shift+U != Ctrl+U).
        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            ),
            None
        );
        assert_eq!(
            action_for(
                &keymap,
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            ),
            None
        );
        // Shift+Space must not trigger bare Space.
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Char(' '), KeyModifiers::SHIFT)),
            None
        );
        // Kitty shifted-lowercase repeats (`Char('u'), SHIFT`) must never trigger lowercase `Undo`.
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Char('u'), KeyModifiers::SHIFT)),
            None
        );
        // Shifted symbols / uppercase bindings still work with or without SHIFT.
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT)),
            Some(Action::Redo)
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Char('U'), KeyModifiers::NONE)),
            Some(Action::Redo)
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::Char('<'), KeyModifiers::SHIFT)),
            Some(Action::Reorder(Direction::Up))
        );
        assert_eq!(
            action_for(&keymap, KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
            Some(Action::CyclePane(Direction::Up))
        );
    }

    #[cfg(unix)]
    #[test]
    fn mouse_capture_enables_button_drag_sgr_without_hover_and_disables_all_modes() {
        let mut enabled = Vec::new();
        enable_mouse_capture(&mut enabled).expect("enable mouse capture");
        let enabled_str = String::from_utf8(enabled).expect("utf-8");
        assert!(enabled_str.contains("\x1b[?1000h"), "{enabled_str:?}");
        assert!(enabled_str.contains("\x1b[?1002h"), "{enabled_str:?}");
        assert!(enabled_str.contains("\x1b[?1006h"), "{enabled_str:?}");
        assert!(
            !enabled_str.contains("\x1b[?1003h"),
            "all-motion hover tracking must stay disabled: {enabled_str:?}"
        );

        let mut disabled = Vec::new();
        disable_mouse_capture(&mut disabled).expect("disable mouse capture");
        let disabled_str = String::from_utf8(disabled).expect("utf-8");
        for code in ["?1006l", "?1015l", "?1003l", "?1002l", "?1000l"] {
            assert!(
                disabled_str.contains(code),
                "disable_mouse_capture must reset {code}: {disabled_str:?}"
            );
        }
    }
}
