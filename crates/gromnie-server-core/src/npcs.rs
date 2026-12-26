//! Characters that the server runs: who they are, and where they stand.
//!
//! They're in the world database, as two tables: `npc_definitions` says what an
//! NPC is like, and `npc_placements` where there is one. The server reads them
//! once, so changes need a restart.
//!
//! TODO: They only stand still, say one line, show what they sell (see `vendors`),
//! and take items for quests (see `quests`). What an NPC does besides that can become more columns, or tables
//! with its `class`.

use serde::Deserialize;

use crate::appearance::CharacterSetup;
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::movement::Position;
use crate::protocol;
use crate::quests::{self, Quest, QuestRecord};
use crate::vendors::{self, Shop, ShopRecord};

/// The IDs that NPCs can have: ACE's range for what's part of the world
/// (`ObjectGuid.cs`, `StaticObjectMin` and `StaticObjectMax`). Players and items
/// have others. Retail did the same, with the landblock in the middle: 0x7AABB000
/// is the first in landblock AABB. The IDs from 0x7F000000 aren't for NPCs, but
/// for what vendors sell, which needs IDs that no item has.
pub const FIRST_NPC_ID: u32 = 0x7000_0000;
pub const LAST_NPC_ID: u32 = 0x7EFF_FFFF;

/// The client can't get a higher class than this.
const MAX_CLASS: u32 = 0x7FFF_FFFF;
/// The longest name and template in bytes. It's twice as long as names of
/// characters can be.
const MAX_NAME_LENGTH: usize = 64;

/// An NPC as it's stored: a row of `npc_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NpcRecord {
    /// The object's ID, which clients name it by.
    pub id: u32,
    /// Which definition it has. Those of retail, the weenie class IDs, are below
    /// a million.
    pub class: u32,
    pub name: String,
    /// What it is, such as "Tailor". The client shows it when a player examines
    /// the NPC.
    pub template: String,
    /// `HeritageGroup`. The body depends on this and the gender.
    pub heritage: u32,
    /// `Gender`
    pub gender: u32,
    pub level: u32,
    pub health: u32,
    /// What it says to a player who uses it.
    pub greeting: String,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
    /// If it's a vendor.
    pub shop: Option<ShopRecord>,
    /// What it gives something for. Vendors can't have any: see `quests`.
    pub quests: Vec<QuestRecord>,
}

/// An NPC that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Npc {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) name: String,
    pub(crate) template: String,
    pub(crate) setup: CharacterSetup,
    pub(crate) level: u32,
    pub(crate) health: u32,
    pub(crate) greeting: String,
    pub(crate) position: Position,
    pub(crate) shop: Option<Shop>,
    pub(crate) quests: Vec<Quest>,
}

impl NpcRecord {
    /// `None` if clients couldn't be told about it. This leaves out its shop and
    /// quests, which need more to be read.
    pub(crate) fn npc(self) -> Option<Npc> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        let fits = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id)
            && self.class <= MAX_CLASS
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && self.template.len() <= MAX_NAME_LENGTH
            && self.greeting.chars().count() <= MAX_MESSAGE_LENGTH
            && [&self.name, &self.template, &self.greeting]
                .into_iter()
                .all(|text| is_readable(text));
        fits.then(|| Npc {
            id: self.id,
            class: self.class,
            name: self.name,
            template: self.template,
            setup: CharacterSetup::from_raw(self.heritage, self.gender),
            level: self.level,
            health: self.health,
            greeting: self.greeting,
            position,
            shop: None,
            quests: Vec::new(),
        })
    }
}

/// Whether clients can show this in one line.
pub(crate) fn is_readable(text: &str) -> bool {
    protocol::is_encodable(text) && !text.contains(char::is_control)
}

/// TODO: These are temporary, until there's data for real ones. They're made up,
/// and stand a few steps from the spawn point, facing it.
pub fn temporary() -> [NpcRecord; 2] {
    let [daily, once] = quests::temporary();
    let greeter = NpcRecord {
        id: 0x7EDE_E000,
        class: 1_000_001,
        name: "Orla the Greeter".into(),
        template: "Greeter".into(),
        heritage: 1, // Aluvian
        gender: 2,
        level: 10,
        health: 100,
        greeting: "Welcome, traveler! There isn't much here yet, but you're in good company."
            .into(),
        cell: 0xEDEE_0025,
        x: 105.5,
        y: 111.0,
        z: 0.005,
        qw: -0.326123,
        qz: 0.945327,
        shop: Some(vendors::temporary()),
        quests: vec![],
    };
    let wanderer = NpcRecord {
        id: 0x7EDE_E001,
        class: 1_000_002,
        name: "Tomas Reed".into(),
        template: "Retired Wanderer".into(),
        heritage: 3, // Sho
        gender: 1,
        level: 25,
        health: 150,
        greeting: "I walked across this sand once. It took all day, and I ran out of food. I'd give my sack for a loaf of bread, and I pay for apples."
            .into(),
        x: 108.0,
        y: 112.5,
        qw: 0.0,
        qz: 1.0,
        shop: None,
        quests: vec![daily, once],
        ..greeter.clone()
    };
    [greeter, wanderer]
}

#[derive(Clone, Copy)]
pub(crate) enum Column {
    /// From the first to the last.
    Number(u32, u32),
    Text,
    /// Text that can't be empty.
    Name,
    /// From the first to the last.
    Real(i32, i32),
    /// 0, or at least this.
    ZeroOrFrom(u32),
}

impl Column {
    /// The checks keep out what `NpcRecord` couldn't have.
    fn check(self, name: &str) -> (&'static str, String) {
        match self {
            Self::Number(first, last) => (
                "INTEGER",
                format!("typeof({name}) = 'integer' AND {name} BETWEEN {first} AND {last}"),
            ),
            Self::Text => ("TEXT", format!("typeof({name}) = 'text'")),
            Self::Name => ("TEXT", format!("typeof({name}) = 'text' AND {name} <> ''")),
            Self::Real(first, last) => (
                "REAL",
                format!("typeof({name}) = 'real' AND {name} BETWEEN {first} AND {last}"),
            ),
            Self::ZeroOrFrom(first) => (
                "INTEGER",
                format!(
                    "typeof({name}) = 'integer' AND ({name} = 0 OR {name} BETWEEN {first} AND {})",
                    u32::MAX
                ),
            ),
        }
    }
}

pub(crate) const ANY: Column = Column::Number(0, u32::MAX);
pub(crate) const CLASS: Column = Column::Number(0, MAX_CLASS);
const LENGTH: Column = Column::Real(-10_000, 10_000);

/// The columns of both tables, apart from `temporary`. The first is the key.
const DEFINITIONS: [(&str, Column); 8] = [
    ("class", CLASS),
    ("name", Column::Name),
    ("template", Column::Text),
    ("heritage", ANY),
    ("gender", ANY),
    ("level", ANY),
    ("health", ANY),
    ("greeting", Column::Text),
];
const PLACEMENTS: [(&str, Column); 8] = [
    ("id", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("class", CLASS),
    ("cell", ANY),
    ("x", LENGTH),
    ("y", LENGTH),
    ("z", LENGTH),
    ("qw", LENGTH),
    ("qz", LENGTH),
];

pub(crate) fn table_name(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

/// Create a table and put its temporary rows in. The first `keys` columns are
/// its key. This also corrects those that
/// are there already, but leaves alone any with `temporary` = 0, which is what
/// new rows have. Running it again writes nothing.
pub(crate) fn table(
    name: &str,
    columns: &[(&str, Column)],
    keys: usize,
    rows: &[String],
) -> String {
    let join = |parts: Vec<String>| parts.join(", ");
    let list = |prefix: &str| {
        let names = columns.iter().map(|(name, _)| format!("{prefix}{name}"));
        join(names.collect())
    };
    let definitions = columns.iter().map(|(name, column)| {
        let (kind, check) = column.check(name);
        format!("{name} {kind} NOT NULL CHECK ({check})")
    });
    let definitions = join(definitions.collect());
    let changes = columns
        .iter()
        .map(|(name, _)| format!("{name} = excluded.{name}"));
    let changes = join(changes.collect());
    let rows = join(rows.iter().map(|row| format!("({row}, 1)")).collect());
    let (names, new) = (list(""), list("excluded."));
    let key = columns[..keys].iter().map(|(name, _)| name.to_string());
    let key = join(key.collect());
    format!(
        "CREATE TABLE IF NOT EXISTS {name} ({definitions}, temporary INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0, 1)), PRIMARY KEY ({key})); INSERT INTO {name} ({names}, temporary) VALUES {rows} ON CONFLICT ({key}) DO UPDATE SET {changes} WHERE temporary = 1 AND ({names}) IS NOT ({new});"
    )
}

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let npcs = temporary();
    let definitions = npcs.each_ref().map(|npc| {
        let [name, template, greeting] = [&npc.name, &npc.template, &npc.greeting].map(|t| text(t));
        format!(
            "{}, {name}, {template}, {}, {}, {}, {}, {greeting}",
            npc.class, npc.heritage, npc.gender, npc.level, npc.health
        )
    });
    let placements = npcs.each_ref().map(|npc| {
        let place = [npc.x, npc.y, npc.z, npc.qw, npc.qz].map(|number| format!("{number:?}"));
        format!(
            "{}, {}, {}, {}",
            npc.id,
            npc.class,
            npc.cell,
            place.join(", ")
        )
    });
    let [definitions, placements] = [
        table(
            &table_name(prefix, "npc_definitions"),
            &DEFINITIONS,
            1,
            &definitions,
        ),
        table(
            &table_name(prefix, "npc_placements"),
            &PLACEMENTS,
            1,
            &placements,
        ),
    ];
    let vendors = vendors::schema(prefix, &npcs);
    let quests = quests::schema(prefix, &npcs);
    format!("{definitions} {placements} {vendors} {quests}")
}

/// Selects `npc`: an `NpcRecord` as JSON. Leaves out placements of a class that
/// has no definition.
pub fn list(prefix: Option<&str>) -> String {
    let [definitions, placements] =
        ["npc_definitions", "npc_placements"].map(|name| table_name(prefix, name));
    let of_placement = PLACEMENTS.iter().map(|(name, _)| ("p", *name));
    let of_definition = DEFINITIONS[1..].iter().map(|(name, _)| ("d", *name));
    let fields = of_placement.chain(of_definition);
    let fields: Vec<String> = fields
        .map(|(table, name)| format!("'{name}', {table}.{name}"))
        .collect();
    let fields = fields.join(", ");
    let shop = vendors::select(prefix, "p.class");
    let quests = quests::select(prefix, "p.class");
    format!(
        "SELECT json_object({fields}, 'shop', {shop}, 'quests', {quests}) AS npc FROM {placements} p JOIN {definitions} d ON d.class = p.class ORDER BY p.id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temporary_npcs_can_be_shown_and_reached_from_the_spawn_point() {
        for record in temporary() {
            let npc = record.npc().unwrap();
            assert!(Position::SPAWN.can_reach(&npc.position), "{}", npc.name);
            assert_eq!(npc.position.cell, Position::SPAWN.cell);
            // They turn left from north by twice the angle in the quaternion.
            let [w, z] = npc.position.heading;
            let angle = 2.0 * z.atan2(w);
            let [x, y, _] = npc.position.origin;
            let [to_x, to_y] = [Position::SPAWN.origin[0] - x, Position::SPAWN.origin[1] - y];
            let ahead = (to_y * angle.cos() - to_x * angle.sin()) / to_x.hypot(to_y);
            assert!(ahead > 0.99, "{} looks away: {ahead}", npc.name);
        }
    }

    #[test]
    fn clients_are_not_told_about_npcs_that_would_confuse_them() {
        let [good, _] = temporary();
        assert!(good.clone().npc().is_some());
        let changes: [fn(&mut NpcRecord); 13] = [
            |npc| npc.id = 0x5000_0001, // A player's
            |npc| npc.id = 0x7F00_0000, // For what vendors sell
            |npc| npc.id = 0x8000_0000, // An item's
            |npc| npc.class = MAX_CLASS + 1,
            |npc| npc.name = String::new(),
            |npc| npc.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |npc| npc.template = "a".repeat(MAX_NAME_LENGTH + 1),
            |npc| npc.greeting = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |npc| npc.name = "日本".into(), // Clients can't show it
            |npc| npc.template = "Tail\nor".into(),
            |npc| npc.greeting = "日本".into(),
            |npc| npc.x = 193.0, // Outside of the landblock
            |npc| npc.qw = f32::NAN,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut npc = good.clone();
            change(&mut npc);
            assert_eq!(npc.npc(), None, "change {i}");
        }
    }
}
