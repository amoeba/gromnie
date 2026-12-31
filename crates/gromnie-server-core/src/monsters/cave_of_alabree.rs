//! The monsters in the Cave of Alabree, the dungeon of the quest Brogord's Axe.
//!
//! Captures from five servers show them. All 18 homes match those in ACE World 0.9.296, with
//! the same numbers, apart from the height, which is that of the captures here. Their looks,
//! levels, health and attributes are from the captures, and are the same in ACE World. So is
//! the experience that they gave. How well they fight and how much damage they do is from ACE
//! World, with ACE's formulas. From how far away they notice someone is from there too.
//!
//! The ways to attack and how long those take are from the client's combat and motion
//! tables, and each came about as often in the captures. All 324 hits in those were
//! piercing, and landed at medium height, even from attacks at other heights. The size of
//! their setup and the speeds of their animations are from client_portal.dat. They stop at the
//! shortest distance that retail told clients.
//!
//! Most came back from one and a half to two and a half minutes after they had died. ACE
//! World has them come back after 90 seconds, and its generators look once a minute. If one dies
//! while all others are there, that's two minutes, see `monsters::temporary`. TODO: Here, it's always
//! that, also if others died before.
//!
//! Of the 185 corpses that players opened in the captures, 4 had one kind of Little Green Seeds
//! and 4 the other, and ACE World has each in 1 of 100. The rest was random treasure. TODO: Nearly
//! all had two items or more, but plain and magic ones aren't here yet.
//!
//! In retail, they ran after players from room to room, up to 71 m from home. TODO: Here,
//! each only leaves its home for players on the same piece of open floor, as the server
//! doesn't know about walls. Those pieces are from client_cell_1.dat, without the two big rocks
//! in the halls. Some have a pillar about a meter wide in the middle, or barrels next to the
//! walls. The server has monsters go straight through those, but clients work out by
//! themselves how something moves past an obstacle.

use asheron_rs::enums::{AttackHeight, Command, DamageType, EmoteType};
use std::f32::consts::FRAC_1_SQRT_2;

use super::{AttackRecord, DropRecord, IdleRecord, MonsterRecord, TileRecord, bodies, numbered};
use crate::items::definitions::{LITTLE_GREEN_SEEDS, MORE_GREEN_SEEDS};
use crate::treasure;

/// Where one lives: the room, `x`, `y`, `qw`, `qz` and the number of its floor in `floors`.
type Home = (u32, [f32; 2], [f32; 2], u32);

/// The number of the floor where several live.
const LOW_HALL: u32 = 1;

const HOMES: [Home; 18] = [
    (0x105, [5.00341, -128.463], [0.658445, -0.752629], LOW_HALL),
    (0x103, [6.73905, -124.984], [0.807861, -0.589373], LOW_HALL),
    (0x105, [6.73625, -133.61], [0.640697, -0.767794], LOW_HALL),
    (0x105, [7.38642, -129.013], [0.74939, -0.662129], LOW_HALL),
    (0x125, [8.92736, -94.8985], [0.948635, -0.316372], 15),
    (0x125, [8.02951, -92.3908], [0.19894, -0.980012], 2),
    (0x133, [29.1937, -127.549], [0.848914, -0.528531], 3),
    (0x15C, [59.1802, -141.048], [0.964586, -0.263767], 4),
    (
        0x15F,
        [64.9012, -140.76],
        [-FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
        5,
    ),
    (0x164, [69.5588, -112.62], [-0.704712, -0.709494], 6),
    (0x17E, [90.0, -100.0], [-FRAC_1_SQRT_2, -FRAC_1_SQRT_2], 7),
    // Behind the Armory Door
    (0x18C, [90.0, -160.0], [1.0, 0.0], 8),
    (
        0x19C,
        [9.7552, -51.0575],
        [FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
        9,
    ),
    (0x1BE, [43.1266, -11.8196], [0.824188, -0.566316], 10),
    (0x1DB, [61.9327, -41.0143], [-0.401748, -0.91575], 11),
    (0x1E5, [60.623, -62.6925], [0.996251, -0.086505], 12),
    (0x1E9, [60.1549, -67.6437], [0.999932, -0.011672], 13),
    (
        0x1F3,
        [71.5837, -57.7406],
        [-FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
        14,
    ),
];

/// Which of `HOMES` is that of the only Hunter Shreth.
const HUNTER: u32 = 3;

/// The number of the first one. The others follow it.
const FIRST: u32 = 0x7EDE_E106;

const CAVE: u32 = 0x0162_0000;

/// The tiles of a floor, by room: west, south, east and north.
fn floor(number: u32) -> Vec<TileRecord> {
    let tiles: &[(u32, [f32; 4])] = match number {
        LOW_HALL => &[
            (0x100, [4.15, -125.0, 5.0, -120.0]),
            (0x101, [4.15, -135.0, 5.0, -125.0]),
            (0x102, [4.15, -140.0, 5.0, -135.0]),
            (0x103, [5.0, -125.0, 10.0, -120.0]),
            (0x105, [5.0, -135.0, 10.0, -125.0]),
            (0x106, [5.0, -140.0, 10.0, -135.0]),
        ],
        // The hall on the middle floor. A rock lies to the south of the first part, and the
        // second one is what's to the east of that.
        2 => &[
            (0x11E, [0.0, -94.93, 5.0, -90.0]),
            (0x125, [5.0, -94.93, 15.0, -90.0]),
            (0x12B, [15.0, -94.93, 20.0, -90.0]),
        ],
        15 => &[
            (0x125, [8.9, -95.0, 15.0, -90.0]),
            (0x126, [8.9, -100.0, 15.0, -95.0]),
            (0x12B, [15.0, -95.0, 20.0, -90.0]),
            (0x12C, [15.0, -100.0, 20.0, -95.0]),
        ],
        3 => &[
            (0x133, [27.7, -134.34, 32.3, -125.66]),
            (0x135, [27.7, -125.66, 32.3, -125.0]),
            (0x137, [27.7, -135.0, 32.3, -134.34]),
            (0x13C, [27.7, -138.33, 32.3, -135.0]),
        ],
        4 => &[
            (0x157, [57.7, -134.34, 62.3, -125.66]),
            (0x15A, [57.7, -135.0, 62.3, -134.34]),
            (0x15C, [57.7, -144.34, 62.3, -135.66]),
            (0x15D, [57.7, -135.66, 62.3, -135.0]),
        ],
        5 => &[
            (0x15C, [57.7, -142.3, 64.34, -137.7]),
            (0x15F, [64.34, -142.3, 65.0, -137.7]),
        ],
        6 => &[
            (0x162, [67.7, -105.0, 72.3, -103.02]),
            (0x164, [67.7, -114.34, 72.3, -105.66]),
            (0x165, [67.7, -105.66, 72.3, -105.0]),
            (0x167, [67.7, -115.0, 72.3, -114.34]),
        ],
        7 => &[(0x17E, [85.5, -104.5, 94.5, -95.5])],
        8 => &[(0x18C, [85.5, -164.5, 94.5, -155.5])],
        9 => &[(0x19C, [5.5, -54.5, 14.5, -45.5])],
        10 => &[
            (0x1BE, [43.1, -12.3, 45.0, -9.6]),
            (0x1C6, [46.98, -12.3, 50.75, -9.6]),
            (0x1C7, [45.0, -12.3, 46.98, -9.6]),
        ],
        11 => &[
            (0x1D7, [57.7, -34.34, 62.3, -25.66]),
            (0x1D9, [57.7, -35.0, 62.3, -34.34]),
            (0x1DB, [57.7, -44.34, 62.3, -35.66]),
            (0x1DC, [57.7, -45.0, 62.3, -44.34]),
            (0x1DE, [57.7, -35.66, 62.3, -35.0]),
            (0x1E4, [57.7, -48.33, 62.3, -45.0]),
        ],
        12 => &[(0x1E5, [55.5, -64.5, 64.5, -55.5])],
        13 => &[(0x1E9, [55.5, -74.5, 64.5, -65.5])],
        14 => &[
            (0x1F0, [69.25, -53.02, 72.3, -49.25]),
            (0x1F1, [69.25, -55.0, 72.3, -53.02]),
            (0x1F3, [69.25, -60.75, 72.3, -56.98]),
            (0x1F5, [69.25, -56.98, 72.3, -55.0]),
        ],
        _ => &[],
    };
    let tile = |(room, [west, south, east, north]): &(u32, [f32; 4])| TileRecord {
        cell: CAVE | room,
        west: *west,
        south: *south,
        east: *east,
        north: *north,
    };
    tiles.iter().map(tile).collect()
}

/// How high they stand in the captures: the cave has three floors, 6 m apart.
fn height(room: u32) -> f32 {
    match room {
        0x100..=0x106 => -0.01,
        0x107..=0x18F => 5.985,
        _ => 11.985,
    }
}

/// The ways in which both kinds attack. The damage is that of the high and the medium one,
/// and of the low one.
fn attacks([damage, low_damage]: [f32; 2]) -> Vec<AttackRecord> {
    let attack = |command: Command, height: AttackHeight, lasts, damage| AttackRecord {
        command: command as u32,
        height: height as u32,
        target_height: AttackHeight::Medium as u32,
        lands: 0.2,
        lasts,
        damage,
        variance: 0.75,
        kind: DamageType::PIERCING.bits(),
    };
    vec![
        attack(Command::AttackHigh1, AttackHeight::High, 1.4333, damage),
        attack(Command::AttackMed1, AttackHeight::Medium, 1.2, damage),
        attack(Command::AttackLow1, AttackHeight::Low, 1.6667, low_damage),
    ]
}

pub(super) fn monsters() -> Vec<MonsterRecord> {
    // The gestures and their chances are from ACE World. The captures have them just as often,
    // compared to each other.
    let gesture = |command: Command, chance| IdleRecord {
        kind: EmoteType::MotionEmoteType as u32,
        chance,
        command: command as u32,
        ..IdleRecord::default()
    };
    let blood = MonsterRecord {
        id: FIRST,
        class: 4110,
        name: "Blood Shreth".into(),
        kind: 32, // Shreth
        level: 8,
        health: 38,
        stamina: 205,
        mana: 40,
        melee_defense: 85,
        missile_defense: 98,
        magic_defense: 33,
        bludgeon_armor: 0.8,
        bludgeon_resistance: 1.0,
        slash_armor: 0.05,
        slash_resistance: 0.58,
        pierce_armor: 0.36,
        pierce_resistance: 0.75,
        fire_armor: 0.22,
        fire_resistance: 0.5,
        cold_armor: 0.6,
        cold_resistance: 1.0,
        acid_armor: 0.8,
        acid_resistance: 1.0,
        electric_armor: 0.28,
        electric_resistance: 0.6,
        parts: bodies::upright([40, 45, 40, 45, 45, 45, 35, 35, 35]),
        melee_attack: 65,
        war_magic: 0,
        strength: 65,
        coordination: 70,
        quickness: 80,
        run: 80,
        walk_speed: 3.7349,
        run_speed: 5.6023,
        turn_speed: 3.5,
        radius: 0.8485,
        awareness: 8.0,
        stops_at: 1.0,
        peaceful: 0,
        experience: 1000,
        falls_for: 1.333,
        attacks: attacks([5.0, 10.0]),
        spells: Vec::new(),
        drops: vec![
            DropRecord::trophy(LITTLE_GREEN_SEEDS, 0.01),
            DropRecord::trophy(MORE_GREEN_SEEDS, 0.01),
        ],
        treasure: 459,
        mundane: treasure::mundane(459),
        plain: treasure::plain(459),
        magic: treasure::magic(459),
        idles_every: 5.0,
        idles: numbered(vec![
            gesture(Command::ChestBeat, 0.025),
            gesture(Command::Twitch1, 0.05),
            gesture(Command::Twitch2, 0.025),
        ]),
        holds: Vec::new(),
        quests: Vec::new(),
        icon: 0x1918,
        setup: 0x0200_05A7,
        motions: 0x0900_0080,
        sounds: 0x2000_004A,
        effects: 0x3400_0065,
        height: 2.0,
        scale: 1.0,
        base_palette: 0x0400_0DFC,
        palette: 0x0400_0E11,
        translucency: 0.0,
        textures: Vec::new(),
        models: Vec::new(),
        cell: CAVE,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qw: 1.0,
        qz: 0.0,
        respawn: 120,
        home_radius: 0.0,
        floor: 0,
        tiles: Vec::new(),
    };
    let hunter = MonsterRecord {
        class: 4111,
        name: "Hunter Shreth".into(),
        level: 15,
        health: 50,
        stamina: 260,
        mana: 60,
        melee_defense: 101,
        missile_defense: 125,
        magic_defense: 63,
        bludgeon_armor: 0.8,
        slash_armor: 0.3,
        pierce_armor: 0.51,
        acid_armor: 0.06,
        acid_resistance: 0.42,
        electric_armor: 0.27,
        electric_resistance: 0.5,
        fire_armor: 0.52,
        cold_armor: 0.6,
        parts: bodies::upright([65, 75, 70, 60, 60, 60, 45, 45, 45]),
        melee_attack: 92,
        strength: 80,
        coordination: 90,
        quickness: 95,
        run: 95,
        awareness: 10.0,
        stops_at: 1.1,
        experience: 2000,
        attacks: attacks([10.0, 15.0]),
        palette: 0x0400_0E12,
        ..blood.clone()
    };
    let placed = (0..).zip(HOMES).map(|(number, home)| {
        let (room, [x, y], [qw, qz], piece) = home;
        let kind = if number == HUNTER { &hunter } else { &blood };
        MonsterRecord {
            id: FIRST + number,
            cell: CAVE | room,
            x,
            y,
            z: height(room),
            qw,
            qz,
            floor: piece,
            tiles: floor(piece),
            ..kind.clone()
        }
    });
    placed.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retail told clients rates of 1.786 and 1.886.
    #[test]
    fn shreths_run_as_fast_as_in_the_captures() {
        let rate = |class| {
            let mut monsters = monsters().into_iter().filter(|it| it.class == class);
            monsters.next().unwrap().monster().unwrap().legs.run_rate
        };
        assert!((rate(4110) - 1.786).abs() < 1e-3, "{}", rate(4110));
        assert!((rate(4111) - 1.886).abs() < 1e-3, "{}", rate(4111));
    }

    #[test]
    fn each_home_is_on_a_floor() {
        for record in monsters() {
            let id = record.id;
            let monster = record.monster();
            assert!(monster.is_some_and(|it| it.floor.is_some()), "{id:#X}");
        }
    }
}
