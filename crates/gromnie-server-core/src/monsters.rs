//! Monsters: what they're like, and where they stand.
//!
//! They're in the world database, as two tables like those of NPCs:
//! `monster_definitions` and `monster_placements`. The server reads them once, so
//! changes need a restart. What happens to a monster is only in memory: see
//! `world::monsters`.
//!
//! TODO: They only stand still so far. How they look is one setup in one color:
//! many of retail's also had other textures and body parts, or held something.

use serde::Deserialize;

use crate::movement::Position;
use crate::npcs::{
    ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, MAX_CLASS, MAX_NAME_LENGTH, PLACEMENTS,
    is_readable, table, table_name,
};

/// The most health that a monster can have. In the captures from WintersEbb, it's
/// far less than this.
const MAX_HEALTH: u32 = 1_000_000;
/// The biggest that a monster can be, compared to its setup.
const MAX_SCALE: f32 = 10.0;
/// The most that damage can be multiplied by.
const MAX_RESISTANCE: f32 = 10.0;

/// A monster as it's stored: a row of `monster_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MonsterRecord {
    /// The object's ID, which clients name it by. It's one of those for NPCs, but
    /// no NPC can have the same.
    pub id: u32,
    /// Which definition it has.
    pub class: u32,
    pub name: String,
    /// `CreatureType`
    pub kind: u32,
    pub level: u32,
    pub health: u32,
    /// How good it is at evading melee attacks, attributes included.
    pub melee_defense: u32,
    /// What protects it from bludgeoning, which bare hands do.
    ///
    /// TODO: In ACE and probably in retail, each part of the body has its own.
    pub bludgeon_armor: u32,
    /// What bludgeoning damage is multiplied by.
    pub bludgeon_resistance: f32,
    /// What the client shows when the monster is selected, without the 0x06000000
    /// that such IDs start with.
    pub icon: u32,
    /// Its body, how that moves and sounds, and the effects that it can have.
    pub setup: u32,
    pub motions: u32,
    pub sounds: u32,
    pub effects: u32,
    /// How big it is, compared to its setup.
    pub scale: f32,
    /// The palette that its setup has, and the one to use instead. 0 for a
    /// monster in its setup's own colors.
    pub base_palette: u32,
    pub palette: u32,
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

/// A monster that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Monster {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) name: String,
    pub(crate) kind: u32,
    pub(crate) level: u32,
    pub(crate) max_health: u32,
    pub(crate) melee_defense: u32,
    pub(crate) bludgeon_armor: u32,
    pub(crate) bludgeon_resistance: f32,
    pub(crate) icon: u32,
    pub(crate) setup: u32,
    pub(crate) motions: u32,
    pub(crate) sounds: u32,
    pub(crate) effects: u32,
    pub(crate) scale: f32,
    /// The setup's palette, and the one to use instead.
    pub(crate) colors: Option<[u32; 2]>,
    pub(crate) position: Position,
}

impl MonsterRecord {
    /// `None` if clients couldn't be told about it, or it couldn't live.
    pub(crate) fn monster(self) -> Option<Monster> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        let fits = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id)
            && self.class <= MAX_CLASS
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && is_readable(&self.name)
            && (1..=MAX_HEALTH).contains(&self.health)
            && (0.0..=MAX_RESISTANCE).contains(&self.bludgeon_resistance)
            && self.scale > 0.0
            && self.scale <= MAX_SCALE;
        let colors = [self.base_palette, self.palette];
        fits.then(|| Monster {
            id: self.id,
            class: self.class,
            name: self.name,
            kind: self.kind,
            level: self.level,
            max_health: self.health,
            melee_defense: self.melee_defense,
            bludgeon_armor: self.bludgeon_armor,
            bludgeon_resistance: self.bludgeon_resistance,
            icon: self.icon,
            setup: self.setup,
            motions: self.motions,
            sounds: self.sounds,
            effects: self.effects,
            scale: self.scale,
            colors: (!colors.contains(&0)).then_some(colors),
            position,
        })
    }
}

/// TODO: These are temporary, until there's data for real ones. They stand a few
/// steps from where new characters arrive in Holtburg, facing that. What they're
/// like is from retail captures. How well they defend themselves is from ACE World
/// 0.9.296, with the armor of an average part of the body.
pub fn temporary() -> [MonsterRecord; 2] {
    let drudge = MonsterRecord {
        id: 0x7EDE_E100,
        class: 7,
        name: "Drudge Skulker".into(),
        kind: 3, // Drudge
        level: 8,
        health: 42,
        melee_defense: 72,
        bludgeon_armor: 6,
        bludgeon_resistance: 0.66,
        icon: 0x1035,
        setup: 0x0200_07DD,
        motions: 0x0900_0008,
        sounds: 0x2000_0007,
        effects: 0x3400_001A,
        scale: 0.95,
        base_palette: 0x0400_0F6C,
        palette: 0x0400_0F71,
        cell: 0xA9B4_0019,
        x: 94.0,
        y: 17.0,
        z: 94.005,
        qw: 0.385027,
        qz: 0.922905,
    };
    let rat = MonsterRecord {
        id: 0x7EDE_E101,
        class: 4131,
        name: "Tan Rat".into(),
        kind: 10, // Rat
        level: 8,
        health: 15,
        melee_defense: 33,
        bludgeon_armor: 4,
        bludgeon_resistance: 1.6,
        icon: 0x103B,
        setup: 0x0200_003D,
        motions: 0x0900_000E,
        sounds: 0x2000_000F,
        effects: 0x3400_0023,
        scale: 2.5,
        base_palette: 0x0400_01B4,
        palette: 0x0400_0AEE,
        x: 75.0,
        y: 16.0,
        qw: 0.384875,
        qz: -0.922969,
        ..drudge.clone()
    };
    [drudge, rat]
}

/// The columns of `monster_definitions`, apart from `temporary`.
const DEFINITIONS: [(&str, Column); 16] = [
    ("class", CLASS),
    ("name", Column::Name),
    ("kind", ANY),
    ("level", ANY),
    ("health", Column::Number(1, MAX_HEALTH)),
    ("melee_defense", ANY),
    ("bludgeon_armor", ANY),
    (
        "bludgeon_resistance",
        Column::Real(0, MAX_RESISTANCE as i32),
    ),
    ("icon", ANY),
    ("setup", ANY),
    ("motions", ANY),
    ("sounds", ANY),
    ("effects", ANY),
    ("scale", Column::Real(0, MAX_SCALE as i32)),
    ("base_palette", ANY),
    ("palette", ANY),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let monsters = temporary();
    let definitions = monsters.each_ref().map(|monster| {
        let name = monster.name.replace('\'', "''");
        let looks = [
            monster.icon,
            monster.setup,
            monster.motions,
            monster.sounds,
            monster.effects,
        ];
        format!(
            "{}, '{name}', {}, {}, {}, {}, {}, {:?}, {}, {:?}, {}, {}",
            monster.class,
            monster.kind,
            monster.level,
            monster.health,
            monster.melee_defense,
            monster.bludgeon_armor,
            monster.bludgeon_resistance,
            looks.map(|id| id.to_string()).join(", "),
            monster.scale,
            monster.base_palette,
            monster.palette,
        )
    });
    let placements = monsters.each_ref().map(|monster| {
        let place = [monster.x, monster.y, monster.z, monster.qw, monster.qz];
        let place = place.map(|number| format!("{number:?}")).join(", ");
        format!(
            "{}, {}, {}, {place}",
            monster.id, monster.class, monster.cell
        )
    });
    let definitions = table(
        &table_name(prefix, "monster_definitions"),
        &DEFINITIONS,
        1,
        &definitions,
    );
    let placements = table(
        &table_name(prefix, "monster_placements"),
        &PLACEMENTS,
        1,
        &placements,
    );
    format!("{definitions} {placements}")
}

/// Selects `monster`: a `MonsterRecord` as JSON. Leaves out placements of a class
/// that has no definition.
pub fn list(prefix: Option<&str>) -> String {
    let [definitions, placements] =
        ["monster_definitions", "monster_placements"].map(|name| table_name(prefix, name));
    let of_placement = PLACEMENTS.iter().map(|(name, _)| ("p", *name));
    let of_definition = DEFINITIONS[1..].iter().map(|(name, _)| ("d", *name));
    let fields: Vec<String> = of_placement
        .chain(of_definition)
        .map(|(table, name)| format!("'{name}', {table}.{name}"))
        .collect();
    let fields = fields.join(", ");
    format!(
        "SELECT json_object({fields}) AS monster FROM {placements} p JOIN {definitions} d ON d.class = p.class ORDER BY p.id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temporary_monsters_are_in_sight_of_where_players_start_but_not_in_reach() {
        for record in temporary() {
            let monster = record.monster().unwrap();
            assert_eq!(monster.position.cell, Position::HOLTBURG.cell);
            assert!(!Position::HOLTBURG.can_reach(&monster.position));
            assert!(Position::HOLTBURG.can_see(&monster.position, false));
        }
    }

    #[test]
    fn clients_are_not_told_about_monsters_that_would_confuse_them() {
        let [good, _] = temporary();
        assert!(good.clone().monster().is_some());
        let changes: [fn(&mut MonsterRecord); 15] = [
            |monster| monster.id = 0x5000_0001, // A player's
            |monster| monster.id = 0x7F00_0000, // For what vendors sell
            |monster| monster.id = 0x8000_0000, // An item's
            |monster| monster.class = MAX_CLASS + 1,
            |monster| monster.name = String::new(),
            |monster| monster.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |monster| monster.name = "日本".into(), // Clients can't show it
            |monster| monster.health = 0,
            |monster| monster.health = MAX_HEALTH + 1,
            |monster| monster.bludgeon_resistance = -1.0,
            |monster| monster.bludgeon_resistance = f32::NAN,
            |monster| monster.scale = 0.0,
            |monster| monster.scale = f32::NAN,
            |monster| monster.scale = MAX_SCALE + 1.0,
            |monster| monster.x = 193.0, // Outside of the landblock
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut monster = good.clone();
            change(&mut monster);
            assert_eq!(monster.monster(), None, "change {i}");
        }
    }
}
