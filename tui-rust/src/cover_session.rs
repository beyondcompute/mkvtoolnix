//! The cover art draft and its nested image picker for a live project.

use std::path::Path;

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{ImagePickerOutcome, Opening};
use crate::command::Request;
use crate::cover_art::{Choice, CoverArt, ImageId, Slot};
use crate::ui::cover_art::{Dialog, Image, Outcome};
use crate::wire::{CoverCatalog, CoverPlan, CoverSource};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    name: String,
    path: Option<String>,
    source: CoverSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Editing {
    pub anchor: String,
    pub dialog: Dialog,
    pub plan: Option<CoverPlan>,
    pub error: Option<String>,
    pub picker: Option<Opening>,
    candidates: Vec<Candidate>,
}

impl Editing {
    pub fn open(catalog: CoverCatalog, anchor: &str) -> Option<Self> {
        let find = |id: &str| {
            catalog
                .images
                .iter()
                .position(|image| image.id == id)
                .map(ImageId)
        };
        let mut art = CoverArt::default();
        for (slot, source) in Slot::ALL.into_iter().zip(&catalog.slots) {
            let choice = match source {
                Some(CoverSource::Image { image }) => Choice::Attached(find(image)?),
                Some(CoverSource::Generate { generate: true }) => Choice::Generate,
                None if slot
                    .parent()
                    .is_some_and(|parent| art.choice(parent) != Choice::None) =>
                {
                    Choice::None
                }
                None => continue,
                Some(_) => return None,
            };
            art = art.choose(slot, choice)?;
        }
        let dialog = Dialog::open(art, find(anchor)?);
        let candidates = catalog
            .images
            .into_iter()
            .map(|image| Candidate {
                name: image.name,
                path: image.path,
                source: CoverSource::Image { image: image.id },
            })
            .collect();
        Some(Self {
            anchor: anchor.to_owned(),
            dialog,
            plan: None,
            error: None,
            picker: None,
            candidates,
        })
    }

    pub fn images(&self) -> Vec<Image<'_>> {
        self.candidates
            .iter()
            .enumerate()
            .map(|(at, image)| Image {
                id: ImageId(at),
                name: &image.name,
            })
            .collect()
    }

    pub fn choices(&self) -> [Option<CoverSource>; 4] {
        Slot::ALL.map(|slot| match self.dialog.draft().choice(slot) {
            Choice::None => None,
            Choice::Generate => Some(CoverSource::Generate { generate: true }),
            Choice::Attached(id) => Some(self.candidates[id.0].source.clone()),
        })
    }

    pub fn key(&mut self, key: KeyCode, modifiers: KeyModifiers) -> (bool, Option<Request>) {
        if let Some(picker) = &mut self.picker {
            self.error = None;
            match picker.key_in_image_picker(key, modifiers) {
                ImagePickerOutcome::Continue => {}
                ImagePickerOutcome::Cancel => self.picker = None,
                ImagePickerOutcome::Selected(path) => match self.stage(&path) {
                    Ok(()) => return (false, Some(Request::PreviewCoverArt)),
                    Err(error) => self.error = Some(error),
                },
            }
            return (false, None);
        }

        let before = self.dialog.draft();
        let images: Vec<_> = self
            .candidates
            .iter()
            .enumerate()
            .map(|(at, image)| Image {
                id: ImageId(at),
                name: &image.name,
            })
            .collect();
        match self.dialog.key(key, modifiers, &images) {
            Outcome::Cancel => return (true, None),
            Outcome::OpenImage => {
                self.error = None;
                self.picker = Some(Opening::cover_images());
            }
            Outcome::Apply(_) if self.plan.is_some() => {
                return (false, Some(Request::ApplyCoverArt));
            }
            Outcome::Continue if self.dialog.draft() != before => {
                return (false, Some(Request::PreviewCoverArt));
            }
            _ => {}
        }
        (false, None)
    }

    fn stage(&mut self, path: &Path) -> Result<(), String> {
        let (canonical, _) = crate::paths::cover_image(path)?;
        let canonical = strip_verbatim_prefix(
            canonical
                .to_str()
                .ok_or("The image path is not valid Unicode")?,
        );
        let comparable = comparable_cover_path(&canonical);
        let existing = self.candidates.iter().position(|candidate| {
            candidate
                .path
                .as_deref()
                .map(comparable_cover_path)
                .as_deref()
                == Some(comparable.as_str())
        });
        let name = path.file_name().ok_or("The image path has no filename")?;
        let id = ImageId(existing.unwrap_or(self.candidates.len()));
        if !self.dialog.assign_opened_image(id) {
            return Err("That image is already used in another slot".to_owned());
        }
        if existing.is_none() {
            self.candidates.push(Candidate {
                name: name.to_string_lossy().into_owned(),
                path: Some(canonical.clone()),
                source: CoverSource::Path { path: canonical },
            });
        }
        self.picker = None;
        Ok(())
    }
}

fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

fn comparable_cover_path(path: &str) -> String {
    let stripped = strip_verbatim_prefix(path).replace('\\', "/");
    #[cfg(windows)]
    {
        stripped.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_verbatim_path_matches_qt_canonical_path() {
        let rust_canonical = strip_verbatim_prefix(r"\\?\C:\art\poster.jpg");
        assert_eq!(rust_canonical, r"C:\art\poster.jpg");
        assert_eq!(
            comparable_cover_path(&rust_canonical),
            comparable_cover_path("C:/art/poster.jpg")
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\cover.png"),
            r"\\server\share\cover.png"
        );
    }
}
