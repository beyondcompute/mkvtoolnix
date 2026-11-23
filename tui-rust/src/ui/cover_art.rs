//! The cover art dialog and its keyboard interaction.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::cover_art::{Choice, CoverArt, ImageId, Slot};
use crate::layout::Layout;
use crate::theme::{CursorState, Theme};

use super::{display_width, elide_end, elide_middle, fit, path_box};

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

    pub fn key(&mut self, key: KeyCode, images: &[Image<'_>]) -> Outcome {
        match self.focus {
            Focus::Form(control) => match (key, control) {
                (KeyCode::Esc, _) => return Outcome::Cancel,
                (KeyCode::Enter, Control::Apply) => return Outcome::Apply(self.draft),
                (KeyCode::Enter, Control::Selector(slot)) => {
                    let cursor = self
                        .choices(slot, images)
                        .iter()
                        .position(|&entry| entry == Entry::Choice(self.draft.choice(slot)))
                        .unwrap_or(0);
                    self.focus = Focus::Choosing { slot, cursor };
                }
                (KeyCode::Up | KeyCode::Down, _) => {
                    let at = CONTROLS.iter().position(|&item| item == control).unwrap();
                    let step = if key == KeyCode::Down {
                        1
                    } else {
                        CONTROLS.len() - 1
                    };
                    self.focus = Focus::Form(CONTROLS[(at + step) % CONTROLS.len()]);
                }
                _ => {}
            },
            Focus::Choosing { slot, cursor } => {
                let choices = self.choices(slot, images);
                match key {
                    KeyCode::Esc => self.focus = Focus::Form(Control::Selector(slot)),
                    KeyCode::Enter => match choices.get(cursor) {
                        Some(Entry::Choice(choice)) => {
                            self.choose(slot, *choice);
                        }
                        Some(Entry::OpenImage) => return Outcome::OpenImage,
                        None => {}
                    },
                    KeyCode::End => {
                        self.focus = Focus::Choosing {
                            slot,
                            cursor: choices.len() - 1,
                        }
                    }
                    KeyCode::Up | KeyCode::Down => {
                        let cursor = if key == KeyCode::Down {
                            cursor.saturating_add(1).min(choices.len() - 1)
                        } else {
                            cursor.saturating_sub(1)
                        };
                        self.focus = Focus::Choosing { slot, cursor };
                    }
                    _ => {}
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
    theme.text_entry().remove_modifier(Modifier::UNDERLINED)
}

fn special_option(theme: &Theme, base: Style, focused: bool) -> Style {
    let style = if focused { base } else { base.fg(theme.accent) };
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
        Choice::None => theme
            .empty_control_value(focused)
            .remove_modifier(Modifier::UNDERLINED),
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
    if renames.is_empty() || room == 0 {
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

pub fn render(frame: &mut Frame, view: View<'_>) {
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
    let area = frame.area();
    let width = area.width.min(72);
    if width < 4 || area.height < 4 {
        return;
    }
    let cells = usize::from(width - 2);
    let body_room = usize::from(area.height - 3); // borders and key hints

    let (title, output_title_at, hint, mut lines) = match dialog.focus {
        Focus::Form(control) => {
            let label_width = 17.min(cells / 2);
            let remaining = cells - label_width;
            let field_width = remaining.saturating_sub(12).max(remaining.min(18)).min(30);
            let output_width = remaining.saturating_sub(field_width);
            let mut lines = Vec::new();
            let mut focused_output = None;
            let mut has_inline_output = false;
            let output_style = theme.normal().fg(theme.destination);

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
            let room = body_room.saturating_sub(lines.len() + 2);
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
                    chosen: ready && control == Control::Apply,
                    available: ready,
                    at: 0,
                }],
                theme,
            ));
            let hint = match control {
                Control::Apply if ready => "↑/↓ move  Enter apply  Esc cancel",
                Control::Apply => "↑/↓ move  Esc cancel",
                Control::Selector(_) => "↑/↓ move  Enter select  Esc cancel",
            };
            (
                "Cover art",
                has_inline_output.then_some(label_width + field_width),
                hint,
                lines,
            )
        }
        Focus::Choosing { slot, cursor } => {
            let choices = dialog.choices(slot, images);
            let rows = body_room.min(13);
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
                                theme
                                    .empty_control_value(true)
                                    .remove_modifier(Modifier::UNDERLINED)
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
                            let style = if focused { base } else { base.fg(theme.accent) };
                            (format!(" {button}"), style.add_modifier(Modifier::BOLD))
                        }
                    };
                    Line::styled(fit(&text, cells), style)
                })
                .collect();
            (
                slot.label(),
                None,
                "↑/↓ move  Enter choose  Esc back",
                lines,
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
    if let Some(at) = output_title_at {
        let title = Line::styled(" Renamed to: ", theme.heading());
        // Keep a border cell between the heading and the right corner.
        let at = at.min(cells.saturating_sub(title.width() + 1));
        frame.buffer_mut().set_line(
            panel.x + 1 + at as u16,
            panel.y,
            &title,
            title.width() as u16,
        );
    }
}
