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
    opened_in: String,
    candidates: Vec<Candidate>,
}

impl Editing {
    pub fn open(catalog: CoverCatalog, anchor: &str, opened_in: Option<&str>) -> Option<Self> {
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
        let opened_in = opened_in
            .filter(|dir| Path::new(dir).is_dir())
            .map(str::to_owned)
            .unwrap_or_else(crate::paths::current_directory);
        Some(Self {
            anchor: anchor.to_owned(),
            dialog,
            plan: None,
            error: None,
            picker: None,
            opened_in,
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

    pub fn point_in_picker(&mut self, entry: usize) -> bool {
        self.picker
            .as_mut()
            .is_some_and(|picker| picker.point(entry))
    }

    pub fn step_picker(&mut self, down: bool) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        picker.step(down);
        true
    }

    pub fn paste_in_picker(&mut self, text: &str) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        picker.paste(text);
        true
    }

    fn remember_dir(&mut self, path: &Path) {
        if let Some(parent) = path.parent()
            && parent.is_dir()
        {
            self.opened_in = crate::paths::with_separator(parent);
        }
    }

    pub fn key(&mut self, key: KeyCode, modifiers: KeyModifiers) -> (bool, Option<Request>) {
        if let Some(picker) = &mut self.picker {
            if self.plan.is_some() {
                self.error = None;
            }
            match picker.key_in_image_picker(key, modifiers) {
                ImagePickerOutcome::Continue => {}
                ImagePickerOutcome::Cancel => {
                    self.picker = None;
                }
                ImagePickerOutcome::Selected(path) => match self.stage(&path) {
                    Ok(()) => {
                        self.error = None;
                        self.remember_dir(&path);
                        return (false, Some(Request::PreviewCoverArt));
                    }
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
                if self.plan.is_some() {
                    self.error = None;
                }
                self.picker = Some(Opening::cover_images_in(self.opened_in.clone()));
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

    #[test]
    fn remember_dir_keeps_trailing_separator_so_reopening_lists_artwork_contents() {
        let root = tempfile::tempdir().expect("tempdir");
        let artwork = root.path().join("artwork");
        std::fs::create_dir(&artwork).expect("artwork dir");
        let poster = artwork.join("poster.jpg");
        let landscape = artwork.join("landscape.jpg");
        std::fs::write(&poster, b"jpg").expect("poster");
        std::fs::write(&landscape, b"jpg").expect("landscape");

        let mut editing = Editing {
            anchor: String::new(),
            candidates: Vec::new(),
            dialog: Dialog::open(CoverArt::default(), ImageId(0)),
            plan: None,
            opened_in: String::new(),
            picker: None,
            error: None,
        };
        editing.remember_dir(&poster);
        assert!(
            editing.opened_in.ends_with(std::path::MAIN_SEPARATOR),
            "remembered directory must retain trailing separator: {:?}",
            editing.opened_in
        );

        let reopened = Opening::cover_images_in(editing.opened_in);
        let listed: Vec<&str> = reopened
            .matches()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert!(
            listed.contains(&"poster.jpg") && listed.contains(&"landscape.jpg"),
            "reopened picker must list files inside artwork/ instead of filtering parent dir: {listed:?}"
        );
        assert!(
            !listed.contains(&"artwork"),
            "reopened picker listed parent directory prefix instead of inside artwork/: {listed:?}"
        );
    }
}
