//! The bolts that war magic throws: what they look like, how they fly, and what they do.
//! Arrows fly the same way, but fall on theirs.
//!
//! Retail servers told clients where a bolt starts and how fast it goes, and then nothing
//! until it hit something. So nothing here follows it on its way, and neither walls nor
//! others stop it.

use asheron_rs::enums::DamageType;

use crate::monsters::Monster;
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
pub(crate) const SPEED: f64 = 15.0;
/// How big they are: the first sphere of the setup in client_portal.dat. It's the same
/// for arrows.
const RADIUS: f64 = 0.1;

/// How big someone is who throws or shoots something, in meters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Build {
    pub(crate) height: f64,
    /// The radius of the sphere that others bump into, and that of all of them.
    pub(crate) bump: f64,
    pub(crate) radius: f64,
}

/// From the setup of human characters (0x02000001 in client_portal.dat).
///
/// TODO: Other heritages have other setups.
pub(crate) const HUMAN: Build = Build {
    height: 1.835,
    bump: 0.48,
    radius: 0.679,
};

impl Build {
    pub(crate) fn of(monster: &Monster) -> Self {
        let height = f64::from(monster.height * monster.scale);
        Self::new(height, monster.legs.radius)
    }

    /// Of someone with this height and radius. In the setups of humans and of the monsters
    /// here with two feet, the radius is that of a sphere times the square root of 2.
    fn new(height: f64, radius: f64) -> Self {
        Self {
            height,
            bump: radius * std::f64::consts::FRAC_1_SQRT_2,
            radius,
        }
    }
}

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

/// How fast something flies that gets this fast at most, and whose target is this far from
/// its start.
///
/// The formula is in ACE's `GetProjectileSpeed` in `WorldObject_Magic.cs`, but ACE doesn't
/// use it. In the captures, 30 bolts of level I flew at just this speed, from 2 to 70 m
/// away. So did most of 6,000 arrows, with other limits.
fn speed(max: f64, distance: f64) -> f64 {
    let share = 0.999_836_3 - 0.620_34 / distance + 0.448_68 / distance.powi(2)
        - 0.252_56 / distance.powi(3);
    (max * share).clamp(1.0, 50.0)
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

/// How something flies.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ballistics {
    /// How fast it is at most, in m/s.
    pub(crate) speed: f64,
    /// How much faster it falls each second, in m/s.
    pub(crate) gravity: f64,
}

/// Bolts fly straight.
pub(crate) const BOLT: Ballistics = Ballistics {
    speed: SPEED,
    gravity: 0.0,
};

impl Ballistics {
    /// How far up to throw it at this speed, in radians, to hit something this far away
    /// and this much higher. There are two ways if it falls, and this is the lower one. If
    /// there's none, it gets as far as possible.
    fn angle(&self, speed: f64, flat: f64, up: f64) -> f64 {
        if self.gravity == 0.0 {
            return f64::atan2(up, flat);
        }
        let square = speed * speed;
        let fallen = self.gravity * (self.gravity * flat * flat + 2.0 * up * square);
        let root = (square * square - fallen).max(0.0).sqrt();
        f64::atan2(square - root, self.gravity * flat)
    }
}

/// The way of a bolt or an arrow from someone here to something this high at `target`. The
/// start and the aim are those of ACE's spells, and fit the captures. ACE has arrows start
/// and end elsewhere.
///
/// TODO: Nearly all shots in the captures were at medium height. Here, the others hit the
/// same place.
pub(crate) fn path(
    here: &Position,
    build: Build,
    target: &Position,
    height: f32,
    throw: Ballistics,
) -> Path {
    let [x, y, up] = here.offset_to(target);
    let distance = x.hypot(y);
    // TODO: This takes the target to be as wide as the caster.
    let between = distance - 2.0 * build.radius;
    let ahead = build.bump + RADIUS;
    let ahead = if between < CLOSE { ahead } else { 2.0 * ahead };
    let start = here.facing(target).ahead(ahead, build.height * HEIGHT);
    let [x, y, _] = start.offset_to(target);
    let up = up + f64::from(height) * HEIGHT - build.height * HEIGHT;
    // It has to go somewhere.
    let flat = x.hypot(y).max(0.01);
    let speed = speed(throw.speed, flat);
    let angle = throw.angle(speed, flat, up);
    let along = angle.cos() * speed;
    let velocity = [x / flat * along, y / flat * along, angle.sin() * speed];
    Path {
        start,
        velocity: velocity.map(|part| part as f32),
        lasts: flat / along,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From a Training Shortbow
    const ARROW: Ballistics = Ballistics {
        speed: 22.5,
        gravity: 9.8,
    };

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
            let speed = speed(SPEED, distance);
            assert!((speed - expected).abs() < 0.1, "{distance}: {speed}");
        }
    }

    #[test]
    fn a_bolt_flies_to_the_middle_of_its_target() {
        let [here, there] = north(12.0);
        let path = path(&here, HUMAN, &there, 1.5, BOLT);
        let lasts = path.lasts as f32;
        let end: [f32; 3] =
            std::array::from_fn(|i| path.start.origin[i] + path.velocity[i] * lasts);
        let expected = [there.origin[0], there.origin[1], there.origin[2] + 1.0];
        for (end, expected) in end.into_iter().zip(expected) {
            assert!((end - expected).abs() < 0.001, "{end} {expected}");
        }
    }

    /// Where an arrow is after its flight, compared to the feet of its target.
    fn end_of_arrow(meters: f32, up: f32) -> [f32; 3] {
        let [here, mut there] = north(meters);
        there.origin[2] += up;
        let path = path(&here, HUMAN, &there, 1.5, ARROW);
        let lasts = path.lasts as f32;
        let mut end: [f32; 3] = std::array::from_fn(|i| {
            path.start.origin[i] + path.velocity[i] * lasts - there.origin[i]
        });
        end[2] -= ARROW.gravity as f32 / 2.0 * lasts * lasts;
        end
    }

    #[test]
    fn an_arrow_falls_onto_the_middle_of_its_target() {
        for (meters, up) in [
            (3.0, 0.0),
            (20.0, 0.0),
            (45.0, 0.0),
            (20.0, 8.0),
            (20.0, -8.0),
        ] {
            let end = end_of_arrow(meters, up);
            for (end, expected) in end.into_iter().zip([0.0, 0.0, 1.0]) {
                assert!((end - expected).abs() < 0.01, "{meters} {up}: {end}");
            }
        }
    }

    /// This is only for show, as the server lets it hit anyway.
    #[test]
    fn an_arrow_at_something_too_high_still_flies() {
        let [here, mut there] = north(10.0);
        there.origin[2] += 50.0;
        let path = path(&here, HUMAN, &there, 1.5, ARROW);
        assert!((0.0..3.0).contains(&path.lasts), "{path:?}");
        assert!(path.velocity[2] > 0.0);
    }

    #[test]
    fn a_bolt_can_be_thrown_at_something_near() {
        for meters in [0.0, 0.3, 0.58, 1.16, 1.9, 2.0] {
            let [here, there] = north(meters);
            for throw in [BOLT, ARROW] {
                let path = path(&here, HUMAN, &there, 1.0, throw);
                assert!((0.0..1.0).contains(&path.lasts), "{meters}: {path:?}");
                assert!(path.velocity.iter().all(|speed| speed.abs() <= 50.0));
            }
        }
    }

    #[test]
    fn words_depend_on_the_share_of_the_health() {
        let verbs = [20, 21, 50, 51, 100, 101].map(|damage| Bolt::verb(damage, 200));
        assert_eq!(verbs, ["graze", "bash", "bash", "smash", "smash", "crush"]);
    }
}
