//! Bows: what new characters get, and how long it takes to have an arrow ready.
//!
//! TODO: Crossbows, atlatls and thrown weapons.

use asheron_rs::enums::{Command, HeritageGroup, SkillId};

use crate::bolts::Ballistics;
use crate::combat::swing_speed;
use crate::items::NewItem;
use crate::skills::Skills;

pub(crate) const TRAINING_SHORTBOW: u32 = 12741;
/// Its name is just "Arrow".
pub(crate) const TRAINING_ARROW: u32 = 31717;

/// What some monsters shoot with. Players can't have one: see its definition.
pub(crate) const YUMI: u32 = 23735;

/// How long a character takes to raise a bow, in seconds: the link from `NonCombat` to
/// `BowCombat` in the motion table of humans (0x09000001 in client_portal.dat).
pub(crate) const RAISING_TIME: f64 = 0.507;
/// The same for `Reload` in `BowCombat`, at normal speed.
const RELOADING_TIME: f64 = 0.333;

/// How long an archer stands there before the next shot, once the arrow is on the bow: the
/// link from `Reload` to `Ready`.
pub(crate) const STANDING_TIME: f64 = 0.739;

/// In m/s²: `PhysicsGlobals.Gravity` in ACE. It fits the captures.
const GRAVITY: f64 = 9.8;

/// How arrows fly from a bow that shoots this fast, in m/s.
pub(crate) fn ballistics(missile_speed: f32) -> Ballistics {
    Ballistics {
        speed: missile_speed.into(),
        gravity: GRAVITY,
    }
}

/// How far away the targets of such a bow can be, in meters (`GetMaxMissileRange` in ACE's
/// `Creature_Missile.cs`).
pub(crate) fn range(bow: Ballistics) -> f32 {
    (bow.speed * bow.speed / bow.gravity) as f32
}

/// How far up or down someone aims, in steps of 15 degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aim(i8);

impl Aim {
    /// How to aim for this way. As in ACE (`GetAimLevel` in `Creature_Missile.cs`), 90
    /// times the sine stands for the angle.
    pub(crate) fn along(velocity: [f32; 3]) -> Self {
        let [x, y, up] = velocity.map(f64::from);
        let length = x.hypot(y).hypot(up);
        let sine = if length > 0.0 { up / length } else { 0.0 };
        Self((sine * 6.0).round() as i8)
    }

    pub(crate) fn command(self) -> Command {
        match self.0 {
            ..=-6 => Command::AimLow90,
            -5 => Command::AimLow75,
            -4 => Command::AimLow60,
            -3 => Command::AimLow45,
            -2 => Command::AimLow30,
            -1 => Command::AimLow15,
            0 => Command::AimLevel,
            1 => Command::AimHigh15,
            2 => Command::AimHigh30,
            3 => Command::AimHigh45,
            4 => Command::AimHigh60,
            5 => Command::AimHigh75,
            6.. => Command::AimHigh90,
        }
    }

    /// How long that takes, in seconds: the links in the motion table for `BowCombat`. The
    /// arrow flies then.
    pub(crate) fn seconds(self) -> f64 {
        match self.0 {
            0 => 0.067,
            steps => f64::from(steps.unsigned_abs().min(6)) * 0.1,
        }
    }
}

/// How well someone with this skill shoots with this much of the accuracy bar, from 0 to 1
/// (`GetAccuracySkillMod` in ACE's `Creature_Combat.cs`).
pub(crate) fn effective_skill(skill: u32, accuracy: f32) -> u32 {
    (f64::from(skill) * (f64::from(accuracy) + 0.6)).round() as u32
}

/// How fast an archer puts the next arrow on a bow with this `weapon_time`, and how many
/// seconds that takes. As in ACE (`ReloadMissileAmmo` in `Creature_Missile.cs`).
pub(crate) fn reload(quickness: u32, weapon_time: u32) -> (f32, f64) {
    let speed = swing_speed(quickness, weapon_time);
    (speed, RELOADING_TIME / f64::from(speed))
}

/// What a new character of this heritage has for shooting, from ACE's `starterGear.json`.
///
/// TODO: The other heritages, which start with crossbows or atlatls.
pub(crate) fn starting(heritage: u32, skills: &Skills) -> Vec<NewItem> {
    let archers = [HeritageGroup::Aluvian, HeritageGroup::Sho];
    let has_bow = archers.into_iter().any(|it| it as u32 == heritage);
    if !has_bow || skills.get(SkillId::MissleWeapons as u32).is_none() {
        return Vec::new();
    }
    vec![
        NewItem::new(TRAINING_SHORTBOW, 1),
        NewItem::new(TRAINING_ARROW, 250),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archers_aim_higher_at_what_is_higher() {
        let aims = [
            ([0.0, 20.0, 0.0], Command::AimLevel, 0.067),
            ([0.0, 20.0, 1.5], Command::AimLevel, 0.067),
            ([20.0, 0.0, 2.0], Command::AimHigh15, 0.1),
            ([0.0, -10.0, 10.0], Command::AimHigh60, 0.4),
            ([0.0, 20.0, -7.0], Command::AimLow30, 0.2),
            ([0.0, 0.0, -20.0], Command::AimLow90, 0.6),
            ([0.0, 0.0, 0.0], Command::AimLevel, 0.067),
        ];
        for (velocity, command, seconds) in aims {
            let aim = Aim::along(velocity);
            assert_eq!(aim.command(), command, "{velocity:?}");
            assert!((aim.seconds() - seconds).abs() < 1e-9, "{velocity:?}");
        }
    }

    #[test]
    fn a_full_bar_makes_up_for_some_skill() {
        assert_eq!(effective_skill(100, 0.0), 60);
        assert_eq!(effective_skill(100, 0.4), 100);
        assert_eq!(effective_skill(100, 1.0), 160);
    }

    /// In the captures, it took 0.18 to 0.2 s at the highest speed.
    #[test]
    fn quick_archers_reload_faster() {
        let (speed, time) = reload(290, 40);
        assert_eq!(speed, 2.0);
        assert!((time - 0.167).abs() < 0.001);
        let (speed, time) = reload(10, 40);
        assert!((speed - 0.811).abs() < 0.001);
        assert!((time - 0.411).abs() < 0.001);
    }
}
