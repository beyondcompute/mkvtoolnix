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

#[cfg(test)]
mod tests {
    use super::*;

    const POOL: [ImageId; 5] = [ImageId(0), ImageId(1), ImageId(2), ImageId(3), ImageId(4)];

    fn all_pairs(pool: &[ImageId]) -> Vec<CoverPair> {
        let mut pairs = Vec::with_capacity(2 + pool.len() * (3 + pool.len()));
        pairs.push(CoverPair::WithoutFull(SmallWithoutFull::DefaultOnFirstFill));
        pairs.push(CoverPair::WithoutFull(SmallWithoutFull::None));
        for &img in pool {
            pairs.push(CoverPair::WithoutFull(SmallWithoutFull::Attached(img)));
        }
        for &full in pool {
            pairs.push(CoverPair::WithFull {
                full,
                small: SmallWithFull::None,
            });
            pairs.push(CoverPair::WithFull {
                full,
                small: SmallWithFull::Generate,
            });
            for &small in pool {
                pairs.push(CoverPair::WithFull {
                    full,
                    small: SmallWithFull::Attached(small),
                });
            }
        }
        pairs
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

    #[test]
    fn cover_selector_transition_preserves_invariants_exhaustively() {
        let pairs = all_pairs(&POOL);
        let mut choices = vec![Choice::None, Choice::Generate];
        choices.extend(POOL.into_iter().map(Choice::Attached));

        for &poster in &pairs {
            for &landscape in &pairs {
                let before = CoverArt { poster, landscape };
                if !unique(before) {
                    continue;
                }
                for slot in Slot::ALL {
                    for &choice in &choices {
                        let invalid_dup = matches!(choice, Choice::Attached(id)
                            if before.slot_of(id).is_some_and(|occ| occ != slot));
                        let invalid_gen = choice == Choice::Generate
                            && slot
                                .parent()
                                .is_none_or(|p| before.choice(p) == Choice::None);
                        let res = before.choose(slot, choice);
                        if invalid_dup || invalid_gen {
                            assert_eq!(res, None, "{before:?} -> ({slot:?}, {choice:?})");
                            continue;
                        }
                        let after = res.expect("valid transition should succeed");
                        assert!(unique(after), "duplicate image after {slot:?} = {choice:?}");
                        assert_eq!(after.choice(slot), choice);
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
                }
            }
        }
    }

    #[test]
    fn full_cover_selection_preserves_an_explicit_small_choice_exhaustively() {
        let pairs = all_pairs(&POOL[..3]);
        for (full_slot, small_slot) in [
            (Slot::Poster, Slot::SmallPoster),
            (Slot::Landscape, Slot::SmallLandscape),
        ] {
            for &pair in &pairs {
                let before = match full_slot {
                    Slot::Poster => CoverArt {
                        poster: pair,
                        landscape: CoverPair::default(),
                    },
                    _ => CoverArt {
                        poster: CoverPair::default(),
                        landscape: pair,
                    },
                };
                if !unique(before) {
                    continue;
                }
                for &img in &POOL[..3] {
                    if before.slot_of(img).is_some_and(|occ| occ != full_slot) {
                        continue;
                    }
                    let after = before
                        .choose(full_slot, Choice::Attached(img))
                        .expect("valid full-slot replacement");
                    let was_default = matches!(
                        pair,
                        CoverPair::WithoutFull(SmallWithoutFull::DefaultOnFirstFill)
                    );
                    let expected = if was_default {
                        Choice::Generate
                    } else {
                        before.choice(small_slot)
                    };
                    assert_eq!(after.choice(small_slot), expected);
                }
            }
        }
    }
}
