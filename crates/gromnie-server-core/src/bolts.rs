//! The bolts that war and void magic throw: what they look like, how they fly, and what they do.
//! Arrows fly the same way, but fall on theirs.
//!
//! Retail servers told clients where a bolt starts and how fast it goes, and then nothing
//! until it hit something. So nothing here follows it on its way, and neither walls nor
//! others stop it.

use asheron_rs::enums::DamageType;

use crate::combat::NETHER;
use crate::monsters::Monster;
use crate::movement::Position;

/// What a kind of bolt looks like and does.
///
/// Each of the values is in retail captures from January 2017, with the same object for
/// the same spell: at least 3,000 objects of each kind. ACE World 0.9.296 has them too.
#[derive(Debug, PartialEq)]
pub(crate) struct Bolt {
    /// The number of its definition.
    pub(crate) class: u32,
    /// The number of its spell of level I. In the captures, the bolts of the higher levels
    /// have it too: 18,854 Acid Streams and Shockwaves of all levels on Solclaim. Those of nether
    /// have that of Bael'zharon's Nether Streak or Arc.
    pub(crate) spell: u16,
    pub(crate) name: &'static str,
    /// Without the 0x06000000 that such IDs start with.
    pub(crate) icon: u32,
    pub(crate) setup: u32,
    pub(crate) sounds: u32,
    pub(crate) effects: u32,
    pub(crate) scale: Option<f32>,
    pub(crate) kind: DamageType,
    pub(crate) flight: Ballistics,
}

impl Bolt {
    const fn new(
        class: u32,
        spell: u16,
        name: &'static str,
        kind: DamageType,
        looks: [u32; 3],
    ) -> Self {
        let [setup, sounds, effects] = looks;
        Self {
            class,
            spell,
            name,
            icon: 0x1066,
            setup,
            sounds,
            effects,
            scale: None,
            kind,
            flight: BOLT,
        }
    }
}

const FLAME: [u32; 3] = [0x0200_040D, 0x2000_0037, 0x3400_0005];

const NETHER_LOOKS: [u32; 3] = [0x0200_1A28, 0x2000_00D6, 0x3400_00CC];

/// All bolts, which are the same for each level, and streaks and arcs of flame and nether. TODO:
/// The other six of those two.
///
/// Those of nether are in the captures 1,423, 40 and 46 times, all with the same name, and as
/// fast as those of flame. ACE World has the object of the streak for the arc, and that of the arc
/// for the streak.
const BOLTS: [Bolt; 13] = [
    Bolt::new(1499, 27, "Flame Bolt", DamageType::FIRE, FLAME),
    Bolt {
        scale: Some(0.4),
        ..Bolt::new(
            1503,
            28,
            "Frost Bolt",
            DamageType::COLD,
            [0x0200_03F4, 0x2000_0036, 0x3400_0006],
        )
    },
    Bolt {
        scale: Some(0.5),
        ..Bolt::new(
            1633,
            58,
            "Acid Stream",
            DamageType::ACID,
            [0x0200_03F6, 0x2000_0039, 0x3400_000B],
        )
    },
    Bolt::new(
        1634,
        64,
        "Shockwave",
        DamageType::BLUDGEONING,
        [0x0200_03FA, 0x2000_003B, 0x3400_0009],
    ),
    Bolt::new(
        1635,
        75,
        "Lightning Bolt",
        DamageType::ELECTRIC,
        [0x0200_03F0, 0x2000_0038, 0x3400_0007],
    ),
    Bolt {
        scale: Some(0.5),
        ..Bolt::new(
            1636,
            92,
            "Whirling Blade",
            DamageType::SLASHING,
            [0x0200_03FC, 0x2000_003C, 0x3400_0008],
        )
    },
    Bolt {
        scale: Some(0.4),
        ..Bolt::new(
            1667,
            86,
            "Force Bolt",
            DamageType::PIERCING,
            [0x0200_03F3, 0x2000_003B, 0x3400_0009],
        )
    },
    // Of Flame Streak
    Bolt {
        flight: STREAK,
        ..Bolt::new(7263, 1796, "Flame Bolt", DamageType::FIRE, FLAME)
    },
    // Of Flame Arc
    Bolt {
        flight: ARC,
        ..Bolt::new(20974, 2739, "Flame Bolt", DamageType::FIRE, FLAME)
    },
    Bolt {
        scale: Some(0.5),
        ..Bolt::new(43230, 5332, "Nether Bolt", NETHER, NETHER_LOOKS)
    },
    // Of Nether Streak
    Bolt {
        flight: STREAK,
        ..Bolt::new(43232, 5332, "Nether Bolt", NETHER, NETHER_LOOKS)
    },
    // Of Nether Arc
    Bolt {
        flight: ARC,
        ..Bolt::new(43231, 5333, "Nether Bolt", NETHER, NETHER_LOOKS)
    },
    // Of Corrosion, 145 times in the captures
    Bolt {
        setup: 0x0200_1A29,
        ..Bolt::new(43344, 5332, "Nether Bolt", NETHER, NETHER_LOOKS)
    },
];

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

/// Bolts and arrows fly from here to here on a body, as a part of its height: ACE's
/// `ProjHeight`.
pub(crate) const MIDDLE: f64 = 2.0 / 3.0;
/// In m/s²: `PhysicsGlobals.Gravity` in ACE. It fits the captures.
pub(crate) const GRAVITY: f64 = 9.8;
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
/// away. So did most of 6,000 arrows, and the streaks, with other limits.
///
/// TODO: Arcs were a bit faster than this: by 4% at 5 m, 2% at 12 m and 0.7% at 30 m.
fn speed(max: f64, distance: f64) -> f64 {
    let share = 0.999_836_3 - 0.620_34 / distance + 0.448_68 / distance.powi(2)
        - 0.252_56 / distance.powi(3);
    (max * share).clamp(1.0, 50.0)
}

impl Bolt {
    pub(crate) fn find(class: u32) -> Option<&'static Self> {
        BOLTS.iter().find(|bolt| bolt.class == class)
    }

    /// Whether it turns over in the air, instead of pointing where it flies.
    pub(crate) fn spins(&self) -> bool {
        self.kind == DamageType::SLASHING
    }

    /// What the caster reads that this much damage does to someone who can have `health`,
    /// and what the target reads that the caster did: `GetAttackVerb` in ACE's
    /// `Strings.cs`. The captures have all of them.
    pub(crate) fn verbs(&self, damage: u32, health: u32) -> [&'static str; 2] {
        // From the least to the most
        let all = match self.kind {
            DamageType::SLASHING => [
                ["scratch", "scratches"],
                ["cut", "cuts"],
                ["slash", "slashes"],
                ["mangle", "mangles"],
            ],
            DamageType::PIERCING => [
                ["nick", "nicks"],
                ["stab", "stabs"],
                ["impale", "impales"],
                ["gore", "gores"],
            ],
            DamageType::FIRE => [
                ["singe", "singes"],
                ["scorch", "scorches"],
                ["burn", "burns"],
                ["incinerate", "incinerates"],
            ],
            DamageType::COLD => [
                ["numb", "numbs"],
                ["chill", "chills"],
                ["frost", "frosts"],
                ["freeze", "freezes"],
            ],
            DamageType::ACID => [
                ["blister", "blisters"],
                ["sear", "sears"],
                ["corrode", "corrodes"],
                ["dissolve", "dissolves"],
            ],
            DamageType::ELECTRIC => [
                ["spark", "sparks"],
                ["shock", "shocks"],
                ["jolt", "jolts"],
                ["blast", "blasts"],
            ],
            NETHER => [
                ["scar", "scars"],
                ["twist", "twists"],
                ["wither", "withers"],
                ["eradicate", "eradicates"],
            ],
            _ => [
                ["graze", "grazes"],
                ["bash", "bashes"],
                ["smash", "smashes"],
                ["crush", "crushes"],
            ],
        };
        let share = f64::from(damage) / f64::from(health);
        let [least, less, more, most] = all;
        if share > 0.5 {
            most
        } else if share > 0.25 {
            more
        } else if share > 0.1 {
            less
        } else {
            least
        }
    }
}

/// How something flies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ballistics {
    /// How fast it is at most, in m/s.
    pub(crate) speed: f64,
    /// How much faster it falls each second, in m/s.
    pub(crate) gravity: f64,
    /// Where it starts and what it's aimed at, as a part of the height of a body.
    pub(crate) from: f64,
    pub(crate) to: f64,
}

/// Bolts fly straight. The speeds are `MaximumVelocity` in ACE World.
const BOLT: Ballistics = Ballistics {
    speed: 15.0,
    gravity: 0.0,
    from: MIDDLE,
    to: MIDDLE,
};
/// 137 streaks in the captures flew this fast.
const STREAK: Ballistics = Ballistics {
    speed: 45.0,
    ..BOLT
};
/// Arcs start above the caster, and fall. The heights are from ACE's `CalculatePreOffset` and
/// `ProjHeightArc`, and fit about 2,000 arcs in the captures.
const ARC: Ballistics = Ballistics {
    speed: 40.0,
    gravity: GRAVITY,
    from: 1.0,
    to: 5.0 / 6.0,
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
    let start = here.facing(target).ahead(ahead, build.height * throw.from);
    let [x, y, _] = start.offset_to(target);
    let up = up + f64::from(height) * throw.to - build.height * throw.from;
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
        gravity: GRAVITY,
        ..BOLT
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
            let speed = speed(BOLT.speed, distance);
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

    #[test]
    fn an_arc_falls_onto_the_upper_part_of_its_target() {
        let [here, there] = north(30.0);
        let path = path(&here, HUMAN, &there, 1.8, ARC);
        assert!((path.start.origin[2] - here.origin[2] - 1.835).abs() < 0.001);
        assert!(path.velocity[2] > 0.0);
        let fallen = path.lasts * (f64::from(path.velocity[2]) - GRAVITY / 2.0 * path.lasts);
        let end = f64::from(path.start.origin[2] - there.origin[2]) + fallen;
        assert!((end - 1.5).abs() < 0.001, "{end}");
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
    fn words_depend_on_the_share_of_the_health_and_the_kind_of_damage() {
        let verbs = |class| {
            let bolt = Bolt::find(class).unwrap();
            [20, 21, 50, 51, 100, 101].map(|damage| bolt.verbs(damage, 200)[0])
        };
        assert_eq!(
            verbs(1634),
            ["graze", "bash", "bash", "smash", "smash", "crush"]
        );
        assert_eq!(
            verbs(1499),
            ["singe", "scorch", "scorch", "burn", "burn", "incinerate"]
        );
    }
}
