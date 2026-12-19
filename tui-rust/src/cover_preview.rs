//! Interactive cover art preview with sample attachments and a read-only image picker.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use mkvtui::app::{ImagePickerOutcome, Opening};
use mkvtui::cover_art::{Choice, CoverArt, ImageId, Slot};
use mkvtui::layout::Layout as TuiLayout;
use mkvtui::paths::{self, CoverFormat as ImageFormat};
use mkvtui::runtime::{PollOutcome, SignalGuard, TerminalPoller};
use mkvtui::theme::{CursorState, Theme};
use mkvtui::ui::{self, cover_art};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};
use ratatui::{Frame, Terminal};

#[derive(Clone)]
struct Attachment {
    id: ImageId,
    original_name: String,
    output_name: String,
    path: Option<PathBuf>,
    format: ImageFormat,
}

impl Attachment {
    fn new(id: ImageId, name: String, path: Option<PathBuf>, format: ImageFormat) -> Self {
        Self {
            id,
            original_name: name.clone(),
            output_name: name,
            path,
            format,
        }
    }

    fn from_path(id: ImageId, path: PathBuf) -> Result<Self, String> {
        let (source, format) = paths::cover_image(&path)?;
        let name = path
            .file_name()
            .expect("a file has a name")
            .to_string_lossy()
            .into_owned();
        Ok(Self::new(id, name, Some(source), format))
    }

    fn image(&self) -> cover_art::Image<'_> {
        cover_art::Image {
            id: self.id,
            name: &self.output_name,
        }
    }

    fn cover_name(&self, slot: Slot) -> String {
        format!(
            "{}.{}",
            slot.output_stem(),
            match self.format {
                ImageFormat::Jpeg => "jpg",
                ImageFormat::Png => "png",
            }
        )
    }
}

struct Picker {
    browser: Opening,
    error: Option<String>,
}

struct Editing {
    dialog: cover_art::Dialog,
    staged: Vec<Attachment>,
    picker: Option<Picker>,
}

struct Preview {
    cover: CoverArt,
    attachments: Vec<Attachment>,
    next_image: usize,
    cursor: usize,
    editing: Option<Editing>,
}

struct OutputNames {
    attachments: Vec<Attachment>,
    slots: [Option<String>; 4],
    renames: Vec<(String, String)>,
}

impl Preview {
    fn new() -> Self {
        let mut cover = CoverArt::default();
        let attachments: Vec<_> = [
            ("Poster.png", ImageFormat::Png, None),
            ("Banner.jpg", ImageFormat::Jpeg, None),
            ("Thumb.png", ImageFormat::Png, None),
            ("Banner Small.png", ImageFormat::Png, None),
            ("cover.jpg", ImageFormat::Jpeg, Some(Slot::Poster)),
            (
                "small_cover.jpg",
                ImageFormat::Jpeg,
                Some(Slot::SmallPoster),
            ),
            ("cover_land.jpg", ImageFormat::Jpeg, Some(Slot::Landscape)),
            (
                "small_cover_land.jpg",
                ImageFormat::Jpeg,
                Some(Slot::SmallLandscape),
            ),
            ("cover_prev_1.jpg", ImageFormat::Jpeg, None),
        ]
        .into_iter()
        .enumerate()
        .map(|(at, (name, format, slot))| {
            let id = ImageId(at);
            if let Some(slot) = slot {
                cover = cover
                    .choose(slot, Choice::Attached(id))
                    .expect("distinct sample covers");
            }
            Attachment::new(id, name.to_owned(), None, format)
        })
        .collect();
        Self {
            cover,
            next_image: attachments.len(),
            attachments,
            cursor: 0,
            editing: None,
        }
    }

    fn output_names(&self, draft: CoverArt, staged: &[Attachment]) -> OutputNames {
        let mut attachments = self.attachments.clone();
        attachments.extend(
            staged
                .iter()
                .filter(|image| draft.slot_of(image.id).is_some())
                .cloned(),
        );
        let slots = Slot::ALL.map(|slot| {
            let image = match draft.choice(slot) {
                Choice::None => return None,
                Choice::Attached(image) => image,
                Choice::Generate => {
                    let full = slot.parent().expect("only small slots can generate");
                    let Choice::Attached(image) = draft.choice(full) else {
                        unreachable!("generation always has a full-size image");
                    };
                    image
                }
            };
            let attachment = attachments
                .iter()
                .find(|attachment| attachment.id == image)
                .expect("an assigned image is in the catalog");
            Some(attachment.cover_name(slot))
        });
        let mut displaced = Vec::new();
        for (index, attachment) in attachments.iter_mut().enumerate() {
            if let Some(slot) = draft.slot_of(attachment.id) {
                attachment.output_name = attachment.cover_name(slot);
            } else if self.cover.slot_of(attachment.id).is_some() {
                displaced.push((index, std::mem::take(&mut attachment.output_name)));
            }
        }

        let mut used: HashSet<_> = attachments
            .iter()
            .map(|image| image.output_name.to_lowercase())
            .collect();
        used.extend(Slot::ALL.into_iter().flat_map(|slot| {
            ["jpg", "png"].map(|suffix| format!("{}.{suffix}", slot.output_stem()).to_lowercase())
        }));
        let mut renames = Vec::new();
        for (index, old) in displaced {
            let attachment = &mut attachments[index];
            let original = &attachment.original_name;
            let resolved =
                if !original.eq_ignore_ascii_case(&old) && used.insert(original.to_lowercase()) {
                    original.clone()
                } else {
                    previous_name(&old, &mut used)
                };
            renames.push((old, resolved.clone()));
            attachment.output_name = resolved;
        }
        OutputNames {
            attachments,
            slots,
            renames,
        }
    }

    fn key_in_editor(&mut self, key: KeyEvent) {
        let editing = self.editing.as_mut().expect("the cover editor is open");
        if let Some(picker) = &mut editing.picker {
            picker.error = None;
            match picker.browser.key_in_image_picker(key.code, key.modifiers) {
                ImagePickerOutcome::Continue => {}
                ImagePickerOutcome::Cancel => editing.picker = None,
                ImagePickerOutcome::Selected(path) => {
                    let image = match Attachment::from_path(ImageId(self.next_image), path) {
                        Ok(image) => image,
                        Err(error) => {
                            picker.error = Some(error);
                            return;
                        }
                    };
                    let existing = self
                        .attachments
                        .iter()
                        .chain(&editing.staged)
                        .find(|attached| attached.path == image.path);
                    let id = existing.map_or(image.id, |attached| attached.id);
                    if editing.dialog.assign_opened_image(id) {
                        if existing.is_none() {
                            self.next_image += 1;
                            editing.staged.push(image);
                        }
                        editing.picker = None;
                    } else {
                        picker.error =
                            Some("That image is already used in another slot".to_owned());
                    }
                }
            }
        } else {
            let images: Vec<_> = self
                .attachments
                .iter()
                .chain(&editing.staged)
                .map(Attachment::image)
                .collect();
            match editing.dialog.key(key.code, key.modifiers, &images) {
                cover_art::Outcome::Continue => {}
                cover_art::Outcome::Cancel => self.editing = None,
                cover_art::Outcome::OpenImage => {
                    editing.picker = Some(Picker {
                        browser: Opening::cover_images(),
                        error: None,
                    });
                }
                cover_art::Outcome::Apply(draft) => {
                    let editing = self.editing.take().expect("the cover editor is open");
                    self.attachments = self.output_names(draft, &editing.staged).attachments;
                    self.cover = draft;
                }
            }
        }
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        if self.editing.is_some() {
            self.key_in_editor(key);
            return true;
        }
        if !key.modifiers.is_empty() {
            return true;
        }
        match key.code {
            KeyCode::Char('q') => return false,
            KeyCode::Char('c') => {
                let image = self.attachments[self.cursor].id;
                self.editing = Some(Editing {
                    dialog: cover_art::Dialog::open(self.cover, image),
                    staged: Vec::new(),
                    picker: None,
                });
            }
            KeyCode::Down => self.cursor = (self.cursor + 1).min(self.attachments.len() - 1),
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            _ => {}
        }
        true
    }

    fn render(&self, frame: &mut Frame, layout: &TuiLayout, theme: &Theme) {
        let [main, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
        let block = Block::bordered()
            .title(" Attachments · cover art preview ")
            .border_style(theme.border(self.editing.is_none()));
        let viewport = block.inner(main);
        let cursor_row = CursorState::for_row(true, self.editing.is_none());
        let start = self
            .cursor
            .saturating_sub((viewport.height as usize).saturating_sub(1));
        let rows = self.attachments.iter().enumerate().map(|(at, attachment)| {
            let style = theme.row(if at == self.cursor {
                cursor_row
            } else {
                CursorState::None
            });
            Line::styled(
                ui::fit(&attachment.output_name, viewport.width as usize),
                style,
            )
        });
        let current = self.output_names(self.cover, &[]);
        let generated = Slot::ALL
            .into_iter()
            .zip(current.slots)
            .filter_map(|(slot, name)| {
                if self.cover.choice(slot) != Choice::Generate {
                    return None;
                }
                name.map(|name| Line::from(format!("{name} (generated)")))
            });
        let visible = rows
            .chain(generated)
            .skip(start)
            .take(viewport.height as usize);
        frame.render_widget(block, main);
        frame.render_widget(Paragraph::new(visible.collect::<Vec<_>>()), viewport);
        if let Some(editing) = &self.editing {
            if let Some(picker) = &editing.picker {
                ui::open::render_image_picker(
                    frame,
                    frame.area(),
                    layout,
                    theme,
                    &picker.browser,
                    picker.error.as_deref(),
                );
                return;
            }
            let images: Vec<_> = self
                .attachments
                .iter()
                .chain(&editing.staged)
                .map(Attachment::image)
                .collect();
            let output = self.output_names(editing.dialog.draft(), &editing.staged);
            cover_art::render(
                frame,
                frame.area(),
                cover_art::View {
                    dialog: &editing.dialog,
                    images: &images,
                    output_names: &output.slots,
                    renames: &output.renames,
                    theme,
                    layout,
                    error: None,
                    ready: true,
                },
            );
        } else {
            frame.render_widget(
                Paragraph::new(" ↑/↓ select  c Cover art…  q quit").style(theme.heading()),
                footer,
            );
        }
    }
}

fn previous_name(old: &str, used: &mut HashSet<String>) -> String {
    let (stem, extension) = old.rsplit_once('.').expect("cover image extension");
    for number in 1.. {
        let name = format!("{stem}_prev_{number}.{extension}");
        if used.insert(name.to_lowercase()) {
            return name;
        }
    }
    unreachable!("a finite attachment list cannot use every name")
}

struct RestoreTerminal;

impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = crossterm::execute!(io::stdout(), LeaveAlternateScreen);
    }
}

pub fn run(theme: Theme) -> Result<(), String> {
    let _signal_guard = SignalGuard::install();
    terminal::enable_raw_mode()
        .map_err(|error| format!("--preview-cover needs an interactive terminal ({error})"))?;
    let _restore = RestoreTerminal;
    crossterm::execute!(io::stdout(), EnterAlternateScreen).map_err(|error| error.to_string())?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).map_err(|error| error.to_string())?;
    let mut preview = Preview::new();
    let layout = TuiLayout::default();
    let mut poller = TerminalPoller::new();

    loop {
        terminal
            .draw(|frame| preview.render(frame, &layout, &theme))
            .map_err(|error| error.to_string())?;
        match poller
            .poll(std::time::Duration::from_millis(120))
            .map_err(|error| error.to_string())?
        {
            PollOutcome::Terminate => break,
            PollOutcome::Timeout => continue,
            PollOutcome::Event(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                if key.code == KeyCode::Char('c')
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    break;
                }
                if !preview.key(key) {
                    break;
                }
            }
            PollOutcome::Event(_) => {}
        }
    }
    Ok(())
}
