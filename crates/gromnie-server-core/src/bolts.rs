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
    /// The radius of the sphere in its setup, in meters. `scale` doesn't change where bolts start, but
    /// see `size`.
    pub(crate) radius: f64,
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
            radius: RADIUS,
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
    Bolt {
        radius: 0.15,
        ..Bolt::new(
            1635,
            75,
            "Lightning Bolt",
            DamageType::ELECTRIC,
            [0x0200_03F0, 0x2000_0038, 0x3400_0007],
        )
    },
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
        radius: 0.25,
        ..Bolt::new(43344, 5332, "Nether Bolt", NETHER, NETHER_LOOKS)
    },
];

/// How big most of them are: the first sphere of the setup in client_portal.dat. It's the same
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
/// Bolts start this far from the caster's upper sphere, in meters: this much, and this many times their
/// own radius. That's our fit for the three radiuses in the captures. With it, 96% of 158,000 bolts
/// of monsters started within 5 cm of where they should, as did 257 of 260 of players. All kinds of
/// casters, targets as near as 1 m, single bolts and several at once were like that.
const CLEARANCE: f64 = 0.05;
const RADIUSES: f64 = 1.5;
/// With less than this between the archer and the target, an arrow starts closer to the
/// archer: `CalculateProjectileOrigins` in ACE's `WorldObject_Magic.cs`, which is for spells.
const CLOSE: f64 = 0.6;

/// How several bolts fly that are thrown at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spread {
    pub(crate) count: u32,
    /// How far apart the outer ones fly, in degrees, or 0 for side by side: `SpreadAngle` in ACE's
    /// `SpellProperties.cs`. In the captures, 16 casts of Corruption with three bolts, 1,500 with five
    /// and those of the blasts of War Magic had 90, and those of the volleys 0.
    pub(crate) degrees: u32,
}

/// How far apart bolts fly side by side, in meters. All volleys in the captures had this, and it's what
/// ACE adds up: 1 m and the size of a bolt.
const GAP: f64 = 1.2;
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
/// its start: see `Ballistics::speed_to`.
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

    /// The way of a single one from someone here to something this high at `target`.
    pub(crate) fn path(
        &self,
        here: &Position,
        build: Build,
        target: &Position,
        height: f32,
    ) -> Path {
        let start = self.start(here, build, target, height, true);
        path_from(start, here, target, height, self.flight)
    }

    /// How far ahead of the caster it starts, and how high. It can be aimed at the target, or fly
    /// beside one that is.
    fn start(
        &self,
        here: &Position,
        build: Build,
        target: &Position,
        height: f32,
        is_aimed: bool,
    ) -> [f64; 2] {
        let [x, y, up] = here.offset_to(target);
        let flat = x.hypot(y);
        // It flies as if it came from inside the caster, and starts on that line: from their middle, or
        // from their full height for arcs.
        let inside = build.height * self.flight.from;
        let up = up + f64::from(height) * self.flight.to - inside;
        let speed = self.flight.speed_to(flat.max(0.01), up);
        let (sin, cos) = self.flight.angle(speed, flat, up).sin_cos();
        // The upper sphere ends as high as the caster.
        let above = inside - (build.height - build.bump);
        let clear = build.bump + RADIUSES * self.radius + CLEARANCE;
        let along = (clear.powi(2) - (above * cos).powi(2)).max(0.0).sqrt() - above * sin;
        // It mustn't start behind the caster, and if it's aimed at the target, not behind that either.
        // Nobody was that thin or that near in the captures.
        let along = along.max(0.0);
        if !is_aimed {
            return [along * cos, inside + along * sin];
        }
        let along = along.min((flat.hypot(up) - 0.01).max(0.0));
        [(along * cos).min(flat), inside + along * sin]
    }

    /// The ways of several that are thrown at once. The first is that of a single one. The others fly
    /// just like it, but to the sides: to the left, to the right, and then farther out. Side by side,
    /// the right one comes first, as in 14 of 14 captured volleys that show the order. They last as
    /// long as a bolt that hits nobody. All of them are turned like the first one, wherever they fly, as
    /// in 1,210 of 1,215 captured casts of flame bolts that spread.
    pub(crate) fn volley(
        &self,
        spread: Spread,
        here: &Position,
        build: Build,
        target: &Position,
        height: f32,
    ) -> Vec<Path> {
        let first = self.path(here, build, target, height);
        let step = f64::from(spread.degrees) / f64::from((spread.count / 2 * 2).max(1));
        // If the target is too near for the first one to start as usual, the others still do. That's our
        // choice: no capture shows several bolts at a target that near.
        let [ahead, up] = self.start(here, build, target, height, false);
        let [east, north, rise] = first.velocity.map(f64::from);
        let along = east.hypot(north);
        let facing = here.facing(target);
        let lasts = FARTHEST / self.flight.speed;
        let sides = (1..spread.count).map(|number| {
            let side = if number % 2 == 1 { -1.0 } else { 1.0 };
            let side = side * f64::from(number.div_ceil(2));
            if spread.degrees == 0 {
                return Path {
                    start: facing.beside([-side * GAP, ahead], up),
                    lasts,
                    ..first
                };
            }
            let way = facing.turned(side * step);
            let [x, y, _] = way.offset_to(&way.ahead(1.0, 0.0));
            let velocity = [x * along, y * along, rise];
            let mut start = way.ahead(ahead, up);
            start.heading = first.start.heading;
            Path {
                start,
                velocity: velocity.map(|part| part as f32),
                lasts,
            }
        });
        std::iter::once(first.clone()).chain(sides).collect()
    }

    /// How big it is when it hits someone: its radius, in meters. Unlike for where it starts, `scale`
    /// matters, as in ACE (`PhysicsObj.transition`).
    ///
    /// Of the bolts in the captures that flew past someone who stood still, 67 to 85% burst there up
    /// to this gap between the middle of the bolt and the body, and 24 to 41% in the 0.05 m after it,
    /// about as many as farther away: 0.25 m for Corruption, 0.15 for lightning, 0.1 for flame and
    /// shock waves, and 0.05 for those with a scale of 0.4 or 0.5. We counted in steps of 0.05 m, so
    /// this can't tell the 0.04 m of a scale of 0.4 from 0.05.
    pub(crate) fn size(&self) -> f64 {
        self.radius * f64::from(self.scale.unwrap_or(1.0))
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
    /// Where its line of flight comes from and what it's aimed at, as a part of the height of a body.
    /// Bolts start farther along that line: see `Bolt::path`.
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
/// The line of flight of arcs comes from the caster's full height, and they fall. The heights are
/// from ACE's `CalculatePreOffset` and `ProjHeightArc`, and fit about 2,000 arcs in the captures.
const ARC: Ballistics = Ballistics {
    speed: 40.0,
    gravity: GRAVITY,
    from: 1.0,
    to: 5.0 / 6.0,
};

impl Ballistics {
    /// How fast it flies to something this far away and this much higher.
    ///
    /// For what flies straight, the whole distance counts. That's our best fit, and not proven: 27
    /// captured bolts had a sure target and would fly at clearly other speeds if only the way ahead
    /// counted. 23 of them were closer to this, and so were all four within 2% of either, but these four
    /// are from only two or three casts.
    ///
    /// TODO: None of them were arcs, streaks or arrows. For those that fall, only the way ahead counts
    /// here.
    fn speed_to(&self, flat: f64, up: f64) -> f64 {
        let distance = match self.gravity == 0.0 {
            true => flat.hypot(up),
            false => flat,
        };
        speed(self.speed, distance)
    }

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

/// The way of an arrow from someone here to something this high at `target`. The start and the aim
/// are those of ACE's spells. ACE has arrows start and end elsewhere.
///
/// TODO: Bolts start elsewhere in the captures, see `Bolt::path`. We haven't compared arrows again
/// since we found that.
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
    path_from(
        [ahead, build.height * throw.from],
        here,
        target,
        height,
        throw,
    )
}

/// The way of something that starts this far ahead of someone here, and this high.
fn path_from(
    [ahead, high]: [f64; 2],
    here: &Position,
    target: &Position,
    height: f32,
    throw: Ballistics,
) -> Path {
    let [_, _, up] = here.offset_to(target);
    let start = here.facing(target).ahead(ahead, high);
    let [x, y, _] = start.offset_to(target);
    let up = up + f64::from(height) * throw.to - high;
    // It has to go somewhere.
    let flat = x.hypot(y).max(0.01);
    let speed = throw.speed_to(flat, up);
    let angle = throw.angle(speed, flat, up);
    let along = angle.cos() * speed;
    // If it starts right at the target, it flies 1 cm ahead, as the others of a volley need a direction.
    let [x, y, _] = match x == 0.0 && y == 0.0 {
        true => start.offset_to(&start.ahead(flat, 0.0)),
        false => [x, y, 0.0],
    };
    let velocity = [x / flat * along, y / flat * along, angle.sin() * speed];
    Path {
        start,
        velocity: velocity.map(|part| part as f32),
        lasts: flat / along,
    }
}

impl Path {
    /// After how many seconds something of this size is at a body like this that stands here, if
    /// that's in its way. It falls faster by `gravity` each second, in m/s.
    pub(crate) fn meets(
        &self,
        there: &Position,
        build: Build,
        gravity: f64,
        size: f64,
    ) -> Option<f64> {
        let [x, y, up] = self.start.offset_to(there);
        let [east, north, rise] = self.velocity.map(f64::from);
        let speed = east.hypot(north);
        let along = (x * east + y * north) / speed;
        let across = (x * north - y * east) / speed;
        let reach = build.bump + size;
        // It can also start right at them.
        let is_ahead = along > 0.0 || x.hypot(y) <= reach;
        let time = along.max(0.0) / speed;
        let height = rise * time - gravity / 2.0 * time * time - up;
        let is_met = is_ahead
            && across.abs() <= reach
            && (-size..=build.height + size).contains(&height)
            && time <= self.lasts;
        is_met.then_some(time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bolt(class: u32) -> &'static Bolt {
        Bolt::find(class).unwrap()
    }

    /// So many of Corruption
    fn spread(count: u32) -> Spread {
        Spread { count, degrees: 90 }
    }

    /// Three bolts from Holtburg's start to someone this far to the north.
    fn three(meters: f32) -> Vec<Path> {
        let [here, there] = north(meters);
        bolt(43344).volley(spread(3), &here, HUMAN, &there, 1.835)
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
            let all = bolt(43344).volley(spread(count), &here, HUMAN, &there, 1.835);
            all.iter().map(degrees).collect::<Vec<_>>()
        };
        assert_eq!(degrees_of(1), [0.0]);
        assert_eq!(degrees_of(3), [0.0, -45.0, 45.0]);
        assert_eq!(degrees_of(5), [0.0, -22.5, 22.5, -45.0, 45.0]);
        let single = bolt(43344).volley(spread(1), &here, HUMAN, &there, 1.835);
        assert_eq!(single, [bolt(43344).path(&here, HUMAN, &there, 1.835)]);
        let paths = three(10.0);
        for path in &paths {
            let [x, y, _] = here.offset_to(&path.start);
            // 0.896 in the captures
            assert!((x.hypot(y) - 0.896).abs() < 0.005, "{x} {y}");
        }
        // The first one never starts behind the target.
        for (meters, start) in [(1.56, 0.896), (0.7, 0.69)] {
            let near = three(meters);
            let speed = |path: &Path| path.velocity[0].hypot(path.velocity[1]);
            for (path, expected) in near.iter().zip([0.0, -45.0, 45.0]) {
                let [x, y, _] = here.offset_to(&path.start);
                let start = if expected == 0.0 { start } else { 0.896 };
                assert!((x.hypot(y) - start).abs() < 0.005, "{x} {y}");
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

    /// Wherever the target is, also if it's too near for the one in the middle to start as usual.
    #[test]
    fn several_bolts_are_all_turned_to_the_target() {
        let here = Position::HOLTBURG;
        for degrees in [0, 90] {
            for [east, north] in [[0.0, 10.0], [6.0, -8.0], [-0.3, 0.4]] {
                let mut there = here;
                there.origin[0] += east;
                there.origin[1] += north;
                let spread = Spread { count: 5, degrees };
                let ways = bolt(1499).volley(spread, &here, HUMAN, &there, 1.835);
                let middle = ways[0].start.heading;
                let expected = here.facing(&there).heading;
                for (part, expected) in middle.iter().zip(expected) {
                    assert!((part - expected).abs() < 1e-6, "{middle:?}");
                }
                assert!(ways.iter().all(|it| it.start.heading == middle), "{ways:?}");
            }
        }
    }

    #[test]
    fn bolts_side_by_side_have_the_same_way() {
        let side_by_side = |count, there: &Position| {
            let spread = Spread { count, degrees: 0 };
            bolt(1499).volley(spread, &Position::HOLTBURG, HUMAN, there, 1.0)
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
                (x - 0.68).abs() < 0.005 && (y + side).abs() < 0.001,
                "{x} {y}"
            );
            // On the line from the caster's middle to the target's, which goes up 0.244 m each meter
            assert!((up - 1.835 * MIDDLE - 0.68 * 0.244).abs() < 0.005, "{up}");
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
            let met = [&outer[0], &outer[1]].map(|it| it.meets(&there, HUMAN, 0.0, 0.1).is_some());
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
            left.meets(&there, HUMAN, 0.0, 0.1)
        };
        let time = at(-5.0, 5.0, 0.0).unwrap();
        let speed = f64::from(left.velocity[0]).hypot(left.velocity[1].into());
        let [x, y, _] = Position::HOLTBURG.offset_to(&left.start);
        assert!((time - (50_f64.sqrt() - x.hypot(y)) / speed).abs() < 0.0001);
        // Someone reaches 0.48 m to each side, and something this big 0.1.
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
        let arcs = bolt(43231).volley(spread(3), &here, HUMAN, &there, 1.835);
        let side = 20.0 * std::f32::consts::FRAC_1_SQRT_2;
        let mut there = here;
        there.origin[0] -= side;
        there.origin[1] += side;
        assert!(arcs[1].meets(&there, HUMAN, GRAVITY, 0.1).is_some());
        assert!(arcs[1].meets(&there, HUMAN, 0.0, 0.1).is_none());
    }

    /// See `Bolt::size` for the captures.
    #[test]
    fn larger_bolts_reach_farther() {
        // How big it is, and how far beside its way and above and below it others can stand
        for (class, size) in [(43344, 0.25), (1635, 0.15), (1499, 0.1), (1633, 0.05)] {
            let [here, there] = north(10.0);
            let ways = bolt(class).volley(spread(3), &here, HUMAN, &there, 1.835);
            let meets = |beside: f64, up: f64| {
                let mut there = there;
                there.origin[0] = here.origin[0] - 5.0 - (beside / 2.0_f64.sqrt()) as f32;
                there.origin[1] = here.origin[1] + 5.0 - (beside / 2.0_f64.sqrt()) as f32;
                there.origin[2] = here.origin[2] + up as f32;
                ways[1]
                    .meets(&there, HUMAN, 0.0, bolt(class).size())
                    .is_some()
            };
            // It flies at two thirds of their height, if they stand on the same ground.
            let (reach, above) = (HUMAN.bump + size, HUMAN.height * MIDDLE + size);
            let below = HUMAN.height * (1.0 - MIDDLE) + size;
            for (side, up) in [(reach, 0.0), (-reach, 0.0), (0.0, above), (0.0, -below)] {
                let at = |share: f64| meets(side * share, up * share);
                assert_eq!([at(0.98), at(1.02)], [true, false], "{class} {side} {up}");
            }
        }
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
        let path = bolt(1499).path(&here, HUMAN, &there, 1.5);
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
        let path = bolt(43231).path(&here, HUMAN, &there, 1.8);
        // It starts on its way up from the caster's full height.
        let [_, ahead, up] = here.offset_to(&path.start);
        let slope = f64::from(path.velocity[2] / path.velocity[1]);
        assert!(ahead > 0.0 && slope > 0.0, "{path:?}");
        assert!((up - 1.835 - ahead * slope).abs() < 0.01, "{path:?}");
        let fallen = path.lasts * (f64::from(path.velocity[2]) - GRAVITY / 2.0 * path.lasts);
        let end = f64::from(path.start.origin[2] - there.origin[2]) + fallen;
        assert!((end - 1.5).abs() < 0.001, "{end}");
    }

    /// Medians of captured bolts: the caster's height and radius, the spell, the slope of the
    /// flight, and how many there were. Then how far ahead of the caster they started, and how high.
    #[test]
    fn bolts_start_where_they_are_clear_of_the_caster() {
        let [human, large] = [[1.835, 0.679], [2.6, 1.838]];
        for ([height, radius], class, slope, _count, expected) in [
            (human, 1499, -0.388, 24, [0.582, 1.017]),
            (human, 1499, -0.195, 291, [0.632, 1.11]),
            (human, 1499, -0.01, 1491, [0.665, 1.217]),
            (human, 1499, 0.203, 94, [0.68, 1.352]),
            // Lightning is larger, and Corruption even more.
            (human, 1635, -0.009, 335, [0.742, 1.217]),
            (human, 1635, 0.217, 19, [0.754, 1.376]),
            (human, 43344, 0.0, 451, [0.896, 1.224]),
            (large, 1499, -0.012, 67, [1.437, 1.716]),
            (large, 1635, -0.095, 228, [1.546, 1.591]),
            ([2.386, 0.882], 43344, -0.015, 140, [1.031, 1.574]),
        ] {
            let build = Build::new(height, radius);
            let bolt = bolt(class);
            for meters in [3.0, 20.0] {
                let [here, mut there] = north(meters);
                // So that the line from the caster to the target has this slope
                there.origin[2] += (f64::from(meters) * slope + (height - 1.5) * MIDDLE) as f32;
                let way = bolt.path(&here, build, &there, 1.5);
                let [_, ahead, up] = here.offset_to(&way.start);
                let is_near = |a: f64, b: f64| (a - b).abs() < 0.01;
                assert!(
                    is_near(ahead, expected[0]) && (up - expected[1]).abs() < 0.02,
                    "{class} {slope}: {ahead} {up}"
                );
                let [_, north, rise] = way.velocity.map(f64::from);
                assert!(is_near(rise / north, slope), "{slope}: {way:?}");
            }
        }
    }

    /// An arrow can start behind a target that's this near, and flies back to it then.
    #[test]
    fn arrows_at_something_near_end_there() {
        // It starts at 0.58 m. From right there, it flies 1 cm ahead, see below.
        for meters in [0.3, 0.575, 0.585, 0.7, 5.0] {
            let [here, there] = north(meters);
            let way = path(&here, HUMAN, &there, 1.5, ARROW);
            let [_, north, _] = way.start.offset_to(&there);
            let end = f64::from(way.velocity[1]) * way.lasts;
            assert!((end - north).abs() < 0.001, "{meters}: {end} {north}");
        }
    }

    /// Without a direction, a bolt couldn't meet anyone. It starts in the middle of a caster who is
    /// where the target is.
    #[test]
    fn a_bolt_that_starts_right_at_its_target_flies_ahead() {
        let here = Position::HOLTBURG;
        let way = bolt(1499).path(&here, HUMAN, &here, 1.5);
        assert_eq!(way.start.offset_to(&here)[..2], [0.0; 2]);
        assert!(way.velocity[1] > 0.0, "{way:?}");
        assert!(way.meets(&here, HUMAN, 0.0, 0.1).is_some(), "{way:?}");
    }

    /// At targets almost or exactly above and below: how far to the side and how much higher they
    /// are. The bolts start clear of the caster there too, and fly as fast as at others that are as
    /// far away.
    #[test]
    fn bolts_fly_as_fast_up_and_down_as_ahead() {
        for class in [1499, 1635, 43344] {
            let bolt = bolt(class);
            for meters in [0.0, 0.005, 0.3, 1.0] {
                for higher in [-20.0, -5.0, 5.0, 20.0] {
                    let [here, mut there] = north(meters);
                    there.origin[2] += higher;
                    let way = bolt.path(&here, HUMAN, &there, 1.835);
                    let about = format!("{class} {meters} {higher}: {way:?}");
                    let [_, ahead, up] = here.offset_to(&way.start);
                    let from_sphere = ahead.hypot(up - (HUMAN.height - HUMAN.bump));
                    let clear = HUMAN.bump + 1.5 * bolt.radius + 0.05;
                    assert!((from_sphere - clear).abs() < 0.001, "{from_sphere} {about}");
                    let [x, y, up] = way.start.offset_to(&there);
                    let far = x.hypot(y).hypot(up + 1.835 * MIDDLE);
                    let [x, y, z] = way.velocity.map(f64::from);
                    let fast = x.hypot(y).hypot(z);
                    assert!((fast - speed(15.0, far)).abs() < 0.01, "{fast} {about}");
                    assert!((way.lasts - far / fast).abs() < 0.001, "{far} {about}");
                }
            }
        }
        // It took 4.2 seconds when only the way ahead counted.
        let [here, mut there] = north(0.3);
        there.origin[2] += 5.0;
        let lasts = bolt(1499).path(&here, HUMAN, &there, 1.835).lasts;
        assert!((lasts - 0.32).abs() < 0.01, "{lasts}");
    }

    /// Only the one in the middle has less room if the target is nearer than where it would start.
    #[test]
    fn outer_bolts_are_clear_of_the_caster_at_any_target() {
        for (class, degrees) in [(1499, 0), (1499, 90), (1635, 90), (43344, 90)] {
            let bolt = bolt(class);
            let clear = HUMAN.bump + 1.5 * bolt.radius + 0.05;
            for meters in [0.0, 0.005, 0.3, 0.6, 1.0, 5.0] {
                for higher in [-1.0, 0.0, 1.0] {
                    let [here, mut there] = north(meters);
                    there.origin[2] += higher;
                    let spread = Spread { count: 5, degrees };
                    let ways = bolt.volley(spread, &here, HUMAN, &there, 1.5);
                    for (way, side) in ways.iter().zip([0.0, 1.2, 1.2, 2.4, 2.4]).skip(1) {
                        let [x, y, up] = here.offset_to(&way.start);
                        let side = if degrees == 0 { side } else { 0.0 };
                        let ahead = (x.hypot(y).powi(2) - side * side).max(0.0).sqrt();
                        let from_sphere = ahead.hypot(up - (HUMAN.height - HUMAN.bump));
                        assert!(
                            (from_sphere - clear).abs() < 0.002,
                            "{class} {degrees} {meters} {higher}: {from_sphere} {way:?}"
                        );
                    }
                }
            }
        }
    }

    /// What falls flies as fast at targets above and below as at others that are as far ahead.
    #[test]
    fn only_the_way_ahead_counts_for_the_speed_of_arcs_and_arrows() {
        for meters in [4.0, 10.0] {
            for higher in [-3.0, 0.0, 3.0] {
                let [here, mut there] = north(meters);
                there.origin[2] += higher;
                for (way, throw) in [
                    (bolt(43231).path(&here, HUMAN, &there, 1.5), ARC),
                    (path(&here, HUMAN, &there, 1.5, ARROW), ARROW),
                ] {
                    let [x, y, _] = way.start.offset_to(&there);
                    let [east, north, rise] = way.velocity.map(f64::from);
                    let fast = east.hypot(north).hypot(rise);
                    let expected = speed(throw.speed, x.hypot(y));
                    assert!(
                        (fast - expected).abs() < 0.01,
                        "{higher}: {fast} {expected}"
                    );
                }
            }
        }
    }

    /// Arcs do too, though they come from the full height.
    #[test]
    fn arcs_start_where_they_are_clear_of_the_caster() {
        let [here, there] = north(30.0);
        let way = bolt(43231).path(&here, HUMAN, &there, 1.8);
        let [_, ahead, up] = here.offset_to(&way.start);
        let from_sphere = ahead.hypot(up - (HUMAN.height - HUMAN.bump));
        let clear = HUMAN.bump + 1.5 * 0.1 + 0.05;
        assert!((from_sphere - clear).abs() < 0.001, "{from_sphere} {clear}");
    }

    /// Of all kinds, from casters of all sizes, at targets of all distances, above and below. The
    /// upper sphere of someone tall and thin is far above their middle.
    #[test]
    fn bolts_start_between_the_caster_and_the_target_and_end_there() {
        let [thin, small, large] =
            [[6.0, 0.2], [0.5, 0.2], [2.6, 1.838]].map(|it| Build::new(it[0], it[1]));
        for bolt in &BOLTS {
            for build in [HUMAN, thin, small, large] {
                for meters in [0.0, 0.005, 0.3, 0.7, 1.4, 3.0, 30.0] {
                    for higher in [-20.0, -1.0, 0.0, 1.0, 20.0] {
                        let [here, mut there] = north(meters);
                        there.origin[2] += higher;
                        let way = bolt.path(&here, build, &there, 1.5);
                        let about = format!("{} {build:?} {meters} {higher}: {way:?}", bolt.class);
                        let [_, ahead, _] = here.offset_to(&way.start);
                        assert!(
                            (0.0..=f64::from(meters) + 0.0001).contains(&ahead),
                            "{about}"
                        );
                        assert!(way.velocity[1] > 0.0 && way.lasts > 0.0, "{about}");
                        // Those that fall can't get to everything that's higher, or that's so near that
                        // they're slow.
                        let [_, north, up] = way.start.offset_to(&there);
                        let [_, along, rise] = way.velocity.map(f64::from);
                        let fallen = bolt.flight.gravity / 2.0 * way.lasts.powi(2);
                        let end = rise * way.lasts - fallen - up - 1.5 * bolt.flight.to;
                        let is_near = meters < 3.0 || higher > 0.0;
                        let is_reached = bolt.flight.gravity > 0.0 && is_near || end.abs() < 0.01;
                        assert!(is_reached, "{end} {about}");
                        // They fly 1 cm at least, as they need a direction.
                        assert!((along * way.lasts - north).abs() < 0.011, "{about}");
                        // Those next to it start as far ahead, or farther if it had no room.
                        let others = bolt.volley(spread(5), &here, build, &there, 1.5);
                        assert_eq!(others[0], way);
                        for other in &others[1..] {
                            let [x, y, _] = here.offset_to(&other.start);
                            assert!(x.hypot(y) > ahead - 0.001, "{about}");
                            assert!(other.velocity.iter().all(|it| it.is_finite()), "{about}");
                        }
                    }
                }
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
            let arrow = path(&here, HUMAN, &there, 1.0, ARROW);
            for path in [bolt(1499).path(&here, HUMAN, &there, 1.0), arrow] {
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
