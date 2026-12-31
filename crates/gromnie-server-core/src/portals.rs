//! Portals: where they stand, where they lead, and whom they take.
//!
//! They're in the world database, as two tables like those of NPCs:
//! `portal_definitions` and `portal_placements`. The server reads them once, so
//! changes need a restart.

use asheron_rs::enums::{PortalBitmask, WeenieError};
use serde::Deserialize;

use crate::appearance::HeritageBody;
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::movement::{Jump, Position};
use crate::npcs::{
    ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, LENGTH, MAX_CLASS, MAX_NAME_LENGTH, PLACEMENTS,
    is_readable, table, table_name,
};
use crate::stamps::{Quest, Stamp, TEMPLE_QUEST, temporary_limit, temporary_wait};

/// What portals can look like. These setups are all shaped the same, and nine out
/// of ten portals in ACE-World have one of them. The server doesn't know how to
/// tell who touches the others.
const SETUPS: [u32; 7] = [
    0x0200_01B3,
    0x0200_05D2,
    0x0200_05D3,
    0x0200_05D4,
    0x0200_05D5,
    0x0200_05D6,
    0x0200_06F4,
];
/// The sphere that players have to touch, in meters: its center above the
/// portal, and its radius. They're from those setups in `client_portal.dat`.
const CENTER: f64 = 1.42;
const RADIUS: f64 = 1.357;
/// How close players have to be to use one, in meters: the client walks right into it.
/// It's what retail said.
pub(crate) const USE_RADIUS: f32 = -0.1;
/// How far apart the places on the way are that are looked at, in meters. It's
/// far less than the size of the spheres.
const STEP: f64 = 0.25;
/// How fast falling gets faster, in m/s²: ACE's `PhysicsGlobals.Gravity`.
const GRAVITY: f64 = 9.8;

/// A portal as it's stored: a row of `portal_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PortalRecord {
    /// The object's ID, which clients name it by. It's one of those for NPCs, but
    /// no NPC or monster can have the same. 0 if it stands nowhere, so that only gems lead
    /// where it does. Then its place doesn't matter.
    pub id: u32,
    /// Which definition it has.
    pub class: u32,
    pub name: String,
    /// What the client shows when a player examines it. It can be empty.
    pub description: String,
    /// The line about its destination, for the same.
    pub leads_to: String,
    /// The levels that a player can have to pass. 0 for no limit.
    pub min_level: u32,
    pub max_level: u32,
    /// Only those can pass who did this quest and can't do it again now. It can be empty.
    pub quest: String,
    /// The wait and limit of that quest: see `Quest`. `None` if there's no such quest.
    pub min_delta: Option<u32>,
    pub max_solves: Option<u32>,
    /// What it doesn't allow, as the bits of `PortalBitmask`. Clients show that. The server
    /// itself only knows `NoSummon` and `NoRecall` so far. The latter also keeps players from
    /// tying to it.
    pub restrictions: u32,
    /// What it looks like: one of `SETUPS`.
    pub setup: u32,
    /// Where it leads: as for its own place below.
    pub to_cell: u32,
    pub to_x: f32,
    pub to_y: f32,
    pub to_z: f32,
    pub to_qw: f32,
    pub to_qz: f32,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
}

/// A portal that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Portal {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) leads_to: String,
    pub(crate) min_level: u32,
    pub(crate) max_level: u32,
    pub(crate) quest: Option<Quest>,
    pub(crate) restrictions: u32,
    pub(crate) setup: u32,
    pub(crate) destination: Position,
    pub(crate) position: Position,
    /// If a spell summoned it: the class of the portal that it stands for.
    pub(crate) original: Option<u32>,
}

/// What a summoned portal is called, its class and its setup.
const GATEWAY: &str = "Gateway";
const GATEWAY_CLASS: u32 = 1955;
const GATEWAY_SETUP: u32 = 0x0200_06F4;
/// How close players have to be to use one, in meters.
const GATEWAY_USE_RADIUS: f32 = 0.75;

impl PortalRecord {
    /// `None` if clients couldn't be told about it, it leads nowhere, or it needs an unknown
    /// quest: everyone could pass then.
    pub(crate) fn portal(self) -> Option<Portal> {
        let to = [self.to_x, self.to_y, self.to_z];
        let destination = Position::new(self.to_cell, to, [self.to_qw, 0.0, 0.0, self.to_qz])?;
        let origin = [self.x, self.y, self.z];
        let position = match self.id {
            0 => destination,
            _ => Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?,
        };
        let quest = match self.quest.is_empty() {
            true => None,
            false => Some(Quest {
                name: self.quest,
                wait: self.min_delta?,
                max_solves: self.max_solves?,
            }),
        };
        let texts = [&self.name, &self.description, &self.leads_to];
        let fits = (self.id == 0 || (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id))
            && self.class <= MAX_CLASS
            && SETUPS.contains(&self.setup)
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && texts
                .into_iter()
                .all(|text| is_readable(text) && text.chars().count() <= MAX_MESSAGE_LENGTH);
        fits.then_some(Portal {
            id: self.id,
            class: self.class,
            name: self.name,
            description: self.description,
            leads_to: self.leads_to,
            min_level: self.min_level,
            max_level: self.max_level,
            quest,
            restrictions: self.restrictions,
            setup: self.setup,
            destination,
            position,
            original: None,
        })
    }
}

/// How a character got from one place to another.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Way {
    pub(crate) body: HeritageBody,
    pub(crate) from: Position,
    pub(crate) to: Position,
    /// The jump that it was in at the start.
    pub(crate) jump: Option<Jump>,
}

impl Portal {
    /// Why it doesn't take someone of this level.
    pub(crate) fn refuses(&self, level: u32) -> Option<WeenieError> {
        if level < self.min_level {
            Some(WeenieError::YouAreNotPowerfulEnoughToUsePortal)
        } else if self.max_level != 0 && level > self.max_level {
            Some(WeenieError::YouAreTooPowerfulToUsePortal)
        } else {
            None
        }
    }

    /// Whether someone with this stamp for its quest can pass now, as in ACE
    /// (`Portal.CheckUseRequirements`): not before they did it, and not when they can do it
    /// again.
    ///
    /// TODO: Those who can do it again should hear `QuestSolvedTooLongAgo` instead, as in 8
    /// captures at other portals. With the one quest here, that can't happen.
    pub(crate) fn is_open_to(&self, stamp: Option<Stamp>, now: f64) -> bool {
        let quest = self.quest.as_ref();
        quest.is_none_or(|quest| stamp.is_some() && !quest.is_open(stamp, now))
    }

    /// The gateway that a spell summons to lead players where this does, from the captures.
    pub(crate) fn gateway(&self, id: u32, position: Position) -> Self {
        let place = self.destination.coordinates();
        Self {
            id,
            class: GATEWAY_CLASS,
            name: GATEWAY.into(),
            description: self.description.clone(),
            leads_to: match place {
                Some(place) => format!("{GATEWAY} ({place})."),
                None => GATEWAY.into(),
            },
            min_level: self.min_level,
            max_level: self.max_level,
            quest: self.quest.clone(),
            restrictions: self.restrictions | PortalBitmask::NoSummon as u32,
            setup: GATEWAY_SETUP,
            destination: self.destination,
            position,
            original: Some(self.lasting_class()),
        }
    }

    /// Whether a spell summoned it. Players have to use those: walking into them does nothing.
    pub(crate) fn is_gateway(&self) -> bool {
        self.original.is_some()
    }

    /// The class of the portal that's still there when a gateway is gone, for the ties of
    /// players.
    pub(crate) fn lasting_class(&self) -> u32 {
        self.original.unwrap_or(self.class)
    }

    pub(crate) fn use_radius(&self) -> f32 {
        if self.is_gateway() {
            GATEWAY_USE_RADIUS
        } else {
            USE_RADIUS
        }
    }

    pub(crate) fn can_be_summoned(&self) -> bool {
        self.restrictions & PortalBitmask::NoSummon as u32 == 0
    }

    /// Whether spells can tie someone to it, and take them where it leads.
    pub(crate) fn can_be_recalled(&self) -> bool {
        self.restrictions & PortalBitmask::NoRecall as u32 == 0
    }

    /// Whether someone who went this way came to touch the portal. Whoever did
    /// already has to leave it first.
    pub(crate) fn is_entered_on(&self, way: &Way) -> bool {
        let Way {
            body,
            from,
            to,
            jump,
        } = way;
        if !from.can_see(&self.position, true) {
            return false;
        }
        let [x, y, z] = from.offset_to(&self.position);
        let (centers, radius) = body.spheres();
        let touches = |[east, north, up]: [f64; 3]| {
            let aside = (x - east).hypot(y - north);
            let reaches = |center| aside.hypot(z + CENTER - up - center) <= RADIUS + radius;
            centers.into_iter().any(reaches)
        };
        let way = from.offset_to(to);
        let [east, north, up] = way;
        let length = east.hypot(north).hypot(up);
        let steps = (length / STEP).ceil() as u32; // Reports can't be far apart
        !touches([0.0; 3])
            && (1..=steps).any(|step| {
                let part = f64::from(step) / f64::from(steps);
                let [east, north, up] = way.map(|distance| distance * part);
                let height = jump.and_then(|jump| height_in(&jump, from, [east, north]));
                // It can have landed and walked on after that.
                touches([east, north, height.map_or(up, |height| height.max(up))])
            })
    }
}

/// How high someone is in a jump, above `from`, this far to the east and north of
/// it. `None` if they only jumped up.
fn height_in(jump: &Jump, from: &Position, [east, north]: [f64; 2]) -> Option<f64> {
    let [x, y, z] = from.offset_to(&jump.takeoff);
    let [to_east, to_north, up] = jump.velocity.map(f64::from);
    let speed = to_east.hypot(to_north);
    let seconds = (east - x).hypot(north - y) / speed;
    (speed > 0.0).then_some(z + up * seconds - GRAVITY / 2.0 * seconds * seconds)
}

/// The first ones: into the Cave of Alabree, west of Holtburg, and out of it.
/// Everything about them is from retail captures of January 2017.
///
/// Then the way into Hotel Swank, where altars make players Player Killers, and out of it.
/// These aren't in the captures, but in ACE-World, except for the rooms' numbers, which are the
/// last client's (see the test in `fixtures`), and for the way in: nobody knows
/// where it stood, so the place in Holtburg is this server's own choice.
///
/// Then the way into the Holtburg Dungeon, which has locks to pick, and out of it. All of that is
/// from the captures, apart from the exact places where players arrive and which way they face,
/// which are ACE World's.
///
/// Then the way into the Asuger Temple, which only opens after a part of the quest Regicide
/// (see `npc_emotes::rylanan`), and out of it. Where they stand and what players see is from the
/// captures. Its quest and the exact places where players arrive are from ACE World, but one
/// capture of each journey fits. The room that they arrive in is the last client's.
///
/// The restrictions of the first four are from ACE-World.
///
/// TODO: These are temporary, until there's data for all of them.
pub fn temporary() -> [PortalRecord; 8] {
    let cave = PortalRecord {
        id: 0x7A7B_3007,
        class: 4937,
        name: "Cave of Alabree".into(),
        description: "This is a good adventure for someone who is newly arrived in Dereth.".into(),
        leads_to: "Cave of Alabree".into(),
        min_level: 1,
        max_level: 20,
        quest: String::new(),
        min_delta: None,
        max_solves: None,
        restrictions: PortalBitmask::Unrestricted as u32,
        setup: 0x0200_05D2,
        to_cell: 0x0162_01D1,
        to_x: 60.0,
        to_y: -10.0,
        to_z: 12.0,
        to_qw: 0.0,
        to_qz: -1.0,
        cell: 0xA7B3_0100,
        x: 117.574,
        y: 134.945,
        z: 24.737,
        qw: -0.675_447_8,
        qz: 0.737_407_8,
    };
    let surface = PortalRecord {
        id: 0x7016_201D,
        class: 4938,
        name: "Surface".into(),
        description: String::new(),
        leads_to: "Surface (41.8N, 32.0E).".into(),
        min_level: 0,
        max_level: 0,
        setup: 0x0200_01B3,
        to_cell: 0xA7B3_001E,
        to_x: 92.3,
        to_y: 136.1,
        to_z: 30.0,
        to_qw: 0.680_721,
        to_qz: -0.732_543,
        cell: 0x0162_01EC,
        x: 70.352_9,
        y: -1.447_56,
        z: 11.937,
        qw: -std::f32::consts::FRAC_1_SQRT_2,
        qz: -std::f32::consts::FRAC_1_SQRT_2,
        ..cave.clone()
    };
    let no_summoning = PortalBitmask::Unrestricted as u32 | PortalBitmask::NoSummon as u32;
    let hotel = PortalRecord {
        id: 0x7A9B_4F00,
        class: 6827,
        name: "Hotel Swank! Portal".into(),
        description: String::new(),
        leads_to: String::new(),
        restrictions: no_summoning,
        setup: 0x0200_01B3,
        to_cell: 0x018A_0273,
        to_x: 120.0,
        to_y: -79.9,
        to_z: 0.0,
        to_qw: -std::f32::consts::FRAC_1_SQRT_2,
        to_qz: -std::f32::consts::FRAC_1_SQRT_2,
        cell: 0xA9B4_0019,
        x: 92.0,
        y: 4.0,
        z: 94.0,
        qw: 1.0,
        qz: 0.0,
        ..surface.clone()
    };
    let way_out = PortalRecord {
        id: 0x7018_A0F0,
        class: 22760,
        name: "Surface".into(),
        leads_to: "Surface (88.8N, 0.1E).".into(),
        restrictions: no_summoning | PortalBitmask::NoRecall as u32,
        to_cell: 0x7FEE_0024,
        to_x: 102.3,
        to_y: 73.5,
        to_z: 108.0,
        to_qw: -0.95882,
        to_qz: -0.284015,
        cell: 0x018A_029C,
        x: 136.464,
        y: -96.3597,
        z: 0.004999,
        qw: 0.382683,
        qz: -0.92388,
        ..hotel.clone()
    };
    let dungeon = PortalRecord {
        id: 0x7A8B_5000,
        class: 1125,
        name: "Holtburg Dungeon".into(),
        leads_to: "Holtburg Dungeon".into(),
        to_cell: 0x01F6_0289,
        to_x: 96.7,
        to_y: -10.0,
        to_z: 0.0,
        to_qw: -0.719279,
        to_qz: -0.694721,
        cell: 0xA8B5_0030,
        x: 126.6,
        y: 173.4,
        z: 27.837,
        qw: 0.422618,
        qz: -0.906308,
        restrictions: PortalBitmask::Unrestricted as u32,
        ..hotel.clone()
    };
    let out_of_dungeon = PortalRecord {
        id: 0x701F_6062,
        class: 1093,
        name: "Surface".into(),
        leads_to: "Surface (43.6N, 33.2E).".into(),
        to_cell: 0xA8B5_0040,
        to_x: 187.3,
        to_y: 175.4,
        to_z: 28.0,
        to_qw: -0.96363,
        to_qz: -0.267238,
        cell: 0x01F6_022E,
        x: 38.8634,
        y: 1.405,
        z: -0.063,
        qw: 0.365892,
        qz: -0.930657,
        restrictions: PortalBitmask::Unrestricted as u32,
        ..hotel.clone()
    };
    let temple = PortalRecord {
        id: 0x7A5B_7000,
        class: 7198,
        name: "Asuger Temple Portal".into(),
        leads_to: "Asuger Temple Portal".into(),
        min_level: 20,
        quest: TEMPLE_QUEST.into(),
        min_delta: temporary_wait(TEMPLE_QUEST),
        max_solves: temporary_limit(TEMPLE_QUEST),
        restrictions: no_summoning | PortalBitmask::NoRecall as u32,
        setup: 0x0200_05D3,
        // ACE World has 0x010B_0101, and retail sent that first, but 0, 0, 0 isn't in it, and
        // clients then show nothing. In the captures, players are in this room a moment later.
        to_cell: 0x010B_0199,
        to_x: 0.0,
        to_y: 0.0,
        to_z: 0.0,
        to_qw: -0.087156,
        to_qz: -0.996195,
        cell: 0xA5B7_001F,
        x: 76.7235,
        y: 148.413,
        z: 99.1497,
        qw: 0.278249,
        qz: -0.960509,
        ..hotel.clone()
    };
    let out_of_temple = PortalRecord {
        id: 0x7010_B01C,
        class: 7199,
        name: "Surface Portal".into(),
        leads_to: "Surface Portal (45.0N, 30.4E).".into(),
        restrictions: PortalBitmask::Unrestricted as u32,
        to_cell: 0xA5B7_001E,
        to_x: 90.619,
        to_y: 120.471,
        to_z: 96.909,
        to_qw: 0.38432,
        to_qz: -0.9232,
        cell: 0x010B_019E,
        x: -0.3497,
        y: -23.1029,
        z: -0.063,
        qw: 1.0,
        qz: 0.0,
        ..hotel.clone()
    };
    [
        cave,
        surface,
        hotel,
        way_out,
        dungeon,
        out_of_dungeon,
        temple,
        out_of_temple,
    ]
}

/// Portals that stand nowhere, for gems that open gateways.
///
/// The Holtburg Portal Gem's leads exactly where all did that someone went through in the captures. What examining it
/// shows is from there too, apart from its class, its name and its setup, which nobody sees. Those
/// are ACE World's.
///
/// TODO: These are temporary, too.
pub fn unplaced() -> [PortalRecord; 1] {
    [PortalRecord {
        id: 0,
        class: 8989,
        name: "Portal to Holtburg".into(),
        description: "This portal goes to Holtburg, an Aluvian town where many new adventurers enter Dereth. This is a good town for characters of all levels.".into(),
        leads_to: String::new(),
        min_level: 0,
        max_level: 0,
        quest: String::new(),
        min_delta: None,
        max_solves: None,
        restrictions: PortalBitmask::Unrestricted as u32
            | PortalBitmask::NoSummon as u32
            | PortalBitmask::NoRecall as u32,
        setup: 0x0200_01B3,
        to_cell: 0xA9B4_0019,
        to_x: 84.0,
        to_y: 7.1,
        to_z: 94.0,
        to_qw: 0.996917,
        to_qz: -0.078459,
        cell: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qw: 0.0,
        qz: 0.0,
    }]
}

/// The columns of `portal_definitions`, apart from `temporary`.
const DEFINITIONS: [(&str, Column); 15] = [
    ("class", CLASS),
    ("name", Column::Name),
    ("description", Column::Text),
    ("leads_to", Column::Text),
    ("min_level", ANY),
    ("max_level", ANY),
    ("quest", Column::Text),
    ("restrictions", ANY),
    ("setup", ANY),
    ("to_cell", ANY),
    ("to_x", LENGTH),
    ("to_y", LENGTH),
    ("to_z", LENGTH),
    ("to_qw", LENGTH),
    ("to_qz", LENGTH),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let place = |place: [f32; 5]| place.map(|number| format!("{number:?}")).join(", ");
    let portals = [&temporary()[..], &unplaced()].concat();
    let definitions = portals.iter().map(|portal| {
        let texts = [&portal.name, &portal.description, &portal.leads_to];
        format!(
            "{}, {}, {}, {}, {}, {}, {}, {}, {}",
            portal.class,
            texts.map(|t| text(t)).join(", "),
            portal.min_level,
            portal.max_level,
            text(&portal.quest),
            portal.restrictions,
            portal.setup,
            portal.to_cell,
            place([
                portal.to_x,
                portal.to_y,
                portal.to_z,
                portal.to_qw,
                portal.to_qz
            ]),
        )
    });
    let placed = portals.iter().filter(|portal| portal.id != 0);
    let placements = placed.map(|portal| {
        let place = place([portal.x, portal.y, portal.z, portal.qw, portal.qz]);
        format!("{}, {}, {}, {place}", portal.id, portal.class, portal.cell)
    });
    let definitions = table(
        &table_name(prefix, "portal_definitions"),
        &DEFINITIONS,
        1,
        &definitions.collect::<Vec<_>>(),
    );
    let placements = table(
        &table_name(prefix, "portal_placements"),
        &PLACEMENTS,
        1,
        &placements.collect::<Vec<_>>(),
    );
    format!("{definitions} {placements}")
}

/// Selects `portal`: a `PortalRecord` as JSON. Leaves out placements of a class
/// that has no definition. A definition without any has 0 for the ID and the place. Also has
/// the wait and limit of its quest.
pub fn list(prefix: Option<&str>) -> String {
    let [definitions, placements, quests] = [
        "portal_definitions",
        "portal_placements",
        "quest_definitions",
    ]
    .map(|name| table_name(prefix, name));
    let of_placement = PLACEMENTS.iter().filter(|(name, _)| *name != "class");
    let of_placement = of_placement.map(|(name, _)| format!("'{name}', COALESCE(p.{name}, 0)"));
    let of_definition = DEFINITIONS.iter();
    let of_definition = of_definition.map(|(name, _)| format!("'{name}', d.{name}"));
    let fields: Vec<String> = of_placement.chain(of_definition).collect();
    let fields = fields.join(", ");
    format!(
        "SELECT json_object({fields}, 'min_delta', q.min_delta, 'max_solves', q.max_solves) AS portal FROM {definitions} d LEFT JOIN {placements} p ON p.class = d.class LEFT JOIN {quests} q ON q.name = d.quest ORDER BY COALESCE(p.id, 0), d.class"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::body_for;

    #[test]
    fn nobody_arrives_inside_of_the_next_portal() {
        let [cave, surface, ..] = temporary().map(|record| record.portal().unwrap());
        for (from, to) in [(&cave, &surface), (&surface, &cave)] {
            let distance = from.destination.distance(&to.position);
            assert!(distance > 5.0, "{}: {distance}", from.name);
        }
    }

    /// The last client's `client_cell_1.dat` says where the rooms are, but it isn't in the
    /// repository. So these were looked up there by hand: each room contains the place.
    /// Otherwise, players see nothing at all. Look up new or changed ones there too, not in
    /// ACE-World.
    #[test]
    fn whoever_arrives_in_a_dungeon_is_in_the_room_that_clients_have_there() {
        let portals = [&temporary()[..], &unplaced()].concat();
        let destinations = portals
            .into_iter()
            .map(|it| (it.class, it.portal().unwrap().destination));
        let indoors = destinations.filter(|(_, to)| to.is_indoors());
        let rooms: Vec<_> = indoors.map(|(id, to)| (id, to.cell, to.origin)).collect();
        let expected = [
            (4937, 0x0162_01D1, [60.0, -10.0, 12.0]), // Cave of Alabree
            (6827, 0x018A_0273, [120.0, -79.9, 0.0]), // Hotel Swank
            (1125, 0x01F6_0289, [96.7, -10.0, 0.0]),  // Holtburg Dungeon
            (7198, 0x010B_0199, [0.0, 0.0, 0.0]),     // Asuger Temple
        ];
        assert_eq!(rooms, expected);
    }

    /// The portal to Hotel Swank takes everyone, so nobody should get into it by accident.
    #[test]
    fn no_portal_is_on_the_way_from_the_start_to_anything_in_holtburg() {
        let npcs = crate::npcs::temporary().map(|it| (it.cell, [it.x, it.y, it.z]));
        let monsters = crate::monsters::all().into_iter();
        let monsters = monsters.map(|it| (it.cell, [it.x, it.y, it.z]));
        let fixtures = crate::fixtures::temporary().into_iter();
        let fixtures = fixtures.map(|it| (it.cell, [it.x, it.y, it.z]));
        let places = npcs.into_iter().chain(monsters).chain(fixtures);
        let near = places.filter(|(cell, _)| cell >> 16 == Position::HOLTBURG.cell >> 16);
        let near: Vec<_> = near.collect();
        assert!(near.len() >= 7);
        for portal in temporary().map(|record| record.portal().unwrap()) {
            for (cell, place) in &near {
                let way = Way {
                    body: body_for(1, 1),
                    from: Position::HOLTBURG,
                    to: Position::new(*cell, *place, [1.0, 0.0, 0.0, 0.0]).unwrap(),
                    jump: None,
                };
                assert!(!portal.is_entered_on(&way), "{}: {place:?}", portal.name);
            }
        }
    }

    #[test]
    fn clients_are_not_told_about_portals_that_would_confuse_them() {
        let [good, ..] = temporary();
        assert!(good.clone().portal().is_some());
        let changes: [fn(&mut PortalRecord); 15] = [
            |portal| portal.id = 0x5000_0001, // A player's
            |portal| portal.id = 0x7F00_0000, // For what vendors sell
            |portal| portal.id = 0x8000_0000, // An item's
            |portal| portal.class = MAX_CLASS + 1,
            |portal| portal.name = String::new(),
            |portal| portal.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |portal| portal.description = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |portal| portal.leads_to = "日本".into(), // Clients can't show it
            |portal| portal.description = "a\nb".into(),
            |portal| portal.setup = 0x0200_0001, // Not the shape of a portal
            |portal| portal.x = 1e6,
            |portal| portal.to_cell = 0xFFFF_0001, // Off the map
            |portal| portal.to_z = f32::NAN,
            |portal| portal.to_qz = 0.5,
            |portal| portal.quest = "Unknown".into(),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut portal = good.clone();
            change(&mut portal);
            assert_eq!(portal.portal(), None, "change {i}");
        }
    }
}
