//! What stands in the world and stays there: signs, doors, lifestones, altars, chests, and
//! what a house is made of. See `houses` for what those cost, `chests` for what's in
//! them, and `hooks` for what hangs on them.
//!
//! They're in the world database, as two tables like those of NPCs:
//! `fixture_definitions` and `fixture_placements`. The server reads them once, so
//! changes need a restart.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::{HookType, PhysicsState};
use serde::Deserialize;

use crate::chests::{self, Chest, ChestRecord, RefillRecord};
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::hooks::{self, Hook};
use crate::houses::{self, Grounds, GroundsRecord, HouseRecord, Offer};
use crate::items::definitions::Definition;
use crate::killers::Altar;
use crate::movement::Position;
use crate::npcs::{
    ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, MAX_CLASS, MAX_NAME_LENGTH, PLACEMENTS,
    is_readable, table, table_name,
};
use crate::treasure::AllDetails;

const SIGN: u32 = 0;
const DOOR: u32 = 1;
const HOUSE: u32 = 2;
const CRYSTAL: u32 = 3;
const LIFESTONE: u32 = 4;
const CHEST: u32 = 5;
const STORAGE: u32 = 6;
const DARK_ALTAR: u32 = 7;
const BRIGHT_ALTAR: u32 = 8;
const WALL_HOOK: u32 = 9;
const FLOOR_HOOK: u32 = 10;
const CEILING_HOOK: u32 = 11;
const YARD_HOOK: u32 = 12;

/// A fixture as it's stored: a row of `fixture_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FixtureRecord {
    /// The object's ID, which clients name it by. It's one of those for NPCs, but
    /// nothing else can have the same. The client's data has the IDs of all
    /// houses: it only lets players in if the one that it expects is there.
    pub id: u32,
    /// Which definition it has.
    pub class: u32,
    /// 0 for a sign, 1 for a door, 2 for the object that stands for a house, 3 for the
    /// crystal that sells one, 4 for a lifestone, 5 for a chest with treasure,
    /// 6 for one that keeps what players put in, 7 for an altar that makes Player
    /// Killers, 8 for one that takes that away, and 9 to 12 for hooks: on a wall, on the
    /// floor, on the ceiling and in the yard.
    pub kind: u32,
    pub name: String,
    /// What the client shows when a player examines a sign or an altar.
    pub text: String,
    pub setup: u32,
    /// Without the 0x06000000 that such IDs start with.
    pub icon: u32,
    /// How big a chest is, compared to its setup. 1 for the others: those of a kind all have the
    /// same size.
    pub scale: f32,
    /// The file that says how it looks different from its setup, as for items. 0 if it doesn't.
    pub clothing_id: u32,
    /// How doors, crystals, lifestones, altars and chests move. 0 for the others, which don't.
    pub motions: u32,
    /// How a door or a chest sounds. 0 for the others: those of a kind all sound the same.
    pub sounds: u32,
    /// The physics state of a door that's closed: some have more flags than others. 0 for
    /// the others, where it depends on the kind.
    pub state: u32,
    /// How hard it is to pick the lock of a door, which is locked when nobody used it. 0 for
    /// doors without a lock, and for the others: `chest` has that of chests.
    pub resistance: u32,
    pub value: u32,
    pub burden: u32,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
    /// What a crystal sells.
    pub house: Option<HouseRecord>,
    /// The house that this object stands for.
    pub grounds: Option<GroundsRecord>,
    /// The lock of a chest, and what's in it. Not for those that players put things in.
    pub chest: Option<ChestRecord>,
    /// The random treasure of a chest without a lock.
    pub refill: Option<RefillRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Sign,
    Door,
    /// Without these, nobody can own it.
    House(Option<Grounds>),
    Crystal(Offer),
    /// Whoever uses it comes back to it.
    Lifestone,
    Altar(Altar),
    Chest(Chest),
    Hook(Hook),
}

/// How far a chest reaches from its center, in meters: the radius of its setup in
/// `client_portal.dat`. Those here have the same (0x0200007C and 0x02000A97), except for the
/// sarcophagus.
const CHEST_WIDTH: f64 = 0.45;
/// The biggest that a fixture can be, compared to its setup.
const MAX_SCALE: i32 = 10;
const SARCOPHAGUS: u32 = 0x0200_00CE;
const SARCOPHAGUS_WIDTH: f64 = 0.785;

impl Kind {
    /// How close players have to be to use it, in meters. It's what retail said.
    /// `None` for what can't be used.
    pub(crate) fn use_radius(&self) -> Option<f32> {
        match self {
            Self::Door | Self::Lifestone => Some(2.0),
            Self::Crystal(_) => Some(3.0),
            Self::Chest(_) => Some(1.0),
            Self::Altar(_) => Some(5.0),
            Self::Hook(_) => Some(10.0),
            Self::Sign | Self::House(_) => None,
        }
    }

    /// The same from its center. Only altars are so wide that players stop walking out of
    /// reach.
    pub(crate) fn use_radius_from_center(&self) -> Option<f32> {
        let own = match self {
            Self::Altar(altar) => altar.radius(),
            _ => 0.0,
        };
        Some(self.use_radius()? + own)
    }
}

/// A fixture that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fixture {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) kind: Kind,
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) setup: u32,
    pub(crate) icon: u32,
    /// `FixtureRecord::scale`
    pub(crate) scale: f32,
    pub(crate) clothing_id: Option<u32>,
    pub(crate) motions: u32,
    /// `FixtureRecord::sounds`
    pub(crate) sounds: u32,
    /// `FixtureRecord::state`
    pub(crate) state: PhysicsState,
    /// `FixtureRecord::resistance`
    pub(crate) resistance: u32,
    pub(crate) value: u32,
    pub(crate) burden: u32,
    pub(crate) position: Position,
}

/// How far north of a lifestone those arrive whom a spell takes there, in meters.
///
/// In the captures, 260 arrived this far north of the stone, whichever way it faced, and 224 right
/// at it. Nothing shows what that depended on, so here it's always the first.
const NORTH_OF_LIFESTONE: f32 = 2.22;

impl Fixture {
    /// Where a spell takes someone who's tied to this lifestone. In the captures, all of them
    /// faced the same way as the stone.
    pub(crate) fn arrival(&self) -> Position {
        let Position {
            cell,
            origin: [x, y, z],
            heading: [w, turn],
        } = self.position;
        let north = [x, y + NORTH_OF_LIFESTONE, z];
        // `None` beyond the edge of a landblock.
        Position::new(cell, north, [w, 0.0, 0.0, turn]).unwrap_or(self.position)
    }

    /// How hard it is to pick its lock. `None` if it has none.
    pub(crate) fn lock(&self) -> Option<u32> {
        match &self.kind {
            Kind::Door => Some(self.resistance).filter(|resistance| *resistance > 0),
            Kind::Chest(chest) => chest.treasure().map(|treasure| treasure.resistance),
            _ => None,
        }
    }

    /// How far a chest reaches from its center, in meters.
    pub(crate) fn chest_width(&self) -> f64 {
        let width = match self.setup {
            SARCOPHAGUS => SARCOPHAGUS_WIDTH,
            _ => CHEST_WIDTH,
        };
        width * f64::from(self.scale)
    }

    /// The number of the house that this shows the owner of.
    pub(crate) fn house(&self) -> Option<u32> {
        match &self.kind {
            Kind::House(grounds) => grounds.as_ref().map(|it| it.house),
            Kind::Crystal(offer) => Some(offer.number),
            Kind::Chest(Chest::Storage { house }) => *house,
            Kind::Hook(hook) => hook.house,
            Kind::Sign | Kind::Door | Kind::Lifestone | Kind::Altar(_) => None,
            Kind::Chest(Chest::Treasure(_) | Chest::Refilling(_)) => None,
        }
    }
}

impl FixtureRecord {
    /// `None` if clients couldn't be told about it. `definitions` has the items
    /// that houses cost and that are in chests, by class, and `details` what's different about
    /// each that's random.
    pub(crate) fn fixture(
        self,
        definitions: &HashMap<u32, Arc<Definition>>,
        details: &AllDetails,
    ) -> Option<Fixture> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        // `World::load_fixtures` knows in which house it is.
        let hook = |kind| Kind::Hook(Hook { kind, house: None });
        let kind = match self.kind {
            SIGN => Kind::Sign,
            DOOR => Kind::Door,
            HOUSE => Kind::House(match self.grounds {
                Some(record) => Some(record.grounds()?),
                None => None,
            }),
            CRYSTAL => Kind::Crystal(self.house?.offer(definitions)?),
            LIFESTONE => Kind::Lifestone,
            DARK_ALTAR => Kind::Altar(Altar::BaelZharon),
            BRIGHT_ALTAR => Kind::Altar(Altar::Asheron),
            CHEST => Kind::Chest(match (self.chest, self.refill) {
                (Some(chest), None) => Chest::Treasure(chest.chest(definitions)?),
                (None, Some(refill)) => Chest::Refilling(refill.refill(definitions, details)?),
                _ => return None,
            }),
            // The same for these.
            STORAGE => Kind::Chest(Chest::Storage { house: None }),
            WALL_HOOK => hook(HookType::WALL),
            FLOOR_HOOK => hook(HookType::FLOOR),
            CEILING_HOOK => hook(HookType::CEILING),
            YARD_HOOK => hook(HookType::YARD),
            _ => return None,
        };
        let fits = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id)
            && self.class <= MAX_CLASS
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && self.text.chars().count() <= MAX_MESSAGE_LENGTH
            && self.burden <= u16::MAX.into()
            && self.scale > 0.0
            && self.scale <= MAX_SCALE as f32
            && is_readable(&self.name)
            && is_readable(&self.text);
        fits.then_some(Fixture {
            id: self.id,
            class: self.class,
            kind,
            name: self.name,
            text: self.text,
            setup: self.setup,
            icon: self.icon,
            scale: self.scale,
            clothing_id: Some(self.clothing_id).filter(|id| *id != 0),
            motions: self.motions,
            sounds: self.sounds,
            state: PhysicsState::from_bits_retain(self.state),
            resistance: self.resistance,
            value: self.value,
            burden: self.burden,
            position,
        })
    }
}

/// The lifestone and Pathwarden Thorolf's chest in Holtburg, and Evensong Settlement, east
/// of there: 8 cottages, each with its door, its crystal, its chest and its hooks, and a sign.
/// Everything about them is from retail captures of January 2017, apart from the places of
/// some hooks.
///
/// A door and a sarcophagus in the Holtburg Dungeon, whose locks can be picked.
///
/// The altars and the lifestone of Hotel Swank, too. The captures have the same altars in
/// other places, and where these stand is from ACE-World.
///
/// TODO: These are temporary, until there's data for all of them.
pub fn temporary() -> Vec<FixtureRecord> {
    type Place = (u32, [f32; 3], [f32; 2]);
    /// All doors in the captures had these flags while they were closed, and some had more.
    const DOOR_STATE: PhysicsState =
        PhysicsState::REPORT_COLLISION.union(PhysicsState::HAS_PHYSICS_BSP);
    const CHEST_SOUNDS: u32 = 0x2000_0021;
    /// Retail numbered them in the order of their IDs.
    const FIRST_HOUSE: u32 = 127;
    // Each has its cell in the landblock, its place, and which way it faces.
    const HOUSES: [Place; 8] = [
        (
            0x132,
            [39.1113, 57.6167, 119.999_504],
            [-0.354247, -0.935152],
        ),
        (
            0x138,
            [33.2587, 110.903, 115.999_504],
            [-0.683005, -0.730413],
        ),
        (
            0x104,
            [37.0361, 152.797, 115.999_504],
            [-0.893686, -0.448693],
        ),
        (
            0x10D,
            [86.3314, 156.589, 115.999_504],
            [-0.999266, -0.038312],
        ),
        (
            0x112,
            [130.572, 158.786, 113.999_504],
            [-0.926603, 0.376041],
        ),
        (
            0x119,
            [134.414, 104.752, 113.999_504],
            [-0.684994, 0.728549],
        ),
        (0x120, [133.45, 61.6635, 113.999_504], [-0.294233, 0.955734]),
        (0x12B, [80.907, 57.9001, 115.999_504], [0.0170412, 0.999855]),
    ];
    const CRYSTALS: [Place; 8] = [
        (0x0B, [44.2491, 57.773, 120.065], [0.380625, 0.924729]),
        (0x0D, [38.5287, 101.934, 116.065], [0.726588, 0.687073]),
        (0x0F, [43.5244, 154.377, 116.065], [0.934403, 0.356218]),
        (0x1F, [82.938, 152.199, 116.065], [0.999979, 0.00648144]),
        (0x2F, [129.971, 153.421, 114.065], [0.917077, -0.398711]),
        (0x2D, [129.114, 113.218, 114.065], [0.726483, -0.687185]),
        (0x2B, [128.303, 62.0495, 114.065], [0.350922, -0.936405]),
        (0x1B, [84.3142, 61.5626, 116.065], [0.00358536, -0.999994]),
    ];
    // The last part of each ID, then the same.
    const DOORS: [(u32, Place); 8] = [
        (
            0x87,
            (0x0B, [41.3747, 60.4895, 120.082], [-0.380259, -0.92488]),
        ),
        (
            0x99,
            (0x0D, [37.0892, 112.167, 116.082], [-0.692852, -0.72108]),
        ),
        (
            0x11,
            (0x0F, [41.6648, 149.004, 116.082], [-0.913012, -0.407933]),
        ),
        (0x28, (0x1F, [87.3088, 152.466, 116.082], [1.0, 0.0])),
        (
            0x3A,
            (0x2F, [126.372, 155.569, 114.082], [0.931056, -0.364876]),
        ),
        (
            0x4C,
            (0x2D, [130.379, 103.287, 114.082], [0.717671, -0.696382]),
        ),
        (
            0x5E,
            (0x2B, [130.438, 65.5191, 114.082], [0.392739, -0.91965]),
        ),
        (
            0x75,
            (0x1B, [79.9809, 61.0281, 116.082], [0.0301024, -0.999547]),
        ),
    ];
    // The same for the chests in the cellars. Every one of them was captured.
    const CHESTS: [(u32, Place); 8] = [
        (
            0x86,
            (0x133, [33.0417, 65.3187, 115.971], [-0.995643, -0.093244]),
        ),
        (
            0x98,
            (0x13D, [34.8372, 105.357, 112.001], [0.303097, -0.95296]),
        ),
        (
            0x10,
            (0x106, [39.5582, 153.634, 112.001], [-0.811829, 0.583895]),
        ),
        (
            0x27,
            (0x10F, [80.5588, 160.276, 112.001], [0.92388, 0.382683]),
        ),
        (
            0x39,
            (0x117, [133.579, 153.27, 110.001], [-0.06279, -0.998027]),
        ),
        (
            0x4B,
            (0x11E, [132.698, 110.074, 110.001], [0.954436, 0.298417]),
        ),
        (
            0x5D,
            (0x125, [128.02, 58.3512, 110.001], [-0.755567, -0.655071]),
        ),
        (
            0x74,
            (0x12D, [87.1886, 53.6384, 112.001], [0.41032, -0.911941]),
        ),
    ];
    let place = |id, (cell, [x, y, z], [qw, qz]): Place, fixture| FixtureRecord {
        id: 0x7B2B_3000 + id,
        cell: 0xB2B3_0000 + cell,
        x,
        y,
        z,
        qw,
        qz,
        ..fixture
    };
    let sign = place(
        0xAB,
        (0x1D, [73.9772, 97.7888, 116.0], [0.912588, -0.40888]),
        FixtureRecord {
            id: 0,
            class: 12601,
            kind: SIGN,
            name: "Evensong Settlement".into(),
            text: "Welcome to Evensong Settlement".into(),
            setup: 0x0200_0BD7,
            icon: 0x12D3,
            scale: 1.0,
            clothing_id: 0,
            motions: 0,
            sounds: 0,
            state: 0,
            resistance: 0,
            value: 125,
            burden: 9000,
            cell: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qw: 1.0,
            qz: 0.0,
            house: None,
            grounds: None,
            chest: None,
            refill: None,
        },
    );
    let plain = |class, kind, name: &str, setup, icon| FixtureRecord {
        class,
        kind,
        name: name.into(),
        text: String::new(),
        setup,
        icon,
        value: 0,
        burden: 0,
        ..sign.clone()
    };
    let doors = DOORS.map(|(id, at)| {
        let door = FixtureRecord {
            motions: 0x0900_0202,
            sounds: 0x2000_0023,
            state: DOOR_STATE.bits(),
            ..plain(412, DOOR, "Door", 0x0200_19FF, 0x1317)
        };
        place(id, at, door)
    });
    let houses = (0..).zip(HOUSES).map(|(i, at)| {
        let house = FixtureRecord {
            burden: 10,
            grounds: Some(houses::temporary_grounds(FIRST_HOUSE + i)),
            ..plain(9819 + i, HOUSE, "Cottage", 0x0200_0A42, 0x2181)
        };
        place(0x9A + i, at, house)
    });
    let crystals = (0..).zip(CRYSTALS).map(|(i, at)| {
        let crystal = FixtureRecord {
            motions: 0x0900_00B8,
            house: Some(houses::temporary(FIRST_HOUSE + i)),
            ..plain(
                houses::CRYSTAL_CLASS,
                CRYSTAL,
                "Cottage",
                0x0200_0AAF,
                0x218C,
            )
        };
        place(0xA2 + i, at, crystal)
    });
    let storage = CHESTS.map(|(id, at)| {
        let chest = FixtureRecord {
            motions: 0x0900_0004,
            sounds: CHEST_SOUNDS,
            value: 200,
            burden: 6000,
            ..plain(9687, STORAGE, "Storage", 0x0200_0A97, 0x218D)
        };
        place(id, at, chest)
    });
    let fixtures = doors.into_iter().chain(houses).chain(crystals);
    let mut fixtures: Vec<_> = fixtures.chain(storage).collect();
    fixtures.push(FixtureRecord {
        id: 0x7A9B_404F,
        motions: 0x0900_0026,
        cell: 0xA9B4_0019,
        x: 81.3304,
        y: 11.7974,
        z: 94.0,
        qw: 0.839091,
        qz: -0.543991,
        ..plain(509, LIFESTONE, "Life Stone", 0x0200_02EE, 0x1355)
    });
    fixtures.push(FixtureRecord {
        id: 0x7A9B_4072,
        motions: 0x0900_0004,
        sounds: CHEST_SOUNDS,
        value: 2500,
        burden: 15_900,
        cell: 0xA9B4_0022,
        x: 99.0,
        y: 29.5,
        z: 94.0,
        qw: 1.0,
        qz: 0.0,
        chest: Some(chests::temporary()),
        ..plain(
            33609,
            CHEST,
            "Aluvian Pathwarden Chest",
            0x0200_007C,
            0x1020,
        )
    });
    // The door in front of Brogord's Axe, in the Cave of Alabree. It's from the captures, and
    // nobody needed a key for it. Only its burden, which clients aren't told, is from ACE
    // World 0.9.296.
    fixtures.push(FixtureRecord {
        id: 0x7016_2012,
        motions: 0x0900_0016,
        sounds: 0x2000_0022,
        state: (DOOR_STATE | PhysicsState::IGNORE_COLLISION).bits(),
        burden: 500,
        cell: 0x0162_018E,
        x: 90.0,
        y: -155.25,
        z: 6.0,
        qw: 1.0,
        qz: 0.0,
        ..plain(5030, DOOR, "Armory Door", 0x0200_024F, 0x1317)
    });
    // One of the four chests in the Cave of Alabree. It's from the captures.
    fixtures.push(FixtureRecord {
        id: 0x7016_2014,
        motions: 0x0900_0004,
        sounds: CHEST_SOUNDS,
        value: 2500,
        burden: 9000,
        cell: 0x0162_019C,
        x: 6.23225,
        y: -48.1714,
        z: 12.0,
        qw: -0.8936653,
        qz: -0.44873413,
        refill: Some(chests::temporary_refill()),
        ..plain(1921, CHEST, "Chest", 0x0200_007C, 0x1020)
    });
    // A locked door in the Holtburg Dungeon, and the sarcophagus in the room behind it. Players
    // picked both in the captures. Their resistance is what examining them showed, and only
    // their burden is from ACE World.
    fixtures.push(FixtureRecord {
        id: 0x701F_6006,
        motions: 0x0900_0016,
        sounds: 0x2000_0022,
        state: (DOOR_STATE | PhysicsState::IGNORE_COLLISION).bits(),
        resistance: 122,
        burden: 500,
        cell: 0x01F6_0127,
        x: 110.0,
        y: -175.25,
        z: -18.0,
        qw: 1.0,
        qz: 0.0,
        ..plain(1298, DOOR, "Door", 0x0200_0281, 0x1412)
    });
    fixtures.push(FixtureRecord {
        id: 0x701F_609B,
        motions: 0x0900_0024,
        sounds: 0x2000_0025,
        value: 200,
        burden: 6000,
        cell: 0x01F6_012F,
        x: 110.682,
        y: -213.196,
        z: -18.0,
        qw: -std::f32::consts::FRAC_1_SQRT_2,
        qz: -std::f32::consts::FRAC_1_SQRT_2,
        chest: Some(chests::temporary_sarcophagus()),
        ..plain(4830, CHEST, "Sarcophagus", SARCOPHAGUS, 0x12C7)
    });
    // The chest in the Asuger Temple, from the captures. Its burden is what's left of theirs
    // without the spherule. The file with its look is from ACE World, and gives the captured one.
    fixtures.push(FixtureRecord {
        id: 0x7010_B031,
        motions: 0x0900_0004,
        sounds: CHEST_SOUNDS,
        value: 200,
        burden: 6000,
        scale: 1.8,
        clothing_id: 0x1000_0358,
        cell: 0x010B_013E,
        x: 139.338,
        y: -41.373,
        z: -12.0,
        qw: 0.9239,
        qz: -0.3827,
        chest: Some(chests::temporary_storage()),
        ..plain(14433, CHEST, "Storage Chest", 0x0200_007C, 0x23D3)
    });
    let altar = |class, kind, name, setup| plain(class, kind, name, setup, 0x134F);
    fixtures.push(FixtureRecord {
        id: 0x7018_A10B,
        text: "Using this altar will convert you into one of Bael'Zharon's Chosen, a Player Killer, freeing you from the protection of Asheron's magic.  This means that you can attack others freed in this manner, and they can attack you.  Be warned: returning to Asheron's protection is difficult.".into(),
        motions: 0x0900_002E,
        burden: 50,
        cell: 0x018A_02BE,
        x: 13.4576,
        y: -50.9505,
        z: 6.005,
        qw: -0.398549,
        qz: -0.917147,
        ..altar(854, DARK_ALTAR, "Altar of Bael'Zharon", 0x0200_0359)
    });
    fixtures.push(FixtureRecord {
        id: 0x7018_A10C,
        text: "Using this altar will let you become one of Asheron's Favored again, a Non-Player Killer protected by Asheron himself -- but to complete the process, you may not have killed anyone for 15 minutes beforehand.".into(),
        motions: 0x0900_002D,
        burden: 100,
        cell: 0x018A_02BE,
        x: 9.04588,
        y: -46.2924,
        z: 6.005,
        qw: 0.373164,
        qz: 0.927765,
        ..altar(855, BRIGHT_ALTAR, "Altar of Asheron", 0x0200_034E)
    });
    fixtures.push(FixtureRecord {
        id: 0x7018_A0D7,
        motions: 0x0900_0026,
        cell: 0x018A_0289,
        x: 130.0,
        y: -80.0,
        z: 0.005,
        qw: 1.0,
        qz: 0.0,
        ..plain(509, LIFESTONE, "Life Stone", 0x0200_02EE, 0x1355)
    });
    let kinds = [WALL_HOOK, FLOOR_HOOK, CEILING_HOOK, YARD_HOOK];
    fixtures.extend(hooks::temporary(&plain(0, SIGN, "", 0, 0), kinds));
    fixtures.push(sign);
    fixtures.sort_by_key(|fixture| fixture.id);
    fixtures
}

/// The columns of `fixture_definitions`, apart from `temporary`.
const DEFINITIONS: [(&str, Column); 14] = [
    ("class", CLASS),
    ("kind", Column::Number(SIGN, YARD_HOOK)),
    ("name", Column::Name),
    ("text", Column::Text),
    ("setup", ANY),
    ("icon", ANY),
    ("scale", Column::Real(0, MAX_SCALE)),
    ("clothing_id", ANY),
    ("motions", ANY),
    ("sounds", ANY),
    ("state", ANY),
    ("resistance", ANY),
    ("value", ANY),
    ("burden", ANY),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let fixtures = temporary();
    let mut definitions: Vec<String> = Vec::new();
    for it in &fixtures {
        let row = format!(
            "{}, {}, {}, {}, {}, {}, {:?}, {}, {}, {}, {}, {}, {}, {}",
            it.class,
            it.kind,
            text(&it.name),
            text(&it.text),
            it.setup,
            it.icon,
            it.scale,
            it.clothing_id,
            it.motions,
            it.sounds,
            it.state,
            it.resistance,
            it.value,
            it.burden
        );
        if !definitions.contains(&row) {
            definitions.push(row);
        }
    }
    let placements: Vec<String> = fixtures
        .iter()
        .map(|it| {
            let place = [it.x, it.y, it.z, it.qw, it.qz].map(|number| format!("{number:?}"));
            format!("{}, {}, {}, {}", it.id, it.class, it.cell, place.join(", "))
        })
        .collect();
    let definitions = table(
        &table_name(prefix, "fixture_definitions"),
        &DEFINITIONS,
        1,
        &definitions,
    );
    let placements = table(
        &table_name(prefix, "fixture_placements"),
        &PLACEMENTS,
        1,
        &placements,
    );
    let houses = houses::schema(prefix, &fixtures);
    let chests = chests::schema(prefix, &fixtures);
    format!("{definitions} {placements} {houses} {chests}")
}

/// Selects `fixture`: a `FixtureRecord` as JSON. Leaves out placements of a class
/// that has no definition.
pub fn list(prefix: Option<&str>) -> String {
    let [definitions, placements] =
        ["fixture_definitions", "fixture_placements"].map(|name| table_name(prefix, name));
    let of_placement = PLACEMENTS.iter().map(|(name, _)| ("p", *name));
    let of_definition = DEFINITIONS[1..].iter().map(|(name, _)| ("d", *name));
    let fields: Vec<String> = of_placement
        .chain(of_definition)
        .map(|(table, name)| format!("'{name}', {table}.{name}"))
        .collect();
    let fields = fields.join(", ");
    let house = houses::select(prefix, "p.id", "p.class");
    let grounds = houses::select_grounds(prefix, "p.id");
    let chest = chests::select(prefix, "p.class");
    let refill = chests::select_refill(prefix, "p.class");
    format!(
        "SELECT json_object({fields}, 'house', {house}, 'grounds', {grounds}, 'chest', {chest}, 'refill', {refill}) AS fixture FROM {placements} p JOIN {definitions} d ON d.class = p.class ORDER BY p.id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions;

    #[test]
    fn clients_are_not_told_about_fixtures_that_would_confuse_them() {
        let items = definitions::by_class(definitions::temporary());
        let sign = temporary().into_iter().find(|it| it.kind == SIGN);
        let sign = sign.unwrap();
        let crystal = temporary()
            .into_iter()
            .find(|it| it.kind == CRYSTAL)
            .unwrap();
        assert!(sign.clone().fixture(&items, &AllDetails::new()).is_some());
        assert!(
            crystal
                .clone()
                .fixture(&items, &AllDetails::new())
                .is_some()
        );
        let changes: [fn(&mut FixtureRecord); 13] = [
            |it| it.id = 0x5000_0001, // A player's
            |it| it.id = 0x8000_0000, // An item's
            |it| it.class = MAX_CLASS + 1,
            |it| it.kind = 13,
            |it| it.name = String::new(),
            |it| it.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |it| it.text = "a\nb".into(),
            |it| it.text = "日本".into(), // Clients can't show it
            |it| it.x = 1e6,
            |it| it.burden = 65_536,
            |it| it.scale = 0.0,
            |it| it.scale = 10.5,
            |it| it.scale = f32::NAN,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = sign.clone();
            change(&mut bad);
            assert_eq!(bad.fixture(&items, &AllDetails::new()), None, "change {i}");
        }
        let without = FixtureRecord {
            house: None,
            ..crystal
        };
        assert_eq!(without.fixture(&items, &AllDetails::new()), None);
    }

    /// The last client's `client_cell_1.dat` has other numbers for the rooms of Hotel Swank
    /// than ACE-World. These are the only rooms there that contain the coordinates. ACE
    /// looks them up in the same way (`WorldObject.AdjustDungeonCells`). With the wrong
    /// ones, players see nothing at all.
    #[test]
    fn everything_in_hotel_swank_is_in_the_room_that_clients_have_there() {
        let fixtures = temporary().into_iter().map(|it| (it.id, it.cell));
        let mut rooms: Vec<_> = fixtures.filter(|(_, cell)| cell >> 16 == 0x018A).collect();
        let [_, _, way_in, way_out, ..] = crate::portals::temporary();
        rooms.extend([(way_in.id, way_in.to_cell), (way_out.id, way_out.cell)]);
        let npcs = crate::npcs::temporary().into_iter();
        let npcs = npcs.map(|it| (it.id, it.cell));
        rooms.extend(npcs.filter(|(_, cell)| cell >> 16 == 0x018A));
        let expected = [
            (0x7018_A0D7, 0x018A_0289), // The lifestone
            (0x7018_A10B, 0x018A_02BE), // The altars
            (0x7018_A10C, 0x018A_02BE),
            (0x7A9B_4F00, 0x018A_0273), // Where players arrive
            (0x7018_A0F0, 0x018A_029C), // The way out
            (0x7018_A0B5, 0x018A_0249), // Jeeves
        ];
        assert_eq!(rooms, expected);
    }
}
