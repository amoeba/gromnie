//! The numbers of melee combat: whether an attack hits, and what it does.
//!
//! Captures only show the results, so the formulas are ACE's, at commit 5929bee,
//! except where retail captures from January 2017 show something else.
//! Each function says where its formula is in `Source/ACE.Server`. Chance comes in
//! as `roll`, a number from 0 up to 1, so that each of them can be tested.

use asheron_rs::enums::{AttackHeight, AttackType, Command, DamageLocation, DamageType};

use crate::movement::Stance;

/// What bare hands do. The variance is ACE's (`WorldObjects/Player_Combat.cs`,
/// `GetBaseDamageMod`). ACE has 2 for the most, but in the captures, new players
/// with nothing in or on their hands did more: about 2.4 to 2.7 fits their hits.
/// 2.5 is the maintainer's pick from that range, not a value that's known.
pub(crate) const UNARMED: Damage = Damage {
    most: 2.5,
    variance: 0.75,
};
/// The weapon time of bare hands. ACE guesses 40, but in the captures an
/// unenchanted player with quickness 50 swung at speed 1.2, and one with
/// quickness 100 at 1.5, which is 0.
pub(crate) const UNARMED_TIME: u32 = 0;
/// How often a hit is critical (`WorldObjects/WorldObject_Weapon.cs`,
/// `GetWeaponCriticalChance`).
pub(crate) const CRITICAL_CHANCE: f32 = 0.1;

/// What an attack does before anything changes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Damage {
    pub(crate) most: f32,
    pub(crate) variance: f32,
}

/// How likely an attack is to hit (`WorldObjects/SkillCheck.cs`).
pub(crate) fn hit_chance(attack: u32, defense: u32) -> f64 {
    crate::skills::chance(attack, defense)
}

/// What strength multiplies the damage by (`WorldObjects/SkillFormula.cs`,
/// `GetAttributeMod`).
pub(crate) fn strength_factor(strength: u32) -> f32 {
    (1.0 + (strength as f32 - 55.0) * 0.011).max(1.0)
}

/// The same for coordination and bows.
pub(crate) fn coordination_factor(coordination: u32) -> f32 {
    (1.0 + (coordination as f32 - 55.0) * 0.008).max(1.0)
}

/// What armor leaves of the damage (`WorldObjects/SkillFormula.cs`,
/// `CalcArmorMod`).
pub(crate) fn armor_factor(armor: f32) -> f32 {
    const HALF: f32 = 200.0 / 3.0;
    if armor >= 0.0 {
        HALF / (armor + HALF)
    } else {
        1.0 - armor / HALF
    }
}

/// What a player's strength and endurance without spells leave of any damage
/// (`WorldObjects/Player_Combat.cs`, `GetNaturalResistance`).
pub(crate) fn natural_resistance(strength: u32, endurance: u32) -> f32 {
    let both = strength as f32 + endurance as f32;
    (1.0 - (both - 200.0) / 600.0).clamp(0.5, 1.0)
}

/// The damage of a hit before it's rounded, from the damage of the weapon, the power
/// bar (0 to 1), the attacker's strength or coordination as a factor, and the target's armor
/// and resistance there
/// (`Entity/DamageEvent.cs`, `DoCalculateDamage`). A critical hit does twice the
/// most that the weapon can do.
pub(crate) fn whole_damage(
    weapon: Damage,
    roll: f32,
    critical: bool,
    power: f32,
    attribute: f32,
    armor: f32,
    resistance: f32,
) -> f32 {
    let least = weapon.most * (1.0 - weapon.variance);
    let base = if critical {
        weapon.most * 2.0
    } else {
        least + (weapon.most - least) * roll
    };
    let power = power.clamp(0.0, 1.0) + 0.5;
    let whole = base * power * attribute;
    whole * armor_factor(armor) * resistance.max(0.0)
}

/// The points of health that a hit by a player takes.
///
/// ACE rounds to the nearest number, but retail rounded up: with a Training Cestus
/// (4 to 8), 8,121 hits by a player with strength 10 all did 2
/// or 3, and 931 of 932 critical hits did 5. No armor gives that with ACE's
/// rounding.
pub(crate) fn points_by_player(damage: f32) -> u32 {
    damage.ceil() as u32
}

/// The damage of a hit by a monster on a player before it's rounded. The effect
/// that players see depends on that. Monsters always use half of the power bar
/// (`WorldObjects/Monster_Melee.cs`, `GetCombatManeuver`).
pub(crate) fn monster_damage(
    weapon: Damage,
    roll: f32,
    critical: bool,
    strength: u32,
    armor: f32,
    resistance: f32,
) -> f32 {
    whole_damage(
        weapon,
        roll,
        critical,
        0.5,
        strength_factor(strength),
        armor,
        resistance,
    )
}

/// The points of health that such a hit takes. Hits on players without armor always
/// did some damage in the captures, and those on players with armor sometimes did
/// none. That fits ACE, which rounds to the nearest number.
pub(crate) fn points(damage: f32) -> u32 {
    damage.round() as u32
}

/// How much stamina a swing costs, from the burden of what the character holds, the
/// power bar (0 to 1) and their endurance without spells.
///
/// ACE's numbers (`WorldObjects/Player_Combat.cs`, `GetAttackStamina`) don't fit the
/// captures. There, a swing with the whole bar cost 2 with one weapon (burden 161 to 412)
/// and 3 with a shield too (720 to 1,140), and one with a third of it or less always 1.
/// That the burden makes the difference, and not the shield, is as in ACE.
/// What the power does is GDLE's formula, which fits. Endurance made it cheaper: 0.969 of
/// that at 100 and 0.722 at 200, over 60,000 swings, by rounding up or down at random.
/// The rest of the line through those two is a guess, with ACE's limit of a half.
pub(crate) fn stamina_cost(burden: u32, power: f32, endurance: u32, roll: f64) -> u32 {
    let whole = f64::from(2 + burden / 700);
    let whole = whole * (0.25 + 0.75 * f64::from(power.clamp(0.0, 1.0)));
    let share = 0.5 + (290.0 - f64::from(endurance)) / 405.0;
    let cost = whole.round().max(1.0) * share.clamp(0.5, 1.0);
    (cost + roll).floor().max(1.0) as u32
}

/// How often being attacked costs someone with this endurance (without spells) no
/// stamina, if they trained Melee Defense (`WorldObjects/Player_Combat.cs`,
/// `OnEvade`). It fits the captures.
pub(crate) fn free_defense_chance(endurance: u32) -> f64 {
    let endurance = f64::from(endurance);
    let chance = endurance * endurance * 0.000_005 + endurance * 0.001_24 - 0.07;
    chance.clamp(0.0, 0.75)
}

/// How fast a player swings, as a multiple of the animation's own speed
/// (`WorldObjects/Creature_Combat.cs`, `GetAnimSpeed`).
pub(crate) fn swing_speed(quickness: u32, weapon_time: u32) -> f32 {
    let time = 1.0 - f64::from(quickness) / 300.0 + f64::from(weapon_time) / 150.0;
    if time <= 0.0 {
        return 2.0;
    }
    (1.0 / time).clamp(0.5, 2.0) as f32
}

/// What a weapon does that can slash or pierce, such as a dagger.
pub(crate) const SLASHES_AND_PIERCES: DamageType = DamageType::SLASHING.union(DamageType::PIERCING);
/// How a weapon can attack: `AttackType`s, all of them together.
pub(crate) const SLASHES: u32 = AttackType::Slash as u32;
pub(crate) const THRUSTS_OR_SLASHES: u32 = AttackType::Thrust as u32 | SLASHES;
pub(crate) const STRIKES_TWICE: u32 =
    AttackType::DoubleThrust as u32 | AttackType::DoubleSlash as u32;
/// Below this much of the power bar, swings are weak ones (`ThrustThreshold` in ACE's
/// `WorldObjects/WorldObject_Weapon.cs`).
const WEAK: f32 = 0.33;
/// Above this much of the power bar, bare hands become kicks (`KickThreshold` in ACE's
/// `WorldObjects/Player_Melee.cs`). In the captures, someone kicked with 0.751, and nobody
/// did with 0.734.
const KICK: f32 = 0.75;

/// A way to hit something.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Swing {
    pub(crate) command: Command,
    /// When the hit lands and when the swing ends, in seconds at normal speed.
    pub(crate) lands: f64,
    /// When the second hit lands, if it strikes twice.
    pub(crate) lands_again: Option<f64>,
    pub(crate) lasts: f64,
}

/// How someone swings, by how much of the power bar they use. The limit is ACE's
/// (`WorldObjects/Player_Melee.cs`, `GetSwingAnimation`), and fits the captures.
/// The times with bare hands are medians of what retail took. Those with a weapon
/// are from the client's own files, and so are the commands (`CombatTable` 0x30000000
/// and `MotionTable` 0x09000001 in client_portal.dat). The captures have the same
/// commands in these stances. `weapon` is how the weapon can attack.
///
/// TODO: In ACE, shoes and gloves with damage of their own change what kicks and punches do.
pub(crate) fn swing(
    stance: Stance,
    weapon: Option<u32>,
    height: &AttackHeight,
    power: f32,
) -> Swing {
    let has_shield = stance == Stance::OneHandedAndShield;
    let manner = weapon.map(|attacks| manner(attacks, stance, power));
    if let Some(manner) = manner
        && manner.is_double
        && matches!(stance, Stance::OneHanded | Stance::OneHandedAndShield)
    {
        return if manner.thrusts {
            double_thrust(height)
        } else {
            double_slash(height)
        };
    }
    // Below that, those that can thrust do, so they slash weakly with up to twice as much.
    let is_versatile = weapon == Some(THRUSTS_OR_SLASHES);
    let is_weak = power < if is_versatile { 2.0 * WEAK } else { WEAK };
    let (command, lands, lasts) = match stance {
        Stance::Peace | Stance::BareHands | Stance::Magic | Stance::Bow if power > KICK => {
            kick(height)
        }
        Stance::Peace | Stance::BareHands | Stance::Magic | Stance::Bow => punch(height, is_weak),
        Stance::OneHanded | Stance::OneHandedAndShield if manner.is_some_and(|it| it.thrusts) => {
            thrust(height, has_shield)
        }
        Stance::OneHanded => slash(height, is_weak),
        Stance::OneHandedAndShield => (slash(height, is_weak).0, 0.472, 1.611),
    };
    Swing {
        command,
        lands,
        lands_again: None,
        lasts,
    }
}

/// How someone swings a weapon.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Manner {
    /// Instead of slashing.
    thrusts: bool,
    is_double: bool,
}

/// How someone swings a weapon that can attack like this. These are ACE's rules
/// (`WorldObjects/WorldObject_Weapon.cs`, `GetAttackType`). In the captures, those who
/// could do both thrusted with less than 0.3 of the power bar, and slashed with more than
/// 0.33. Others struck twice without a shield even with an empty bar, always slashing.
fn manner(attacks: u32, stance: Stance, power: f32) -> Manner {
    let thrusts_weakly = attacks & AttackType::Thrust as u32 != 0 && power < WEAK;
    let is_double = attacks & STRIKES_TWICE != 0 && !thrusts_weakly;
    let has_shield = stance == Stance::OneHandedAndShield;
    Manner {
        thrusts: thrusts_weakly || (is_double && has_shield),
        is_double,
    }
}

/// The kind of damage that a swing does with a weapon that does `kind` and can attack like
/// this. In the captures, thrusts always pierced, and slashes never did.
pub(crate) fn swing_damage(
    kind: DamageType,
    attacks: u32,
    stance: Stance,
    power: f32,
) -> DamageType {
    match kind {
        SLASHES_AND_PIERCES if manner(attacks, stance, power).thrusts => DamageType::PIERCING,
        SLASHES_AND_PIERCES => DamageType::SLASHING,
        one => one,
    }
}

/// With a shield. Nobody does this without one.
fn double_thrust(height: &AttackHeight) -> Swing {
    let (command, lands, again, lasts) = match height {
        AttackHeight::High => (Command::DoubleThrustHigh, 0.857, 1.619, 3.143),
        AttackHeight::Medium => (Command::DoubleThrustMed, 0.857, 1.619, 3.048),
        AttackHeight::Low => (Command::DoubleThrustLow, 0.714, 1.476, 2.952),
    };
    Swing {
        command,
        lands,
        lands_again: Some(again),
        lasts,
    }
}

/// Without a shield. Nobody does this with one.
fn double_slash(height: &AttackHeight) -> Swing {
    let (command, lands, again, lasts) = match height {
        AttackHeight::High => (Command::DoubleSlashHigh, 0.857, 1.667, 2.619),
        AttackHeight::Medium => (Command::DoubleSlashMed, 0.905, 1.524, 2.619),
        AttackHeight::Low => (Command::DoubleSlashLow, 0.857, 1.571, 2.524),
    };
    Swing {
        command,
        lands,
        lands_again: Some(again),
        lasts,
    }
}

fn thrust(height: &AttackHeight, has_shield: bool) -> (Command, f64, f64) {
    match (height, has_shield) {
        (AttackHeight::High, false) => (Command::ThrustHigh, 0.472, 1.389),
        (AttackHeight::Medium, false) => (Command::ThrustMed, 0.472, 1.389),
        (AttackHeight::Low, false) => (Command::ThrustLow, 0.5, 1.389),
        (AttackHeight::High, true) => (Command::ThrustHigh, 0.556, 1.528),
        (AttackHeight::Medium, true) => (Command::ThrustMed, 0.528, 1.5),
        (AttackHeight::Low, true) => (Command::ThrustLow, 0.5, 1.444),
    }
}

fn slash(height: &AttackHeight, is_weak: bool) -> (Command, f64, f64) {
    match (height, is_weak) {
        (AttackHeight::High, true) => (Command::BackhandHigh, 0.444, 1.333),
        (AttackHeight::Medium, true) => (Command::BackhandMed, 0.444, 1.333),
        (AttackHeight::Low, true) => (Command::BackhandLow, 0.444, 1.417),
        (AttackHeight::High, false) => (Command::SlashHigh, 0.389, 1.778),
        (AttackHeight::Medium, false) => (Command::SlashMed, 0.5, 1.528),
        (AttackHeight::Low, false) => (Command::SlashLow, 0.5, 1.528),
    }
}

fn punch(height: &AttackHeight, is_weak: bool) -> (Command, f64, f64) {
    match (height, is_weak) {
        (AttackHeight::High, true) => (Command::AttackHigh1, 0.26, 1.35),
        (AttackHeight::Medium, true) => (Command::AttackMed1, 0.58, 1.15),
        (AttackHeight::Low, true) => (Command::AttackLow1, 0.59, 1.14),
        (AttackHeight::High, false) => (Command::AttackHigh2, 0.46, 1.15),
        (AttackHeight::Medium, false) => (Command::AttackMed2, 0.46, 1.15),
        (AttackHeight::Low, false) => (Command::AttackLow2, 0.50, 1.15),
    }
}

fn kick(height: &AttackHeight) -> (Command, f64, f64) {
    match height {
        AttackHeight::High => (Command::AttackHigh3, 0.51, 1.16),
        AttackHeight::Medium => (Command::AttackMed3, 0.49, 1.15),
        AttackHeight::Low => (Command::AttackLow3, 0.49, 1.15),
    }
}

/// Where a hit lands on a player. The parts are those of the captures for each
/// height. None of them had a high one, so those are ACE's (`Entity/BodyPart.cs`).
///
/// TODO: All of them are as likely here, but the lower leg was the most likely one
/// in the captures.
pub(crate) fn hit_location(height: &AttackHeight, roll: f64) -> DamageLocation {
    use DamageLocation::{
        Abdomen, Chest, Foot, Hand, Head, LowerArm, LowerLeg, UpperArm, UpperLeg,
    };
    let parts: &[DamageLocation] = match height {
        AttackHeight::High => &[Head, Chest, UpperArm],
        AttackHeight::Medium => &[Chest, Abdomen, UpperArm, LowerArm, Hand, UpperLeg],
        AttackHeight::Low => &[UpperLeg, LowerLeg, Foot],
    };
    pick(parts, roll).cloned().unwrap_or(Chest)
}

/// The first of ACE's `PlayScript`s for blood, `SplatterLowLeftBack`. asheron-rs has
/// no names for these. There are four for each height, from low to high: left back,
/// left front, right back and right front.
const SPLATTER: i32 = 0x5B;

/// The script for blood where something was hit from this side.
pub(crate) fn splatter(height: &AttackHeight, [is_right, is_front]: [bool; 2]) -> i32 {
    let height = match height {
        AttackHeight::Low => 0,
        AttackHeight::Medium => 4,
        AttackHeight::High => 8,
    };
    SPLATTER + height + i32::from(is_right) * 2 + i32::from(is_front)
}

/// One of `from`, or `None` if it's empty.
pub(crate) fn pick<T>(from: &[T], roll: f64) -> Option<&T> {
    from.get((roll * from.len() as f64) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn damage(
        weapon: Damage,
        roll: f32,
        critical: bool,
        power: f32,
        attribute: f32,
        armor: f32,
        resistance: f32,
    ) -> u32 {
        let whole = whole_damage(weapon, roll, critical, power, attribute, armor, resistance);
        points_by_player(whole)
    }

    #[test]
    fn monsters_hit_with_half_the_power_bar() {
        // A skulker's hand: 0.5 to 2, and a bit more with strength 70
        let hand = Damage {
            most: 2.0,
            variance: 0.75,
        };
        let damage = |roll, critical| monster_damage(hand, roll, critical, 70, 0.0, 1.0);
        assert!((damage(0.0, false) - 0.5825).abs() < 1e-4);
        assert!((damage(1.0, false) - 2.33).abs() < 1e-4);
        assert!((damage(0.0, true) - 4.66).abs() < 1e-4);
        assert_eq!([0.4, 0.5, 1.49, 2.33, 4.66].map(points), [0, 1, 1, 2, 5]);
    }

    #[test]
    fn weapons_slash_as_in_the_clients_files() {
        use AttackHeight::{High, Low, Medium};
        let axe = Some(SLASHES);
        let number = |stance, height, power| swing(stance, axe, &height, power).command as u16;
        for stance in [Stance::OneHanded, Stance::OneHandedAndShield] {
            let weak = [High, Medium, Low].map(|height| number(stance, height, 0.3));
            assert_eq!(weak, [0x5E, 0x5F, 0x60]);
            let strong = [High, Medium, Low].map(|height| number(stance, height, 0.35));
            assert_eq!(strong, [0x5B, 0x5C, 0x5D]);
        }
        let times = |stance| {
            let swing = swing(stance, axe, &High, 1.0);
            (swing.lands, swing.lasts)
        };
        assert_eq!(times(Stance::OneHanded), (0.389, 1.778));
        assert_eq!(times(Stance::OneHandedAndShield), (0.472, 1.611));
    }

    /// The commands and times are those of the client's files.
    #[test]
    fn some_weapons_thrust_with_little_power() {
        use AttackHeight::{High, Low, Medium};
        for (stance, thrusts) in [
            (
                Stance::OneHanded,
                [
                    (0x5A, 0.472, 1.389),
                    (0x58, 0.472, 1.389),
                    (0x59, 0.5, 1.389),
                ],
            ),
            (
                Stance::OneHandedAndShield,
                [(0x5A, 0.556, 1.528), (0x58, 0.528, 1.5), (0x59, 0.5, 1.444)],
            ),
        ] {
            let swings = |power| {
                [High, Medium, Low].map(|height| {
                    let swing = swing(stance, Some(THRUSTS_OR_SLASHES), &height, power);
                    assert_eq!(swing.lands_again, None);
                    (swing.command as u16, swing.lands, swing.lasts)
                })
            };
            assert_eq!(swings(0.32), thrusts);
            let commands = |power| swings(power).map(|it| it.0);
            assert_eq!(commands(0.33), [0x5E, 0x5F, 0x60]);
            assert_eq!(commands(0.65), [0x5E, 0x5F, 0x60]);
            assert_eq!(commands(0.66), [0x5B, 0x5C, 0x5D]);
        }
    }

    /// The commands and times are those of the client's files.
    #[test]
    fn some_weapons_strike_twice() {
        use AttackHeight::{High, Low, Medium};
        let swings = |attacks, stance, power| {
            [High, Medium, Low].map(|height| {
                let swing = swing(stance, Some(attacks), &height, power);
                let again = swing.lands_again.unwrap_or_default();
                (swing.command as u16, swing.lands, again, swing.lasts)
            })
        };
        let slashes = [
            (0x121, 0.857, 1.667, 2.619),
            (0x120, 0.905, 1.524, 2.619),
            (0x11F, 0.857, 1.571, 2.524),
        ];
        let thrusts = [
            (0x127, 0.857, 1.619, 3.143),
            (0x126, 0.857, 1.619, 3.048),
            (0x125, 0.714, 1.476, 2.952),
        ];
        let all = THRUSTS_OR_SLASHES | STRIKES_TWICE;
        for (stance, expected) in [
            (Stance::OneHanded, slashes),
            (Stance::OneHandedAndShield, thrusts),
        ] {
            for power in [0.0, 0.33, 1.0] {
                assert_eq!(swings(STRIKES_TWICE, stance, power), expected);
            }
            assert_eq!(swings(all, stance, 0.33), expected);
            let commands = swings(all, stance, 0.32).map(|it| it.0);
            assert_eq!(commands, [0x5A, 0x58, 0x59]);
        }
    }

    #[test]
    fn thrusts_pierce_and_slashes_slash() {
        let (one, shield) = (Stance::OneHanded, Stance::OneHandedAndShield);
        let (slashing, piercing) = (DamageType::SLASHING, DamageType::PIERCING);
        for (attacks, stance, power, expected) in [
            (THRUSTS_OR_SLASHES, one, 0.32, piercing),
            (THRUSTS_OR_SLASHES, one, 0.33, slashing),
            (THRUSTS_OR_SLASHES, shield, 1.0, slashing),
            (STRIKES_TWICE, one, 0.0, slashing),
            (STRIKES_TWICE, shield, 1.0, piercing),
        ] {
            let kind = swing_damage(SLASHES_AND_PIERCES, attacks, stance, power);
            assert_eq!(kind, expected, "{attacks:#x} {power}");
        }
        let blunt = DamageType::BLUDGEONING;
        assert_eq!(swing_damage(blunt, SLASHES, one, 0.0), blunt);
    }

    #[test]
    fn hits_land_where_they_did_in_retail() {
        let at = |height, roll| hit_location(&height, roll) as u32;
        let all = |height: AttackHeight, count: u32| -> Vec<u32> {
            let rolls = (0..count).map(|i| f64::from(i) / f64::from(count));
            rolls.map(|roll| at(height.clone(), roll)).collect()
        };
        assert_eq!(all(AttackHeight::High, 3), [0, 1, 3]);
        assert_eq!(all(AttackHeight::Medium, 6), [1, 2, 3, 4, 5, 6]);
        assert_eq!(all(AttackHeight::Low, 3), [6, 7, 8]);
        assert_eq!(at(AttackHeight::Low, 0.999_999), 8);
        assert_eq!(pick::<u32>(&[], 0.0), None);
    }

    #[test]
    fn equal_skills_hit_half_the_time() {
        assert_eq!(hit_chance(100, 100), 0.5);
        assert!((hit_chance(150, 100) - 0.8176).abs() < 0.0001);
        assert!((hit_chance(100, 150) - 0.1824).abs() < 0.0001);
        assert_eq!(hit_chance(u32::MAX, 0), 1.0);
        assert_eq!(hit_chance(0, u32::MAX), 0.0);
    }

    #[test]
    fn strength_only_helps_above_55() {
        assert_eq!(strength_factor(10), 1.0);
        assert_eq!(strength_factor(55), 1.0);
        assert!((strength_factor(100) - 1.495).abs() < 0.0001);
    }

    #[test]
    fn armor_takes_a_part_of_the_damage() {
        assert_eq!(armor_factor(0.0), 1.0);
        assert!((armor_factor(200.0 / 3.0) - 0.5).abs() < 0.0001);
        assert!((armor_factor(-200.0 / 3.0) - 2.0).abs() < 0.0001);
    }

    #[test]
    fn strength_and_endurance_protect_above_200() {
        let left = [(10, 10), (100, 100), (200, 150), (250, 250), (300, 290)];
        let left = left.map(|(strength, endurance)| natural_resistance(strength, endurance));
        assert_eq!(left, [1.0, 1.0, 0.75, 0.5, 0.5]);
        assert_eq!(natural_resistance(u32::MAX, u32::MAX), 0.5);
    }

    #[test]
    fn unarmed_damage_depends_on_the_roll_and_the_power_bar() {
        let hit = |roll, critical, power| {
            damage(
                UNARMED,
                roll,
                critical,
                power,
                strength_factor(100),
                0.0,
                1.0,
            )
        };
        // 0.625 to 2.5, times 1.495 for the strength, times 0.5 to 1.5 for the power.
        assert_eq!(hit(0.0, false, 0.0), 1);
        assert_eq!(hit(0.0, false, 1.0), 2);
        assert_eq!(hit(1.0, false, 1.0), 6);
        assert_eq!(hit(0.0, true, 1.0), 12);
        // The client can't ask for more than a full bar.
        assert_eq!(hit(1.0, false, 50.0), 6);
        assert_eq!(hit(1.0, false, f32::NAN), 0);
    }

    #[test]
    fn damage_matches_what_a_new_player_did_to_drudge_skulkers() {
        // Retail, January 2017: strength 100, bare hands. The armor and the
        // resistance to bludgeoning are ACE World's for class 7.
        let hit = |roll, critical, power| {
            damage(
                UNARMED,
                roll,
                critical,
                power,
                strength_factor(100),
                6.0,
                0.66,
            )
        };
        assert_eq!(hit(0.0, false, 0.0), 1);
        assert_eq!(hit(1.0, false, 0.0), 2);
        assert_eq!(hit(0.0, true, 0.0), 3);
        assert_eq!(hit(0.0, true, 0.5), 5);
    }

    #[test]
    fn swings_cost_what_they_did_in_retail() {
        // The lightest and the heaviest that the captures have of one weapon, and of a
        // weapon and a shield
        let cost = |power| [161, 412, 967, 1140].map(|it| stamina_cost(it, power, 10, 0.5));
        assert_eq!(cost(1.0), [2, 2, 3, 3]);
        assert_eq!(cost(0.33), [1, 1, 1, 1]);
        assert_eq!(cost(0.0), [1, 1, 1, 1]);
        assert_eq!(stamina_cost(0, 1.0, 10, 0.999), 2, "bare hands");
        assert_eq!(stamina_cost(u32::MAX, 50.0, 10, 0.0), 6_135_669);
    }

    #[test]
    fn swings_cost_the_enduring_less() {
        let mean = |endurance| {
            let rolls = (0..1000).map(|i| f64::from(i) / 1000.0);
            let costs = rolls.map(|roll| stamina_cost(300, 1.0, endurance, roll));
            f64::from(costs.sum::<u32>()) / 2000.0
        };
        for (endurance, share) in [(10, 1.0), (100, 0.969), (140, 0.87), (200, 0.722)] {
            let mean = mean(endurance);
            assert!((mean - share).abs() < 0.001, "{mean} at {endurance}");
        }
        assert_eq!([mean(290), mean(1000)], [0.5, 0.5]);
        // But never nothing
        assert_eq!(stamina_cost(0, 0.0, 290, 0.0), 1);
    }

    #[test]
    fn some_attacks_cost_the_enduring_nothing() {
        for (endurance, chance) in [(10, 0.0), (100, 0.104), (200, 0.378), (290, 0.7101)] {
            let free = free_defense_chance(endurance);
            assert!((free - chance).abs() < 1e-9, "{free} at {endurance}");
        }
        assert_eq!(free_defense_chance(u32::MAX), 0.75);
    }

    #[test]
    fn quick_players_swing_faster() {
        assert_eq!(swing_speed(0, 0), 1.0);
        assert_eq!(swing_speed(100, UNARMED_TIME), 1.5);
        assert_eq!(swing_speed(50, UNARMED_TIME), 1.2);
        // A Training Cestus has 25.
        assert!((swing_speed(10, 25) - 0.88235).abs() < 0.00001);
        assert_eq!(swing_speed(300, 0), 2.0);
        assert_eq!(swing_speed(1000, 0), 2.0);
        assert_eq!(swing_speed(0, 1000), 0.5);
    }

    #[test]
    fn stronger_swings_look_different() {
        use AttackHeight::*;
        let number = |height, power| swing(Stance::BareHands, None, &height, power).command as u16;
        let weak = [High, Medium, Low].map(|height| number(height, 0.3));
        assert_eq!(weak, [0x62, 0x63, 0x64]);
        let strong = [High, Medium, Low].map(|height| number(height, 0.35));
        assert_eq!(strong, [0x65, 0x66, 0x67]);
        let punches = [High, Medium, Low].map(|height| number(height, 0.75));
        assert_eq!(punches, strong);
        let kicks = [High, Medium, Low].map(|height| number(height, 0.751));
        assert_eq!(kicks, [0x68, 0x69, 0x6A]);
    }
}
