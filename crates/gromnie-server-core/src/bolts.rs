//! The bolts that war magic throws: what they look like, how they fly, and what they do.
//!
//! Retail servers told clients where a bolt starts and how fast it goes, and then nothing
//! until it hit something. So nothing here follows it on its way, and neither walls nor
//! others stop it.

use asheron_rs::enums::DamageType;

use crate::movement::Position;

/// What a kind of bolt looks like and does.
///
/// Each of the values is in retail captures from January 2017, with the same object for
/// the same spell. ACE World 0.9.296 has them too.
#[derive(Debug, PartialEq)]
pub(crate) struct Bolt {
    /// The number of its definition.
    pub(crate) class: u32,
    pub(crate) name: &'static str,
    /// Without the 0x06000000 that such IDs start with.
    pub(crate) icon: u32,
    pub(crate) setup: u32,
    pub(crate) sounds: u32,
    pub(crate) effects: u32,
    pub(crate) kind: DamageType,
}

/// TODO: The other six bolts of level I, when monsters have a resistance for each kind of
/// damage.
const BOLTS: [Bolt; 1] = [Bolt {
    class: SHOCK_WAVE,
    name: "Shockwave",
    icon: 0x1066,
    setup: 0x0200_03FA,
    sounds: 0x2000_003B,
    effects: 0x3400_0009,
    kind: DamageType::BLUDGEONING,
}];
pub(crate) const SHOCK_WAVE: u32 = 1634;

/// How fast bolts are at most, in m/s: `MaximumVelocity` in ACE World.
const SPEED: f64 = 15.0;
/// How big they are: the first sphere of the setup in client_portal.dat.
const RADIUS: f64 = 0.1;

/// From the setup of human characters (0x02000001 in client_portal.dat): their height,
/// the radius of the sphere that others bump into, and that of all of them.
///
/// TODO: Other heritages have other setups.
pub(crate) const CASTER_HEIGHT: f64 = 1.835;
const CASTER_RADIUS: f64 = 0.48;
const CASTER_SIZE: f64 = 0.679;
/// Bolts fly from here to here on a body, as a part of its height: ACE's `ProjHeight`.
const HEIGHT: f64 = 2.0 / 3.0;
/// With less than this between the caster and the target, the bolt starts closer to the
/// caster: `CalculateProjectileOrigins` in ACE's `WorldObject_Magic.cs`.
const CLOSE: f64 = 0.6;

/// The way of a bolt.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path {
    pub(crate) start: Position,
    /// In m/s, to the east, to the north, and up.
    pub(crate) velocity: [f32; 3],
    /// How long it flies, in seconds.
    pub(crate) lasts: f64,
}

/// How fast a bolt flies whose target is this far from its start.
///
/// The formula is in ACE's `GetProjectileSpeed` in `WorldObject_Magic.cs`, but ACE doesn't
/// use it. In the captures, 30 bolts of level I flew at just this speed, from 2 to 70 m
/// away.
fn speed(distance: f64) -> f64 {
    let share = 0.999_836_3 - 0.620_34 / distance + 0.448_68 / distance.powi(2)
        - 0.252_56 / distance.powi(3);
    (SPEED * share).clamp(1.0, 50.0)
}

impl Bolt {
    pub(crate) fn find(class: u32) -> Option<&'static Self> {
        BOLTS.iter().find(|bolt| bolt.class == class)
    }

    /// What the caster reads that this much damage does to someone who can have `health`:
    /// `GetAttackVerb` in ACE's `Strings.cs`. The captures have all four.
    pub(crate) fn verb(damage: u32, health: u32) -> &'static str {
        let share = f64::from(damage) / f64::from(health);
        if share > 0.5 {
            "crush"
        } else if share > 0.25 {
            "smash"
        } else if share > 0.1 {
            "bash"
        } else {
            "graze"
        }
    }
}

/// The way of a bolt from someone here to something this high at `target`. The start and
/// the aim are those of ACE, and fit the captures.
pub(crate) fn path(here: &Position, target: &Position, height: f32) -> Path {
    let [x, y, up] = here.offset_to(target);
    let distance = x.hypot(y);
    // TODO: This takes the target to be as wide as the caster.
    let between = distance - 2.0 * CASTER_SIZE;
    let ahead = CASTER_RADIUS + RADIUS;
    let ahead = if between < CLOSE { ahead } else { 2.0 * ahead };
    let start = here.facing(target).ahead(ahead, CASTER_HEIGHT * HEIGHT);
    let [x, y, _] = start.offset_to(target);
    let up = up + f64::from(height) * HEIGHT - CASTER_HEIGHT * HEIGHT;
    let flat = x.hypot(y);
    // It has to go somewhere.
    let length = flat.hypot(up).max(0.01);
    let speed = speed(flat.max(0.01));
    Path {
        start,
        velocity: [x, y, up].map(|part| (part / length * speed) as f32),
        lasts: length / speed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This far to the north of Holtburg's start.
    fn north(meters: f32) -> [Position; 2] {
        let here = Position::HOLTBURG;
        let mut there = here;
        there.origin[1] += meters;
        [here, there]
    }

    #[test]
    fn bolts_are_as_fast_as_in_the_captures() {
        // Those of Force Bolt I and Shock Wave I
        let captured = [
            (1.87, 11.44),
            (5.13, 13.42),
            (8.60, 14.00),
            (11.18, 14.22),
            (18.37, 14.50),
            (44.62, 14.80),
        ];
        for (distance, expected) in captured {
            let speed = speed(distance);
            assert!((speed - expected).abs() < 0.1, "{distance}: {speed}");
        }
    }

    #[test]
    fn a_bolt_flies_to_the_middle_of_its_target() {
        let [here, there] = north(12.0);
        let path = path(&here, &there, 1.5);
        let lasts = path.lasts as f32;
        let end: [f32; 3] =
            std::array::from_fn(|i| path.start.origin[i] + path.velocity[i] * lasts);
        let expected = [there.origin[0], there.origin[1], there.origin[2] + 1.0];
        for (end, expected) in end.into_iter().zip(expected) {
            assert!((end - expected).abs() < 0.001, "{end} {expected}");
        }
    }

    #[test]
    fn a_bolt_can_be_thrown_at_something_near() {
        for meters in [0.0, 0.3, 0.58, 1.16, 1.9, 2.0] {
            let [here, there] = north(meters);
            let path = path(&here, &there, 1.0);
            assert!((0.0..1.0).contains(&path.lasts), "{meters}: {path:?}");
            assert!(path.velocity.iter().all(|speed| speed.abs() <= 50.0));
        }
    }

    #[test]
    fn words_depend_on_the_share_of_the_health() {
        let verbs = [20, 21, 50, 51, 100, 101].map(|damage| Bolt::verb(damage, 200));
        assert_eq!(verbs, ["graze", "bash", "bash", "smash", "smash", "crush"]);
    }
}
