//! The cover art dialog and its keyboard interaction.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::{SurfaceBinding, find_surface_action, surface_keys_row, surface_plain};
use crate::cover_art::{Choice, CoverArt, ImageId, Slot};
use crate::layout::Layout;
use crate::theme::{CursorState, Theme};

use super::{display_width, elide_end, elide_middle, fit, path_box};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoverAction {
    Move(bool),
    JumpHome,
    JumpEnd,
    Activate,
    Back,
}

const COVER_KEYS: &[SurfaceBinding<CoverAction>] = &[
    surface_plain(KeyCode::Up, CoverAction::Move(false), Some("arrows")),
    surface_plain(KeyCode::Down, CoverAction::Move(true), None),
    surface_plain(KeyCode::Tab, CoverAction::Move(true), None),
    surface_plain(KeyCode::BackTab, CoverAction::Move(false), None),
    surface_plain(KeyCode::Home, CoverAction::JumpHome, None),
    surface_plain(KeyCode::End, CoverAction::JumpEnd, None),
    surface_plain(KeyCode::Enter, CoverAction::Activate, Some("enter")),
    surface_plain(KeyCode::Esc, CoverAction::Back, Some("esc")),
];

fn cover_keys_row(focus: &Focus, ready: bool) -> String {
    surface_keys_row(COVER_KEYS, |action| match (focus, action) {
        (_, CoverAction::Move(false)) => Some("move"),
        (_, CoverAction::Move(true) | CoverAction::JumpHome | CoverAction::JumpEnd) => None,
        (Focus::Form(Control::Apply), CoverAction::Activate) if ready => Some("apply"),
        (Focus::Form(Control::Apply), CoverAction::Activate) => None,
        (Focus::Form(Control::Selector(_)), CoverAction::Activate) => Some("select"),
        (Focus::Choosing { .. }, CoverAction::Activate) => Some("choose"),
        (Focus::Form(_), CoverAction::Back) => Some("cancel"),
        (Focus::Choosing { .. }, CoverAction::Back) => Some("back"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Selector(Slot),
    Apply,
}

const CONTROLS: [Control; 5] = [
    Control::Selector(Slot::Poster),
    Control::Selector(Slot::SmallPoster),
    Control::Selector(Slot::Landscape),
    Control::Selector(Slot::SmallLandscape),
    Control::Apply,
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Focus {
    Form(Control),
    Choosing { slot: Slot, cursor: usize },
}

pub enum Outcome {
    Continue,
    OpenImage,
    Apply(CoverArt),
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Choice(Choice),
    OpenImage,
}

pub struct Image<'a> {
    pub id: ImageId,
    pub name: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    draft: CoverArt,
    focus: Focus,
}

impl Dialog {
    pub fn open(current: CoverArt, image: ImageId) -> Self {
        let draft = if current.slot_of(image).is_some() {
            current
        } else {
            current
                .choose(Slot::Poster, Choice::Attached(image))
                .expect("an unused image can be assigned as poster")
        };

        Self {
            draft,
            focus: Focus::Form(Control::Apply),
        }
    }

    pub fn draft(&self) -> CoverArt {
        self.draft
    }

    pub fn at_apply(&self) -> bool {
        matches!(self.focus, Focus::Form(Control::Apply))
    }

    fn choices(&self, slot: Slot, images: &[Image<'_>]) -> Vec<Entry> {
        [Choice::None, Choice::Generate]
            .into_iter()
            .chain(images.iter().map(|image| Choice::Attached(image.id)))
            .filter(|&choice| self.draft.choose(slot, choice).is_some())
            .map(Entry::Choice)
            .chain([Entry::OpenImage])
            .collect()
    }

    pub fn assign_opened_image(&mut self, image: ImageId) -> bool {
        let Focus::Choosing { slot, .. } = self.focus else {
            return false;
        };
        self.choose(slot, Choice::Attached(image))
    }

    fn choose(&mut self, slot: Slot, choice: Choice) -> bool {
        let Some(draft) = self.draft.choose(slot, choice) else {
            return false;
        };
        self.draft = draft;
        self.focus = Focus::Form(Control::Selector(slot));
        true
    }

    pub fn key(&mut self, key: KeyCode, modifiers: KeyModifiers, images: &[Image<'_>]) -> Outcome {
        let Some(action) = find_surface_action(COVER_KEYS, key, modifiers, |_| true) else {
            return Outcome::Continue;
        };

        match self.focus {
            Focus::Form(control) => match action {
                CoverAction::Back => return Outcome::Cancel,
                CoverAction::Activate => match control {
                    Control::Apply => return Outcome::Apply(self.draft),
                    Control::Selector(slot) => {
                        let cursor = self
                            .choices(slot, images)
                            .iter()
                            .position(|&entry| entry == Entry::Choice(self.draft.choice(slot)))
                            .unwrap_or(0);
                        self.focus = Focus::Choosing { slot, cursor };
                    }
                },
                CoverAction::Move(down) => {
                    let at = CONTROLS.iter().position(|&item| item == control).unwrap();
                    let step = if down { 1 } else { CONTROLS.len() - 1 };
                    self.focus = Focus::Form(CONTROLS[(at + step) % CONTROLS.len()]);
                }
                CoverAction::JumpHome => {
                    self.focus = Focus::Form(CONTROLS[0]);
                }
                CoverAction::JumpEnd => {
                    self.focus = Focus::Form(*CONTROLS.last().unwrap());
                }
            },
            Focus::Choosing { slot, cursor } => {
                let choices = self.choices(slot, images);
                match action {
                    CoverAction::Back => self.focus = Focus::Form(Control::Selector(slot)),
                    CoverAction::Activate => match choices.get(cursor) {
                        Some(Entry::Choice(choice)) => {
                            self.choose(slot, *choice);
                        }
                        Some(Entry::OpenImage) => return Outcome::OpenImage,
                        None => {}
                    },
                    CoverAction::JumpHome => {
                        self.focus = Focus::Choosing { slot, cursor: 0 };
                    }
                    CoverAction::JumpEnd => {
                        self.focus = Focus::Choosing {
                            slot,
                            cursor: choices.len().saturating_sub(1),
                        };
                    }
                    CoverAction::Move(down) => {
                        let cursor = if down {
                            cursor.saturating_add(1).min(choices.len().saturating_sub(1))
                        } else {
                            cursor.saturating_sub(1)
                        };
                        self.focus = Focus::Choosing { slot, cursor };
                    }
                }
            }
        }
        Outcome::Continue
    }
}

fn choice_label<'a>(slot: Slot, choice: Choice, images: &[Image<'a>]) -> &'a str {
    match choice {
        Choice::None => "None",
        Choice::Attached(id) => {
            images
                .iter()
                .find(|image| image.id == id)
                .expect("an assigned image is in the dialog's catalog")
                .name
        }
        Choice::Generate => match slot {
            Slot::SmallPoster => "Generate from poster",
            Slot::SmallLandscape => "Generate from landscape",
            Slot::Poster | Slot::Landscape => unreachable!("generation is a small-slot choice"),
        },
    }
}

pub struct View<'a> {
    pub dialog: &'a Dialog,
    pub images: &'a [Image<'a>],
    pub output_names: &'a [Option<String>; 4],
    pub renames: &'a [(String, String)],
    pub theme: &'a Theme,
    pub layout: &'a Layout,
    pub error: Option<&'a str>,
    pub ready: bool,
}

fn selection_highlight(theme: &Theme) -> Style {
    theme.active_control()
}

fn special_option(theme: &Theme, base: Style, focused: bool) -> Style {
    let style = if focused {
        base
    } else {
        base.patch(theme.accent())
    };
    style.add_modifier(Modifier::BOLD | Modifier::ITALIC)
}

fn selector_line(
    theme: &Theme,
    slot: Slot,
    choice: Choice,
    label: &str,
    size: (usize, usize),
    focused: bool,
) -> Line<'static> {
    let (label_width, field_width) = size;
    let chrome = if focused {
        selection_highlight(theme)
    } else {
        theme.editable_cell(CursorState::None)
    };
    let value = match choice {
        Choice::None => theme.empty_control_value(focused),
        Choice::Generate => special_option(theme, chrome, focused),
        Choice::Attached(_) => chrome,
    };
    let marker = if choice == Choice::Generate {
        "↻ "
    } else {
        "  "
    };
    let control_text = format!("{marker}{}", fit(label, field_width.saturating_sub(6)));
    Line::from(vec![
        Span::styled(
            fit(&format!(" {}", slot.label()), label_width),
            theme.normal(),
        ),
        Span::styled("[", chrome),
        Span::styled(control_text, value),
        Span::styled(" ▾]", chrome),
    ])
}

fn rename_status(
    renames: &[(String, String)],
    cells: usize,
    room: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if renames.is_empty() || room < 2 {
        return Vec::new();
    }
    let listed = room - 1;
    let status = if renames.len() > listed {
        format!(" Will rename ({}):", renames.len())
    } else {
        " Will rename:".to_owned()
    };
    let longest_from = renames
        .iter()
        .map(|(from, _)| display_width(from))
        .max()
        .unwrap_or(0);
    let longest_to = renames
        .iter()
        .map(|(_, to)| display_width(to))
        .max()
        .unwrap_or(0);
    let indent = usize::from(longest_from + longest_to + 3 < cells);
    let available = cells.saturating_sub(indent + 3);
    let reserved_to = longest_to.min(available / 2);
    let from_width = longest_from.min(available - reserved_to);
    let to_width = available - from_width;

    let mut lines = vec![Line::styled(elide_end(&status, cells), theme.heading())];
    lines.extend(renames.iter().take(listed).map(|(from, to)| {
        Line::styled(
            format!(
                "{}{} → {}",
                " ".repeat(indent),
                fit(&elide_middle(from, from_width), from_width),
                elide_middle(to, to_width),
            ),
            theme.dim(),
        )
    }));
    lines
}

pub fn render(frame: &mut Frame, area: Rect, view: View<'_>) -> Option<Rect> {
    let View {
        dialog,
        images,
        output_names,
        renames,
        theme,
        layout,
        error,
        ready,
    } = view;
    let width = area.width.min(72);
    if width < 4 || area.height < 4 {
        return None;
    }
    let cells = usize::from(width - 2);
    let body_room = usize::from(area.height - 3); // borders and key hints

    let (title, output_title_at, hint, mut lines, scroll) = match dialog.focus {
        Focus::Form(control) => {
            let label_width = 17.min(cells / 2);
            let remaining = cells - label_width;
            let field_width = remaining.saturating_sub(12).max(remaining.min(18)).min(30);
            let output_width = remaining.saturating_sub(field_width);
            let mut lines = Vec::new();
            let mut focused_output = None;
            let mut has_inline_output = false;
            let output_style = theme.destination();

            for (slot, output) in Slot::ALL.into_iter().zip(output_names) {
                let focused = control == Control::Selector(slot);
                let choice = dialog.draft.choice(slot);
                let label = choice_label(slot, choice, images);
                let mut line = selector_line(
                    theme,
                    slot,
                    choice,
                    label,
                    (label_width, field_width),
                    focused,
                );
                if let Some(name) = output.as_ref().filter(|name| name.as_str() != label) {
                    let output = format!(" → {name}");
                    if display_width(&output) <= output_width {
                        line.spans.push(Span::styled(output, output_style));
                        has_inline_output = true;
                    } else if focused {
                        focused_output = Some(format!(" Output name  {name}"));
                    }
                }
                lines.push(line);
            }
            let room = body_room.saturating_sub(lines.len() + 1);
            let error_line = usize::from(error.is_some() && room > 0);
            let status_gap = usize::from(!renames.is_empty() && room >= error_line + 3);
            let rename_lines = rename_status(renames, cells, room - status_gap - error_line, theme);
            if let Some(text) =
                focused_output.filter(|_| rename_lines.len() + status_gap + error_line < room)
            {
                lines.push(Line::styled(elide_end(&text, cells), output_style));
            }
            if status_gap > 0 {
                lines.push(Line::default());
            }
            lines.extend(rename_lines);
            if let Some(text) = error.filter(|_| error_line > 0) {
                lines.push(Line::styled(
                    elide_end(&format!(" {text}"), cells),
                    theme.alert_notice(),
                ));
            }
            if lines.len() + 1 < body_room {
                lines.push(Line::default());
            }
            lines.push(path_box::action_line(
                cells,
                &[path_box::Action {
                    shown: "Apply",
                    chosen: control == Control::Apply,
                    available: ready,
                    at: 0,
                }],
                theme,
            ));
            let scroll = if lines.len() > body_room {
                let focused_row = match control {
                    Control::Selector(slot) => Slot::ALL
                        .iter()
                        .position(|candidate| *candidate == slot)
                        .unwrap_or(0),
                    Control::Apply => lines.len().saturating_sub(1),
                };
                let total = lines.len();
                let start = path_box::window(focused_row, total, body_room);
                lines = lines.into_iter().skip(start).take(body_room).collect();
                Some((start, body_room, total))
            } else {
                None
            };
            let hint = cover_keys_row(&dialog.focus, ready);
            (
                " cover art ".to_string(),
                has_inline_output.then_some(label_width + field_width),
                hint,
                lines,
                scroll,
            )
        }
        Focus::Choosing { slot, cursor } => {
            let choices = dialog.choices(slot, images);
            let total = choices.len();
            let rows = body_room.min(13);
            let shown = total.min(rows);
            let start = cursor.saturating_sub(rows.saturating_sub(1));
            let lines = choices
                .into_iter()
                .enumerate()
                .skip(start)
                .take(rows)
                .map(|(at, entry)| {
                    let focused = at == cursor;
                    let base = if focused {
                        selection_highlight(theme)
                    } else {
                        theme.normal()
                    };
                    let (text, style) = match entry {
                        Entry::Choice(Choice::None) => (
                            "   None".to_owned(),
                            if focused {
                                theme.empty_control_value(true)
                            } else {
                                theme.dim().add_modifier(Modifier::ITALIC)
                            },
                        ),
                        Entry::Choice(Choice::Generate) => (
                            format!(" ↻ {}", choice_label(slot, Choice::Generate, images)),
                            special_option(theme, base, focused),
                        ),
                        Entry::Choice(choice) => {
                            (format!("   {}", choice_label(slot, choice, images)), base)
                        }
                        Entry::OpenImage => {
                            let label = "+ Open image…";
                            let button = path_box::button(label, display_width(label) + 4);
                            let style = if focused {
                                base
                            } else {
                                base.patch(theme.accent())
                            };
                            (format!(" {button}"), style.add_modifier(Modifier::BOLD))
                        }
                    };
                    Line::styled(fit(&text, cells), style)
                })
                .collect();
            (
                format!(" {} ", slot.label().to_lowercase()),
                None,
                cover_keys_row(&dialog.focus, ready),
                lines,
                (total > shown).then_some((start, shown, total)),
            )
        }
    };

    lines.truncate(body_room);
    lines.push(Line::styled(
        fit(&format!(" {hint}"), cells),
        theme.footer(),
    ));
    let height = lines.len() as u16 + 2;
    let panel = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let block = super::titled_block(layout, theme, Span::styled(title, theme.heading()), true);
    frame.render_widget(Clear, panel);
    frame.render_widget(Paragraph::new(lines).block(block), panel);
    if let Some((offset, shown, total)) = scroll
        && panel.width >= 4
    {
        super::scroll_track(frame, layout, theme, panel, 0, offset, shown, total, true);
    }
    if let Some(at) = output_title_at {
        let title = Line::styled(" renamed to ", theme.heading());
        // Keep a border cell between the heading and the right corner.
        let at = at.min(cells.saturating_sub(title.width() + 1));
        frame.buffer_mut().set_line(
            panel.x + 1 + at as u16,
            panel.y,
            &title,
            title.width() as u16,
        );
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn cover_dialog_ignores_modified_keys_and_derives_footer_from_table() {
        let mut dialog = Dialog::open(CoverArt::default(), ImageId(0));

        assert!(matches!(
            dialog.key(KeyCode::Esc, KeyModifiers::CONTROL, &[]),
            Outcome::Continue
        ));
        assert!(matches!(
            dialog.key(KeyCode::Down, KeyModifiers::ALT, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Apply));

        let apply_footer = cover_keys_row(&dialog.focus, true);
        assert!(apply_footer.contains("arrows move"), "{apply_footer}");
        assert!(apply_footer.contains("enter apply"), "{apply_footer}");
        assert!(apply_footer.contains("esc cancel"), "{apply_footer}");

        assert!(matches!(
            dialog.key(KeyCode::Down, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Selector(Slot::Poster)));
        assert!(cover_keys_row(&dialog.focus, true).contains("enter select"));

        assert!(matches!(
            dialog.key(KeyCode::Esc, KeyModifiers::NONE, &[]),
            Outcome::Cancel
        ));
    }

    #[test]
    fn cover_dialog_renders_lowercase_padded_titles() {
        let theme = Theme::dark();
        let layout = Layout::default();
        let images = [Image {
            id: ImageId(1),
            name: "image.png",
        }];
        let mut dialog = Dialog::open(CoverArt::default(), ImageId(1));
        let output_names = [Some("renamed.png".to_string()), None, None, None];
        let renames = [];

        let render_to_string = |dialog: &Dialog| -> String {
            let mut terminal = Terminal::new(TestBackend::new(72, 20)).unwrap();
            terminal
                .draw(|frame| {
                    render(
                        frame,
                        frame.area(),
                        View {
                            dialog,
                            images: &images,
                            output_names: &output_names,
                            renames: &renames,
                            theme: &theme,
                            layout: &layout,
                            error: None,
                            ready: true,
                        },
                    );
                })
                .unwrap();
            let mut text = String::new();
            for y in 0..20 {
                for x in 0..72 {
                    text.push_str(terminal.backend().buffer()[(x, y)].symbol());
                }
                text.push('\n');
            }
            text
        };

        // Form mode with inline output contains " cover art " and " renamed to "
        let form_screen = render_to_string(&dialog);
        assert!(form_screen.contains(" cover art "), "{form_screen}");
        assert!(form_screen.contains(" renamed to "), "{form_screen}");
        assert!(!form_screen.contains("Cover art"), "{form_screen}");
        assert!(!form_screen.contains("Renamed to"), "{form_screen}");

        // Choosing mode contains slot title " poster "
        dialog.focus = Focus::Choosing {
            slot: Slot::Poster,
            cursor: 0,
        };
        let choosing_screen = render_to_string(&dialog);
        assert!(choosing_screen.contains(" poster "), "{choosing_screen}");
    }

    #[test]
    fn cover_dialog_home_key_navigation() {
        let mut dialog = Dialog::open(CoverArt::default(), ImageId(0));
        assert_eq!(dialog.focus, Focus::Form(Control::Apply));

        // In Form mode, Home jumps to CONTROLS[0] (Selector(Slot::Poster))
        assert!(matches!(
            dialog.key(KeyCode::Home, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Selector(Slot::Poster)));

        // In Choosing mode, Home jumps cursor to 0
        dialog.focus = Focus::Choosing {
            slot: Slot::Poster,
            cursor: 3,
        };
        assert!(matches!(
            dialog.key(KeyCode::Home, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(
            dialog.focus,
            Focus::Choosing {
                slot: Slot::Poster,
                cursor: 0,
            }
        );
    }

    #[test]
    fn cover_dialog_tab_and_backtab_navigation() {
        let mut dialog = Dialog::open(CoverArt::default(), ImageId(0));
        assert_eq!(dialog.focus, Focus::Form(Control::Apply));

        // Tab moves forward through Form CONTROLS: Apply -> Poster
        assert!(matches!(
            dialog.key(KeyCode::Tab, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Selector(Slot::Poster)));

        // Tab moves forward: Poster -> SmallPoster
        assert!(matches!(
            dialog.key(KeyCode::Tab, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(
            dialog.focus,
            Focus::Form(Control::Selector(Slot::SmallPoster))
        );

        // Shift+Tab (BackTab with crossterm's SHIFT or fallback NONE) moves backward: SmallPoster -> Poster
        assert!(matches!(
            dialog.key(KeyCode::BackTab, KeyModifiers::SHIFT, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Selector(Slot::Poster)));

        // Shift+Tab (with KeyModifiers::NONE) moves backward: Poster -> Apply (wraps around)
        assert!(matches!(
            dialog.key(KeyCode::BackTab, KeyModifiers::NONE, &[]),
            Outcome::Continue
        ));
        assert_eq!(dialog.focus, Focus::Form(Control::Apply));

        // In Choosing mode: Tab and Shift+Tab navigate choices
        let images = [Image {
            id: ImageId(1),
            name: "image.png",
        }];
        dialog.focus = Focus::Choosing {
            slot: Slot::Poster,
            cursor: 0,
        };

        // Tab moves down
        assert!(matches!(
            dialog.key(KeyCode::Tab, KeyModifiers::NONE, &images),
            Outcome::Continue
        ));
        assert_eq!(
            dialog.focus,
            Focus::Choosing {
                slot: Slot::Poster,
                cursor: 1,
            }
        );

        // Shift+Tab moves up with SHIFT or NONE
        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::NONE] {
            dialog.focus = Focus::Choosing {
                slot: Slot::Poster,
                cursor: 1,
            };
            assert!(matches!(
                dialog.key(KeyCode::BackTab, modifiers, &images),
                Outcome::Continue
            ));
            assert_eq!(
                dialog.focus,
                Focus::Choosing {
                    slot: Slot::Poster,
                    cursor: 0,
                },
                "BackTab with {modifiers:?} must navigate up in choices"
            );
        }
    }

    #[test]
    fn choosing_modal_draws_scrollbar_only_when_choices_overflow() {
        let layout = Layout::default();
        let theme = Theme::dark();
        let render_right = |image_count: usize| {
            let images: Vec<Image> = (0..image_count)
                .map(|i| Image {
                    id: ImageId(i + 1),
                    name: "img.png",
                })
                .collect();
            let output_names = [None, None, None, None];
            let mut dialog = Dialog::open(CoverArt::default(), ImageId(0));
            dialog.focus = Focus::Choosing {
                slot: Slot::Poster,
                cursor: 0,
            };
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            let mut panel = None;
            terminal
                .draw(|frame| {
                    panel = render(
                        frame,
                        frame.area(),
                        View {
                            dialog: &dialog,
                            images: &images,
                            output_names: &output_names,
                            renames: &[],
                            theme: &theme,
                            layout: &layout,
                            error: None,
                            ready: true,
                        },
                    );
                })
                .unwrap();
            let panel = panel.expect("cover art panel");
            let right_x = panel.x + panel.width - 1;
            (panel.y + 1..panel.y + panel.height - 1)
                .map(|y| terminal.backend().buffer()[(right_x, y)].symbol().to_owned())
                .collect::<Vec<_>>()
        };

        assert!(!render_right(2).iter().any(|s| s == "\u{2551}"));
        assert!(render_right(16).iter().any(|s| s == "\u{2551}"));
    }
}
