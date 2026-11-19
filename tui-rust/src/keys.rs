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
//!
//! # The scheme
//!
//! Every binding below carries a good argument for itself. For a long time there
//! was no argument anywhere for the *scheme* those arguments are instances of, so
//! each new verb was decided from scratch and the answers did not have to agree --
//! four different meanings for `ctrl`, two for a capital, and a taxonomy of
//! handovers that was noticed rather than chosen. These are the rules, and each one
//! is enforced somewhere rather than hoped for. A rule with no test is a rule that
//! will be broken; that is how this list came to be needed.
//!
//! **R1. A verb's object is named by the cursor when the verb begins, captured
//! then, and never read again.** A surface that asks what is selected as it commits
//! asks a different question from the one it opened to ask, because the cursor
//! moves while it is open -- a click is an `Action` dispatched straight to the
//! table, and no surface's keys see it. *Enforced:* `app::Mode::anchor`, exhaustive,
//! and one test over every surface. Learned twice as a bug, in the language overlay
//! and the name prompt.
//!
//! **R2. A key is the first letter of the word the screen uses, or the departure is
//! written down.** Non-letter keys -- space, enter, the arrows, tab, `<`, `>` -- are
//! gestures and need no mnemonic. The letter must begin some word of the label, not
//! necessarily the first: `l` for `show log` / `hide log` names the noun, and the
//! other word is which way the key is about to go. *Enforced:* `a_hinted_letter_is_the_first_letter_of_what_the_bar_calls_it`,
//! against a `DEPARTURES` list that must carry a reason. Three departures exist.
//! *Forbids* `i` for a pane labelled Files, and a second-choice letter taken because
//! the first was gone.
//!
//! **R3. Case is inversion. A modifier is not inversion, and a pair is not an
//! inversion.** `u` and `U`. Up and down are a pair -- neither undoes the other --
//! and `Action::counterpart` is where pairs live. *Enforced:* `Action::inverse`,
//! exhaustive, plus `an_inverse_is_the_capital_of_its_own_letter`. *Forbids* `E` for
//! "encode everything" beside `e`.
//!
//! **R4. `ctrl`+letter is the same letter's verb, varied -- never a different
//! verb.** `a` appends onto a file, `ctrl+a` un-appends one. `x` is this row,
//! `ctrl+x` this column. One written exception, `ctrl+u`: readline's
//! kill-to-start, which no shell user reads as undo-with-a-modifier. *Enforced:*
//! `Action::varies_from`, exhaustive, plus
//! `a_control_binding_is_a_variation_of_its_own_letter`. *Forbids* `ctrl+r` for
//! reload -- there is no `r` verb for it to vary -- and forbids `ctrl+i` and
//! `ctrl+m` outright, which the terminal cannot send.
//!
//! **R5. Handover is two questions, and one of the four answers is impossible.**
//! Who reads the file -- a child we wait for, or something we cannot wait for --
//! times what comes back: values, a file the mux reads, or nothing. The reader
//! decides permissions and terminal handling; what comes back decides lifetime.
//! Desktop-and-comes-back does not exist, because there is no exit to wait on, and
//! that is *why* `v` writes read-only. *Decides* that editing tags is `x` on a tags
//! row -- a child, a file kept for the mux, the same cell as chapters -- and needs
//! no new key. Not yet enforced; it wants doing with the tags editor, where one new
//! cell is what proves a taxonomy predicts anything.
//!
//! **R6. One verb, one key. Where the object differs by pane or row kind the key
//! delegates, and the hint says what it would do.** *Enforced:* `App::delegation_of`,
//! exhaustive, read by both `effect_of` and the bar. Two hints lied for months
//! because only the first of those could see the delegation.
//!
//! **R7. The bar is a budget with a rank, not a list with an order.** Where a hint
//! is drawn and whether it survives are different questions; position in this file
//! must never answer the second. *Enforced:* `Action::rank`, exhaustive, and
//! `rank_decides_what_survives_rather_than_position`. *Forbids* what adding `v view`
//! did: pushing `e encode` off a hundred-column bar because `v` sits earlier here.
//!
//! **R8. A verb earns a key here only when the cursor already names its object.**
//! Anything needing a path, free text or a choice from a list belongs to a surface
//! that owns the keyboard and names the act in its own title -- the open box does
//! already. Two corollaries that do real work: a verb that only undoes an automatic
//! act is not a verb (stopping a scan is closing the file), and anything set once
//! per session is a flag or a settings screen. Validation is refusal at the
//! keystroke, as `Typing::accept` does it, never a `check` verb. Not enforceable in
//! code, and saying so is better than inventing machinery for it -- what R2's
//! departures list enforces is that a verb with no legal letter cannot quietly take
//! an illegal one.
//!
//! ## Surfaces that own the keyboard
//!
//! R1-R8 are enforced over `default_keymap`, which governs the three panes.
//! Four surfaces take the keyboard from it -- the open box, the re-encode box,
//! the name prompt and the confirm dialog -- and were governed by nothing. The
//! re-encode box is what that cost: `tab`, `backtab`, `left` and `right` were
//! four synonyms for one toggle, `backtab` was not the inverse of `tab`, `enter`
//! meant "advance" on one row and "start" on another, and the bitrate ladder was
//! walked with `up` and `down` through a list that was never drawn -- so `up`
//! meant fewer kilobits. None of it could be listed, dimmed or tested, because
//! none of it was in a table.
//!
//! These rules cover those surfaces. They are stated because the interaction
//! model may well be rethought later, and a rewrite should have to *repeal* an
//! argument rather than quietly diverge from it again.
//!
//! **S1. A list where the cursor is the answer cannot be walked out of, and
//! anything beside it is not a place to go.** `up` and `down` move within the
//! list and stop at its ends, as they do in every pane. A value that belongs to
//! the chosen row is set in place, with keys the list does not use.
//!
//! Two wrong turns are worth writing down, because both are the obvious design.
//! *One cursor for the whole box*, with the bitrate as the row after the last
//! codec: the codec is chosen **by** where the cursor is, so walking down to
//! reach the rate drags the choice to the bottom -- ask for `libopus`, press
//! down until you arrive, and the job that starts is `libmp3lame`. Then *a key
//! to move between the two*, which fixes that and buys a journey nobody needs to
//! make: the rate is not a second place, it is a property of the row you are on.
//! `up`/`down` pick the codec, `left`/`right` set its rate, and there is nothing
//! in between. *Enforced:* `choosing_a_codec_and_then_its_rate_keeps_the_codec`,
//! which asks what someone wants rather than which key moves what -- the tests
//! that let the first design through checked that `down` reached the row and
//! committed without ever asking which codec came back.
//!
//! **S2. A key means one thing within a surface.** A key whose meaning depends on
//! where the cursor is, is two keys wearing one label. The tell is a footer that
//! rewords itself: `enter` read "advance" on one row and "start" on another.
//! *Enforced:* `enter_starts_the_job_and_only_that`.
//!
//! **S3. A value drawn along a line is changed along that line.** `left` and
//! `right`, and the values it moves between are on screen. Drawing one value and
//! moving through the rest with `up` and `down` is a list nobody can see -- and
//! since the rungs run smallest-first, `up` meant *fewer* kilobits.
//! *Enforced:* `the_bitrate_field_steps_through_the_ladder` and
//! `the_bitrate_ladder_holds_its_columns`, the second because a control that
//! shifts under the hand is its own defect.
//!
//! **S4. Esc backs out of a surface; `q` quits from normal navigation.** A surface
//! that owns the keyboard may need to accept `q` as text, and one extra `esc`
//! before quitting is clearer than a second, hidden quit command. `ctrl+q` is not
//! a TUI convention and is traditionally terminal flow control, so it is not a
//! binding here.
//!
//! **S5. Bindings live in a table, never in a `match`.** The reason this file
//! opens with: a binding inside a `match` cannot be listed, dimmed, tested or
//! changed, and its footer becomes a second list maintained by hand. *Enforced:*
//! `app::ENCODE_KEYS`, from which the box's footer is generated, and by the
//! prompt and confirmation tables. The open box has not had this treatment yet.
//!
//! Where the next few go, so they are not decided twice: **attach** is `ctrl+a`
//! *inside* the open box (R2 says the letter is taken, R8 says it needs a path, R4
//! says a control key is how a box switches act); **save** is `s`, opening the same
//! box when there is no path yet; **reload** is `r`; **jobs** is `j`, free since
//! reorder moved; **tags** is `x` on a tags row; **viewing a subtitle** is `v`, with
//! the reader chosen by the object rather than the key.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{Action, Direction, Pane, Side};

/// One binding. `hint` is what the status bar shows.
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

/// The default keymap.
///
/// Arrows move and cross between panes at an edge; `<` and `>` reorder; f, t and p
/// jump straight to a pane.
///
/// No binding depends on a modifier surviving *on an arrow key*: measurement with
/// --keys on Terminal.app showed shift stripped, ctrl taken by the system, and
/// alt decomposed into the literal bytes of its own escape sequence. Shift on a
/// letter is delivered normally.
pub fn default_keymap() -> Vec<Binding> {
    vec![
        plain(
            KeyCode::Up,
            Action::MoveCursor(Direction::Up),
            Some("arrows"),
        ),
        plain(KeyCode::Down, Action::MoveCursor(Direction::Down), None),
        // Arrows belong to form fields in the Properties pane. Paging belongs
        // to the document around them, so long facts and tags remain fully
        // keyboard-scrollable without making labels pretend to be controls.
        plain(
            KeyCode::PageUp,
            Action::ScrollPage(Direction::Up),
            Some("pgup/dn"),
        ),
        plain(KeyCode::PageDown, Action::ScrollPage(Direction::Down), None),
        // One entry for every way of changing focus, and it names the letters
        // rather than tab. Two entries said the same thing twice in a bar that is
        // short of columns, and of the two ways to say it the letters are worth
        // the room: tab is the key a reader tries unprompted in any program with
        // panes, while `f`/`t`/`p`/`d` are this program's and are guessed by
        // nobody. Tab still cycles, unadvertised, as backtab always has.
        //
        // The hint still hangs on *this* binding rather than on the three
        // letters, and that is what keeps it lit. A hint is dimmed when a bare
        // letter carrying it is shadowed by a cell taking text -- so hung on the
        // letters it would go dark while all four keys still worked. `shadowed_by_typing`
        // asks which binding carries the text, not what the text says, so tab
        // holding it is what makes the entry honest about being available.
        plain(
            KeyCode::Tab,
            Action::CyclePane(Direction::Down),
            Some("f/t/p/d"),
        ),
        plain(KeyCode::BackTab, Action::CyclePane(Direction::Up), None),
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
        // Angle brackets need shift, and shift on a character is carried by the
        // character -- `action_for` ignores the flag for every `Char`, which is what
        // makes one binding enough on terminals that report it and terminals that
        // do not. This is a default rather than a decision: the table is data, and
        // the keymap becomes configurable with the layout config.
        //
        // These were `shift+K` and `shift+J` for a while, and the paragraphs above
        // are the argument that was written for `<`/`>` before that. Three things
        // brought it back. A capital is where an *inverse* belongs -- `u`/`U` -- and
        // reorder up and down are a pair rather than a verb and its undoing, so the
        // case was saying the wrong thing about them. `K` is not the first letter of
        // "reorder", so it could not be justified as a mnemonic either. And J and K
        // are the two letters `h/j/k/l` motions would want, which the keymap had
        // promised to keep free while spending them.
        plain(
            KeyCode::Char('<'),
            Action::Reorder(Direction::Up),
            Some("< >"),
        ),
        plain(KeyCode::Char('>'), Action::Reorder(Direction::Down), None),
        // Jump straight to a pane. Stepping there with arrows already works, so
        // these are for going directly, and a letter cannot be intercepted.
        // One letter per pane, named after the pane -- `f` for files, and not `i`
        // for input: the pane is called Files, the screen says "file", and the
        // terminology table in the README says that is the word. A key named after
        // a word nothing on screen uses is a key you have to be told about.
        //
        // No hint of their own: `f/t/p/d focus` above names them. Unhinted is
        // not undocumented -- the same arrangement Left/Right and BackTab have,
        // where a visible hint spells the key out even though the binding carries
        // nothing.
        plain(KeyCode::Char('f'), Action::Focus(Pane::Files), None),
        plain(KeyCode::Char('t'), Action::Focus(Pane::Tracks), None),
        plain(KeyCode::Char('p'), Action::Focus(Pane::Properties), None),
        plain(KeyCode::Char('d'), Action::FocusDestination, None),
        // No binding for keeping or dropping every tags row at once, though the
        // action exists: `space` on the tags captions row does it, because the
        // tick under the cursor there *is* the keep-or-drop-all tick. A second
        // key for a control already on screen spent a hint on saying twice what
        // the obvious gesture says once.
        // u and U rather than ctrl+z: in a terminal that is SIGTSTP, and raw
        // mode hands it to us instead of suspending -- so binding it would take
        // away something a terminal program is expected to do. ctrl+r stays free
        // for reloading.
        // Two hints, not one. "u/U" was a single entry covering both actions, so
        // it stayed lit whenever *either* was available -- which after undoing
        // everything meant an "undo" that could not undo. A hint that has to
        // stand for two answers cannot give either.
        plain(KeyCode::Char('u'), Action::Undo, Some("u")),
        plain(KeyCode::Char('U'), Action::Redo, Some("U")),
        // Right steps out of the table into the details, left steps back. The
        // pane is literally to the right, and this is the same rule the vertical
        // arrows already follow: you cross a pane boundary at its edge.
        // No hint of its own. The arrows are one control: up and down walk the
        // rows, left and right walk the cells and step into the pane beside
        // them, and two entries in the status line for one pair of keys spent
        // room saying twice what "arrows move" says once.
        plain(KeyCode::Right, Action::CrossPane(Side::Right), None),
        plain(KeyCode::Left, Action::CrossPane(Side::Left), None),
        plain(KeyCode::Char(' '), Action::ToggleCopy, Some("space")),
        plain(KeyCode::Enter, Action::Edit, Some("enter")),
        // `o` is open, as every editor has it. The output uses `d` for
        // destination: it is where the result is written, and "open" is the
        // more frequent act by far.
        plain(KeyCode::Char('o'), Action::Open, Some("o")),
        // A configuration snapshot uses the same path box as opening, with its
        // act named in the title. The key is the verb the screen uses.
        plain(KeyCode::Char('s'), Action::Save, Some("s")),
        // Beside it, and present only while the cursor is on a file -- which is
        // the whole of how the two are told apart. Adding puts a file *next to* the
        // others; appending concatenates it *onto* one, and that needs a target.
        // A key whose target exists only in one pane has nothing to say in the
        // other panes, and the box it opens names what it will append to rather
        // than leaving it to be inferred.
        plain(KeyCode::Char('a'), Action::Append, Some("a")),
        // In the files pane, beside `a`: `a` appends something onto this file, and
        // ctrl+a undoes that relationship for the file itself. Cousins, and the
        // modifier is what keeps them apart -- the letter is the same because the
        // word is.
        //
        // `ctrl+a` and not `A`: shift+a reads as append with emphasis, which is the
        // confusion this pair exists to avoid. See todo.txt on the keyspace, which
        // also records that attachments must not take this key now.
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('a'),
            Action::ToggleAppended,
            Some("ctrl+a"),
        ),
        // The row under the cursor, in $EDITOR: every property it can carry, not
        // the five the table has columns for. `x` because it is free, short, and
        // next to nothing it could be confused with -- `e` is encode.
        //
        // No prefix and no mode. A prefix key that is also a command has to guess
        // when you have stopped typing, and the alternative -- reading the key
        // *release* -- is not available: ordinary terminal input has no key-up,
        // and only kitty-protocol terminals report one. A gesture built on it
        // would work here and silently not somewhere else.
        plain(KeyCode::Char('x'), Action::EditRow, Some("x")),
        // Its column instead: one property, down every row that has it. The
        // modifier is what separates the two, as it does for a/ctrl+a, and the
        // pair really is one idea in two extents -- this row, or this column.
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('x'),
            Action::EditColumn,
            Some("ctrl+x"),
        ),
        // The third handover, and the only one that is one-way: an attachment
        // written out and given to whatever the desktop opens it with. Not beside
        // `x` because it is not an edit -- nothing comes back, which is why the
        // file it writes is read-only.
        //
        // Dark on every row but an attachment, and dark on all of them where there
        // is no desktop to hand a file to: over SSH the launcher would open it on
        // the machine running this and report success.
        plain(KeyCode::Char('v'), Action::View, Some("v")),
        plain(KeyCode::Char('m'), Action::Mux, Some("m")),
        // Beside it, because it is the other thing that runs a process and
        // writes a file. Dark on every row but an audio one, and dark
        // altogether when there is no ffmpeg to run.
        plain(KeyCode::Char('e'), Action::Encode, Some("e")),
        // Kill-to-start, as readline has it. ctrl+backspace would be the other
        // obvious choice and cannot be relied on: Terminal.app sends the same
        // byte for it as for plain backspace, so the two are indistinguishable
        // by the time they reach us.
        // One key, and in the files pane it closes the file instead. Not a
        // second meaning bolted on: ctrl+u means "get rid of what is here", and
        // in a pane of files what is here is a file. The two can never both
        // apply -- a file row has no cell -- so the action delegates rather
        // than the keymap branching, which is how `space` already reaches the
        // keep-or-drop-all tick.
        with(
            KeyModifiers::CONTROL,
            KeyCode::Char('u'),
            Action::ClearCell,
            Some("ctrl+u"),
        ),
        plain(KeyCode::Char('q'), Action::Quit, Some("q")),
        // `l` opens the log and closes it again.
        plain(KeyCode::Char('l'), Action::CycleLog, Some("l")),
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
    // A character carries its shift in the character itself, and terminals differ
    // on whether they set the flag as well -- Terminal.app does. Comparing the flag
    // too is counting the same thing twice, and left a binding dead on half the
    // terminals in the world.
    //
    // K and J were bound twice to work around it, with a comment explaining why;
    // U was added later, bound once, and simply did not work. A trap that has to
    // be remembered at every binding is a trap in the matcher.
    //
    // Every character, not just the capitals, which is what this said until the
    // reorder keys moved to `<` and `>`. Those need shift on most layouts, exactly
    // as a capital does, and `'<'.is_uppercase()` is false -- so the narrower rule
    // would have left them dead on the terminals that report the flag, which is the
    // very defect it was written to fix. There is nothing to lose by widening it:
    // shift+a and A are the same event, so no binding can want to tell them apart.
    let ignore_shift = matches!(event.code, KeyCode::Char(_));
    let without_shift = |modifiers: KeyModifiers| {
        if ignore_shift {
            modifiers.difference(KeyModifiers::SHIFT)
        } else {
            modifiers
        }
    };

    keymap
        .iter()
        .find(|binding| {
            binding.code == event.code
                && without_shift(binding.modifiers) == without_shift(event.modifiers)
        })
        .map(|binding| binding.action)
}

/// The bindings worth showing, in order, each with every action it labels.
///
/// Bindings with the same displayed hint form one group, and each action also
/// contributes the counterpart its type supplies: `Reorder(Up)` knows its
/// opposite is `Reorder(Down)`. Thus both a directional pair and a label
/// such as `< >` are available when any key they visibly name is available.
///
/// The earlier shape, `(hint, Action)` with the directions as separate variants,
/// is what let "reorder" grey out on the first track: up was impossible, down
/// was fine, and the hint only knew about up.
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

/// Whether this hint's key stops working while a cell is taking text.
///
/// A *bare* lower-case letter is a letter there. The hint has to say so, or the
/// bar goes on advertising `i` for the input pane at the moment `i` types an i
/// -- which is worse than not advertising it, because it is wrong rather than
/// missing.
///
/// A modifier can make a letter a command instead of text. `ctrl+u` clears a
/// cell, and this function used to ignore the modifier: it read
/// `KeyCode::Char('u')` off the `ctrl+u`
/// binding and dimmed a hint for a key that works perfectly well there. The
/// modifiers are half of what identifies a binding, and every reader has to use
/// both halves.
pub fn shadowed_by_typing(keymap: &[Binding], hint: &str) -> bool {
    keymap
        .iter()
        .filter(|binding| binding.hint == Some(hint))
        .any(|binding| {
            binding.modifiers.is_empty()
                && matches!(binding.code, KeyCode::Char(character)
                    if !character.is_uppercase() && crate::app::takes_a_language_character(character))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bindings that do not follow a rule, each with the reason it does not.
    ///
    /// The list is the point. A key may depart -- three do -- but the departure has
    /// to be written down beside the key, so the next person to want a letter reads
    /// what was already decided instead of deciding it again. An empty list would be
    /// a stricter rule than this program can keep; an unwritten departure is how the
    /// keymap got here.
    const DEPARTURES: &[(&str, &str)] = &[
        (
            "U",
            "the inverse of `u`, so case names it rather than the word: R3 says an \
             inverse is the capital of its letter, and \"redo\" has no `U` in it",
        ),
        (
            "x",
            "no word to be the first letter of. `e` is encode and `r` reads as \
             reload; `x` was taken because it is free, short and confusable with \
             nothing -- see the binding",
        ),
        (
            "ctrl+u",
            "readline's kill-to-start, which is not a variation of undo. Every shell \
             binds it and nobody reads it as `u` with a modifier",
        ),
        (
            "a",
            "inside the re-encode box only, where it widens the encoder list and \
             then narrows it again -- so it is the first letter of \"all codecs\" \
             one way and of nothing at all the other, where the word is \
             \"shortlist\". A \
             second letter for the second direction would break R6 instead, and the \
             box has no `a` verb of its own for this to collide with. See \
             `app::ENCODE_KEYS`",
        ),
    ];

    fn departure(key: &str) -> bool {
        DEPARTURES
            .iter()
            .any(|(named, reason)| (*named == key) && !reason.is_empty())
    }

    /// What a bare character is bound to, if anything.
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
        // R4. `a` appends and `ctrl+a` un-appends; `x` is this row and `ctrl+x` this
        // column. A control key
        // that means an unrelated verb is a second keyspace nobody can predict, so
        // it has to name the plain letter it varies -- or say why it does not.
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
        // R3. Case is inversion, and nothing else is: a modifier does not invert,
        // and a capital whose lower case is an unrelated verb is a coincidence
        // waiting to mislead.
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

            // The inverse is bound to the same letter in the other case, and to
            // nothing else.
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
        // R2. A key named after a word nothing on screen uses is a key you have to
        // be told about. Checked on the hinted bindings, because the hint and its
        // label are what a reader sees -- `f`/`t`/`p` carry no hint of their own and
        // are named after the panes they jump to, which the bar says in the text of
        // tab's entry.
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

            // Any word of the label, not only the first. A two-word label whose
            // first word is the direction -- `show log`, `hide log` -- still
            // names the key after something on screen, which is the whole of
            // what R2 asks. It stays a real constraint: `i` for a pane called
            // Files matches no word of it either.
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
        // ctrl+i and ctrl+m do not exist as far as a terminal is concerned. Ctrl
        // with a letter sends the letter minus 0x40, so `I` (0x49) becomes 0x09 --
        // which is Tab -- and `M` (0x4D) becomes 0x0D, which is Enter. crossterm
        // reads those two bytes as `Tab` and `Enter` with no modifier
        // (event/sys/unix/parse.rs: the `b'\r'` and `b'\t'` arms sit above the
        // `\x01..=\x1A` one and win), so a binding on either compiles, reads
        // correctly in the table above, and can never fire.
        //
        // Only the kitty keyboard protocol can tell them apart. This asks for it
        // (`request_unambiguous_keys`) and must not depend on it, because most
        // terminals do not answer.
        //
        // ctrl+j and ctrl+h are fine, and for a reason worth knowing: raw mode is
        // what saves ctrl+j, since crossterm maps `\n` to Enter only when raw mode
        // is off.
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
        // The capital already carries the shift; whether the flag comes with it
        // is a property of the terminal. Terminal.app sets it, others do not,
        // and an exact comparison leaves the key dead on one of them.
        //
        // K and J were bound twice to dodge this, with a comment saying why. U
        // was added later, bound once, and did nothing at all -- which is what a
        // trap that must be remembered at every binding eventually costs.
        let keymap = default_keymap();

        for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('U'), modifiers)),
                Some(Action::Redo),
                "redo, {modifiers:?}"
            );
            // The same argument for a character that is not a letter: `<` needs
            // shift as surely as a capital does, and `'<'.is_uppercase()` is false --
            // so a rule that only ignored the flag for capitals would leave the
            // reorder keys dead on the terminals that report it.
            assert_eq!(
                action_for(&keymap, KeyEvent::new(KeyCode::Char('<'), modifiers)),
                Some(Action::Reorder(Direction::Up)),
                "reorder, {modifiers:?}"
            );
        }

        // Lower case still needs its modifiers to match exactly, or ctrl+u would
        // be indistinguishable from u.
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
    fn a_plain_arrow_only_ever_moves_the_cursor() {
        // Measured: some terminals strip shift from an arrow entirely, so a
        // shift+arrow binding would fire on every plain arrow press. Nothing may
        // depend on the modifier surviving.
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
        // A malformed alt+arrow arrives as Esc followed by the literal characters
        // of its own escape sequence, so a binding on any of them fires by
        // accident. Measured, not theoretical: alt+up produced Esc, '[', 'A'.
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
        // `<` and `>` need shift on most layouts, and whether the flag arrives with
        // them varies by terminal. One binding each, because the matcher ignores the
        // flag for every character -- the shift is already in the character.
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
        // Reorder moved to `<`/`>`, which freed `h j k l` -- the letters motions
        // would want, and which `todo.txt` had promised to keep free while
        // `shift+K/J` was spending two of them. `l` has since gone to the log, on
        // purpose and with the promise amended to match. The other three are the
        // ones a motion scheme cannot do without, and they are still free.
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
        // The bar is generated from the keymap, so a hint cannot describe a key
        // that does nothing.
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
        // "< >" and "↑↓" each label two opposite actions. If a hint only
        // knew about the first, it would grey out at the top of a list where
        // going up is impossible but going down is not.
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
        // Both directions of tab, and nothing else: the four letters ride along in
        // the *text* rather than in the group.
        //
        // That is deliberate and it is what keeps the entry honest. A hint is
        // dimmed when any bare letter it names is shadowed by a cell taking text,
        // so grouping f/t/p in would dim it while tab still cycled -- the mirror of
        // the defect that split `u/U` apart. Availability answers for tab, which
        // works everywhere.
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
            !shadowed_by_typing(&keymap, "f/t/p/d"),
            "it must survive a cell taking text, because tab does"
        );

        // The letters are bound, and hinted by that text rather than by a group of
        // their own. Unhinted is not unbound.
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
}
