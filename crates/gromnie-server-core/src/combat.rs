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

/// The damage of a hit before the target's resistance and before it's rounded, from the
/// damage of the weapon, the power bar (0 to 1), the attacker's strength or coordination as a
/// factor, the target's armor there, and what its shield leaves
/// (`Entity/DamageEvent.cs`, `DoCalculateDamage`). A critical hit does twice the
/// most that the weapon can do. Callers apply the resistance, because how loud the target
/// cries out doesn't depend on it.
pub(crate) fn whole_damage(
    weapon: Damage,
    roll: f32,
    critical: bool,
    power: f32,
    attribute: f32,
    armor: f32,
    shield: f32,
) -> f32 {
    let least = weapon.most * (1.0 - weapon.variance);
    let base = if critical {
        weapon.most * 2.0
    } else {
        least + (weapon.most - least) * roll
    };
    let power = power.clamp(0.0, 1.0) + 0.5;
    let whole = base * power * attribute;
    whole * armor_factor(armor) * shield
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

/// The same for a hit by a monster on a player. Monsters always use half of the power bar
/// (`WorldObjects/Monster_Melee.cs`, `GetCombatManeuver`).
pub(crate) fn monster_damage(
    weapon: Damage,
    roll: f32,
    critical: bool,
    strength: u32,
    armor: f32,
    shield: f32,
) -> f32 {
    whole_damage(
        weapon,
        roll,
        critical,
        0.5,
        strength_factor(strength),
        armor,
        shield,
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
pub(crate) const STRIKES_TWICE: u32 =
    AttackType::DoubleThrust as u32 | AttackType::DoubleSlash as u32;
/// Below this much of the power bar, swings are weak ones (`ThrustThreshold` in ACE's
/// `WorldObjects/WorldObject_Weapon.cs`).
const WEAK: f32 = 0.33;
/// The same with a weapon for two hands. ACE has the same limit for all, but in the captures,
/// 31,150 of 31,200 such swings with 0.5 to 0.6 were strong, and 13,180 of 13,210 with 0.4 to
/// 0.5 weak.
const WEAK_WITH_TWO_HANDS: f32 = 0.5;
/// The same for thrusts and slashes with a weapon in each hand. In the captures, 982 of 983
/// swings of the right hand with 0.333 were thrusts, and all with 0.5 or more slashes. Only one
/// was in between, a thrust with 0.41, so the limit could be lower.
const WEAK_WITH_TWO_WEAPONS: f32 = 0.5;
/// How much of the usual time the power bar takes to fill with a weapon in each hand
/// (`refillMod` in ACE's `WorldObjects/Player_Melee.cs`). It fits the captures.
pub(crate) const REFILL_WITH_TWO_WEAPONS: f64 = 0.8;
/// Above this much of the power bar, bare hands become kicks (`KickThreshold` in ACE's
/// `WorldObjects/Player_Melee.cs`). In the captures, someone kicked with 0.751, and nobody
/// did with 0.734.
const KICK: f32 = 0.75;

/// Which hand someone swings with, if they have a weapon in each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hand {
    Right,
    Left,
}

impl Hand {
    pub(crate) fn other(self) -> Self {
        match self {
            Self::Right => Self::Left,
            Self::Left => Self::Right,
        }
    }
}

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
/// commands in these stances. `weapon` is how the weapon can attack. `hand` only matters with
/// two of them.
///
/// TODO: In ACE, shoes and gloves with damage of their own change what kicks and punches do.
pub(crate) fn swing(
    stance: Stance,
    hand: Hand,
    weapon: Option<u32>,
    height: &AttackHeight,
    power: f32,
) -> Swing {
    if weapon == Some(STRIKES_TWICE) {
        match stance {
            Stance::OneHanded => return double_slash(height),
            Stance::OneHandedAndShield => return double_thrust(height),
            Stance::Peace
            | Stance::BareHands
            | Stance::TwoHanded
            | Stance::TwoWeapons
            | Stance::Magic
            | Stance::Missiles(_)
            | Stance::ThrownAndShield => {}
        }
    }
    let is_weak = power < WEAK;
    let (command, lands, lasts) = match stance {
        Stance::Peace
        | Stance::BareHands
        | Stance::Magic
        | Stance::Missiles(_)
        | Stance::ThrownAndShield
            if power > KICK =>
        {
            kick(height)
        }
        Stance::Peace
        | Stance::BareHands
        | Stance::Magic
        | Stance::Missiles(_)
        | Stance::ThrownAndShield => punch(height, is_weak),
        Stance::TwoHanded => return slash_with_both(height, power < WEAK_WITH_TWO_HANDS),
        Stance::TwoWeapons => return swing_one_of_two(hand, weapon, height, power),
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

/// The kind of damage that a swing does with a weapon that does `kind` and can attack like
/// this. In the captures, thrusts always pierced, and slashes never did. That those who
/// strike twice thrust with a shield and slash with nothing else is ACE's rule
/// (`WorldObjects/WorldObject_Weapon.cs`, `GetAttackType`), and fits the captures. They
/// slashed there with an empty power bar too.
///
/// TODO: Weapons that strike once and can do both, such as a Khanjar. In ACE and the
/// captures, they thrust with less than a third of the power bar.
pub(crate) fn swing_damage(
    kind: DamageType,
    attacks: u32,
    stance: Stance,
    power: f32,
) -> DamageType {
    let thrusts = attacks == STRIKES_TWICE
        && match stance {
            Stance::OneHandedAndShield => true,
            Stance::TwoWeapons => power < WEAK_WITH_TWO_WEAPONS,
            _ => false,
        };
    match kind {
        SLASHES_AND_PIERCES if thrusts => DamageType::PIERCING,
        SLASHES_AND_PIERCES => DamageType::SLASHING,
        one => one,
    }
}

/// With a weapon in each hand. The times are the same for all heights. A hand without a
/// weapon punches, as in ACE. Nobody did that in the captures.
fn swing_one_of_two(hand: Hand, weapon: Option<u32>, height: &AttackHeight, power: f32) -> Swing {
    use Hand::{Left, Right};
    let by_height = |[high, medium, low]: [Command; 3]| match height {
        AttackHeight::High => high,
        AttackHeight::Medium => medium,
        AttackHeight::Low => low,
    };
    let thrusts = power < WEAK_WITH_TWO_WEAPONS;
    let (commands, lands, lands_again, lasts) = match (weapon, hand) {
        (Some(STRIKES_TWICE), Right) if thrusts => (
            [
                Command::DoubleThrustHigh,
                Command::DoubleThrustMed,
                Command::DoubleThrustLow,
            ],
            0.567,
            Some(1.5),
            2.1,
        ),
        (Some(STRIKES_TWICE), Right) => (
            [
                Command::DoubleSlashHigh,
                Command::DoubleSlashMed,
                Command::DoubleSlashLow,
            ],
            0.5,
            Some(1.4),
            2.1,
        ),
        (Some(STRIKES_TWICE), Left) if thrusts => (
            [
                Command::OffhandDoubleThrustHigh,
                Command::OffhandDoubleThrustMed,
                Command::OffhandDoubleThrustLow,
            ],
            0.633,
            Some(1.467),
            2.1,
        ),
        (Some(STRIKES_TWICE), Left) => (
            [
                Command::OffhandDoubleSlashHigh,
                Command::OffhandDoubleSlashMed,
                Command::OffhandDoubleSlashLow,
            ],
            0.833,
            Some(1.433),
            2.1,
        ),
        (Some(_), Right) => (
            [Command::SlashHigh, Command::SlashMed, Command::SlashLow],
            0.5,
            None,
            1.2,
        ),
        (Some(_), Left) => (
            [
                Command::OffhandSlashHigh,
                Command::OffhandSlashMed,
                Command::OffhandSlashLow,
            ],
            0.633,
            None,
            1.2,
        ),
        // The left hand always has a weapon.
        (None, _) if power < WEAK => (
            [
                Command::PunchFastHigh,
                Command::PunchFastMed,
                Command::PunchFastLow,
            ],
            0.4,
            None,
            0.867,
        ),
        (None, _) => (
            [
                Command::PunchSlowHigh,
                Command::PunchSlowMed,
                Command::PunchSlowLow,
            ],
            0.4,
            None,
            0.867,
        ),
    };
    Swing {
        command: by_height(commands),
        lands,
        lands_again,
        lasts,
    }
}

/// With a shield. Nobody does this without one, or a weapon in the other hand.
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

/// With nothing in the other hand. Nobody does this with a shield.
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

/// Always strikes twice, whatever the weapon.
fn slash_with_both(height: &AttackHeight, is_weak: bool) -> Swing {
    let (lands, again) = match height {
        AttackHeight::High => (0.375, 1.083),
        AttackHeight::Medium | AttackHeight::Low => (0.458, 1.0),
    };
    Swing {
        command: slash(height, is_weak).0,
        lands,
        lands_again: Some(again),
        lasts: 1.875,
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

/// The same for sparks, `SparkLowLeftBack`.
const SPARK: i32 = 0x67;

/// How fast sparks play.
pub(crate) const SPARK_SPEED: f32 = 0.5;

/// How fast blood plays, from what a hit does, what's left of the target's health, and the most
/// that it can have. `None` if it does nothing: then there are sparks instead.
///
/// In retail captures of January 2017, that fits 99% of the hits on players, and 97% of the
/// first hits on monsters. A player's blood played at 1 at most.
pub(crate) fn blood(damage: u32, left: u32, max: u32) -> Option<f32> {
    let speed = 6.0 * f64::from(damage) / (f64::from(max.max(1)) + 2.0 * f64::from(left));
    (damage > 0).then_some(speed.min(1.0) as f32)
}

/// From which share of the target's health a hit makes it cry out. Its resistance doesn't
/// matter for that, but its armor does.
const WOUND: f64 = 0.2;

/// How loud the target cries out, if it does, from what a hit would do without the target's
/// resistance, and the most health that it can have. That fits nearly all hits in the captures.
pub(crate) fn cry(unresisted: u32, max: u32) -> Option<f32> {
    let share = f64::from(unresisted) / f64::from(max.max(1));
    (share >= WOUND).then_some((0.5 + share / 2.0).min(1.0) as f32)
}

/// The script for blood where something was hit from this side.
pub(crate) fn splatter(height: &AttackHeight, side: [bool; 2]) -> i32 {
    SPLATTER + quarter(height, side)
}

/// The same for sparks.
pub(crate) fn spark(height: &AttackHeight, side: [bool; 2]) -> i32 {
    SPARK + quarter(height, side)
}

fn quarter(height: &AttackHeight, [is_right, is_front]: [bool; 2]) -> i32 {
    let height = match height {
        AttackHeight::Low => 0,
        AttackHeight::Medium => 4,
        AttackHeight::High => 8,
    };
    height + i32::from(is_right) * 2 + i32::from(is_front)
}

/// One of `from`, or `None` if it's empty.
pub(crate) fn pick<T>(from: &[T], roll: f64) -> Option<&T> {
    from.get((roll * from.len() as f64) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of these are hits from retail captures, but for the last two of each.
    #[test]
    fn blood_and_cries_depend_on_what_a_hit_does() {
        // The first two hits on a Tusker Redeemer with 250 health, which did 14 each
        for (damage, left, expected) in [
            (14, 225, Some(0.12)),
            (14, 211, Some(0.125)),
            (125, 0, Some(1.0)),
            (0, 250, None),
        ] {
            let blood = blood(damage, left, 250);
            assert_eq!(blood.is_some(), expected.is_some(), "{damage} {left}");
            let [blood, expected] = [blood, expected].map(Option::unwrap_or_default);
            assert!((blood - expected).abs() < 1e-4, "{blood} {expected}");
        }
        // Male Tuskers with 100 health, which didn't resist
        for (damage, expected) in [
            (31, Some(0.655)),
            (47, Some(0.735)),
            (20, Some(0.6)),
            (19, None),
            (300, Some(1.0)),
        ] {
            assert_eq!(cry(damage, 100), expected, "{damage}");
        }
    }

    fn damage(
        weapon: Damage,
        roll: f32,
        critical: bool,
        power: f32,
        attribute: f32,
        armor: f32,
        shield: f32,
    ) -> u32 {
        let whole = whole_damage(weapon, roll, critical, power, attribute, armor, shield);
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
        let number =
            |stance, height, power| swing(stance, Hand::Right, axe, &height, power).command as u16;
        for stance in [Stance::OneHanded, Stance::OneHandedAndShield] {
            let weak = [High, Medium, Low].map(|height| number(stance, height, 0.3));
            assert_eq!(weak, [0x5E, 0x5F, 0x60]);
            let strong = [High, Medium, Low].map(|height| number(stance, height, 0.35));
            assert_eq!(strong, [0x5B, 0x5C, 0x5D]);
        }
        let times = |stance| {
            let swing = swing(stance, Hand::Right, axe, &High, 1.0);
            (swing.lands, swing.lasts)
        };
        assert_eq!(times(Stance::OneHanded), (0.389, 1.778));
        assert_eq!(times(Stance::OneHandedAndShield), (0.472, 1.611));
    }

    /// The commands and times are those of the client's files.
    #[test]
    fn some_weapons_strike_twice() {
        use AttackHeight::{High, Low, Medium};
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
        let kind = |stance| swing_damage(SLASHES_AND_PIERCES, STRIKES_TWICE, stance, 1.0);
        for (stance, expected, damage) in [
            (Stance::OneHanded, slashes, DamageType::SLASHING),
            (Stance::OneHandedAndShield, thrusts, DamageType::PIERCING),
        ] {
            for power in [0.0, 0.33, 1.0] {
                let swings = [High, Medium, Low].map(|height| {
                    let swing = swing(stance, Hand::Right, Some(STRIKES_TWICE), &height, power);
                    let again = swing.lands_again.unwrap_or_default();
                    (swing.command as u16, swing.lands, again, swing.lasts)
                });
                assert_eq!(swings, expected);
            }
            assert_eq!(kind(stance), damage);
            let blunt = swing_damage(DamageType::BLUDGEONING, SLASHES, stance, 1.0);
            assert_eq!(blunt, DamageType::BLUDGEONING);
        }
    }

    /// The commands and times are those of the client's files.
    #[test]
    fn each_hand_swings_in_its_own_way() {
        use AttackHeight::{High, Low, Medium};
        use Hand::{Left, Right};
        let axe = Some(SLASHES);
        let dagger = Some(STRIKES_TWICE);
        for (hand, weapon, power, commands, times) in [
            (Right, axe, 0.2, [0x5B, 0x5C, 0x5D], (0.5, None, 1.2)),
            (Left, axe, 1.0, [0x173, 0x174, 0x175], (0.633, None, 1.2)),
            (
                Right,
                dagger,
                0.49,
                [0x127, 0x126, 0x125],
                (0.567, Some(1.5), 2.1),
            ),
            (
                Right,
                dagger,
                0.5,
                [0x121, 0x120, 0x11F],
                (0.5, Some(1.4), 2.1),
            ),
            (
                Left,
                dagger,
                0.49,
                [0x181, 0x180, 0x17F],
                (0.633, Some(1.467), 2.1),
            ),
            (
                Left,
                dagger,
                0.5,
                [0x17B, 0x17A, 0x179],
                (0.833, Some(1.433), 2.1),
            ),
            (Right, None, 0.3, [0x18F, 0x190, 0x191], (0.4, None, 0.867)),
            (Right, None, 1.0, [0x192, 0x193, 0x194], (0.4, None, 0.867)),
        ] {
            let swings = [High, Medium, Low]
                .map(|height| swing(Stance::TwoWeapons, hand, weapon, &height, power));
            assert_eq!(
                swings.each_ref().map(|it| it.command.clone() as u16),
                commands
            );
            for swing in swings {
                assert_eq!((swing.lands, swing.lands_again, swing.lasts), times);
            }
        }
        let kind = |power| {
            swing_damage(
                SLASHES_AND_PIERCES,
                STRIKES_TWICE,
                Stance::TwoWeapons,
                power,
            )
        };
        assert_eq!(
            [0.49, 0.5].map(kind),
            [DamageType::PIERCING, DamageType::SLASHING]
        );
    }

    /// The times are those of the client's files.
    #[test]
    fn swings_with_both_hands_strike_twice() {
        use AttackHeight::{High, Low, Medium};
        let swings = |power| {
            [High, Medium, Low].map(|height| {
                let swing = swing(
                    Stance::TwoHanded,
                    Hand::Right,
                    Some(SLASHES),
                    &height,
                    power,
                );
                let again = swing.lands_again.unwrap_or_default();
                (swing.command as u16, swing.lands, again, swing.lasts)
            })
        };
        let times = [
            (0.375, 1.083, 1.875),
            (0.458, 1.0, 1.875),
            (0.458, 1.0, 1.875),
        ];
        for (power, commands) in [
            (0.0, [0x5E, 0x5F, 0x60]),
            (0.49, [0x5E, 0x5F, 0x60]),
            (0.5, [0x5B, 0x5C, 0x5D]),
            (1.0, [0x5B, 0x5C, 0x5D]),
        ] {
            for ((swing, command), time) in swings(power).into_iter().zip(commands).zip(times) {
                let (lands, again, lasts) = time;
                assert_eq!(swing, (command, lands, again, lasts));
            }
        }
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
        let number = |height, power| {
            swing(Stance::BareHands, Hand::Right, None, &height, power).command as u16
        };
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
