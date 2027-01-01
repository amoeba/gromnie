//! Augmentations: what players buy with their unspent experience, and keep for good.
//!
//! This is only what each of them is. `alterations` has the rules for buying them, and
//! `connection::alterations` asks the player first.

use asheron_rs::enums::PropertyInt;
use serde::{Deserialize, Serialize};

/// What `Definition::augmentation` can be, from ACE's `AugmentationType`, as asheron-rs has no names
/// for it.
pub(crate) const BURDEN_LIMIT: u32 = 13;
pub(crate) const DEATH_SPELL_LOSS: u32 = 15;

/// How many burden units someone can carry for each point of strength without being slowed down.
/// From ACE's `EncumbranceSystem`.
const CAPACITY: u32 = 150;
/// How much more that is for each Might of the Seventh Mule. The gem says 20%. The client works it
/// out by itself, in the same way (`EncumbranceSystem::EncumbranceCapacity` in Mag-nus/acclient-AI-RE
/// at 6d74cf5), and so do ACE and GDLE.
const MORE_CAPACITY: u32 = 30;

/// One that there is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Augmentation {
    /// Might of the Seventh Mule: the character can carry more.
    Carrying,
    /// Enduring Enchantment: spells that do the character good stay when it dies.
    LastingSpells,
}

impl Augmentation {
    pub const ALL: [Self; 2] = [Self::Carrying, Self::LastingSpells];

    pub(crate) fn from_number(number: u32) -> Option<Self> {
        match number {
            BURDEN_LIMIT => Some(Self::Carrying),
            DEATH_SPELL_LOSS => Some(Self::LastingSpells),
            _ => None,
        }
    }

    /// What it's called in retail.
    pub fn name(self) -> &'static str {
        match self {
            Self::Carrying => "Might of the Seventh Mule",
            Self::LastingSpells => "Enduring Enchantment",
        }
    }

    /// Where clients have how many of it their character has.
    pub(crate) fn property(self) -> PropertyInt {
        match self {
            Self::Carrying => PropertyInt::AugmentationIncreasedCarryingCapacity,
            Self::LastingSpells => PropertyInt::AugmentationSpellsRemainPastDeath,
        }
    }

    /// How many of it someone can have. The gems say so, and nobody in the captures had more. ACE has
    /// the same (`MaxAugs` in `AugmentationDevice.cs`).
    pub(crate) fn limit(self) -> u32 {
        match self {
            Self::Carrying => 5,
            Self::LastingSpells => 1,
        }
    }
}

/// How many of each a character has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Augmentations {
    #[serde(default)]
    carrying: u32,
    #[serde(default)]
    lasting_spells: u32,
}

impl Augmentations {
    pub fn count(&self, which: Augmentation) -> u32 {
        let count = match which {
            Augmentation::Carrying => self.carrying,
            Augmentation::LastingSpells => self.lasting_spells,
        };
        count.min(which.limit())
    }

    /// Get another one. Returns whether the character didn't have all of them yet.
    pub fn add(&mut self, which: Augmentation) -> bool {
        let count = self.count(which) + 1;
        if count > which.limit() {
            return false;
        }
        match which {
            Augmentation::Carrying => self.carrying = count,
            Augmentation::LastingSpells => self.lasting_spells = count,
        }
        true
    }

    /// How many burden units the character can carry for each point of strength without being slowed
    /// down.
    pub(crate) fn capacity(&self) -> u32 {
        CAPACITY + MORE_CAPACITY * self.count(Augmentation::Carrying)
    }

    /// Whether spells that do the character good stay when it dies.
    pub(crate) fn keeps_spells(&self) -> bool {
        self.count(Augmentation::LastingSpells) > 0
    }

    /// Those that the character has, and how many.
    pub fn all(&self) -> impl Iterator<Item = (Augmentation, u32)> {
        let all = Augmentation::ALL.map(|it| (it, self.count(it)));
        all.into_iter().filter(|(_, count)| *count > 0)
    }

    pub(crate) fn is_none(&self) -> bool {
        self.all().next().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_the_numbers_of_the_captures() {
        let numbers = Augmentation::ALL.map(|it| it.property() as u32);
        assert_eq!(numbers, [230, 232]);
    }

    #[test]
    fn nobody_can_have_more_than_the_limit() {
        for (which, limit) in [
            (Augmentation::Carrying, 5),
            (Augmentation::LastingSpells, 1),
        ] {
            let mut all = Augmentations::default();
            assert!(all.is_none());
            for count in 1..=limit {
                assert!(all.add(which));
                assert_eq!(all.all().collect::<Vec<_>>(), [(which, count)]);
            }
            let before = all.clone();
            assert!(!all.add(which));
            assert_eq!(all, before);
        }
        // Operators can have changed it.
        let stored = r#"{"carrying":4294967295,"lasting_spells":7}"#;
        let mut stored: Augmentations = serde_json::from_str(stored).unwrap();
        let counts = Augmentation::ALL.map(|it| stored.count(it));
        assert_eq!(counts, [5, 1]);
        assert!(!stored.add(Augmentation::Carrying));
    }

    #[test]
    fn each_mule_is_20_percent_more() {
        let mut all = Augmentations::default();
        let capacities = [0; 6].map(|_| {
            let capacity = all.capacity();
            all.add(Augmentation::Carrying);
            capacity
        });
        assert_eq!(capacities, [150, 180, 210, 240, 270, 300]);
    }
}
