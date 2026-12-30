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
    /// How far in front of the caster several of them start, in meters: see `volley`.
    pub(crate) ahead: f64,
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
            ahead: 0.65,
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
    // Of Corrosion and Corruption, 145 times in the captures
    Bolt {
        setup: 0x0200_1A29,
        ahead: 0.89,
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

/// How several bolts fly that are thrown at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spread {
    pub(crate) count: u32,
    /// How far apart the outer ones fly, in degrees, or 0 for side by side: `SpreadAngle` in ACE's
    /// `SpellProperties.cs`. In the captures, 16 casts of Corruption with three bolts, 1,500 with five
    /// and those of the blasts of War Magic had 90, and those of the volleys 0.
    pub(crate) degrees: u32,
    /// How far in front of the caster each of them starts, in meters. In the captures, that was
    /// mostly 0.89 for Corruption, and 0.62 to 0.68 for war bolts. It hardly depended on the target.
    pub(crate) ahead: f64,
}

/// How far apart bolts fly side by side, in meters. All volleys in the captures had this, and it's what
/// ACE adds up: 1 m and the size of a bolt.
const GAP: f64 = 1.2;
/// If the target is nearer than this, in meters, they start closer to the caster, or that could be
/// behind the target. That's from ACE's `CalculateProjectileOrigins` again, but its own limit would
/// be 1.96 m between two humans. In the captures, bolts of Corruption started as usual down to
/// 1.56 m, where these captures end, and that's where our own limit is from. War bolts did down to
/// 1.4 m. As they start nearer to the caster anyway, the limit only makes a difference of 0.07 m
/// for them.
const SPREAD_CLOSE: f64 = 1.5;
/// A bolt that hits nobody bursts after the time in which it would get this far at its top speed, in
/// meters, however fast it really is. In the captures, those of players did: 88 bolts of Corrosion
/// and Corruption that flew at 0.96 to 15.1 m/s burst within 0.1 seconds of 5.0, and only 2 of 1,617
/// more than 0.15 seconds later. Nether bolts and war bolts, streaks and arcs fit too, with their
/// own top speeds. That it comes from these 75 m is our reading of that: it's as far as any spell
/// reaches.
const FARTHEST: f64 = 75.0;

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
    let [x, y, _] = here.offset_to(target);
    let distance = x.hypot(y);
    // TODO: This takes the target to be as wide as the caster.
    let between = distance - 2.0 * build.radius;
    let ahead = build.bump + RADIUS;
    let ahead = if between < CLOSE { ahead } else { 2.0 * ahead };
    path_from(ahead, here, build, target, height, throw)
}

/// The same for something that starts this far ahead.
fn path_from(
    ahead: f64,
    here: &Position,
    build: Build,
    target: &Position,
    height: f32,
    throw: Ballistics,
) -> Path {
    let [_, _, up] = here.offset_to(target);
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

/// The ways of several bolts that are thrown at once. The first is that of a bolt to `target`. The
/// others fly just like it, but to the sides: to the left, to the right, and then farther out. Side by
/// side, the right one comes first, as in 14 of 14 captured volleys that show the order. They last as
/// long as a bolt that hits nobody.
pub(crate) fn volley(
    spread: Spread,
    here: &Position,
    build: Build,
    target: &Position,
    height: f32,
    throw: Ballistics,
) -> Vec<Path> {
    let count = spread.count;
    if count < 2 {
        return vec![path(here, build, target, height, throw)];
    }
    let [x, y, _] = here.offset_to(target);
    let ahead = match x.hypot(y) < SPREAD_CLOSE {
        true => build.bump + RADIUS,
        false => spread.ahead,
    };
    let first = path_from(ahead, here, build, target, height, throw);
    let step = f64::from(spread.degrees) / f64::from(count / 2 * 2);
    let up = build.height * throw.from;
    let [east, north, rise] = first.velocity.map(f64::from);
    let along = east.hypot(north);
    let facing = here.facing(target);
    let lasts = FARTHEST / throw.speed;
    let sides = (1..count).map(|number| {
        let side = if number % 2 == 1 { -1.0 } else { 1.0 };
        let side = side * f64::from(number.div_ceil(2));
        if spread.degrees == 0 {
            return Path {
                start: facing.beside([-side * GAP, ahead], up),
                lasts,
                ..first
            };
        }
        let facing = facing.turned(side * step);
        let [x, y, _] = facing.offset_to(&facing.ahead(1.0, 0.0));
        let velocity = [x * along, y * along, rise];
        Path {
            start: facing.ahead(ahead, up),
            velocity: velocity.map(|part| part as f32),
            lasts,
        }
    });
    std::iter::once(first.clone()).chain(sides).collect()
}

impl Path {
    /// After how many seconds it's at a body like this that stands here, if that's in its way.
    /// It falls faster by `gravity` each second, in m/s.
    pub(crate) fn meets(&self, there: &Position, build: Build, gravity: f64) -> Option<f64> {
        let [x, y, up] = self.start.offset_to(there);
        let [east, north, rise] = self.velocity.map(f64::from);
        let speed = east.hypot(north);
        let along = (x * east + y * north) / speed;
        let across = (x * north - y * east) / speed;
        let reach = build.bump + RADIUS;
        // It can also start right at them.
        let is_ahead = along > 0.0 || x.hypot(y) <= reach;
        let time = along.max(0.0) / speed;
        let height = rise * time - gravity / 2.0 * time * time - up;
        let is_met = is_ahead
            && across.abs() <= reach
            && (-RADIUS..=build.height + RADIUS).contains(&height)
            && time <= self.lasts;
        is_met.then_some(time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// So many of Corruption
    fn spread(count: u32) -> Spread {
        Spread {
            count,
            degrees: 90,
            ahead: 0.89,
        }
    }

    /// Three bolts from Holtburg's start to someone this far to the north.
    fn three(meters: f32) -> Vec<Path> {
        let [here, there] = north(meters);
        volley(spread(3), &here, HUMAN, &there, 1.835, BOLT)
    }

    fn degrees(path: &Path) -> f64 {
        let [east, north, _] = path.velocity.map(f64::from);
        let degrees = east.atan2(north).to_degrees();
        (degrees * 10.0).round() / 10.0
    }

    #[test]
    fn several_bolts_spread_as_in_the_captures() {
        let [here, there] = north(10.0);
        let degrees_of = |count| {
            let all = volley(spread(count), &here, HUMAN, &there, 1.835, BOLT);
            all.iter().map(degrees).collect::<Vec<_>>()
        };
        assert_eq!(degrees_of(1), [0.0]);
        assert_eq!(degrees_of(3), [0.0, -45.0, 45.0]);
        assert_eq!(degrees_of(5), [0.0, -22.5, 22.5, -45.0, 45.0]);
        // A single one starts farther away.
        let single = volley(spread(1), &here, HUMAN, &there, 1.835, BOLT);
        assert_eq!(single, [path(&here, HUMAN, &there, 1.835, BOLT)]);
        let paths = three(10.0);
        for path in &paths {
            let [x, y, _] = here.offset_to(&path.start);
            assert!((x.hypot(y) - 0.89).abs() < 0.001, "{x} {y}");
            // They face where they fly.
            let ahead = path.start.offset_to(&path.start.ahead(1.0, 0.0));
            let turned = ahead[0].atan2(ahead[1]).to_degrees();
            assert!((turned - degrees(path)).abs() < 0.1, "{turned}");
        }
        // They start nearer if the target is right next to the caster.
        for (meters, start) in [(1.56, 0.89), (0.7, 0.58)] {
            let near = three(meters);
            let speed = |path: &Path| path.velocity[0].hypot(path.velocity[1]);
            for (path, expected) in near.iter().zip([0.0, -45.0, 45.0]) {
                let [x, y, _] = here.offset_to(&path.start);
                assert!((x.hypot(y) - start).abs() < 0.001, "{x} {y}");
                assert!((degrees(path) - expected).abs() < 0.2, "{path:?}");
                assert!((speed(path) - speed(&near[0])).abs() < 0.001, "{path:?}");
            }
            // However slow they are.
            assert_eq!(
                near[1..].iter().map(|it| it.lasts).collect::<Vec<_>>(),
                [5.0; 2]
            );
        }
    }

    #[test]
    fn bolts_side_by_side_have_the_same_way() {
        let side_by_side = |count, there: &Position| {
            let spread = Spread {
                count,
                degrees: 0,
                ahead: 0.65,
            };
            volley(spread, &Position::HOLTBURG, HUMAN, there, 1.0, BOLT)
        };
        // To the east, and up. The right is south then.
        let mut there = Position::HOLTBURG;
        there.origin[0] += 10.0;
        there.origin[2] += 3.0;
        let paths = side_by_side(5, &there);
        for (path, side) in paths.iter().zip([0.0, 1.2, -1.2, 2.4, -2.4]) {
            assert_eq!(path.velocity, paths[0].velocity);
            let [x, y, up] = Position::HOLTBURG.offset_to(&path.start);
            assert!(
                (x - 0.65).abs() < 0.001 && (y + side).abs() < 0.001,
                "{x} {y}"
            );
            assert!((up - 1.835 * MIDDLE).abs() < 0.001, "{up}");
        }
        assert!(paths[0].velocity[2] > 0.0);
        assert!(paths[1..].iter().all(|it| it.lasts == 5.0));
        // The outer ones miss someone who stands alone, but one hits whoever stands next to them.
        let [_, there] = north(10.0);
        let outer = side_by_side(3, &there).split_off(1);
        for (east, expected) in [
            (0.0, [false, false]),
            (1.7, [true, false]),
            (1.9, [false; 2]),
        ] {
            let mut there = there;
            there.origin[0] += east;
            let met = [&outer[0], &outer[1]].map(|it| it.meets(&there, HUMAN, 0.0).is_some());
            assert_eq!(met, expected, "{east}");
        }
    }

    #[test]
    fn a_bolt_meets_whoever_is_in_its_way() {
        let [_, left, _] = &three(10.0)[..] else {
            panic!();
        };
        let at = |x: f32, y: f32, z: f32| {
            let mut there = Position::HOLTBURG;
            there.origin[0] += x;
            there.origin[1] += y;
            there.origin[2] += z;
            left.meets(&there, HUMAN, 0.0)
        };
        let time = at(-5.0, 5.0, 0.0).unwrap();
        let speed = f64::from(left.velocity[0]).hypot(left.velocity[1].into());
        assert!((time - (50_f64.sqrt() - 0.89) / speed).abs() < 0.001);
        // Someone reaches 0.48 m to each side, and the bolt 0.1.
        assert!(at(-5.0 - 0.4, 5.0 - 0.4, 0.0).is_some());
        assert!(at(-5.0 - 0.42, 5.0 - 0.42, 0.0).is_none());
        // Above it, below it, behind it and too far away
        assert!(at(-5.0, 5.0, 1.5).is_none());
        assert!(at(-5.0, 5.0, -1.5).is_none());
        assert!(at(5.0, -5.0, 0.0).is_none());
        assert!(at(-48.0, 48.0, 0.0).is_some());
        assert!(at(-55.0, 55.0, 0.0).is_none());
        // Right where it starts
        assert_eq!(at(-0.5, 0.5, 0.0), Some(0.0));
        // Arcs fall onto someone as far away as the target.
        let [here, there] = north(20.0);
        let arcs = volley(spread(3), &here, HUMAN, &there, 1.835, ARC);
        let side = 20.0 * std::f32::consts::FRAC_1_SQRT_2;
        let mut there = here;
        there.origin[0] -= side;
        there.origin[1] += side;
        assert!(arcs[1].meets(&there, HUMAN, GRAVITY).is_some());
        assert!(arcs[1].meets(&there, HUMAN, 0.0).is_none());
    }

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
