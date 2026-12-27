//! Bows: what new characters get, and how long it takes to have an arrow ready.
//!
//! TODO: Crossbows, atlatls and thrown weapons.

use asheron_rs::enums::{HeritageGroup, SkillId};

use crate::combat::swing_speed;
use crate::items::NewItem;
use crate::skills::Skills;

pub(crate) const TRAINING_SHORTBOW: u32 = 12741;
/// Its name is just "Arrow".
pub(crate) const TRAINING_ARROW: u32 = 31717;

/// How long a character takes to raise a bow, in seconds: the link from `NonCombat` to
/// `BowCombat` in the motion table of humans (0x09000001 in client_portal.dat).
pub(crate) const RAISING_TIME: f64 = 0.507;
/// The same for `Reload` in `BowCombat`, at normal speed.
const RELOADING_TIME: f64 = 0.333;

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
        NewItem {
            class: TRAINING_SHORTBOW,
            amount: 1,
        },
        NewItem {
            class: TRAINING_ARROW,
            amount: 250,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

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
