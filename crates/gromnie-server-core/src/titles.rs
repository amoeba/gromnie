//! The titles that a character has earned, and the one that it shows. The
//! server decides which ones those are; clients only choose among them.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// What everyone can call themselves.
const ADVENTURER: u32 = 1;
/// The titles for the templates in character creation, in their order: custom
/// (Adventurer), Bow Hunter, Swashbuckler, Life Caster, War Mage, Wayfarer and
/// Soldier. They're in the retail client's `client_portal.dat` (iteration 2072,
/// file 0x0E000002), and the same for each heritage that isn't an Olthoi's.
const TEMPLATE_TITLES: [u32; 7] = [ADVENTURER, 9, 12, 10, 13, 14, 11];
/// The heritages of Olthoi, and their titles. The data file says Adventurer,
/// but this is what the retail server gave them.
const OLTHOI_TITLES: [(u32, u32); 2] = [(12, 711), (13, 712)]; // Ripper, Acid Spitter

/// What the titles are called that new characters get. The client knows the names of all
/// titles, but this server only these.
pub(crate) fn name(title: u32) -> Option<&'static str> {
    Some(match title {
        ADVENTURER => "Adventurer",
        9 => "Bow Hunter",
        10 => "Life Caster",
        11 => "Soldier",
        12 => "Swashbuckler",
        13 => "War Mage",
        14 => "Wayfarer",
        711 => "Ripper",
        712 => "Acid Spitter",
        _ => return None,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Titles {
    earned: BTreeSet<u32>,
    shown: u32,
}

/// The character hasn't earned this title, or it doesn't exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotEarned;

impl Titles {
    /// What a new character gets. `template` is the client's choice, so it can
    /// be anything.
    pub(crate) fn starting(heritage: u32, template: u32) -> Self {
        let olthoi = OLTHOI_TITLES.iter().find(|(id, _)| *id == heritage);
        let title = match olthoi {
            Some((_, title)) => *title,
            None => usize::try_from(template)
                .ok()
                .and_then(|template| TEMPLATE_TITLES.get(template).copied())
                .unwrap_or(ADVENTURER),
        };
        Self {
            earned: [title].into(),
            shown: title,
        }
    }

    /// Give a character without titles what it would get if it were new. That's
    /// for those that are older than titles; nobody knows their template
    /// anymore.
    pub(crate) fn fill_in(&mut self, heritage: u32) {
        if self.earned.is_empty() {
            *self = Self::starting(heritage, 0);
        }
    }

    /// Returns whether the title is new. It isn't shown.
    pub(crate) fn earn(&mut self, title: u32) -> bool {
        self.earned.insert(title)
    }

    pub(crate) fn show(&mut self, title: u32) -> Result<(), NotEarned> {
        if !self.earned.contains(&title) {
            return Err(NotEarned);
        }
        self.shown = title;
        Ok(())
    }

    pub(crate) fn shown(&self) -> u32 {
        self.shown
    }

    pub(crate) fn earned(&self) -> &BTreeSet<u32> {
        &self.earned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_have_the_titles_that_retail_gave() {
        // Heritage, template and title, from the character creations in retail
        // captures.
        for (heritage, template, title) in [
            (1, 0, 1),
            (1, 1, 9),
            (1, 2, 12),
            (1, 3, 10),
            (1, 4, 13),
            (1, 5, 14),
            (1, 6, 11),
            (2, 4, 13),
            (9, 6, 11),
            (11, 0, 1),
            (12, 0, 711),
            (13, 0, 712),
        ] {
            let titles = Titles::starting(heritage, template);
            assert_eq!(titles.shown(), title, "{heritage} {template}");
            assert_eq!(titles.earned(), &[title].into());
        }
    }

    #[test]
    fn a_made_up_template_only_makes_an_adventurer() {
        for (heritage, template, title) in [
            (1, 7, 1),
            (1, 711, 1),
            (99, u32::MAX, 1),
            (u32::MAX, 0, 1),
            (12, 1, 711),
        ] {
            assert_eq!(Titles::starting(heritage, template).shown(), title);
        }
    }

    #[test]
    fn a_new_title_is_not_shown_at_once() {
        let mut titles = Titles::starting(1, 0);
        assert!(titles.earn(425) && !titles.earn(425));
        assert_eq!(titles.earned(), &[1, 425].into());
        assert_eq!(titles.shown(), 1);
        assert_eq!(titles.show(425), Ok(()));
    }

    #[test]
    fn only_an_earned_title_can_be_shown() {
        let mut titles: Titles =
            serde_json::from_str(r#"{"earned": [9, 1, 9], "shown": 9}"#).unwrap();
        assert_eq!(titles.earned().len(), 2, "there are no duplicates");
        assert_eq!(titles.show(1), Ok(()));
        for title in [0, 2, 894, u32::MAX] {
            assert_eq!(titles.show(title), Err(NotEarned));
            assert_eq!(titles.shown(), 1);
        }
        titles.fill_in(12);
        assert_eq!(titles.earned().len(), 2, "that's only for older characters");
    }
}
