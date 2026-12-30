//! Where characters are and how they move.
//!
//! Clients simulate their own character and report what it does. The server
//! doesn't simulate anything, so it can't tell whether there's a wall in the
//! way, or ground to stand on. It only accepts reports that are plausible:
//! a position that can exist, no farther away than a character could have
//! gone in the time since the last one. Everything that others are told is
//! worked out from that, never copied from the client.
//!
//! The limits come from retail captures of January 2017, where fast
//! characters ran 12.5 to 13.3 m/s, and from ACE's formulas.

use std::io::Cursor;

use asheron_rs::enums::{CombatMode, HoldKey};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::RawMotionState;

use crate::bows::{Aim, Launcher};
use crate::emotes::{Gesture, Gestures, Pose};
use crate::experience::CharacterStats;
use crate::skills;
use crate::ties::Ties;

/// How far speech and emotes carry, in meters. It's ACE's value.
const HEARING_RANGE: f64 = 96.0;
/// How close players have to be to deal with each other or with anything else, in
/// meters. In ACE, the server walks a player to within 2 m. This one can be behind on
/// where they are.
const REACH: f64 = 5.0;
/// How far apart the centers of two things can be that touch, in meters. The client
/// walks up to something until there's only so much space in between, and the server
/// doesn't know how wide everything is. In the retail captures from Darktide, about 90% of
/// the players who had been walked somewhere stood no further away than this and the
/// distance that they were sent to.
pub(crate) const TOUCHING: f64 = 1.5;
/// How far someone who becomes a Player Killer Lite can be from where they started, in
/// meters. It's GDLE's limit for recalls (`SetupRecall` in `UseManager.cpp`). In the
/// retail captures, 3.68 m was near enough and 5.67 m wasn't.
const TURNING_RANGE: f64 = 5.0;
/// How far someone who uses a lifestone can be from it by the end, in meters. In the
/// retail captures, the furthest was 5.06 m away. Nobody was refused, so what retail's
/// limit was isn't known.
const ATTUNING_RANGE: f64 = 5.1;
/// How close a player has to be to a monster to hit it, in meters. It's ACE's
/// `StickyDistance` (`Player_Melee.cs`), but between their centers.
const STRIKING_RANGE: f64 = 4.0;
/// How far a player with the option to charge runs up to what they attack, in meters. It's how
/// far retail let clients run for that before they gave up. Attacks that repeat by themselves
/// also only go on if the target is at most this far away.
pub(crate) const CHARGING_RANGE: f32 = 15.0;
/// How near someone has to come to be seen. It's the size of a landblock.
const SIGHT_RANGE: f64 = 192.0;
/// How far away someone who's in sight has to go to get out of it. The
/// difference stops them from flickering at the edge.
const LOST_RANGE: f64 = 216.0;
/// Whoever is at most this far from where a character last was gets to know
/// that it moved. It's more than `LOST_RANGE`, as a character can go some way
/// before that's announced.
const NEWS_RANGE: f64 = 600.0;
/// Up to this far away, fellows get their whole share of the experience for a monster. From
/// there on it's less, and nothing at twice as far.
const SHARING_RANGE: f64 = 600.0;

/// The size of a landblock, in meters.
const BLOCK_SIZE: f32 = 192.0;
const CELL_SIZE: f32 = 24.0;
/// Dungeons extend beyond their landblock. In the captures, that's up to
/// 1574 m sideways, and heights are between -210 and 770 m.
const MAX_INDOOR_OFFSET: f32 = 3000.0;
const MAX_HEIGHT: f32 = 1500.0;

/// The fastest that a character can move by itself, in m/s: 18 with the best
/// run skill, and a bit more for running diagonally.
const MAX_SPEED: f64 = 20.0;
/// How fast objects fall at most.
const MAX_FALL_SPEED: f64 = 50.0;
/// The speed of the highest jump: 22 m high.
const MAX_JUMP_SPEED: f64 = 21.0;
/// How many seconds of movement can arrive at once, after lag.
const LAG: f64 = 4.0;

/// How often others are told that a character moved, per second. In the
/// captures, no client sent more than this for longer than a moment.
const NEWS_RATE: f64 = 20.0;
const NEWS_BURST: f64 = 30.0;
/// The shortest jumps last about half a second.
const JUMP_RATE: f64 = 2.0;
const JUMP_BURST: f64 = 4.0;
/// How many gestures others see, per second. Even short ones take longer.
const GESTURE_RATE: f64 = 1.0;
const GESTURE_BURST: f64 = 5.0;
/// How long to wait before telling a client its position again, in seconds.
const CORRECTION_INTERVAL: f64 = 2.0;
/// How often a client is told where its own character is, per second. The
/// retail server did it 2.2 to 2.6 times a second while someone moved.
const ANSWER_RATE: f64 = 5.0;
const ANSWER_BURST: f64 = 5.0;
/// How long others aren't told where a jumping character is. Their clients
/// work it out from the jump, and a position would interrupt it. The highest
/// jump takes 4.3 seconds.
const AIRBORNE_SILENCE: f64 = 4.5;
/// How long after a jump others are told that the character runs on. It has
/// to leave the ground in their clients first: see `motion_goes_with`. The
/// shortest jumps last about half a second.
const RESUME_DELAY: f64 = 0.2;

/// How many recalls others see at once, and how many more per second. Without
/// casting time, someone could otherwise fill everyone's screen with them.
const FLASH_BURST: f64 = 3.0;
const FLASH_RATE: f64 = 0.1;
/// How long clients have to load a place, in seconds. In the captures, 99% of
/// them were done after 16. This is for when what they say about it is lost,
/// or they never say it to stay hidden.
const LOADING_TIME: f64 = 30.0;
/// How far a character can go before its client must have loaded the place, in
/// meters. While it's loading, it doesn't go anywhere.
const LOADING_RANGE: f64 = 1.0;

/// The number of a character's incarnation. Nothing changes it yet.
pub(crate) const INSTANCE_SEQUENCE: u16 = 1;

// MotionCommand values from ACE that clients can hold keys for.
const WALK_FORWARD: u32 = 0x4500_0005;
const WALK_BACKWARDS: u32 = 0x4500_0006;
const RUN_FORWARD: u32 = 0x4400_0007;
const TURN_RIGHT: u32 = 0x6500_000D;
const TURN_LEFT: u32 = 0x6500_000E;
const SIDESTEP_RIGHT: u32 = 0x6500_000F;
const SIDESTEP_LEFT: u32 = 0x6500_0010;
const MAX_TURN_SPEED: f32 = 1.5;

/// A place that can exist. It's in a landblock, and either in one of its
/// outdoor cells or in an indoor one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    /// The landblock in the upper half, and the cell in the lower one.
    pub(crate) cell: u32,
    /// In meters from the landblock's southwest corner.
    pub(crate) origin: [f32; 3],
    /// Which way it faces, as the W and Z of a quaternion. Characters don't
    /// lean, so the others are 0.
    pub(crate) heading: [f32; 2],
}

/// The outdoor cell at this place in the landblock of `cell`.
fn outdoor_cell(cell: u32, [x, y, _]: [f32; 3]) -> u32 {
    let index = |v: f32| ((v / CELL_SIZE) as u32).min(7);
    cell & 0xFFFF_0000 | (index(x) * 8 + index(y) + 1)
}

impl Position {
    /// A place for tests, where nearly every character starts.
    #[cfg(test)]
    pub(crate) const HOLTBURG: Self = crate::towns::StartingTown::Holtburg.position();

    /// `rotation` is a quaternion: W, X, Y, Z.
    pub(crate) fn new(cell: u32, origin: [f32; 3], rotation: [f32; 4]) -> Option<Self> {
        let [x, y, z] = origin;
        let [w, _, _, qz] = rotation;
        // These are also false for numbers that aren't finite.
        let is_rotation = (0.9..=1.1).contains(&rotation.iter().map(|v| v * v).sum::<f32>());
        let length = w.hypot(qz);
        let on_map = cell >> 24 != 0xFF && (cell >> 16) & 0xFF != 0xFF;
        if !(is_rotation && length > 0.5 && on_map && z.abs() <= MAX_HEIGHT) {
            return None;
        }
        let cell = match cell & 0xFFFF {
            1..=0x40 => {
                let block = 0.0..=BLOCK_SIZE;
                if !(block.contains(&x) && block.contains(&y)) {
                    return None;
                }
                outdoor_cell(cell, origin)
            }
            0x100..=0xFFFD if x.abs().max(y.abs()) <= MAX_INDOOR_OFFSET => cell,
            _ => return None,
        };
        Some(Self {
            cell,
            origin,
            heading: [w / length, qz / length],
        })
    }

    /// For the store. It has every digit that's needed to read back the same.
    pub fn to_text(self) -> String {
        let Self {
            cell,
            origin: [x, y, z],
            heading: [w, turn],
        } = self;
        format!("{cell} {x} {y} {z} {w} {turn}")
    }

    /// `None` if there can't be such a position.
    pub fn from_text(text: &str) -> Option<Self> {
        let (cell, numbers) = text.split_once(' ')?;
        let numbers: Result<Vec<f32>, _> = numbers.split(' ').map(str::parse).collect();
        let [x, y, z, w, turn] = numbers.ok()?[..] else {
            return None;
        };
        // `new` would round the heading again.
        let position = Self::new(cell.parse().ok()?, [x, y, z], [w, 0.0, 0.0, turn])?;
        Some(Self {
            heading: [w, turn],
            ..position
        })
    }

    /// As the client shows it on the map, such as "42.1N, 33.6E". `None` indoors.
    pub(crate) fn coordinates(&self) -> Option<String> {
        if self.is_indoors() {
            return None;
        }
        let along = |landblock: u32, meters: f32, signs: [char; 2]| {
            // A landblock is 192 m wide, and a unit of the map 240 m.
            let along = (f64::from(landblock) * 192.0 + f64::from(meters)) / 240.0 - 101.95;
            let sign = signs[usize::from(along < 0.0)];
            format!("{:.1}{sign}", along.abs())
        };
        let [east, north] = self.landblock();
        let [x, y, _] = self.origin;
        let (north, east) = (along(north, y, ['N', 'S']), along(east, x, ['E', 'W']));
        Some(format!("{north}, {east}"))
    }

    pub(crate) fn is_indoors(&self) -> bool {
        self.cell & 0xFFFF >= 0x100
    }

    /// The cell of the same place outdoors, as if there were no building.
    pub(crate) fn outdoor_cell(&self) -> u32 {
        outdoor_cell(self.cell, self.origin)
    }

    /// The landblock as one number, and the cell in it. Indoors, that's a room.
    pub(crate) fn room(&self) -> (u16, u16) {
        ((self.cell >> 16) as u16, self.cell as u16)
    }

    fn landblock(&self) -> [u32; 2] {
        [self.cell >> 24, (self.cell >> 16) & 0xFF]
    }

    /// How far it is to `other` to the east, to the north, and up.
    pub(crate) fn offset_to(&self, other: &Self) -> [f64; 3] {
        let global = |position: &Self| {
            let [x, y] = position
                .landblock()
                .map(|v| f64::from(v) * f64::from(BLOCK_SIZE));
            let [dx, dy, z] = position.origin.map(f64::from);
            [x + dx, y + dy, z]
        };
        let (from, to) = (global(self), global(other));
        std::array::from_fn(|i| to[i] - from[i])
    }

    /// How much of a share someone at `other` gets of the experience that a fellow earned here,
    /// from 0 to 1. Only ACE has this (`GetDistanceScalar` in `Entity/Fellowship.cs`), from
    /// what the players were told in January 2004.
    pub(crate) fn share_at(&self, other: &Self) -> f64 {
        let is_same_block = self.landblock() == other.landblock();
        if self.is_indoors() != other.is_indoors() || (self.is_indoors() && !is_same_block) {
            return 0.0;
        }
        let [x, y, _] = self.offset_to(other);
        (2.0 - x.hypot(y) / SHARING_RANGE).clamp(0.0, 1.0)
    }

    /// Whether these only differ in where they face, if at all.
    pub(crate) fn is_same_place(&self, other: &Self) -> bool {
        (self.cell, self.origin) == (other.cell, other.origin)
    }

    pub(crate) fn distance(&self, other: &Self) -> f64 {
        let [x, y, z] = self.offset_to(other);
        x.hypot(y).hypot(z)
    }

    /// Whether this is in a dungeon that extends beyond its landblock.
    /// Buildings don't.
    fn is_off_block(&self) -> bool {
        let [x, y, _] = self.origin;
        let block = 0.0..=BLOCK_SIZE;
        self.is_indoors() && !(block.contains(&x) && block.contains(&y))
    }

    /// Whether the way to `other` can be as short as it looks. The
    /// coordinates of dungeons can be the same as those of places that they
    /// have nothing to do with. A dungeon that fits in its landblock can't be
    /// told from a building. Neither can part of one, so everything indoors
    /// in a landblock counts as connected: many dungeons cross its edge.
    fn is_connected_to(&self, other: &Self, blocks: u32) -> bool {
        let (a, b) = (self.landblock(), other.landblock());
        let far = |i: usize| a[i].abs_diff(b[i]) > blocks;
        if self.is_indoors() && other.is_indoors() {
            a == b
        } else {
            !(self.is_off_block() || other.is_off_block() || far(0) || far(1))
        }
    }

    pub(crate) fn is_within(&self, range: f64, other: &Self) -> bool {
        self.is_connected_to(other, 2) && self.distance(other) <= range
    }

    pub(crate) fn can_hear(&self, other: &Self) -> bool {
        self.is_within(HEARING_RANGE, other)
    }

    pub(crate) fn can_reach(&self, other: &Self) -> bool {
        self.is_within(REACH, other)
    }

    /// Whether there's no more than `radius` between someone here and something at
    /// `other`.
    pub(crate) fn is_beside(&self, other: &Self, radius: f32) -> bool {
        self.is_within(f64::from(radius) + TOUCHING, other)
    }

    /// Whether someone here can use something at `other` that has this use radius. That's
    /// always so once they've walked up to it.
    pub(crate) fn can_use(&self, other: &Self, radius: f32) -> bool {
        self.can_reach(other) || self.is_beside(other, radius)
    }

    /// Whether someone who became a Player Killer Lite here was near enough to where
    /// they started.
    pub(crate) fn is_still_at(&self, start: &Self) -> bool {
        self.is_within(TURNING_RANGE, start)
    }

    /// Whether someone here is near enough to a lifestone to finish using it.
    pub(crate) fn can_attune_to(&self, lifestone: &Self) -> bool {
        self.is_within(ATTUNING_RANGE, lifestone)
    }

    pub(crate) fn can_strike(&self, other: &Self) -> bool {
        self.is_within(STRIKING_RANGE, other)
    }

    pub(crate) fn can_charge(&self, other: &Self) -> bool {
        self.is_within(f64::from(CHARGING_RANGE), other)
    }

    /// The same place, but facing `other`. If that's right here, nothing changes.
    pub(crate) fn facing(mut self, other: &Self) -> Self {
        let [x, y, _] = self.offset_to(other);
        if x != 0.0 || y != 0.0 {
            // North is 0, and it goes to the left from there.
            let half = f64::atan2(-x, y) / 2.0;
            self.heading = [half.cos() as f32, half.sin() as f32];
        }
        self
    }

    /// The same place, but facing this many degrees clockwise from north.
    pub(crate) fn heading_to(mut self, degrees: f32) -> Self {
        let half = -degrees.to_radians() / 2.0;
        self.heading = [half.cos(), half.sin()];
        self
    }

    /// The same place, but facing this many degrees more to the right.
    pub(crate) fn turned(mut self, degrees: f64) -> Self {
        let half = -degrees.to_radians() / 2.0;
        let [w, z] = self.heading.map(f64::from);
        let (cos, sin) = (half.cos(), half.sin());
        self.heading = [w * cos - z * sin, w * sin + z * cos].map(|it| it as f32);
        self
    }

    /// Whether `other` is to the right of where this faces, and whether it's in
    /// front.
    pub(crate) fn side_of(&self, other: &Self) -> [bool; 2] {
        let [x, y, _] = self.offset_to(other);
        // The same as `turn`, but the other way around
        let [w, z] = self.heading.map(f64::from);
        let (cos, sin) = (w * w - z * z, 2.0 * w * z);
        [x * cos + y * sin > 0.0, y * cos - x * sin >= 0.0]
    }

    /// The place this many meters ahead, and this much higher. Outdoors, that can be in
    /// the next landblock.
    pub(crate) fn ahead(&self, meters: f64, up: f64) -> Self {
        self.beside([0.0, meters], up)
    }

    /// The same for a place this many meters to the right and ahead.
    pub(crate) fn beside(&self, offset: [f64; 2], up: f64) -> Self {
        let [x, y] = self.turn(offset).map(|v| v as f32);
        let mut to = *self;
        to.origin = [
            self.origin[0] + x,
            self.origin[1] + y,
            self.origin[2] + up as f32,
        ];
        if self.is_indoors() {
            return to;
        }
        let mut blocks = self.landblock();
        for (block, v) in blocks.iter_mut().zip(&mut to.origin) {
            let steps = (*v / BLOCK_SIZE).floor();
            *v = (*v - steps * BLOCK_SIZE).clamp(0.0, BLOCK_SIZE);
            *block = block.saturating_add_signed(steps as i32);
        }
        let [east, north] = blocks;
        let [w, z] = self.heading;
        // Off the map, there's nothing to show anyway.
        let cell = (east << 24) | (north << 16) | 1;
        Self::new(cell, to.origin, [w, 0.0, 0.0, z]).unwrap_or(*self)
    }

    /// The place this many meters further in a straight line to `other`, but not beyond it.
    /// It has to face `other`.
    pub(crate) fn toward(&self, other: &Self, meters: f64) -> Self {
        let [x, y, z] = self.offset_to(other);
        let share = meters / self.distance(other);
        if share < 1.0 {
            return self.ahead(x.hypot(y) * share, z * share);
        }
        Self {
            heading: self.heading,
            ..*other
        }
    }

    /// How far someone here has to turn to face `other`, in radians.
    pub(crate) fn angle_to(&self, other: &Self) -> f64 {
        let [x, y, _] = self.offset_to(other);
        // The same as `turn`, but the other way around
        let [w, z] = self.heading.map(f64::from);
        let (cos, sin) = (w * w - z * z, 2.0 * w * z);
        f64::atan2(x * cos + y * sin, y * cos - x * sin).abs()
    }

    /// Where this faces, in degrees clockwise from north.
    pub(crate) fn degrees(&self) -> f64 {
        let [w, z] = self.heading.map(f64::from);
        (-2.0 * f64::atan2(z, w)).to_degrees().rem_euclid(360.0)
    }

    /// How far someone here has to turn to face this many degrees clockwise from north, in
    /// radians.
    pub(crate) fn angle_to_heading(&self, degrees: f32) -> f64 {
        let turn = (self.degrees() - f64::from(degrees)).rem_euclid(360.0);
        turn.min(360.0 - turn).to_radians()
    }

    /// Whether `other` is within this many meters.
    pub(crate) fn is_in_range(&self, other: &Self, range: f32) -> bool {
        self.is_within(f64::from(range), other)
    }

    /// Whether `other` is in sight, given whether it was already.
    pub(crate) fn can_see(&self, other: &Self, already: bool) -> bool {
        self.is_within(if already { LOST_RANGE } else { SIGHT_RANGE }, other)
    }

    /// Whether someone here should look again after something changed at
    /// `other`.
    pub(crate) fn gets_news_from(&self, other: &Self) -> bool {
        self.is_connected_to(other, 4) && self.distance(other) <= NEWS_RANGE
    }

    /// Turn a vector that's relative to where this faces into one that isn't.
    fn turn(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [w, z] = self.heading.map(f64::from);
        let (cos, sin) = (w * w - z * z, 2.0 * w * z);
        [x * cos - y * sin, x * sin + y * cos]
    }
}

/// How much faster a character with this many points in Run is than one with
/// none, who runs 4 m/s. The retail client works it out like this, and so
/// does GDLE.
///
/// TODO: Carrying more than their capacity slows players down. The client knows
/// that about its own character, but others see it run at full speed.
pub(crate) fn run_rate(skill: u32) -> f32 {
    // Only at exactly 800. ACE does this from there up, but on retail servers,
    // better runners were slower than that.
    if skill == 800 {
        return 4.5;
    }
    let skill = f64::from(skill);
    ((skill / (skill + 200.0) * 11.0 + 4.0) / 4.0) as f32
}

impl CharacterStats {
    /// How much faster the character runs than one without any skill.
    pub(crate) fn run_rate(&self) -> f32 {
        let level = skills::info(skills::RUN).and_then(|run| self.skill_level(run));
        run_rate(level.unwrap_or_default())
    }
}

/// How a character moves. It can't have any other motions than these, and
/// gestures.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Motion {
    pub(crate) forward: Option<Forward>,
    pub(crate) sidestep: Option<Sidestep>,
    /// To the right, if it's positive.
    pub(crate) turn: Option<f32>,
    /// Whether the player holds the key to run. It also makes sidesteps and
    /// walking backwards faster.
    pub(crate) runs: bool,
    /// Whether the player holds the jump key while standing still.
    pub(crate) charging_jump: bool,
    /// Only the server changes it.
    pub(crate) stance: Stance,
}

/// Whether someone is ready to fight, and with what.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Stance {
    #[default]
    Peace,
    BareHands,
    /// With a weapon in one hand
    OneHanded,
    OneHandedAndShield,
    /// With a weapon that takes both
    TwoHanded,
    /// With one in each hand, or only in the left one
    TwoWeapons,
    /// With something to cast spells with
    Magic,
    /// With something to shoot with, and ammunition for it, or with something to throw
    Missiles(Launcher),
    ThrownAndShield,
}

impl Stance {
    /// What someone in this stance shoots with.
    pub(crate) fn launcher(self) -> Option<Launcher> {
        match self {
            Self::Missiles(launcher) => Some(launcher),
            Self::ThrownAndShield => Some(Launcher::Thrown),
            _ => None,
        }
    }

    pub(crate) fn fights(self) -> bool {
        self != Self::Peace
    }

    /// How many seconds someone takes from the peaceful stance to this one, or back. Between
    /// two others, they go through the peaceful one. From the client's animations.
    pub(crate) fn raising_time(self) -> f64 {
        match self {
            Self::Peace => 0.0,
            Self::BareHands => 0.606,
            Self::OneHanded | Self::TwoHanded | Self::TwoWeapons => 0.545,
            Self::OneHandedAndShield => 0.576,
            Self::Magic => 0.521,
            Self::Missiles(launcher) => launcher.raising_time(),
            Self::ThrownAndShield => Launcher::Thrown.raising_time(),
        }
    }

    /// What the client calls it.
    pub(crate) fn mode(self) -> CombatMode {
        match self {
            Self::Peace => CombatMode::NON_COMBAT,
            Self::BareHands
            | Self::OneHanded
            | Self::OneHandedAndShield
            | Self::TwoHanded
            | Self::TwoWeapons => CombatMode::MELEE,
            Self::Magic => CombatMode::MAGIC,
            Self::Missiles(_) | Self::ThrownAndShield => CombatMode::MISSLE,
        }
    }
}

impl Motion {
    /// Standing still in the same stance.
    pub(crate) fn standing(&self) -> Self {
        Self {
            stance: self.stance,
            ..Self::default()
        }
    }

    pub(crate) fn is_standing(&self) -> bool {
        *self == self.standing()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Forward {
    Walk,
    Run,
    Back,
    Pose(Pose),
    /// It aims with its bow.
    Aim(Aim),
    /// It puts an arrow on it, this fast.
    Reload(f32),
    /// A monster holds its arms out to cast a spell.
    Cast,
    /// It falls down and dies.
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Sidestep {
    Left,
    Right,
}

/// The numbers of the latest message about each of these. Clients ignore
/// those that are older than what they have, and say in their reports which
/// ones they know about.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sequences {
    pub(crate) position: u16,
    pub(crate) movement: u16,
    pub(crate) vector: u16,
    pub(crate) teleport: u16,
    pub(crate) server_control: u16,
    pub(crate) force_position: u16,
    /// What the character looks like.
    pub(crate) look: u16,
    /// How many gestures there were. It isn't in any message.
    pub(crate) gestures: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Jump {
    pub(crate) takeoff: Position,
    /// East, north and up, in m/s.
    pub(crate) velocity: [f32; 3],
    /// The number of the message that stops the character first.
    pub(crate) movement_sequence: u16,
    /// How many gestures there were before it.
    pub(crate) gestures: u16,
    /// The number of the last position that others have to know. They're only
    /// told where the jump starts if they don't: in their clients, the
    /// character goes back there after it lands.
    pub(crate) needs_position: u16,
}

/// What a client is told about whether a character is hidden or can't move. Each client gets
/// its own numbers, as not all of them are told every time. They ignore
/// anything that isn't newer than the last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Visibility {
    pub(crate) hidden: bool,
    pub(crate) frozen: bool,
    /// 0 is for how the character first appears.
    pub(crate) number: u16,
}

impl Visibility {
    /// What to tell the client next.
    pub(crate) fn next(self, hidden: bool, frozen: bool) -> Self {
        let number = self.number.wrapping_add(1);
        Self {
            hidden,
            frozen,
            number,
        }
    }
}

/// What can be told about a character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) position: Position,
    pub(crate) motion: Motion,
    /// How fast the character runs, as a factor. It's what it was when
    /// `motion` began: a client that raises a skill doesn't say so, and others
    /// see the new speed with the next motion, like in retail.
    pub(crate) run_rate: f32,
    pub(crate) jump: Option<Jump>,
    /// Whether others can't see the character, as its client is still loading.
    /// Clients show an effect when this begins, and when it ends.
    pub(crate) hidden: bool,
    /// Whether clients keep the character from moving, as it logs off after a fight with
    /// another player.
    pub(crate) frozen: bool,
    pub(crate) gestures: Gestures,
    pub(crate) sequences: Sequences,
}

impl Snapshot {
    /// Whether there's a motion after `jump` that can be told together with
    /// it. A client that knows already that the character walks on takes the
    /// jump's speed from that, and it hardly leaves the ground.
    pub(crate) fn motion_goes_with(&self, jump: &Jump) -> bool {
        let walks = self.motion.forward.is_some() || self.motion.sidestep.is_some();
        self.sequences.movement != jump.movement_sequence && !walks && self.moves_since(jump)
    }

    /// Whether it does anything that others don't see in the jump. They see
    /// it stop first.
    fn moves_since(&self, jump: &Jump) -> bool {
        !self.motion.is_standing() || self.sequences.gestures != jump.gestures
    }
}

impl Snapshot {
    /// Someone who stands still at `position`.
    pub(crate) fn at(position: Position) -> Self {
        Self {
            position,
            motion: Motion::default(),
            run_rate: 1.0,
            jump: None,
            hidden: false,
            frozen: false,
            gestures: Gestures::default(),
            sequences: Sequences::default(),
        }
    }
}

/// What a client says that its character does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Report {
    kind: Kind,
    /// Also those that the client reported before.
    gestures: Vec<Gesture>,
    /// The number of the game action.
    sequence: u32,
    /// `None` if there can't be such a position.
    position: Option<Position>,
    instance: u16,
    /// The last time the client heard that the server moves the character. In the
    /// captures, that's always the latest, except within moments after one.
    server_control: u16,
    teleport: u16,
    force_position: u16,
    airborne: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Position,
    Motion(Motion),
    /// The velocity is relative to where the character faces.
    Jump([f32; 3]),
}

/// Reads untrusted data. Everything is `None` once it ends.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn f32s<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = f32::from_bits(self.u32()?);
        }
        Some(values)
    }

    fn position(&mut self) -> Option<Option<Position>> {
        Some(Position::new(self.u32()?, self.f32s()?, self.f32s()?))
    }

    /// Read a RawMotionState, and keep the parts that are allowed.
    fn motion(&mut self) -> Option<(Motion, Vec<Gesture>)> {
        let mut cursor = Cursor::new(self.0);
        let raw = RawMotionState::read(&mut cursor).ok()?;
        self.0 = self.0.get(cursor.position() as usize..)?;
        // The stance is left out, as only the server decides that: `follow` keeps
        // it. Each direction also has a key and a speed. ACE ignores them, except for
        // how fast the mouse turns the character.
        let RawMotionState {
            forward_command: forward,
            sidestep_command: sidestep,
            turn_command: turn,
            turn_speed,
            ..
        } = raw;
        let gestures = raw.commands.iter().filter_map(Gesture::new).collect();

        let runs = raw.current_holdkey == Some(HoldKey::Run);
        let turn_speed = turn_speed
            .filter(|speed| speed.is_finite() && *speed != 0.0)
            .map(|speed| speed.clamp(-MAX_TURN_SPEED, MAX_TURN_SPEED))
            .unwrap_or(if runs { MAX_TURN_SPEED } else { 1.0 });
        let motion = Motion {
            forward: match forward {
                Some(WALK_FORWARD) if !runs => Some(Forward::Walk),
                Some(WALK_FORWARD | RUN_FORWARD) => Some(Forward::Run),
                Some(WALK_BACKWARDS) => Some(Forward::Back),
                Some(id) => Pose::from_motion_id(id).map(Forward::Pose),
                None => None,
            },
            sidestep: match sidestep {
                Some(SIDESTEP_RIGHT) => Some(Sidestep::Right),
                Some(SIDESTEP_LEFT) => Some(Sidestep::Left),
                _ => None,
            },
            turn: match turn {
                Some(TURN_RIGHT) => Some(turn_speed),
                Some(TURN_LEFT) => Some(-turn_speed),
                _ => None,
            },
            runs: false,
            charging_jump: false,
            stance: Stance::Peace,
        };
        let walks = !matches!(motion.forward, None | Some(Forward::Pose(_)));
        let motion = Motion {
            runs: runs && (walks || motion.sidestep.is_some()),
            ..motion
        };
        Some((motion, gestures))
    }

    fn report(mut self, sequence: u32, kind: Kind) -> Option<Report> {
        let position = self.position()?;
        let instance = self.u16()?;
        let server_control = self.u16()?;
        let mut report = Report {
            kind,
            gestures: Vec::new(),
            sequence,
            position,
            instance,
            server_control,
            teleport: self.u16()?,
            force_position: self.u16()?,
            airborne: false,
        };
        // A jump doesn't have this, and starts from the ground.
        if !matches!(kind, Kind::Jump(_)) {
            let [contact] = self.array()?;
            report.airborne = contact & 1 == 0;
            if let Kind::Motion(motion) = &mut report.kind
                && contact & 2 != 0
            {
                *motion = Motion {
                    forward: None,
                    sidestep: None,
                    runs: false,
                    charging_jump: true,
                    ..*motion
                };
            }
        }
        Some(report)
    }
}

impl Report {
    /// Movement_AutonomousPosition.
    pub(crate) fn parse_position(sequence: u32, data: &[u8]) -> Option<Self> {
        Reader(data).report(sequence, Kind::Position)
    }

    /// Movement_MoveToState.
    pub(crate) fn parse_motion(sequence: u32, data: &[u8]) -> Option<Self> {
        let mut reader = Reader(data);
        let (motion, gestures) = reader.motion()?;
        let report = reader.report(sequence, Kind::Motion(motion))?;
        Some(Self { gestures, ..report })
    }

    /// Whether the player does something that ends what the server has the character
    /// do. Letting go of a key doesn't.
    fn takes_over(&self) -> bool {
        match self.kind {
            Kind::Position => false,
            Kind::Motion(motion) => !motion.is_standing(),
            Kind::Jump(_) => true,
        }
    }

    /// Movement_Jump. ACE and asheron-rs expect the sequence numbers right
    /// after the velocity, but in all 3936 of these in the retail captures
    /// that were checked, there's a position in between.
    pub(crate) fn parse_jump(sequence: u32, data: &[u8]) -> Option<Self> {
        let mut reader = Reader(data);
        let [extent, velocity @ ..] = reader.f32s::<4>()?;
        let plausible = (0.0..=1.0).contains(&extent)
            && velocity.iter().all(|v| v.is_finite())
            && velocity[2] >= 0.0;
        plausible.then(|| reader.report(sequence, Kind::Jump(velocity)))?
    }
}

/// An amount that refills over time.
#[derive(Debug)]
struct Budget {
    rate: f64,
    most: f64,
    left: f64,
    updated_at: f64,
}

impl Budget {
    fn new(rate: f64, most: f64) -> Self {
        Self {
            rate,
            most,
            left: most,
            updated_at: f64::NEG_INFINITY,
        }
    }

    fn refill(&mut self, now: f64) {
        let elapsed = (now - self.updated_at).max(0.0);
        self.left = (self.left + elapsed * self.rate).min(self.most);
        self.updated_at = now;
    }

    fn spend(&mut self, now: f64, amount: f64) -> bool {
        self.refill(now);
        let enough = amount <= self.left;
        if enough {
            self.left -= amount;
        }
        enough
    }
}

/// What to tell a client about its own character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Correction {
    /// It's where the client says. The retail client has to be told: it slows
    /// down 10 m after the last position from the server and stops after 50 m,
    /// or 5 and 20 m indoors. This doesn't move it.
    Unneeded(Snapshot),
    /// It has to go back to this position.
    PullBack(Snapshot),
    /// It was teleported here. It's hidden for its client until that has loaded
    /// the place.
    Teleport {
        state: Snapshot,
        visibility: Visibility,
    },
}

/// A character's body: where it is, and what it's allowed to do next.
#[derive(Debug)]
pub(crate) struct Body {
    state: Snapshot,
    /// The town where it started.
    town: Position,
    /// Where it was when it used a lifestone last.
    lifestone: Option<Position>,
    ties: Ties,
    /// Where it was last on the ground, as far as its client said. It comes back
    /// there.
    ground: Position,
    /// How fast it runs from its next motion on, as a factor.
    pub(crate) run_rate: f32,
    /// Where it was when others were last told about it.
    announced: Position,
    /// Whether others have to be told about it again.
    has_news: bool,
    /// How far it can go by itself, and how far it can fall.
    travel: Budget,
    fall: Budget,
    news: Budget,
    jumps: Budget,
    gestures: Budget,
    /// The client's number of its last gesture.
    last_gesture: u16,
    /// The number of the last report of each kind.
    last_reports: [Option<u32>; 3],
    corrected_at: f64,
    /// The number of the last position that its own client was told. Others
    /// aren't told as often, so theirs are numbered separately.
    own_position: u16,
    /// The numbers of the last motion that its own client was told, and of the last
    /// action in one. Others also get those that the client started itself.
    own_movement: u16,
    own_actions: u16,
    /// What its own client was told last about whether it's hidden. That's each
    /// time it's teleported.
    own_visibility: Visibility,
    answers: Budget,
    /// The position that others know about, or will.
    told: Position,
    /// Whether its client has yet to load the place where it is, and where and
    /// when that started. Its player sees it hidden as long.
    loading: bool,
    loading_at: Position,
    loading_since: f64,
    /// Whether its client said that it loaded the last place. If it didn't,
    /// the character isn't hidden from others again.
    has_loaded: bool,
    /// How many more times it can be hidden from others.
    flashes: Budget,
    /// Whether to tell the client that its character isn't hidden anymore, or that it's
    /// frozen now or not anymore.
    owes_visibility: bool,
    /// Since when others haven't been told where it is, because it jumps.
    hidden_since: Option<f64>,
    /// The number of the last position that others have to know, even if it
    /// jumps before they're told.
    needs_position: u16,
    /// When to tell others how it moves after a jump, if it hasn't landed by
    /// then.
    resumes_at: Option<f64>,
    /// Whether the server has it walk somewhere, until something else moves or stops it.
    /// Others know that already, so standing isn't news when it lands, or when the
    /// player lets go of a key.
    walks_on: bool,
    /// Whether its client was told to show it eating or reading, until something else
    /// moves it.
    poses: bool,
}

impl Body {
    /// The body of a character that enters the world at `place`, hidden.
    pub(crate) fn enter(now: f64, town: Position, place: Position) -> Self {
        Self {
            state: Snapshot {
                hidden: true,
                ..Snapshot::at(place)
            },
            town,
            lifestone: None,
            ties: Ties::default(),
            ground: place,
            run_rate: 1.0,
            announced: place,
            has_news: false,
            travel: Budget::new(MAX_SPEED, MAX_SPEED * LAG),
            fall: Budget::new(MAX_FALL_SPEED, MAX_FALL_SPEED * LAG),
            news: Budget::new(NEWS_RATE, NEWS_BURST),
            jumps: Budget::new(JUMP_RATE, JUMP_BURST),
            gestures: Budget::new(GESTURE_RATE, GESTURE_BURST),
            last_gesture: 0,
            last_reports: [None; 3],
            corrected_at: f64::NEG_INFINITY,
            own_position: 0,
            own_movement: 0,
            own_actions: 0,
            own_visibility: Visibility {
                hidden: true,
                frozen: false,
                number: 0,
            },
            answers: Budget::new(ANSWER_RATE, ANSWER_BURST),
            told: place,
            loading: true,
            loading_at: place,
            loading_since: now,
            has_loaded: false,
            flashes: Budget::new(FLASH_RATE, FLASH_BURST),
            owes_visibility: false,
            hidden_since: None,
            needs_position: 0,
            resumes_at: None,
            walks_on: false,
            poses: false,
        }
    }
}

fn bump(sequence: &mut u16) {
    *sequence = sequence.wrapping_add(1);
}

impl Body {
    pub(crate) fn state(&self) -> &Snapshot {
        &self.state
    }

    pub(crate) fn position(&self) -> &Position {
        &self.state.position
    }

    /// Where it stands, or stood before it jumped.
    pub(crate) fn footing(&self) -> Position {
        let jump = self.state.jump;
        jump.map_or(self.state.position, |jump| jump.takeoff)
    }

    /// Where to enter the world the next time.
    pub(crate) fn ground(&self) -> Position {
        self.ground
    }

    pub(crate) fn town(&self) -> Position {
        self.town
    }

    /// Where it comes back after dying, and where `/lifestone` takes it: to the last
    /// lifestone that it used, or to the town where it started.
    pub(crate) fn comes_back_to(&self) -> Position {
        self.lifestone.unwrap_or(self.town)
    }

    /// Where it was when it used a lifestone last. `None` if it never did.
    pub(crate) fn lifestone(&self) -> Option<Position> {
        self.lifestone
    }

    /// Have it come back to this place from now on, if there's one.
    pub(crate) fn set_lifestone(&mut self, place: Option<Position>) {
        self.lifestone = place;
    }

    /// What spells tied it to.
    pub(crate) fn ties(&self) -> Ties {
        self.ties
    }

    pub(crate) fn set_ties(&mut self, ties: Ties) {
        self.ties = ties;
    }

    pub(crate) fn announced(&self) -> &Position {
        &self.announced
    }

    /// Whether the client sent this before it heard what the server has the character do.
    fn is_late(&self, report: &Report) -> bool {
        let latest = self.state.sequences.server_control;
        (1..0x8000).contains(&latest.wrapping_sub(report.server_control))
    }

    /// Whether the player does something that ends what the server has the character do.
    pub(crate) fn is_taken_over_by(&self, report: &Report) -> bool {
        report.takes_over() && !self.is_late(report)
    }

    /// Do what the client says that the character does, if it's plausible.
    pub(crate) fn follow(&mut self, now: f64, report: &Report) -> Option<Correction> {
        let is_late = self.is_late(report);
        if !self.is_next(report) || report.instance != INSTANCE_SEQUENCE {
            return None;
        }
        // Until the client knows that the server moved it, its reports are
        // about where it was before.
        let sequences = self.state.sequences;
        let teleported = report.teleport != sequences.teleport;
        if teleported || report.force_position != sequences.force_position {
            if (0.0..CORRECTION_INTERVAL).contains(&(now - self.corrected_at)) {
                return None;
            }
            // The last message may have been lost.
            self.corrected_at = now;
            return Some(if teleported {
                self.teleported()
            } else {
                Correction::PullBack(self.own_state())
            });
        }
        let Some(position) = report.position.filter(|to| self.can_go_to(now, to)) else {
            self.corrected_at = now;
            self.stop();
            bump(&mut self.state.sequences.force_position);
            // Without an answer now, there's one after `CORRECTION_INTERVAL`.
            return self.answer(now).map(Correction::PullBack);
        };
        if position != self.state.position {
            self.state.position = position;
            self.has_news = true;
            if self.loading && position.distance(&self.loading_at) > LOADING_RANGE {
                self.show();
            }
        }
        if !report.airborne {
            self.ground = position;
        }
        let landed = !report.airborne && self.state.jump.take().is_some();
        if landed {
            self.resumes_at = None;
            // Others saw the character stop for the jump.
            if !self.walks_on {
                bump(&mut self.state.sequences.movement);
            }
        }
        let silent = self.state.jump.is_some() && self.can_hide(now);
        // Someone who came during a jump saw the character in the air, so
        // landing counts even if it's where the jump started.
        if landed || self.told != position && !silent {
            self.told = position;
            bump(&mut self.state.sequences.position);
            self.has_news = true;
            if self.state.jump.is_none() && !matches!(report.kind, Kind::Jump(_)) {
                self.end_hiding();
            }
            // The numbers wrap, so an old one would look new at some point.
            let position = self.state.sequences.position;
            let age = position.wrapping_sub(self.needs_position);
            self.needs_position = position.wrapping_sub(age.min(0x4000));
        }
        match report.kind {
            Kind::Position => {}
            Kind::Motion(motion) => {
                self.poses &= !self.is_taken_over_by(report);
                // If it's late, the client starts to eat, read or walk any moment.
                let motion = if self.poses {
                    self.state.motion
                } else if self.walks_on && is_late {
                    motion.standing()
                } else {
                    motion
                };
                self.walks_on &= motion.is_standing();
                let gestures = self.state.sequences.gestures;
                self.state.motion = Motion {
                    stance: self.state.motion.stance,
                    ..motion
                };
                self.state.run_rate = self.run_rate;
                self.gesture(now, &report.gestures);
                let goes_on = self.walks_on || self.poses;
                let is_known = goes_on && self.state.sequences.gestures == gestures;
                if self.resumes_at.is_none() && !is_known {
                    bump(&mut self.state.sequences.movement);
                    self.has_news = true;
                }
            }
            Kind::Jump(velocity) => {
                if self.poses && !is_late {
                    self.poses = false;
                    self.state.motion = self.state.motion.standing();
                    // Others have to know, even if the jump is refused.
                    bump(&mut self.state.sequences.movement);
                    self.has_news = true;
                }
                self.jump(now, velocity);
            }
        }
        self.answer(now).map(Correction::Unneeded)
    }

    /// What to tell the client about its own character.
    fn own_state(&mut self) -> Snapshot {
        bump(&mut self.own_position);
        let mut state = self.state;
        state.sequences.position = self.own_position;
        state
    }

    /// The same, unless the client was told too often.
    fn answer(&mut self, now: f64) -> Option<Snapshot> {
        self.answers.spend(now, 1.0).then(|| self.own_state())
    }

    /// Make the gestures that are new, unless there are too many.
    fn gesture(&mut self, now: f64, gestures: &[Gesture]) {
        for gesture in gestures {
            if !gesture.is_after(self.last_gesture) {
                continue;
            }
            self.last_gesture = gesture.number();
            if self.gestures.spend(now, 1.0) {
                self.state.gestures.add(gesture);
            }
        }
        self.state.sequences.gestures = self.state.gestures.count();
    }

    /// Whether this isn't a replay, or older than the last report of its kind
    /// or the last jump. Other kinds can overtake each other: the retail
    /// client puts positions last in a packet.
    fn is_next(&mut self, report: &Report) -> bool {
        const JUMP: usize = 2;
        let kind = match report.kind {
            Kind::Position => 0,
            Kind::Motion(_) => 1,
            Kind::Jump(_) => JUMP,
        };
        let is_next = [kind, JUMP].iter().all(|kind| {
            let last = self.last_reports[*kind];
            let ahead = last.map_or(1, |last| report.sequence.wrapping_sub(last));
            (1..=u32::MAX / 2).contains(&ahead)
        });
        if is_next {
            self.last_reports[kind] = Some(report.sequence);
        }
        is_next
    }

    /// Whether the character can be at `to` by now. If so, that uses up some
    /// of how far it can go.
    fn can_go_to(&mut self, now: f64, to: &Position) -> bool {
        let from = self.state.position;
        let [x, y, up] = from.offset_to(to);
        let travel = x.hypot(y).hypot(up.max(0.0));
        let fall = (-up).max(0.0);
        self.travel.refill(now);
        self.fall.refill(now);
        from.is_connected_to(to, 1)
            && travel <= self.travel.left
            && fall <= self.fall.left
            && self.travel.spend(now, travel)
            && self.fall.spend(now, fall)
    }

    /// Whether others can still go without its position. Jumping again and
    /// again doesn't make that longer.
    fn can_hide(&self, now: f64) -> bool {
        self.hidden_since
            .is_none_or(|since| (0.0..AIRBORNE_SILENCE).contains(&(now - since)))
    }

    /// Whoever hasn't been told the position by now has to be.
    fn end_hiding(&mut self) {
        if self.hidden_since.take().is_some() {
            self.needs_position = self.state.sequences.position;
        }
    }

    fn jump(&mut self, now: f64, velocity: [f32; 3]) {
        if std::mem::take(&mut self.state.motion.charging_jump) {
            // Others have to know, even if the jump is refused.
            bump(&mut self.state.sequences.movement);
            self.has_news = true;
        }
        if !self.jumps.spend(now, 1.0) {
            self.end_hiding();
            return;
        }
        if !self.can_hide(now) {
            self.end_hiding();
        }
        self.hidden_since.get_or_insert(now);
        self.resumes_at = Some(now + RESUME_DELAY);
        self.walks_on = false;
        let [x, y, up] = velocity.map(f64::from);
        let slower = (MAX_SPEED / x.hypot(y)).min(1.0);
        let [x, y] = self.state.position.turn([x * slower, y * slower]);
        bump(&mut self.state.sequences.movement);
        bump(&mut self.state.sequences.vector);
        self.state.jump = Some(Jump {
            takeoff: self.state.position,
            velocity: [x as f32, y as f32, up.min(MAX_JUMP_SPEED) as f32],
            movement_sequence: self.state.sequences.movement,
            gestures: self.state.sequences.gestures,
            needs_position: self.needs_position,
        });
        self.has_news = true;
    }

    /// Be this high in the air after a jump from `place`.
    #[cfg(test)]
    pub(crate) fn jump_from(&mut self, place: Position, up: f64) {
        self.state.position = place.ahead(0.0, up);
        self.state.jump = Some(Jump {
            takeoff: place,
            velocity: [0.0; 3],
            movement_sequence: 0,
            gestures: 0,
            needs_position: 0,
        });
    }

    #[cfg(test)]
    pub(crate) fn set_jump(&mut self, jump: Option<Jump>) {
        self.state.jump = jump;
    }

    /// Stop, but stay ready to fight.
    fn stand(&mut self) {
        self.walks_on = false;
        self.state.motion = self.state.motion.standing();
    }

    /// Get ready to fight, or stop that. Returns what to tell its own client, which
    /// needs to hear it even if nothing changed.
    pub(crate) fn fight(&mut self, stance: Stance) -> Snapshot {
        // Its client also stops walking and resting.
        let rests = matches!(self.state.motion.forward, Some(Forward::Pose(it)) if it.is_resting());
        if self.state.motion.stance != stance || self.walks_on || rests {
            // There are no gestures for spells in other stances, and nothing to reload.
            let stops = match self.state.motion.forward {
                Some(Forward::Pose(pose)) => rests || pose.is_casting(),
                Some(Forward::Aim(_) | Forward::Reload(_)) => true,
                _ => false,
            };
            if stops {
                self.state.motion = self.state.motion.standing();
            }
            self.state.motion.stance = stance;
            bump(&mut self.state.sequences.movement);
            self.has_news = true;
        }
        // Someone who reads goes on with that.
        let poses = self.poses;
        let own = self.take_control();
        self.poses = poses;
        own
    }

    /// Swing at something. Returns what to tell its own client, and what to tell
    /// others, who also hear where it is.
    pub(crate) fn strike(&mut self) -> [Snapshot; 2] {
        self.stand_here();
        self.state.gestures.skip();
        self.state.sequences.gestures = self.state.gestures.count();
        bump(&mut self.own_actions);
        [self.take_control(), self.state]
    }

    /// How many swings and gestures the server had the character make.
    pub(crate) fn actions(&self) -> u16 {
        self.own_actions
    }

    /// Whether the character reaches for a hook.
    pub(crate) fn reaches(&self) -> bool {
        matches!(self.state.motion.forward, Some(Forward::Pose(pose)) if pose.is_reaching())
    }

    /// Whether the server has the character walk up to something, as far as it knows.
    pub(crate) fn walks_on(&self) -> bool {
        self.walks_on
    }

    /// Walk up to something to hit it. Returns the same as `strike`, but nothing for
    /// others if they heard too much already: a client can ask for this at any time.
    pub(crate) fn approach(&mut self, now: f64) -> (Snapshot, Option<Snapshot>) {
        self.stand_here();
        self.resumes_at = None;
        self.state.run_rate = self.run_rate;
        let own = self.take_control();
        self.walks_on = true;
        if self.news.spend(now, 1.0) {
            (own, Some(self.state))
        } else {
            self.has_news = true;
            (own, None)
        }
    }

    /// Stop walking up to something. Returns what to tell its own client.
    pub(crate) fn halt(&mut self) -> Snapshot {
        self.stand();
        bump(&mut self.state.sequences.movement);
        self.has_news = true;
        self.take_control()
    }

    /// The client stops walking up to something by itself, so only others have to be told.
    pub(crate) fn stop_short(&mut self) {
        self.stand();
        bump(&mut self.state.sequences.movement);
        self.has_news = true;
    }

    /// Stop for something that others are told with where it is.
    fn stand_here(&mut self) {
        self.stand();
        bump(&mut self.state.sequences.movement);
        bump(&mut self.state.sequences.position);
        self.told = self.state.position;
        self.needs_position = self.state.sequences.position;
    }

    /// The server says how the character moves now. Returns what to tell its client,
    /// with the numbers of the motion and the action.
    fn take_control(&mut self) -> Snapshot {
        self.walks_on = false;
        self.poses = false;
        bump(&mut self.own_movement);
        bump(&mut self.state.sequences.server_control);
        let mut state = self.state;
        state.sequences.movement = self.own_movement;
        state.sequences.gestures = self.own_actions;
        state
    }

    /// Others have to know where it is after this.
    fn stop(&mut self) {
        self.stand();
        self.state.jump = None;
        self.hidden_since = None;
        self.resumes_at = None;
        bump(&mut self.state.sequences.movement);
        bump(&mut self.state.sequences.position);
        self.needs_position = self.state.sequences.position;
        self.has_news = true;
    }

    /// Move the character, whatever it does. Returns what to tell its client.
    pub(crate) fn teleport(&mut self, now: f64, to: Position) -> Correction {
        self.stop();
        self.state.position = to;
        self.ground = to;
        self.told = to;
        self.corrected_at = now;
        let sequences = &mut self.state.sequences;
        bump(&mut sequences.teleport);
        bump(&mut sequences.server_control);
        if std::mem::take(&mut self.has_loaded) && self.flashes.spend(now, 1.0) {
            self.state.hidden = true;
        }
        // Teleporting again doesn't give anyone more time to be hidden.
        if !std::mem::replace(&mut self.loading, true) {
            self.loading_since = now;
        }
        self.loading_at = to;
        self.owes_visibility = false;
        self.teleported()
    }

    /// Tell the client that it was teleported. It needs a new number for the
    /// state each time, or it would ignore that.
    fn teleported(&mut self) -> Correction {
        self.own_visibility = self.own_visibility.next(self.loading, self.state.frozen);
        Correction::Teleport {
            state: self.own_state(),
            visibility: self.own_visibility,
        }
    }

    /// The client has loaded the place where its character is. Returns what to
    /// tell it, unless that's no news.
    pub(crate) fn finish_loading(&mut self) -> Option<Visibility> {
        self.has_loaded = true;
        if self.loading {
            self.show();
        }
        self.take_visibility()
    }

    /// Stop waiting for the client if it has been loading for too long.
    pub(crate) fn show_if_overdue(&mut self, now: f64) {
        // Hosts' clocks can be set back.
        let is_due = !(0.0..LOADING_TIME).contains(&(now - self.loading_since));
        if self.loading && is_due {
            self.show();
        }
    }

    /// Stop hiding the character from everyone.
    fn show(&mut self) {
        self.loading = false;
        self.owes_visibility = true;
        self.has_news |= std::mem::take(&mut self.state.hidden);
    }

    /// Stop, and fall down dead in the stance that it's in. Returns what to tell its own
    /// client.
    pub(crate) fn fall(&mut self) -> Snapshot {
        self.stop();
        self.poses = false;
        self.state.motion.forward = Some(Forward::Dead);
        self.take_control()
    }

    /// Clap while crafting. Returns the same as `gesture_by_server`.
    pub(crate) fn clap(&mut self, now: f64) -> Snapshot {
        self.gesture_by_server(now, Gestures::clap)
    }

    /// Stop, and eat or read until `end_pose`. Returns what to tell its own client.
    pub(crate) fn pose(&mut self, pose: Pose) -> Snapshot {
        self.do_until_end_pose(Forward::Pose(pose))
    }

    /// The same for putting an arrow on a bow, this fast.
    pub(crate) fn reload(&mut self, speed: f32) -> Snapshot {
        self.do_until_end_pose(Forward::Reload(speed))
    }

    pub(crate) fn aim(&mut self, aim: Aim) -> Snapshot {
        self.do_until_end_pose(Forward::Aim(aim))
    }

    fn do_until_end_pose(&mut self, forward: Forward) -> Snapshot {
        let own = self.take_pose(Some(forward));
        self.poses = true;
        own
    }

    /// Stop eating or reading, unless the character does something else already. Returns
    /// the same.
    pub(crate) fn end_pose(&mut self) -> Option<Snapshot> {
        // Its client goes on even if a teleport stopped it for everyone else.
        self.poses.then(|| self.take_pose(None))
    }

    /// Stop aiming or reloading. Gestures and jumps end other poses early, but the character
    /// would go on with this. Reaching for a hook isn't over then. Returns the same as
    /// `end_pose`.
    pub(crate) fn end_reload(&mut self) -> Option<Snapshot> {
        let ends = self.reloads() || (self.poses && !self.reaches());
        ends.then(|| self.take_pose(None))
    }

    /// Stop reaching for a hook. A shot can have ended that already, and goes on. Returns the
    /// same as `end_pose`.
    pub(crate) fn end_reach(&mut self) -> Option<Snapshot> {
        (!self.reloads()).then(|| self.end_pose())?
    }

    fn reloads(&self) -> bool {
        let forward = self.state.motion.forward;
        matches!(forward, Some(Forward::Aim(_) | Forward::Reload(_)))
    }

    fn take_pose(&mut self, forward: Option<Forward>) -> Snapshot {
        if self.hidden_since.is_some() {
            // Others don't know where it is while it jumps.
            self.stand_here();
        } else {
            self.stand();
            bump(&mut self.state.sequences.movement);
        }
        self.state.motion.forward = forward;
        self.has_news = true;
        self.take_control()
    }

    /// The character has turned to this.
    pub(crate) fn face(&mut self, other: &Position) {
        self.state.position = self.state.position.facing(other);
    }

    /// Turn to something. Returns what to tell its own client, and what to tell others.
    pub(crate) fn turn_to(&mut self) -> [Snapshot; 2] {
        self.stand_here();
        [self.take_control(), self.state]
    }

    /// Start to use a lifestone. Returns the same as `gesture_by_server`.
    pub(crate) fn attune(&mut self, now: f64) -> Snapshot {
        self.gesture_by_server(now, Gestures::attune)
    }

    /// Use a healing kit. Returns the same as `gesture_by_server`.
    pub(crate) fn heal(&mut self, now: f64, is_self: bool) -> Snapshot {
        let gesture = if is_self {
            Gestures::heal_self
        } else {
            Gestures::heal_other
        };
        self.gesture_by_server(now, gesture)
    }

    /// Have the character make a gesture. If that happens too often, others don't see
    /// each time. Returns what to tell its own client.
    pub(crate) fn gesture_by_server(
        &mut self,
        now: f64,
        add: impl FnOnce(&mut Gestures),
    ) -> Snapshot {
        if self.gestures.spend(now, 1.0) {
            add(&mut self.state.gestures);
            self.state.sequences.gestures = self.state.gestures.count();
            bump(&mut self.state.sequences.movement);
            self.has_news = true;
        }
        bump(&mut self.own_actions);
        self.take_control()
    }

    /// Stop, and stay like that until `log_out`. Someone who was hidden shows.
    /// Returns what to tell its own client.
    pub(crate) fn freeze(&mut self) -> Snapshot {
        if self.loading {
            self.show();
        }
        self.state.motion.stance = Stance::Peace;
        self.stop();
        self.state.frozen = true;
        self.owes_visibility = true;
        self.take_control()
    }

    /// Stop, and start the animation for logging off. Someone who was hidden
    /// shows. Returns what to tell its own client.
    pub(crate) fn log_out(&mut self) -> Snapshot {
        if self.loading {
            self.show();
        }
        self.owes_visibility |= std::mem::take(&mut self.state.frozen);
        self.state.motion.stance = Stance::Peace;
        self.stop();
        self.state.gestures.log_out();
        self.state.sequences.gestures = self.state.gestures.count();
        bump(&mut self.own_actions);
        self.take_control()
    }

    /// Whether the client has to be told that its character isn't hidden
    /// anymore, or about being frozen.
    pub(crate) fn owes_visibility(&self) -> bool {
        self.owes_visibility
    }

    /// What to tell the client, if it has to be told that its character isn't
    /// hidden anymore, or about being frozen. After this, it doesn't.
    pub(crate) fn take_visibility(&mut self) -> Option<Visibility> {
        std::mem::take(&mut self.owes_visibility).then(|| {
            self.own_visibility = self.own_visibility.next(false, self.state.frozen);
            self.own_visibility
        })
    }

    /// Whether others should be told about the character now. If so, whoever
    /// is near `announced` and `position` has to be.
    pub(crate) fn has_news(&mut self, now: f64) -> bool {
        // Also if the clock went back.
        let is_due = |at: &mut f64| *at <= now || *at > now + RESUME_DELAY;
        let resumes = self.resumes_at.take_if(is_due).is_some();
        // Others saw the character stop for the jump.
        let jump = self.state.jump.filter(|_| resumes);
        if jump.is_some_and(|jump| self.state.moves_since(&jump)) {
            bump(&mut self.state.sequences.movement);
            self.has_news = true;
        }
        self.has_news && self.news.spend(now, 1.0)
    }

    /// The character looks different now. Returns the number of the change.
    pub(crate) fn change_look(&mut self) -> u16 {
        bump(&mut self.state.sequences.look);
        self.has_news = true;
        self.state.sequences.look
    }

    /// Remember that others were told.
    pub(crate) fn announce(&mut self) {
        self.has_news = false;
        self.announced = self.state.position;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    /// These are three of the villas in the captures. The places of their crystals are from ACE World.
    #[test]
    fn a_house_is_in_a_cell_outdoors_too() {
        for (block, [x, y], expected) in [
            (0x40BF_0000, [145.426, 88.4125], 0x40BF_0034),
            (0xD6BA_0000, [149.146, 96.5527], 0xD6BA_0035),
            (0x912A_0000, [167.473, 149.321], 0x912A_0037),
        ] {
            let room = Position::new(block | 0x100, [x, y, 8.0], [1.0, 0.0, 0.0, 0.0]).unwrap();
            assert_eq!(room.outdoor_cell(), expected);
        }
        let corner = Position::new(0x40BF_0040, [192.0, 192.0, 8.0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(corner.unwrap().outdoor_cell(), 0x40BF_0040);
    }

    /// The body of a character whose client has loaded the world.
    fn loaded_body() -> Body {
        let mut body = Body::enter(0.0, Position::HOLTBURG, Position::HOLTBURG);
        body.finish_loading();
        body
    }

    fn report(sequence: u32, kind: Kind, origin: [f32; 3]) -> Report {
        Report {
            kind,
            gestures: Vec::new(),
            sequence,
            position: Position::new(Position::HOLTBURG.cell, origin, [1.0, 0.0, 0.0, 0.0]),
            instance: INSTANCE_SEQUENCE,
            server_control: 0,
            teleport: 0,
            force_position: 0,
            airborne: false,
        }
    }

    #[test]
    fn what_is_ahead_can_be_in_the_next_landblock() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        // From the edges in the north, west, south and east, looking there
        let cases = [
            ([100.0, 191.5], [1.0, 0.0], 0xA9B5, [100.0, 0.7]),
            ([0.5, 100.0], [half, half], 0xA8B4, [191.3, 100.0]),
            ([100.0, 0.5], [0.0, 1.0], 0xA9B3, [100.0, 191.3]),
            ([191.5, 100.0], [half, -half], 0xAAB4, [0.7, 100.0]),
        ];
        for ([x, y], [w, z], block, expected) in cases {
            let here = Position::new(0xA9B4_0001, [x, y, 94.0], [w, 0.0, 0.0, z]).unwrap();
            let ahead = here.ahead(1.2, 0.5);
            assert_eq!(ahead.cell >> 16, block);
            for (v, expected) in ahead.origin.into_iter().zip(expected) {
                assert!((v - expected).abs() < 0.001, "{ahead:?}");
            }
            assert!((here.distance(&ahead) - 1.3).abs() < 0.001, "{ahead:?}");
            assert!(here.angle_to(&ahead) < 0.001);
        }
        let inside = Position::new(0xA9B4_0100, [0.5, 1.0, 94.0], [half, 0.0, 0.0, half]);
        let ahead = inside.unwrap().ahead(1.2, 0.0);
        assert_eq!(ahead.cell, 0xA9B4_0100);
        assert!((ahead.origin[0] + 0.7).abs() < 0.001, "{ahead:?}");
    }

    #[test]
    fn sides_are_seen_from_the_one_who_was_hit() {
        // A drudge in a capture faced almost north, and the player was at its left
        // and behind it.
        let place = |x, y, heading| Position {
            origin: [x, y, 0.0],
            heading,
            ..Position::HOLTBURG
        };
        let drudge = place(111.2, 158.8, [0.9994, 0.0333]);
        let player = place(109.2, 157.5, [1.0, 0.0]);
        assert_eq!(drudge.side_of(&player), [false, false]);
        let east = place(111.2, 158.8, [0.5_f32.sqrt(), -(0.5_f32.sqrt())]);
        assert_eq!(east.side_of(&place(115.0, 157.0, [1.0, 0.0])), [true, true]);
    }

    #[test]
    fn only_a_player_who_heard_about_the_meal_can_end_it() {
        let still = Motion::default();
        let runs = Motion {
            forward: Some(Forward::Run),
            ..still
        };
        // What the client says, whether it heard about the meal, and whether that goes on
        for (motion, has_heard, goes_on) in [
            (still, false, true),
            (runs, false, true),
            (still, true, true),
            (runs, true, false),
        ] {
            let mut body = loaded_body();
            let told = body.pose(Pose::EATING);
            let mut report = report(1, Kind::Motion(motion), Position::HOLTBURG.origin);
            if has_heard {
                report.server_control = told.sequences.server_control;
            }
            body.follow(1.0, &report);
            let eats = body.state().motion.forward == Some(Forward::Pose(Pose::EATING));
            assert_eq!(eats, goes_on, "{motion:?} {has_heard}");
            assert_eq!(body.end_pose().is_some(), goes_on);
        }
    }

    #[test]
    fn everyone_who_jumps_stops_eating() {
        for has_heard in [false, true] {
            let mut body = loaded_body();
            let told = body.pose(Pose::EATING);
            let jump = Kind::Jump([0.0, 0.0, 5.0]);
            let mut report = report(1, jump, Position::HOLTBURG.origin);
            if has_heard {
                report.server_control = told.sequences.server_control;
            }
            body.follow(1.0, &report);
            // Its client goes on eating if it jumped before it heard about the meal.
            assert_eq!(body.end_pose().is_some(), !has_heard);
            assert!(body.state().motion.is_standing());
        }
    }

    #[test]
    fn others_see_the_meal_end_even_if_the_jump_is_refused() {
        let mut body = loaded_body();
        while body.jumps.spend(1.0, 1.0) {}
        let told = body.pose(Pose::EATING);
        let before = body.state().sequences.movement;
        let jump = Kind::Jump([0.0, 0.0, 5.0]);
        let mut report = report(1, jump, Position::HOLTBURG.origin);
        report.server_control = told.sequences.server_control;
        body.follow(1.0, &report);
        assert!(body.state().jump.is_none());
        assert!(body.state().motion.is_standing());
        assert_ne!(body.state().sequences.movement, before);
    }

    #[test]
    fn others_hear_where_someone_poses_only_during_a_jump() {
        for jumps in [false, true] {
            let mut body = loaded_body();
            if jumps {
                body.jump(1.0, [0.0, 0.0, 5.0]);
            }
            let before = body.state().sequences.position;
            body.pose(Pose::READING);
            assert_eq!(body.state().sequences.position != before, jumps);
        }
    }

    #[test]
    fn someone_who_gets_ready_to_fight_reads_on() {
        let mut body = loaded_body();
        body.pose(Pose::READING);
        body.fight(Stance::default());
        assert!(body.end_pose().is_some());
    }

    #[test]
    fn someone_who_is_teleported_stops_eating_too() {
        let mut body = loaded_body();
        body.pose(Pose::EATING);
        body.teleport(1.0, Position::HOLTBURG);
        let told = body.end_pose().expect("its client still shows it eating");
        assert!(told.motion.is_standing());
        assert_eq!(body.end_pose(), None);
    }

    #[test]
    fn someone_can_turn_to_something() {
        let mut here = Position::HOLTBURG;
        here.heading = [0.6, 0.8];
        for (east, north, expected) in [
            (0.0, 1.0, [1.0, 0.0]),
            (-1.0, 0.0, [0.5f32.sqrt(), 0.5f32.sqrt()]),
            (0.0, -1.0, [0.0, -1.0]),
            (1.0, 0.0, [0.5f32.sqrt(), -0.5f32.sqrt()]),
            (0.0, 0.0, here.heading),
        ] {
            let mut there = here;
            there.origin[0] += east;
            there.origin[1] += north;
            let turned = here.facing(&there);
            assert_eq!(turned.origin, here.origin);
            let same = [0, 1].map(|i| (turned.heading[i] - expected[i]).abs() < 1e-6);
            // Both signs are the same way.
            let other = [0, 1].map(|i| (turned.heading[i] + expected[i]).abs() < 1e-6);
            assert!(same == [true; 2] || other == [true; 2], "{east} {north}");
        }
    }

    // These are messages of retail clients, from captures of January 2017.

    #[test]
    fn positions_are_the_same_after_they_were_stored() {
        let odd = Position {
            origin: [80.0 + 1.0 / 3.0, 19.999_99, -1e-7],
            ..Position::HOLTBURG
        };
        for position in [Position::HOLTBURG, odd] {
            assert_eq!(Position::from_text(&position.to_text()), Some(position));
        }
        for text in ["", "1", "1 2 3 4 5 6", "x 1 1 1 1 0", "3991797797 1 1 1 1"] {
            assert_eq!(Position::from_text(text), None, "{text}");
        }
        let far = format!("{} 1 1 NaN 1 0", Position::HOLTBURG.cell);
        assert_eq!(Position::from_text(&far), None);
    }

    #[test]
    fn fellows_get_less_from_far_away() {
        let here = Position::HOLTBURG;
        let share = |x: f32, y: f32, z: f32| {
            let mut there = here;
            there.origin = [here.origin[0] + x, here.origin[1] + y, here.origin[2] + z];
            (here.share_at(&there) * 100.0).round()
        };
        // How high they are doesn't count.
        assert_eq!(share(0.0, 600.0, 500.0), 100.0);
        assert_eq!(share(540.0, 720.0, 0.0), 50.0);
        assert_eq!(share(1200.0, 0.0, 0.0), 0.0);
        assert_eq!(share(0.0, 5000.0, 0.0), 0.0);
        let at = |cell| Position { cell, ..here };
        let (room, next, other) = (at(0xA9B4_0100), at(0xA9B4_0101), at(0xA9B5_0100));
        assert_eq!(room.share_at(&next), 1.0);
        for (from, to) in [(&here, &room), (&room, &here), (&room, &other)] {
            assert_eq!(from.share_at(to), 0.0);
        }
    }

    /// Where players died in the captures from Solclaim, Verdantine and Morningthaw, and
    /// where they read that their corpse was.
    #[test]
    fn coordinates_are_those_that_retail_told() {
        for (cell, x, y, text) in [
            (0xA9B4_0022, 98.126, 24.735, "42.2N, 33.7E"),
            (0xA9B4_0029, 122.81, 19.65, "42.1N, 33.8E"),
            (0xA9B4_0024, 116.53, 77.44, "42.4N, 33.7E"),
            (0xA9B4_0019, 86.13, 7.73, "42.1N, 33.6E"),
            (0x2F2F_0022, 119.97, 33.36, "64.2S, 63.9W"),
        ] {
            let place = Position {
                cell,
                origin: [x, y, 0.0],
                ..Position::HOLTBURG
            };
            assert_eq!(place.coordinates().as_deref(), Some(text));
        }
        let indoors = Position {
            cell: 0xA9B4_0100,
            ..Position::HOLTBURG
        };
        assert_eq!(indoors.coordinates(), None);
    }

    #[test]
    fn retail_move_to_state() {
        // Running forward and turning right, with a wand in hand
        let data = bytes(concat!(
            "070100000200000049000080050000450D000065",
            "2101E001D12250412720D8C1F628C040",
            "000000000000000000000000000080BF",
            "C40001000100000001000000"
        ));
        let report = Report::parse_motion(7, &data).unwrap();
        assert_eq!(
            report.kind,
            Kind::Motion(Motion {
                forward: Some(Forward::Run),
                turn: Some(1.5),
                runs: true,
                ..Motion::default()
            })
        );
        let position = report.position.unwrap();
        assert_eq!(position.cell, 0x01E0_0121);
        assert_eq!(position.heading, [0.0, -1.0]);
        assert_eq!(
            (report.instance, report.teleport, report.force_position),
            (0xC4, 1, 0)
        );
        assert!(!report.airborne);
    }

    #[test]
    fn retail_move_to_state_in_the_air() {
        let data = bytes(concat!(
            "01000000020000007C0116011D96AE42FD761DC344AA8FC2",
            "899B34BE00000000000000009AFC7B3FEB02E2050F00040000000000"
        ));
        let report = Report::parse_motion(7, &data).unwrap();
        assert_eq!(report.kind, Kind::Motion(Motion::default()));
        assert!(report.airborne);
        assert_eq!((report.teleport, report.force_position), (0xF, 4));
    }

    #[test]
    fn retail_autonomous_position() {
        let data = bytes(concat!(
            "0201EAB50CD1034386DF7C4252380B42",
            "94FD7FBF000000000000008030E00CBC",
            "EB0248061100050001000000"
        ));
        let report = Report::parse_position(7, &data).unwrap();
        assert_eq!(report.position.unwrap().cell, 0xB5EA_0102);
        assert_eq!((report.teleport, report.force_position), (0x11, 5));
    }

    #[test]
    fn retail_jump() {
        let data = bytes(concat!(
            "AA1A303F806B31B2FFFF2F4108C50341",
            "2301E00142C8C6417F7772C1F628C040",
            "EF5EFC3E000000000000000084BD5E3F",
            "C400050002000100"
        ));
        let report = Report::parse_jump(7, &data).unwrap();
        let Kind::Jump([x, y, z]) = report.kind else {
            panic!("{report:?}");
        };
        assert!(x.abs() < 0.001 && (y - 11.0).abs() < 0.001 && (z - 8.235).abs() < 0.001);
        assert_eq!(report.position.unwrap().cell, 0x01E0_0123);
        assert_eq!((report.teleport, report.force_position), (2, 1));
    }

    #[test]
    fn run_rates_are_those_of_the_retail_client() {
        for (skill, expected) in [
            (0, 1.0),
            (15, 1.19186),
            (799, 3.19945),
            (800, 4.5),
            (801, 3.20055),
            (930, 3.26327),
            (u32::MAX, 3.75),
        ] {
            assert!((run_rate(skill) - expected).abs() < 1e-5, "{skill}");
        }
        assert_eq!(CharacterStats::new().run_rate(), run_rate(15));
    }

    #[test]
    fn a_jump_goes_where_the_character_faces() {
        // From a capture: what a client sent, and what the server told others
        let position = Position::new(0x1100_001D, [1.0; 3], [-0.771654, 0.0, 0.0, -0.636_042_5]);
        let [x, y] = position.unwrap().turn([0.0, 11.0]);
        assert!((x + 10.797705).abs() < 0.001 && (y - 2.0999).abs() < 0.001);
    }

    #[test]
    fn turns_go_the_shorter_way() {
        for degrees in [0.0, 90.0, 180.0, 270.0] {
            let here = Position::HOLTBURG.heading_to(degrees);
            assert!((here.degrees() - f64::from(degrees)).abs() < 1e-3);
        }
        let here = Position::HOLTBURG.heading_to(350.0);
        for (to, turn) in [(10.0, 20.0f64), (300.0, 50.0), (350.0, 0.0)] {
            assert!((here.angle_to_heading(to) - turn.to_radians()).abs() < 1e-3);
        }
    }

    #[test]
    fn distances_cross_landblocks() {
        let facing = [1.0, 0.0, 0.0, 0.0];
        let west = Position::new(0x1111_0039, [190.0, 1.0, 0.0], facing).unwrap();
        let east = Position::new(0x1211_0001, [2.0, 1.0, 3.0], facing).unwrap();
        assert_eq!(west.distance(&east), 5.0);
        assert!(west.can_hear(&east) && east.can_hear(&west));
    }

    #[test]
    fn dungeons_are_apart() {
        let facing = [1.0, 0.0, 0.0, 0.0];
        let dungeon = Position::new(0x1111_0100, [10.0, -374.0, 0.0], facing).unwrap();
        // The same coordinates, two landblocks south
        let field = Position::new(0x110F_0001, [10.0, 10.0, 0.0], facing).unwrap();
        let next = Position::new(0x1110_0100, [10.0, -182.0, 0.0], facing).unwrap();
        assert_eq!(dungeon.distance(&next), 0.0);
        assert!(!dungeon.can_hear(&next) && !dungeon.can_see(&next, false));
        assert!(!dungeon.is_connected_to(&next, 1));
        assert_eq!(dungeon.distance(&field), 0.0);
        assert!(!dungeon.can_hear(&field) && !field.can_hear(&dungeon));
        assert!(!dungeon.can_see(&field, true) && !field.can_see(&dungeon, true));

        let house = Position::new(0x110F_0100, [20.0, 10.0, 0.0], facing).unwrap();
        assert!(house.can_hear(&field) && field.can_hear(&house));
        assert!(house.is_connected_to(&field, 1));

        assert!(!dungeon.gets_news_from(&field) && !field.gets_news_from(&dungeon));
        assert!(!dungeon.gets_news_from(&next));
        assert!(house.gets_news_from(&field) && field.gets_news_from(&house));
        // As many landblocks apart as they can be
        let south = Position::new(0x110F_0008, [10.0, 190.0, 0.0], facing).unwrap();
        let north = Position::new(0x1113_0001, [10.0, 10.0, 0.0], facing).unwrap();
        assert_eq!(south.distance(&north), 588.0);
        assert!(south.gets_news_from(&north));
    }

    #[test]
    fn dungeons_can_cross_the_edge_of_their_landblock() {
        // Someone walked from one to the other in a retail capture.
        let facing = [1.0, 0.0, 0.0, 0.0];
        let inside = Position::new(0x200F_0A6B, [69.1, 2.7, 0.0], facing).unwrap();
        let outside = Position::new(0x200F_0A6B, [71.0, -2.3, 0.0], facing).unwrap();
        assert!(inside.is_connected_to(&outside, 1));
        assert!(inside.can_hear(&outside) && outside.can_see(&inside, false));
    }

    #[test]
    fn sequence_numbers_can_wrap() {
        let mut body = loaded_body();
        for sequence in [u32::MAX - 1, u32::MAX, 0, 1] {
            assert!(body.is_next(&report(sequence, Kind::Position, [1.0; 3])));
        }
        for sequence in [1, 0, u32::MAX] {
            assert!(!body.is_next(&report(sequence, Kind::Position, [1.0; 3])));
        }
        let motion = Kind::Motion(Motion::default());
        assert!(body.is_next(&report(0, motion, [1.0; 3])));
    }

    #[test]
    fn a_client_is_told_its_position_without_being_moved() {
        let mut body = loaded_body();
        body.follow(
            10.0,
            &report(1, Kind::Jump([0.0, 5.0, 5.0]), Position::HOLTBURG.origin),
        );
        let others = body.state.sequences;
        let mut last = body.own_position;
        for i in 2..5u8 {
            let answer = body.follow(9.0 + f64::from(i), &airborne(i.into(), 85.0));
            let Some(Correction::Unneeded(told)) = answer else {
                panic!("{answer:?}");
            };
            assert_eq!(told.position, *body.position());
            assert_eq!(told.sequences.position, last.wrapping_add(1));
            assert_eq!(
                (told.sequences.teleport, told.sequences.force_position),
                (0, 0)
            );
            last = told.sequences.position;
        }
        assert_eq!(body.state.sequences, others, "not news for others");
    }

    fn airborne(sequence: u32, x: f32) -> Report {
        Report {
            airborne: true,
            ..report(sequence, Kind::Position, [x, 7.1, 99.0])
        }
    }

    #[test]
    fn a_position_in_a_jump_is_only_told_after_a_while() {
        let mut body = loaded_body();
        body.follow(10.0, &report(1, Kind::Position, [85.0, 7.1, 94.0]));
        let jump = Kind::Jump([0.0, 5.0, 5.0]);
        // Long after the last position
        body.follow(50.0, &report(2, jump, [85.0, 7.1, 94.0]));
        let told = body.state.sequences.position;
        body.follow(50.1, &airborne(3, 86.0));
        assert_eq!(body.state.sequences.position, told);
        assert_eq!(body.position().origin[0], 86.0, "but the server knows");
        body.follow(55.0, &airborne(4, 87.0));
        assert_eq!(body.state.sequences.position, told.wrapping_add(1));
        body.follow(55.1, &airborne(5, 88.0));
        assert_eq!(body.state.sequences.position, told.wrapping_add(2));
        // Landing in the same place
        body.follow(55.2, &report(6, Kind::Position, [88.0, 7.1, 99.0]));
        assert_eq!(body.state.sequences.position, told.wrapping_add(3));
    }

    #[test]
    fn a_runner_who_never_jumps_has_no_old_position_to_tell() {
        let mut body = loaded_body();
        for i in 1..=70_000u32 {
            let x = if i % 2 == 0 { 85.0 } else { 86.0 };
            let now = f64::from(i);
            body.follow(now, &report(i, Kind::Position, [x, 7.1, 94.0]));
            let age = body
                .state
                .sequences
                .position
                .wrapping_sub(body.needs_position);
            assert!(age <= 0x4000, "{age} after {i}");
        }
    }

    #[test]
    fn a_fall_without_a_jump_is_told_at_once() {
        let mut body = loaded_body();
        body.follow(10.0, &report(1, Kind::Position, [85.0, 7.1, 99.0]));
        let told = body.state.sequences.position;
        body.follow(10.2, &airborne(2, 86.0));
        assert_eq!(body.state.sequences.position, told.wrapping_add(1));
        body.follow(10.4, &airborne(3, 87.0));
        assert_eq!(body.state.sequences.position, told.wrapping_add(2));
    }

    #[test]
    fn a_jump_ends_the_charging() {
        let mut body = loaded_body();
        let charging = Motion {
            charging_jump: true,
            ..Motion::default()
        };
        body.follow(10.0, &report(1, Kind::Motion(charging), [84.0, 7.1, 94.0]));
        assert!(body.state.motion.charging_jump);
        let jump = Kind::Jump([0.0, 5.0, 5.0]);
        body.follow(11.0, &report(2, jump, [84.0, 7.1, 94.0]));
        body.follow(12.0, &report(3, Kind::Position, [85.0, 7.1, 94.0]));
        assert!(!body.state.motion.charging_jump);
    }

    #[test]
    fn a_refused_jump_ends_the_charging_for_others_too() {
        let mut body = loaded_body();
        assert!(body.jumps.spend(10.0, JUMP_BURST));
        let charging = Motion {
            charging_jump: true,
            ..Motion::default()
        };
        let here = Position::HOLTBURG.origin;
        body.follow(10.0, &report(1, Kind::Motion(charging), here));
        let told = body.state.sequences;
        body.has_news = false;
        body.follow(10.0, &report(2, Kind::Jump([0.0, 5.0, 5.0]), here));
        assert_eq!(body.state.jump, None, "it's refused");
        assert!(!body.state.motion.charging_jump && body.has_news);
        assert_ne!(body.state.sequences.movement, told.movement);
    }

    #[test]
    fn a_jump_after_standing_still_is_not_interrupted() {
        let mut body = loaded_body();
        let jump = Kind::Jump([0.0, 5.0, 5.0]);
        body.follow(10.0, &report(0, Kind::Position, [84.0, 7.1, 94.0]));
        body.follow(100.0, &report(1, jump, [84.0, 7.1, 94.0]));
        let told = body.state.sequences.position;
        body.follow(101.0, &airborne(2, 85.0));
        assert_eq!(body.state.sequences.position, told);
        assert!(body.state.jump.is_some());
        body.follow(101.5, &report(3, Kind::Position, [86.0, 7.1, 94.0]));
        assert_eq!(body.state.sequences.position, told.wrapping_add(1));
        assert_eq!(body.state.jump, None, "it's over");
    }

    #[test]
    fn a_report_from_before_a_jump_does_not_end_it() {
        let mut body = loaded_body();
        let here = Position::HOLTBURG.origin;
        body.follow(10.0, &report(5, Kind::Jump([0.0, 5.0, 5.0]), here));
        let jumping = body.state;
        body.follow(10.1, &report(3, Kind::Position, here));
        let running = Motion {
            forward: Some(Forward::Run),
            ..Motion::default()
        };
        body.follow(10.1, &report(4, Kind::Motion(running), here));
        assert_eq!(body.state, jumping);
    }

    #[test]
    fn a_clock_that_goes_back_does_not_delay_news() {
        let mut body = loaded_body();
        let here = Position::HOLTBURG.origin;
        body.follow(100.0, &report(1, Kind::Jump([0.0, 5.0, 5.0]), here));
        let told = body.state.sequences.position;
        body.follow(50.0, &airborne(2, 85.0));
        assert_eq!(body.state.sequences.position, told.wrapping_add(1));

        let running = Motion {
            forward: Some(Forward::Run),
            ..Motion::default()
        };
        body.follow(100.0, &report(3, Kind::Motion(running), here));
        body.follow(100.0, &report(4, Kind::Jump([0.0, 5.0, 5.0]), here));
        body.announce();
        assert!(!body.has_news(100.1), "it's too early to run on");
        assert!(body.has_news(50.0));

        body.teleport(100.0, Position::HOLTBURG);
        let correction = body.follow(50.0, &report(5, Kind::Position, here));
        assert!(matches!(correction, Some(Correction::Teleport { .. })));
    }

    #[test]
    fn jumping_again_and_again_does_not_hide_anyone() {
        let mut body = loaded_body();
        let mut told = Vec::new();
        for i in 0..12u8 {
            let x = 86.0 + f32::from(i);
            let jump = Kind::Jump([0.0, 5.0, 5.0]);
            body.follow(f64::from(i), &report(i.into(), jump, [x, 7.1, 94.0]));
            if body.state.jump.unwrap().needs_position == body.state.sequences.position {
                told.push(i);
            }
        }
        assert_eq!(told, [5, 10]);
        // Nor does it make the last jump's silence any longer.
        let sequence = body.state.sequences.position;
        body.follow(14.4, &airborne(12, 98.0));
        assert_eq!(body.state.sequences.position, sequence);
        body.follow(14.6, &airborne(13, 99.0));
        assert_eq!(body.state.sequences.position, sequence.wrapping_add(1));
    }

    #[test]
    fn a_clock_that_goes_back_does_not_stop_anyone() {
        let mut budget = Budget::new(1.0, 2.0);
        assert!(budget.spend(100.0, 2.0));
        assert!(!budget.spend(50.0, 1.0));
        assert!(budget.spend(51.0, 1.0));
    }

    #[test]
    fn a_character_is_hidden_until_its_client_has_loaded() {
        let mut body = Body::enter(100.0, Position::HOLTBURG, Position::HOLTBURG);
        assert!(body.state().hidden);
        let told = |hidden, number| Visibility {
            hidden,
            frozen: false,
            number,
        };
        assert_eq!(body.finish_loading(), Some(told(false, 1)));
        assert!(!body.state().hidden);
        assert_eq!(body.finish_loading(), None);

        let correction = body.teleport(200.0, Position::HOLTBURG);
        let Correction::Teleport { state, visibility } = correction else {
            panic!("{correction:?}");
        };
        assert!(state.hidden);
        assert_eq!(visibility, told(true, 2));
    }

    #[test]
    fn hiding_ends_after_a_while() {
        let mut body = Body::enter(100.0, Position::HOLTBURG, Position::HOLTBURG);
        body.show_if_overdue(129.9);
        assert!(body.state().hidden);
        body.show_if_overdue(130.0);
        assert!(!body.state().hidden);
        assert!(body.take_visibility().is_some(), "the client has to know");
        assert_eq!(body.take_visibility(), None);
        // Its client never said that it loaded, so this can't be used to stay
        // hidden.
        body.teleport(200.0, Position::HOLTBURG);
        assert!(!body.state().hidden);
        body.finish_loading();
        body.teleport(300.0, Position::HOLTBURG);
        assert!(body.state().hidden);
        // Neither can teleporting again.
        body.teleport(320.0, Position::HOLTBURG);
        body.show_if_overdue(330.0);
        assert!(!body.state().hidden);

        // If the clock is set back, it doesn't take longer.
        let mut body = Body::enter(100.0, Position::HOLTBURG, Position::HOLTBURG);
        body.show_if_overdue(99.0);
        assert!(!body.state().hidden);
    }

    #[test]
    fn a_client_that_missed_a_teleport_is_told_what_state_it_is_in() {
        for loaded in [false, true] {
            let mut body = loaded_body();
            body.teleport(100.0, Position::HOLTBURG);
            if loaded {
                body.finish_loading();
            }
            let before = body.own_visibility;
            let late = report(1, Kind::Position, Position::HOLTBURG.origin);
            let correction = body.follow(110.0, &late);
            let Some(Correction::Teleport { visibility, .. }) = correction else {
                panic!("{correction:?}");
            };
            assert_eq!(visibility, before.next(!loaded, false));
        }
    }
}
