//! Cover selector state and transitions, independent of the terminal and muxer.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Poster,
    SmallPoster,
    Landscape,
    SmallLandscape,
}

impl Slot {
    pub const ALL: [Self; 4] = [
        Self::Poster,
        Self::SmallPoster,
        Self::Landscape,
        Self::SmallLandscape,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Poster => "Poster",
            Self::SmallPoster => "Small poster",
            Self::Landscape => "Landscape",
            Self::SmallLandscape => "Small landscape",
        }
    }

    pub fn output_stem(self) -> &'static str {
        match self {
            Self::Poster => "cover",
            Self::SmallPoster => "small_cover",
            Self::Landscape => "cover_land",
            Self::SmallLandscape => "small_cover_land",
        }
    }

    pub fn parent(self) -> Option<Self> {
        match self {
            Self::SmallPoster => Some(Self::Poster),
            Self::SmallLandscape => Some(Self::Landscape),
            Self::Poster | Self::Landscape => None,
        }
    }

    fn is_landscape(self) -> bool {
        matches!(self, Self::Landscape | Self::SmallLandscape)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    None,
    Attached(ImageId),
    Generate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmallWithoutFull {
    DefaultOnFirstFill,
    None,
    Attached(ImageId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmallWithFull {
    None,
    Attached(ImageId),
    Generate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoverPair {
    WithoutFull(SmallWithoutFull),
    WithFull { full: ImageId, small: SmallWithFull },
}

impl Default for CoverPair {
    fn default() -> Self {
        Self::WithoutFull(SmallWithoutFull::DefaultOnFirstFill)
    }
}

impl CoverPair {
    fn choice(self, small_slot: bool) -> Choice {
        match (small_slot, self) {
            (false, Self::WithoutFull(_)) => Choice::None,
            (false, Self::WithFull { full, .. }) => Choice::Attached(full),
            (true, Self::WithoutFull(SmallWithoutFull::Attached(image)))
            | (
                true,
                Self::WithFull {
                    small: SmallWithFull::Attached(image),
                    ..
                },
            ) => Choice::Attached(image),
            (
                true,
                Self::WithFull {
                    small: SmallWithFull::Generate,
                    ..
                },
            ) => Choice::Generate,
            (
                true,
                Self::WithoutFull(_)
                | Self::WithFull {
                    small: SmallWithFull::None,
                    ..
                },
            ) => Choice::None,
        }
    }

    fn choose_full(self, choice: Choice) -> Option<Self> {
        match (self, choice) {
            (_, Choice::Generate) => None,
            (Self::WithoutFull(_), Choice::None) => Some(self),
            (Self::WithFull { small, .. }, Choice::None) => {
                let small = match small {
                    SmallWithFull::Generate => SmallWithoutFull::DefaultOnFirstFill,
                    SmallWithFull::None => SmallWithoutFull::None,
                    SmallWithFull::Attached(image) => SmallWithoutFull::Attached(image),
                };
                Some(Self::WithoutFull(small))
            }
            (pair, Choice::Attached(full)) => {
                let small = match pair {
                    Self::WithFull { small, .. } => small,
                    Self::WithoutFull(SmallWithoutFull::DefaultOnFirstFill) => {
                        SmallWithFull::Generate
                    }
                    Self::WithoutFull(SmallWithoutFull::None) => SmallWithFull::None,
                    Self::WithoutFull(SmallWithoutFull::Attached(image)) => {
                        SmallWithFull::Attached(image)
                    }
                };
                Some(Self::WithFull { full, small })
            }
        }
    }

    fn choose_small(self, choice: Choice) -> Option<Self> {
        match self {
            Self::WithoutFull(_) => {
                let small = match choice {
                    Choice::None => SmallWithoutFull::None,
                    Choice::Attached(image) => SmallWithoutFull::Attached(image),
                    Choice::Generate => return None,
                };
                Some(Self::WithoutFull(small))
            }
            Self::WithFull { full, .. } => {
                let small = match choice {
                    Choice::None => SmallWithFull::None,
                    Choice::Attached(image) => SmallWithFull::Attached(image),
                    Choice::Generate => SmallWithFull::Generate,
                };
                Some(Self::WithFull { full, small })
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CoverArt {
    poster: CoverPair,
    landscape: CoverPair,
}

impl CoverArt {
    pub fn choice(self, slot: Slot) -> Choice {
        let pair = if slot.is_landscape() {
            self.landscape
        } else {
            self.poster
        };
        pair.choice(slot.parent().is_some())
    }

    pub fn slot_of(self, image: ImageId) -> Option<Slot> {
        Slot::ALL
            .into_iter()
            .find(|&slot| self.choice(slot) == Choice::Attached(image))
    }

    /// Computes the next draft, or declines a choice that would break a slot invariant.
    pub fn choose(mut self, slot: Slot, choice: Choice) -> Option<Self> {
        if let Choice::Attached(image) = choice
            && self.slot_of(image).is_some_and(|occupied| occupied != slot)
        {
            return None;
        }

        let pair = if slot.is_landscape() {
            &mut self.landscape
        } else {
            &mut self.poster
        };
        *pair = if slot.parent().is_some() {
            pair.choose_small(choice)?
        } else {
            pair.choose_full(choice)?
        };
        Some(self)
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn image() -> ImageId {
        ImageId(kani::any())
    }

    fn pair() -> CoverPair {
        if kani::any() {
            CoverPair::WithoutFull(match kani::any::<u8>() % 3 {
                0 => SmallWithoutFull::DefaultOnFirstFill,
                1 => SmallWithoutFull::None,
                _ => SmallWithoutFull::Attached(image()),
            })
        } else {
            CoverPair::WithFull {
                full: image(),
                small: match kani::any::<u8>() % 3 {
                    0 => SmallWithFull::Generate,
                    1 => SmallWithFull::None,
                    _ => SmallWithFull::Attached(image()),
                },
            }
        }
    }

    fn unique(art: CoverArt) -> bool {
        for (at, slot) in Slot::ALL.into_iter().enumerate() {
            let choice = art.choice(slot);
            if matches!(choice, Choice::Attached(_))
                && Slot::ALL[..at]
                    .iter()
                    .any(|&other| art.choice(other) == choice)
            {
                return false;
            }
        }
        true
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn cover_selector_transition_preserves_invariants() {
        let before = CoverArt {
            poster: pair(),
            landscape: pair(),
        };
        kani::assume(unique(before));
        let slot = Slot::ALL[kani::any::<usize>() % 4];
        let choice = match kani::any::<u8>() % 3 {
            0 => Choice::None,
            1 => Choice::Generate,
            _ => Choice::Attached(image()),
        };
        let Some(after) = before.choose(slot, choice) else {
            return;
        };

        assert!(unique(after));
        for row in Slot::ALL {
            if after.choice(row) == Choice::Generate {
                assert!(matches!(
                    after.choice(row.parent().unwrap()),
                    Choice::Attached(_)
                ));
            }
            if row.is_landscape() != slot.is_landscape() {
                assert_eq!(after.choice(row), before.choice(row));
            }
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn full_cover_selection_preserves_an_explicit_small_choice() {
        let before = CoverArt {
            poster: pair(),
            landscape: CoverPair::default(),
        };
        kani::assume(unique(before));
        let Some(after) = before.choose(Slot::Poster, Choice::Attached(image())) else {
            return;
        };
        let expected = match before.poster {
            CoverPair::WithoutFull(SmallWithoutFull::DefaultOnFirstFill) => Choice::Generate,
            _ => before.choice(Slot::SmallPoster),
        };
        assert_eq!(after.choice(Slot::SmallPoster), expected);
    }
}
