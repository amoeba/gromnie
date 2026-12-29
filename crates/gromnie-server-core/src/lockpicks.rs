//! Lockpicks: how likely someone is to pick a lock with one.
//!
//! The chance and what a lockpick adds to the skill are ACE's (`Lock.cs` at 5929bee4). They fit
//! the 833 uses in the retail captures from January 2017.

use asheron_rs::enums::ObjectDescriptionFlag;

use crate::experience::CharacterStats;
use crate::items::Definition;
use crate::skills::{self, LOCKPICK};

/// How much stamina each try takes. In the captures, it was 2 for 717 of 787 of them.
///
/// TODO: It was 3 for the others, and it isn't clear why.
pub(crate) const STAMINA_COST: u32 = 2;

/// The skill that retail showed those who didn't train it their chance for, whatever their
/// attributes were. In the captures, that was 21% for a resistance of 50, so it could also have
/// been 7.
const UNTRAINED: u32 = 6;

/// How much a lockpick adds to the skill. `None` if this isn't one.
pub(crate) fn bonus(definition: &Definition) -> Option<u32> {
    let behavior = ObjectDescriptionFlag::from_bits_retain(definition.behavior);
    let is_lockpick = behavior.contains(ObjectDescriptionFlag::LOCKPICK);
    definition
        .lockpick_bonus
        .filter(|_| is_lockpick && definition.max_uses.is_some())
}

/// How good someone is at picking locks without a lockpick. `None` if they didn't train it.
pub(crate) fn skill(stats: &CharacterStats) -> Option<u32> {
    stats.skill_level(skills::info(LOCKPICK)?)
}

/// How likely someone is to pick a lock, in percent, as examining the lock shows it. That's
/// without what a lockpick adds.
pub(crate) fn shown_chance(stats: &CharacterStats, resistance: u32) -> u32 {
    let level = skill(stats).unwrap_or(UNTRAINED);
    (skills::chance(level, resistance) * 100.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions;

    #[test]
    fn only_lockpicks_pick_locks() {
        let picks = definitions::temporary().into_iter();
        let picks = picks.filter_map(|it| Some((bonus(&it)?, it.name)));
        let expected = [
            (0, "Plain Lockpick"),
            (10, "Excellent Lockpick"),
            (0, "Reliable Lockpick"),
        ];
        let expected = expected.map(|(bonus, name)| (bonus, name.to_string()));
        assert_eq!(picks.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn untrained_players_see_the_chance_that_retail_showed() {
        let mut stats = CharacterStats::new();
        assert_eq!(shown_chance(&stats, 50), 21);
        stats.attributes[3].innate = 290;
        assert_eq!(shown_chance(&stats, 50), 21);
    }
}
