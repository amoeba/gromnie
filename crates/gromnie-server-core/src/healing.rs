//! Healing kits: how likely someone is to heal with one, and how much.
//!
//! The chance is that of ACE (`Healer.cs` at 5929bee4) and GDLE. ACE marks its amounts as
//! guesses, and heals in 90 captures from January 2017 don't fit them, so those are GDLE's
//! (`CPlayerWeenie::PerformUseEx`), which do.

use crate::items::Definition;
use crate::skills;

/// How often a heal is an expert one: 19.9% of 22,859 in the captures.
pub(crate) const EXPERT_CHANCE: f64 = 0.199;

/// How much more an expert heal is. Fitted, as nobody has the number: 4,987 heals in the
/// captures were compared with 1,239 expert ones, each only with those of the same player
/// with the same kit, which made 122 groups. The likeliest factor is 1.065, with a 95%
/// interval from 1.04 to 1.085. Heals up to the most health that someone can have count
/// as at least that much. Those who trained the skill (1.055) and those who specialized
/// in it (1.04) don't differ measurably.
const EXPERT_FACTOR: f64 = 1.065;

/// How much health one point of stamina is worth, in ACE, GDLE and the captures.
const HEALTH_PER_STAMINA: u32 = 5;

/// What a healing kit does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Kit {
    /// What it adds to the skill.
    pub(crate) bonus: u32,
    /// By how much it multiplies what's healed.
    pub(crate) factor: f32,
}

impl Kit {
    /// `None` if it isn't a healing kit.
    pub(crate) fn of(definition: &Definition) -> Option<Self> {
        definition.max_uses?;
        Some(Self {
            bonus: definition.healing_bonus?,
            factor: definition.healing_factor?,
        })
    }
}

/// Someone who heals with a kit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Healer {
    pub(crate) skill: u32,
    pub(crate) is_specialized: bool,
    pub(crate) kit: Kit,
}

impl Healer {
    fn skill_with_kit(&self) -> f64 {
        f64::from(self.skill) + f64::from(self.kit.bonus)
    }

    /// How likely it is to work, from 0 to 1, if this much health is `missing`. It's
    /// harder for someone who's ready to fight.
    pub(crate) fn chance(&self, missing: u32, fights: bool) -> f64 {
        let practice = if self.is_specialized { 1.5 } else { 1.1 };
        let level = (self.skill_with_kit() * practice).round() as u32;
        skills::chance(level, difficulty(missing, fights))
    }

    /// How much health it gives, before any limit. `luck` is from 0 to 1.
    pub(crate) fn heals(&self, luck: f64, is_expert: bool) -> u32 {
        let (least, most) = if self.is_specialized {
            (0.09, 0.28)
        } else {
            (0.07, 0.235)
        };
        let share = least + (most - least) * luck;
        let factor = if is_expert { EXPERT_FACTOR } else { 1.0 };
        (self.skill_with_kit() * f64::from(self.kit.factor) * share * factor).round() as u32
    }
}

/// How hard it is to heal someone who's `missing` this much health.
pub(crate) fn difficulty(missing: u32, fights: bool) -> u32 {
    let hurry = if fights { 1.1 } else { 1.0 };
    (f64::from(missing) * 2.0 * hurry).round() as u32
}

/// How much of a heal someone gets who's `missing` this much health, and how much stamina
/// it costs. With less `stamina` than that, it's only as much as that's enough for.
pub(crate) fn limit(amount: u32, missing: u32, stamina: u32) -> (u32, u32) {
    let amount = amount.min(missing);
    // Rounded to the nearest
    let cost = amount.saturating_add(HEALTH_PER_STAMINA / 2) / HEALTH_PER_STAMINA;
    if cost > stamina {
        (stamina * HEALTH_PER_STAMINA, stamina)
    } else {
        (amount, cost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healer(skill: u32, is_specialized: bool) -> Healer {
        let kit = Kit {
            bonus: 50,
            factor: 1.0,
        };
        Healer {
            skill,
            is_specialized,
            kit,
        }
    }

    /// A character with this skill healed 13 to 42 with a Handy Healing Kit in the
    /// captures, most of the time.
    #[test]
    fn amounts_fit_the_captures() {
        let healer = healer(88, true);
        assert_eq!(healer.heals(0.0, false), 12);
        assert_eq!(healer.heals(1.0, false), 39);
        assert_eq!(healer.heals(1.0, true), 41);
    }

    #[test]
    fn specialists_heal_more_and_kits_multiply_it() {
        let trained = healer(150, false);
        assert_eq!(
            [0.0, 0.5, 1.0].map(|it| trained.heals(it, false)),
            [14, 31, 47]
        );
        let special = healer(150, true);
        assert_eq!(
            [0.0, 0.5, 1.0].map(|it| special.heals(it, false)),
            [18, 37, 56]
        );
        let kit = Kit {
            factor: 1.5,
            ..trained.kit
        };
        assert_eq!(Healer { kit, ..trained }.heals(0.0, false), 21);
    }

    #[test]
    fn chances_are_even_if_the_skill_is_as_high_as_the_difficulty() {
        // 200 with the kit, so 220 or 300
        assert_eq!(healer(150, false).chance(110, false), 0.5);
        assert_eq!(healer(150, false).chance(100, true), 0.5);
        assert_eq!(healer(150, true).chance(150, false), 0.5);
        assert!(healer(150, true).chance(110, false) > 0.9);
        assert!(healer(150, false).chance(200, false) < 0.01);
    }

    #[test]
    fn nobody_heals_more_than_what_is_missing_or_their_stamina_is_enough_for() {
        assert_eq!(limit(30, 100, 60), (30, 6));
        assert_eq!(limit(30, 12, 60), (12, 2));
        assert_eq!(limit(30, 13, 60), (13, 3));
        assert_eq!(limit(30, 2, 60), (2, 0));
        assert_eq!(limit(30, 100, 4), (20, 4));
        assert_eq!(limit(30, 100, 0), (0, 0));
        assert_eq!(limit(30, 0, 60), (0, 0));
    }
}
