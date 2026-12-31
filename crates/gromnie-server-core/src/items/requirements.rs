//! What someone needs before they can wear or hold an item, such as a skill.
//!
//! Characters only need it when they put the item on: in the captures, items stayed on when a
//! spell ended without which their owner couldn't have worn them, and it's the same in ACE.

use asheron_rs::enums::WieldRequirement;

use super::Definition;
use crate::experience::CharacterStats;
use crate::skills;

/// One of up to four things that an item needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Requirement {
    /// `WieldRequirement`
    pub(crate) kind: u32,
    /// Which skill or attribute. Retail had 1 for levels.
    pub(crate) what: u32,
    pub(crate) least: u32,
}

impl Requirement {
    /// Nobody meets one of a kind that isn't here.
    ///
    /// TODO: Training, vitals, attributes with spells, kinds of creatures and heritages, which
    /// no item here needs yet.
    fn is_met(self, stats: &CharacterStats) -> bool {
        let skill = || skills::info(self.what);
        // Numbers in asheron-rs start with 1, and are in the order of `CharacterStats`.
        let index = (self.what as usize).checked_sub(1);
        let attribute = || index.and_then(|index| stats.attributes.get(index));
        let kind = i32::try_from(self.kind).ok();
        let has = match kind.and_then(|kind| WieldRequirement::try_from(kind).ok()) {
            Some(WieldRequirement::Skill) => skill().map(|it| stats.untrained_level(it)),
            Some(WieldRequirement::RawSkill) => skill().map(|it| stats.base_untrained_level(it)),
            Some(WieldRequirement::RawAttrib) => attribute().map(|it| it.base()),
            Some(WieldRequirement::Level) => Some(stats.level),
            _ => None,
        };
        has.is_some_and(|has| has >= self.least)
    }
}

impl Definition {
    /// What someone needs to wear or hold it. `None` if that makes no sense.
    pub(crate) fn requirements(&self) -> Option<Vec<Requirement>> {
        let numbers = self.requirements.iter();
        let numbers = numbers.flat_map(|it| it.split_whitespace());
        let numbers: Vec<u32> = numbers.map(str::parse).collect::<Result<_, _>>().ok()?;
        let requirements = numbers.chunks(3).map(|numbers| match *numbers {
            [kind, what, least] => Some(Requirement { kind, what, least }),
            _ => None,
        });
        requirements.collect()
    }

    /// Whether a character with these stats can put it on now.
    pub(crate) fn can_be_put_on(&self, stats: &CharacterStats) -> bool {
        let requirements = self.requirements();
        requirements.is_some_and(|all| all.iter().all(|it| it.is_met(stats)))
    }

    /// Whether someone who changes from `before` to `after` loses anything that it needs.
    pub(crate) fn is_lost_by(&self, before: &CharacterStats, after: &CharacterStats) -> bool {
        let requirements = self.requirements().unwrap_or_default();
        let mut requirements = requirements.iter();
        requirements.any(|it| it.is_met(before) && !it.is_met(after))
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::SkillId;

    use super::*;
    use crate::enchantments::Enchantment;
    use crate::items::definitions::temporary;
    use crate::spells;

    fn needing(requirements: &str) -> Definition {
        Definition {
            requirements: Some(requirements.into()),
            ..temporary().remove(0)
        }
    }

    #[test]
    fn everyone_can_put_on_what_needs_nothing() {
        let shirt = Definition {
            requirements: None,
            ..needing("")
        };
        assert_eq!(shirt.requirements(), Some(Vec::new()));
        assert!(shirt.can_be_put_on(&CharacterStats::new()));
    }

    #[test]
    fn the_exact_number_is_enough() {
        let mut stats = CharacterStats::new();
        stats.level = 30;
        stats.attributes[0].innate = 50;
        stats.attributes[0].ranks = 50;
        for (requirement, is_met) in [
            ("7 1 30", true),
            ("7 1 31", false),
            ("4 1 100", true),
            ("4 1 101", false),
            ("4 2 100", false),
            ("4 2 10", true),
        ] {
            assert_eq!(needing(requirement).can_be_put_on(&stats), is_met);
        }
    }

    #[test]
    fn all_of_several_count() {
        let mut stats = CharacterStats::new();
        stats.level = 30;
        assert!(needing("7 1 30 4 1 10").can_be_put_on(&stats));
        assert!(!needing("7 1 30 4 1 11").can_be_put_on(&stats));
        assert!(!needing("7 1 31 4 1 10").can_be_put_on(&stats));
    }

    /// Operators can have changed them.
    #[test]
    fn nobody_can_put_on_what_needs_something_unknown() {
        let stats = CharacterStats::new();
        for requirements in [
            "7 1",
            "0 0 0",
            "99 1 0",
            "1 999 0",
            "4 0 0",
            "4 7 0",
            "7 1 99999999999",
        ] {
            assert!(
                !needing(requirements).can_be_put_on(&stats),
                "{requirements}"
            );
        }
    }

    #[test]
    fn skills_count_without_training() {
        let mut stats = CharacterStats::new();
        // A third of strength and coordination
        stats.attributes[0].innate = 100;
        stats.attributes[3].innate = 50;
        let axes = SkillId::HeavyWeapons as u32;
        for kind in [1, 2] {
            assert!(needing(&format!("{kind} {axes} 50")).can_be_put_on(&stats));
            assert!(!needing(&format!("{kind} {axes} 51")).can_be_put_on(&stats));
        }
    }

    #[test]
    fn a_change_can_leave_someone_without_what_they_had() {
        let with = |strength, coordination| {
            let mut stats = CharacterStats::new();
            stats.attributes[0].innate = strength;
            stats.attributes[3].innate = coordination;
            stats
        };
        for (requirements, before, after, is_lost) in [
            ("4 1 90", with(100, 40), with(90, 50), false),
            ("4 1 91", with(100, 40), with(90, 50), true),
            // They didn't have it anyway.
            ("4 1 101", with(100, 40), with(90, 50), false),
            // One of two is enough, also if the other wasn't there.
            ("4 1 91 7 1 200", with(100, 40), with(90, 50), true),
            ("4 4 40", with(100, 40), with(90, 50), false),
            ("7 1", with(100, 40), with(90, 50), false),
            // Fletching is a third of coordination and focus, and focus is 10: from 37 to 33. In
            // the captures, arrows that need it stopped such a change.
            ("2 37 33", with(50, 100), with(60, 90), false),
            ("2 37 34", with(50, 100), with(60, 90), true),
            ("1 37 34", with(50, 100), with(60, 90), true),
        ] {
            let item = needing(requirements);
            assert_eq!(item.is_lost_by(&before, &after), is_lost, "{requirements}");
        }
    }

    /// Leadership goes by nothing but experience.
    #[test]
    fn spells_only_count_for_some_requirements() {
        let leadership = SkillId::Leadership as u32;
        let spells = spells::temporary().into_iter();
        // Invulnerability Self I, which adds 10 to Melee Defense
        let mut spell = spells.into_iter().find(|it| it.id == 18).unwrap();
        spell.stat_key = leadership;
        let mut stats = CharacterStats::new();
        stats.enchantments.add(Enchantment::cast(&spell, 1, 0));
        assert!(needing(&format!("1 {leadership} 10")).can_be_put_on(&stats));
        assert!(!needing(&format!("1 {leadership} 11")).can_be_put_on(&stats));
        assert!(!needing(&format!("2 {leadership} 1")).can_be_put_on(&stats));
    }

    /// Everything here has to be possible for someone.
    #[test]
    fn all_items_need_something_that_someone_can_have() {
        let mut stats = CharacterStats::new();
        stats.level = 275;
        for attribute in &mut stats.attributes {
            attribute.innate = 1000;
        }
        let leadership = SkillId::Leadership as u32;
        for definition in temporary() {
            let requirements = definition.requirements().unwrap();
            // Attributes don't help with it.
            let is_other = requirements.iter().all(|it| it.what != leadership);
            assert!(
                !is_other || definition.can_be_put_on(&stats),
                "{}",
                definition.name
            );
        }
    }
}
