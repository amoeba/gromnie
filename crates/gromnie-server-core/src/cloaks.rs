//! Cloaks, which someone wears over everything else. They have levels of their own, a set that
//! makes a skill better, and an effect that sometimes helps when their wearer is hit.
//!
//! Unless a comment says otherwise, it's from retail captures of January 2017: 2,666 cloaks that
//! someone examined, 263 times again after the wearer had earned something.
//!
//! A cloak gains all experience that its wearer gets for kills, also those of fellows, and for
//! quests, but none for using skills. That goes on when the wearer is at the highest level, and ends
//! when the cloak is at its own. Three more things don't count, which is from ACE (`GrantXP` in
//! `Player_Xp.cs`): what vassals earn, what an operator gives, and shares of what fellows get for
//! using skills.
//!
//! What its wearer earns isn't added to it each time, which would be one more thing to store for
//! each kill. Instead, `CharacterStats::item_experience` counts that, and a worn cloak knows what the
//! count was when someone put it on.
//!
//! How often the effect helps is our own estimate: see `chance`. What counts is what a hit would take
//! after armor, shields and resistances, also if it's critical. It can save someone from dying, and
//! works again right after it did.

use asheron_rs::enums::{CoverageMask, EquipMask, EquipmentSet};

use crate::items::definitions::{CHEVRON_CLOAK, PLAIN_CLOAK};
use crate::items::{Definition, Own, Stack};

/// Where cloaks are worn, and what they cover, both as in the captures. asheron-rs has no names for
/// these. ACE calls the first `Cloak` in its `EquipMask`, and has the second only in ACE World.
pub(crate) const SLOT: EquipMask = EquipMask::from_bits_retain(0x0800_0000);
pub(crate) const COVERAGE: CoverageMask = CoverageMask::from_bits_retain(0x2_0000);

/// How much experience the first level takes. Each of the others takes twice as much as the one
/// before, which is what `ItemXpStyle::ScalesWithLevel` means.
pub(crate) const FIRST_LEVEL: u64 = 1_000_000_000;

/// How far a cloak can get at most. Most can't.
const MAX_LEVEL: u32 = 5;

/// How far one gets that doesn't say so.
pub(crate) const USUAL_MAX_LEVEL: u32 = 1;

/// No spells work on things that resist this much (ACE's `IsEnchantable`). All cloaks had it.
pub(crate) const RESISTS_ALL: i32 = 9999;

/// What one has gained that doesn't say so and can only get to level 1. Of those
/// that monsters had left, 418 of 419 had this much, and 1,289 of 1,292 that can get further had none.
const USUAL_EXPERIENCE: u64 = 750_000_000;

/// Cloaked in Skill, which makes all skills better for a while.
const CLOAKED_IN_SKILL: u16 = 5753;

/// What a cloak does sometimes when its wearer is hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// It casts this spell.
    Spell(u16),
    /// It takes some of the damage away.
    LessDamage,
}

impl Effect {
    /// What clients were told as `PropertyInt::CloakWeaveProc`. asheron-rs has no names for
    /// these. In the captures, 1 came with a spell and 2 without one, all 2,666 times.
    pub(crate) fn number(self) -> i32 {
        match self {
            Self::Spell(_) => 1,
            Self::LessDamage => 2,
        }
    }

    pub(crate) fn spell(self) -> Option<u16> {
        match self {
            Self::Spell(spell) => Some(spell),
            Self::LessDamage => None,
        }
    }
}

/// What hurts someone who wears a cloak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Harm {
    /// A weapon, an arrow, or what monsters have instead.
    Hit,
    /// A tick of the curses on them.
    Curse,
    /// A spell that takes health at once.
    Spell,
}

/// How often an effect helps, for each level of the cloak and as much damage as its wearer's highest
/// health.
///
/// This is OUR OWN ESTIMATE, as nobody knows retail's formula. In 103,153 captured hits on players
/// whose cloak had a level, it predicts 229 effects, and there were 233. But two players account for
/// 122 of these, and hits of 0.5 to 1% of someone's health made cloaks take damage away more often: 30
/// times instead of 17. 407 ticks of curses had 12 effects, and it predicts 8.
///
/// ACE's (`Cloak.cs`, which says that it isn't retail's either) predicts about 1,425, and has a wait of
/// 5 seconds between two. In the captures, there were five pairs within that, some in the same second.
const CHANCE: f64 = 0.05;

/// How much of that is left for a spell that takes health at once. This is OUR OWN ESTIMATE too, and it
/// rests on only 3 effects, where `CHANCE` predicts 30 for 1,418 spells. All three are certain: the
/// player read in the same moment that the spell did 0 points. Two were bolts and one an arc, all by
/// monsters, which is too few to tell kinds of spells or casters apart. ACE has no such difference.
const TAKES_FROM_SPELLS: f64 = 0.1;

/// The same for cloaks that cast a spell: none did in 3,362 spells, where `CHANCE` predicts 58.
const CASTS_AT_SPELLS: f64 = 0.0;

/// How likely the effect of a cloak at this level helps against something that takes this share of its
/// wearer's highest health.
pub(crate) fn chance(effect: Effect, level: u32, harm: Harm, share: f64) -> f64 {
    let left = match (harm, effect) {
        (Harm::Hit | Harm::Curse, _) => 1.0,
        (Harm::Spell, Effect::LessDamage) => TAKES_FROM_SPELLS,
        (Harm::Spell, Effect::Spell(_)) => CASTS_AT_SPELLS,
    };
    CHANCE * f64::from(level) * share.clamp(0.0, 1.0) * left
}

/// How much damage a cloak takes away at most. In the captures, 120 of 122 were down to 0, and one
/// was from 261 to 61.
const TAKES_AWAY: u32 = 200;

/// The same if another player did it. One in the captures was from 162 to 62, most likely by a player,
/// and ACE has the same.
const TAKES_AWAY_FROM_PLAYERS: u32 = 100;

/// What a cloak leaves of this much damage.
pub(crate) fn reduced(damage: u32, by_player: bool) -> u32 {
    damage.saturating_sub(match by_player {
        true => TAKES_AWAY_FROM_PLAYERS,
        false => TAKES_AWAY,
    })
}

/// How many of these points are still there if a cloak left only `left` of the `whole` damage: what the
/// caster of a drain gains, for example, as that can't be what the target didn't lose.
pub(crate) fn scaled(points: u32, left: u32, whole: u32) -> u32 {
    if left >= whole {
        return points;
    }
    (u64::from(points) * u64::from(left) / u64::from(whole)) as u32
}

/// What makes a cloak different from other clothes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cloak {
    pub(crate) max_level: u32,
    /// Since it was made.
    pub(crate) experience: u64,
    pub(crate) set: SkillSet,
    pub(crate) effect: Effect,
}

/// The sets that cloaks here can have.
///
/// TODO: The captures have 38.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkillSet {
    MeleeDefense,
}

impl SkillSet {
    pub(crate) fn number(self) -> i32 {
        match self {
            Self::MeleeDefense => EquipmentSet::CloakMeleeDefense as i32,
        }
    }

    /// The spells that make the skill better, one for each level.
    fn spells(self) -> [u16; MAX_LEVEL as usize] {
        match self {
            Self::MeleeDefense => [5693, 5694, 5695, 5696, 5697],
        }
    }
}

/// The set that this spell belongs to, which clients are told with it.
pub(crate) fn set_of(spell: u16) -> EquipmentSet {
    if SkillSet::MeleeDefense.spells().contains(&spell) {
        EquipmentSet::CloakMeleeDefense
    } else {
        EquipmentSet::None
    }
}

impl Cloak {
    /// `None` if it isn't a cloak. In retail, each class could have each effect.
    pub(crate) fn of(stack: &Stack) -> Option<Self> {
        let effect = match stack.class() {
            PLAIN_CLOAK => Effect::LessDamage,
            CHEVRON_CLOAK => Effect::Spell(CLOAKED_IN_SKILL),
            _ => return None,
        };
        let own = stack.own.as_ref().map(Own::values);
        let max_level = own.and_then(|it| it.max_level).unwrap_or(USUAL_MAX_LEVEL);
        let usual = match max_level {
            USUAL_MAX_LEVEL => USUAL_EXPERIENCE,
            _ => 0,
        };
        Some(Self {
            max_level,
            experience: own.and_then(|it| it.item_experience).unwrap_or(usual),
            set: SkillSet::MeleeDefense,
            effect,
        })
    }

    pub(crate) fn level(&self) -> u32 {
        let reached = |level: &u32| experience_for(*level) <= self.experience;
        (1..=self.max_level).take_while(reached).count() as u32
    }

    /// The spell of its set that works now. In the captures, cloaks below level 1 had none.
    pub(crate) fn spell(&self) -> Option<u16> {
        let index = self.level().checked_sub(1)?;
        self.set.spells().get(index as usize).copied()
    }

    /// How much experience it has once it got this much more.
    pub(crate) fn after(&self, gained: u64) -> u64 {
        let experience = self.experience.saturating_add(gained);
        experience.min(experience_for(self.max_level))
    }
}

/// How much experience a cloak needs in all for this level.
fn experience_for(level: u32) -> u64 {
    FIRST_LEVEL * ((1 << level) - 1)
}

/// Whether a cloak can be like this. None had more experience than its highest level takes.
pub(crate) fn is_possible(max_level: Option<u32>, experience: Option<u64>) -> bool {
    let max_level = max_level.unwrap_or(USUAL_MAX_LEVEL);
    (1..=MAX_LEVEL).contains(&max_level)
        && experience.is_none_or(|it| it <= experience_for(max_level))
}

/// Which level someone needs to wear a cloak that can get this far, as `Definition::requirements`.
/// TODO: 258 of the 2,666 needed 180, whatever that was. 251 of those had a rating, and no others
/// did, so that goes with ratings, which nothing here has.
pub(crate) fn requirements(max_level: u32) -> String {
    format!("7 1 {}", 30 * max_level)
}

/// The number in the corner of its icon, which is how far it can get.
pub(crate) fn icon_overlay(max_level: u32) -> u32 {
    0x6C33 + max_level
}

impl Definition {
    pub(crate) fn is_cloak(&self) -> bool {
        self.slots == Some(SLOT.bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::temporary;

    #[test]
    fn each_level_takes_twice_as_much_as_the_one_before() {
        let billions = [1, 2, 3, 4, 5].map(|level| experience_for(level) / 1_000_000_000);
        assert_eq!(billions, [1, 3, 7, 15, 31]);
    }

    #[test]
    fn a_cloak_has_the_level_and_the_spell_that_its_experience_reaches() {
        let cloak = |max_level, experience| Cloak {
            max_level,
            experience,
            set: SkillSet::MeleeDefense,
            effect: Effect::LessDamage,
        };
        for (experience, level, spell) in [
            (0, 0, None),
            (999_999_999, 0, None),
            (1_000_000_000, 1, Some(5693)),
            (2_999_999_999, 1, Some(5693)),
            (3_000_000_000, 2, Some(5694)),
            (31_000_000_000, 5, Some(5697)),
        ] {
            let cloak = cloak(5, experience);
            assert_eq!((cloak.level(), cloak.spell()), (level, spell));
        }
        assert_eq!(cloak(2, 2_999_999_999).after(5), 3_000_000_000);
        assert_eq!(cloak(2, 5).after(5), 10);
        assert_eq!(cloak(2, 5).after(u64::MAX), 3_000_000_000);
    }

    /// The captures have all five.
    #[test]
    fn the_icon_says_how_far_it_can_get() {
        assert_eq!(
            [1, 2, 3, 4, 5].map(icon_overlay),
            [0x6C34, 0x6C35, 0x6C36, 0x6C37, 0x6C38]
        );
    }

    #[test]
    fn spells_for_armor_do_not_work_on_cloaks() {
        let all = temporary();
        let (cloaks, others): (Vec<_>, Vec<_>) = all.iter().partition(|it| it.is_cloak());
        let classes: Vec<u32> = cloaks.iter().map(|it| it.class).collect();
        assert_eq!(classes, [PLAIN_CLOAK, CHEVRON_CLOAK]);
        assert!(cloaks.iter().all(|it| !it.is_vestment()));
        assert!(others.iter().any(|it| it.is_vestment()));
    }

    #[test]
    fn the_chance_grows_with_the_level_and_the_damage() {
        let casts = Effect::Spell(CLOAKED_IN_SKILL);
        for (effect, level, harm, share, expected) in [
            (casts, 0, Harm::Hit, 1.0, 0.0),
            (casts, 1, Harm::Hit, 0.1, 0.005),
            (casts, 5, Harm::Hit, 0.1, 0.025),
            (casts, 5, Harm::Hit, 1.0, 0.25),
            (casts, 5, Harm::Hit, 7.0, 0.25),
            (casts, 5, Harm::Curse, 0.1, 0.025),
            (casts, 5, Harm::Spell, 1.0, 0.0),
            (Effect::LessDamage, 3, Harm::Hit, 0.1, 0.015),
            (Effect::LessDamage, 3, Harm::Curse, 0.1, 0.015),
            (Effect::LessDamage, 3, Harm::Spell, 0.1, 0.0015),
        ] {
            let chance = chance(effect, level, harm, share);
            assert!((chance - expected).abs() < 1e-12, "{chance} {expected}");
        }
    }

    /// All of these are from the captures, but for the last one.
    #[test]
    fn a_cloak_takes_a_lot_of_damage_away_but_not_all() {
        assert_eq!([120, 187, 261].map(|it| reduced(it, false)), [0, 0, 61]);
        assert_eq!([162, 99].map(|it| reduced(it, true)), [62, 0]);
    }

    #[test]
    fn a_drain_gives_its_caster_no_more_than_it_takes() {
        assert_eq!(scaled(90, 180, 180), 90);
        assert_eq!(scaled(90, 80, 180), 40);
        assert_eq!(scaled(90, 0, 180), 0);
        assert_eq!(scaled(5, 0, 0), 5);
    }

    #[test]
    fn sets_and_effects_have_the_numbers_of_retail() {
        assert_eq!(SkillSet::MeleeDefense.number(), 71);
        assert_eq!(Effect::Spell(CLOAKED_IN_SKILL).number(), 1);
        assert_eq!(Effect::LessDamage.number(), 2);
    }
}
