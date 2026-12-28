//! Bows, crossbows, atlatls and thrown weapons: what new characters get, and how long it
//! takes to have an arrow ready.

use asheron_rs::enums::{AmmoType, Command, EquipMask, HeritageGroup, SkillId, Sound};

use crate::bolts::Ballistics;
use crate::combat::{coordination_factor, strength_factor, swing_speed};
use crate::items::{Definition, NewItem};
use crate::skills::Skills;

pub(crate) const TRAINING_SHORTBOW: u32 = 12741;
/// Its name is just "Arrow".
pub(crate) const TRAINING_ARROW: u32 = 31717;
pub(crate) const TRAINING_CROSSBOW: u32 = 12749;
/// Its name is just "Quarrel".
pub(crate) const TRAINING_QUARREL: u32 = 31716;
pub(crate) const TRAINING_ATLATL: u32 = 12746;
/// Its name is just "Atlatl Dart".
pub(crate) const TRAINING_DART: u32 = 31715;

/// Nobody starts with it.
pub(crate) const THROWING_DAGGER: u32 = 315;

/// What some monsters shoot with. Players can't have one: see its definition.
pub(crate) const YUMI: u32 = 23735;

/// What someone shoots with. The times are in seconds, and those of the links in the motion
/// table of humans (0x09000001 in client_portal.dat).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Launcher {
    Bow,
    Crossbow,
    Atlatl,
    /// Something that's thrown itself, a stack of which is in the hand.
    Thrown,
}

impl Launcher {
    /// By the ammunition that it takes. A missile weapon that takes none is thrown.
    pub(crate) fn of(definition: &Definition) -> Option<Self> {
        if definition.ammunition_type.is_none() {
            let is_thrown = definition.slots == Some(EquipMask::MISSILE_WEAPON.bits());
            return is_thrown.then_some(Self::Thrown);
        }
        let kinds = [
            (AmmoType::ARROW, Self::Bow),
            (AmmoType::BOLT, Self::Crossbow),
            (AmmoType::DART, Self::Atlatl),
        ];
        let kinds = kinds.into_iter().map(|(kind, it)| (kind.bits(), it));
        let mut kinds = kinds.filter(|(kind, _)| Some(*kind) == definition.ammunition_type);
        kinds.next().map(|(_, launcher)| launcher)
    }

    /// How long a character takes to raise it: from `NonCombat` to its stance.
    pub(crate) fn raising_time(self) -> f64 {
        match self {
            Self::Bow => 0.507,
            Self::Crossbow => 0.47,
            Self::Atlatl | Self::Thrown => 0.698,
        }
    }

    /// How fast someone gets the first arrow ready with this `weapon_time`, and how many
    /// seconds that takes: from `Ready` to `Reload`. As in ACE (`ReloadMissileAmmo` in
    /// `Creature_Missile.cs`).
    pub(crate) fn load(self, quickness: u32, weapon_time: u32) -> (f32, f64) {
        let seconds = match self {
            Self::Bow => 0.333,
            Self::Crossbow => 0.274,
            Self::Atlatl | Self::Thrown => 0.733,
        };
        at_speed(quickness, weapon_time, seconds)
    }

    /// The same for the next arrow after a shot. Only for what's thrown, also with an atlatl,
    /// there's a shorter link from aiming to `Reload`, which fits the captures: 0.36 s at
    /// double speed.
    pub(crate) fn reload(self, quickness: u32, weapon_time: u32) -> (f32, f64) {
        match self {
            Self::Bow | Self::Crossbow => self.load(quickness, weapon_time),
            Self::Atlatl | Self::Thrown => at_speed(quickness, weapon_time, 0.667),
        }
    }

    /// How long an archer stands there before the next shot, once the arrow is ready: from
    /// `Reload` to `Ready`.
    pub(crate) fn standing_time(self) -> f64 {
        match self {
            Self::Bow => 0.739,
            Self::Crossbow => 1.262,
            Self::Atlatl => 0.733,
            Self::Thrown => 0.978,
        }
    }

    /// How long it takes to aim like that. The arrow flies then.
    pub(crate) fn aiming_time(self, aim: Aim) -> f64 {
        match self {
            Self::Bow | Self::Crossbow => aim.seconds(),
            Self::Atlatl | Self::Thrown => 0.4,
        }
    }

    /// What everyone near hears when it's shot. In the captures, there was none for all 155
    /// shots with atlatls and 309 throws. ACE sends `ThrownWeaponRelease1`.
    pub(crate) fn sound(self) -> Option<Sound> {
        match self {
            Self::Bow => Some(Sound::BowRelease),
            Self::Crossbow => Some(Sound::CrossbowRelease),
            Self::Atlatl | Self::Thrown => None,
        }
    }

    /// What someone's attributes multiply the damage by. Things are thrown with strength:
    /// this is from ACE (`GetAttributeMod` in `Creature_Combat.cs`), and not checked in the
    /// captures.
    pub(crate) fn damage_factor(self, strength: u32, coordination: u32) -> f32 {
        match self {
            Self::Bow | Self::Crossbow => coordination_factor(coordination),
            Self::Atlatl | Self::Thrown => strength_factor(strength),
        }
    }
}

/// Whether it's thrown itself.
pub(crate) fn is_thrown(definition: &Definition) -> bool {
    Launcher::of(definition) == Some(Launcher::Thrown)
}

/// How fast someone does what takes so many seconds, and how many it takes them.
fn at_speed(quickness: u32, weapon_time: u32, seconds: f64) -> (f32, f64) {
    let speed = swing_speed(quickness, weapon_time);
    (speed, seconds / f64::from(speed))
}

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

    /// How long that takes with a bow or crossbow, in seconds.
    fn seconds(self) -> f64 {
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

/// What a new character of this heritage has for shooting, from ACE's `starterGear.json`. In
/// the captures, 75 characters of nine heritages had one of these weapons, and always this
/// one. None was Umbraen (`Shadowbound`) or Penumbraen, so theirs is only from ACE.
pub(crate) fn starting(heritage: u32, skills: &Skills) -> Vec<NewItem> {
    let heritage = u8::try_from(heritage).ok();
    let Some(heritage) = heritage.and_then(|it| HeritageGroup::try_from(it).ok()) else {
        return Vec::new();
    };
    let (weapon, ammunition) = match heritage {
        HeritageGroup::Aluvian | HeritageGroup::Sho | HeritageGroup::Empyrean => {
            (TRAINING_SHORTBOW, TRAINING_ARROW)
        }
        HeritageGroup::Viamontian
        | HeritageGroup::Shadowbound
        | HeritageGroup::Gearknight
        | HeritageGroup::Penumbraen => (TRAINING_CROSSBOW, TRAINING_QUARREL),
        HeritageGroup::Gharundim
        | HeritageGroup::Tumerok
        | HeritageGroup::Lugian
        | HeritageGroup::Undead => (TRAINING_ATLATL, TRAINING_DART),
        HeritageGroup::Invalid | HeritageGroup::Olthoi | HeritageGroup::OlthoiAcid => {
            return Vec::new();
        }
    };
    if skills.get(SkillId::MissleWeapons as u32).is_none() {
        return Vec::new();
    }
    vec![NewItem::new(weapon, 1), NewItem::new(ammunition, 250)]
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

    /// In the captures, it took 0.18 to 0.2 s with a bow at the highest speed.
    #[test]
    fn quick_archers_reload_faster() {
        let (speed, time) = Launcher::Bow.reload(290, 40);
        assert_eq!(speed, 2.0);
        assert!((time - 0.167).abs() < 0.001);
        let (speed, time) = Launcher::Bow.reload(10, 40);
        assert!((speed - 0.811).abs() < 0.001);
        assert!((time - 0.411).abs() < 0.001);
    }

    /// The medians of the captures at double speed: 0.19 s with a crossbow, and 0.36 s with
    /// an atlatl, and 0.37 s with thrown weapons. They're a bit longer than the motions, as with bows.
    #[test]
    fn each_kind_takes_its_own_time_to_reload() {
        for (launcher, seconds) in [
            (Launcher::Bow, 0.167),
            (Launcher::Crossbow, 0.137),
            (Launcher::Atlatl, 0.333),
            (Launcher::Thrown, 0.333),
        ] {
            let (speed, time) = launcher.reload(1000, 0);
            assert_eq!(speed, 2.0);
            assert!((time - seconds).abs() < 0.001, "{launcher:?}: {time}");
        }
    }

    #[test]
    fn only_a_bow_and_a_crossbow_take_longer_to_aim_higher() {
        let steep = Aim::along([0.0, 1.0, 9.0]);
        let level = Aim::along([0.0, 9.0, 0.0]);
        for (launcher, times) in [
            (Launcher::Bow, [0.067, 0.6]),
            (Launcher::Crossbow, [0.067, 0.6]),
            (Launcher::Atlatl, [0.4, 0.4]),
            (Launcher::Thrown, [0.4, 0.4]),
        ] {
            for (aim, time) in [level, steep].into_iter().zip(times) {
                let taken = launcher.aiming_time(aim);
                assert!((taken - time).abs() < 0.001, "{launcher:?}: {taken}");
            }
        }
    }
}
