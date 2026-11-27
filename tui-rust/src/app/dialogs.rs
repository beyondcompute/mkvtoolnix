use crate::command::Request;

use super::surface::{SurfaceBinding, find_surface_action, surface_keys_row, surface_plain};
use super::{App, Direction, Mode};

/// Actions inside the confirmation dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    Yes,
    No,
    Step(bool),
    Cycle(bool),
    Activate,
}

const CONFIRM_KEYS: &[SurfaceBinding<ConfirmAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Left,
        ConfirmAction::Step(false),
        Some("arrows"),
    ),
    surface_plain(crossterm::event::KeyCode::Right, ConfirmAction::Step(true), None),
    surface_plain(crossterm::event::KeyCode::Tab, ConfirmAction::Cycle(true), None),
    surface_plain(
        crossterm::event::KeyCode::BackTab,
        ConfirmAction::Cycle(false),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::Enter,
        ConfirmAction::Activate,
        Some("enter"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        ConfirmAction::No,
        Some("esc"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Char('y'),
        ConfirmAction::Yes,
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Char('Y'), ConfirmAction::Yes, None),
    surface_plain(
        crossterm::event::KeyCode::Char('n'),
        ConfirmAction::No,
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Char('N'), ConfirmAction::No, None),
];

pub fn confirm_keys_row(chosen: bool) -> String {
    surface_keys_row(CONFIRM_KEYS, |action| match action {
        ConfirmAction::Step(false) => Some("choose"),
        ConfirmAction::Activate if chosen => Some("confirm"),
        ConfirmAction::No => Some("cancel"),
        _ => None,
    })
}

/// Actions inside the `?` keyboard reference overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpAction {
    Close,
    Scroll(Direction),
    Page(Direction),
    Jump(bool),
}

const HELP_KEYS: &[SurfaceBinding<HelpAction>] = &[
    surface_plain(
        crossterm::event::KeyCode::Up,
        HelpAction::Scroll(Direction::Up),
        Some("arrows"),
    ),
    surface_plain(
        crossterm::event::KeyCode::Down,
        HelpAction::Scroll(Direction::Down),
        None,
    ),
    surface_plain(
        crossterm::event::KeyCode::PageUp,
        HelpAction::Page(Direction::Up),
        Some("pgup/dn"),
    ),
    surface_plain(
        crossterm::event::KeyCode::PageDown,
        HelpAction::Page(Direction::Down),
        None,
    ),
    surface_plain(crossterm::event::KeyCode::Home, HelpAction::Jump(false), None),
    surface_plain(crossterm::event::KeyCode::End, HelpAction::Jump(true), None),
    surface_plain(
        crossterm::event::KeyCode::Esc,
        HelpAction::Close,
        Some("esc / ?"),
    ),
    surface_plain(crossterm::event::KeyCode::Char('?'), HelpAction::Close, None),
    surface_plain(crossterm::event::KeyCode::Char('q'), HelpAction::Close, None),
];

pub fn help_keys_row(scrollable: bool) -> String {
    surface_keys_row(HELP_KEYS, |action| match action {
        HelpAction::Scroll(Direction::Up) if scrollable => Some("scroll"),
        HelpAction::Page(Direction::Up) if scrollable => Some("page"),
        HelpAction::Close => Some("close"),
        _ => None,
    })
}

/// Scroll state for the `?` keyboard reference overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Help {
    scroll: usize,
    page: usize,
    max_scroll: usize,
}

impl Help {
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    fn set_viewport(&mut self, rows: usize, max_scroll: usize) {
        self.page = rows.max(1);
        self.max_scroll = max_scroll;
        self.scroll = self.scroll.min(max_scroll);
    }

    fn step(&mut self, direction: Direction, lines: usize) {
        self.scroll = match direction {
            Direction::Up => self.scroll.saturating_sub(lines),
            Direction::Down => self.scroll.saturating_add(lines).min(self.max_scroll),
        };
    }

    fn jump(&mut self, end: bool) {
        self.scroll = if end { self.max_scroll } else { 0 };
    }
}

/// Binary confirmation dialog carrying the `Request` to run on `"yes"`.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    pub(super) question: String,
    pub(super) then: Request,
    /// Selected answer (`None` until an arrow/Tab key explicitly highlights a button).
    pub(super) chosen: Option<bool>,
    /// Optional mode restored when cancelling (`No`/`Esc`) instead of returning to browsing.
    pub(super) on_cancel: Option<Box<Mode>>,
}

impl Confirm {
    pub fn question(&self) -> &str {
        &self.question
    }

    pub fn chosen(&self) -> Option<bool> {
        self.chosen
    }

    fn step(&mut self, right: bool) {
        self.chosen = Some(match (self.chosen, right) {
            (None, true) => true,
            (None, false) => false,
            (Some(_), right) => !right,
        });
    }

    fn cycle(&mut self, forwards: bool) {
        self.chosen = Some(match self.chosen {
            None => forwards,
            Some(chosen) => !chosen,
        });
    }
}

impl App {
    pub fn confirm_incomplete_mux(&mut self, overwrite: bool, detail: Option<String>) {
        let question = match detail.filter(|text| !text.trim().is_empty()) {
            Some(detail) => format!("{detail} Recover the available data?"),
            None => "An input may be incomplete. Recover the available data?".to_owned(),
        };
        self.mode = Mode::Confirming(Confirm {
            question,
            then: Request::Mux {
                overwrite,
                allow_incomplete: true,
            },
            chosen: None,
            on_cancel: None,
        });
    }

    pub fn answer(&mut self, yes: bool) -> Option<Request> {
        let Mode::Confirming(confirm) = std::mem::take(&mut self.mode) else {
            return None;
        };

        if yes {
            Some(confirm.then)
        } else {
            if let Some(previous) = confirm.on_cancel {
                self.mode = *previous;
            }
            None
        }
    }

    pub fn key_in_help(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) {
        let Mode::Help(help) = &mut self.mode else {
            return;
        };
        let Some(action) = find_surface_action(HELP_KEYS, key, modifiers, |_| true) else {
            return;
        };
        match action {
            HelpAction::Close => self.mode = Mode::Browsing,
            HelpAction::Scroll(direction) => help.step(direction, 1),
            HelpAction::Page(direction) => {
                let page = help.page.max(1);
                help.step(direction, page);
            }
            HelpAction::Jump(end) => help.jump(end),
        }
    }

    pub fn set_help_viewport(&mut self, rows: usize, max_scroll: usize) {
        if let Mode::Help(help) = &mut self.mode {
            help.set_viewport(rows, max_scroll);
        }
    }

    pub fn scroll_help(&mut self, direction: Direction, lines: usize) {
        if let Mode::Help(help) = &mut self.mode {
            help.step(direction, lines);
        }
    }

    pub fn close_help(&mut self) {
        if matches!(self.mode, Mode::Help(_)) {
            self.mode = Mode::Browsing;
        }
    }

    pub fn key_in_confirm(
        &mut self,
        key: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Request> {
        self.mode.confirming()?;
        let action = find_surface_action(CONFIRM_KEYS, key, modifiers, |_| true)?;

        match action {
            ConfirmAction::Yes => self.answer(true),
            ConfirmAction::No => self.answer(false),
            ConfirmAction::Step(right) => {
                if let Mode::Confirming(confirm) = &mut self.mode {
                    confirm.step(right);
                }
                None
            }
            ConfirmAction::Cycle(forwards) => {
                if let Mode::Confirming(confirm) = &mut self.mode {
                    confirm.cycle(forwards);
                }
                None
            }
            ConfirmAction::Activate => self
                .mode
                .confirming()
                .and_then(Confirm::chosen)
                .and_then(|yes| self.answer(yes)),
        }
    }
}
