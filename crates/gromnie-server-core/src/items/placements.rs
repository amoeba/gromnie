//! Items that the world has in a certain place, for anyone who comes there. After
//! someone takes one, another one appears there.
//!
//! The table `item_placements` in the world database has them. The server reads
//! them once, so changes need a restart. The items themselves are like any others on
//! the ground, except that they don't disappear: see `world::ground`.
//!
//! If the item's definition names a quest, whoever takes it here gets a stamp for
//! that, and has to wait until they can take the next one: see `stamps`. That's
//! only about items that the world has, not those that someone dropped, as in ACE.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;

use super::Definition;
use super::store::table as table_name;
use crate::movement::Position;
use crate::npcs::{ANY, Column, LENGTH, table};
use crate::stamps;

/// A row of `item_placements`, with the wait of the item's quest.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlacementRecord {
    pub id: u32,
    /// Which definition the item has.
    pub class: u32,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
    /// How many seconds after someone took it another one appears.
    pub respawn: u32,
    /// How many seconds a character has to wait after they took one. `None` if the
    /// item has no quest, or an unknown one.
    pub min_delta: Option<u32>,
}

/// An item that the world has in a certain place.
#[derive(Debug, PartialEq)]
pub(crate) struct Placement {
    pub(crate) definition: Arc<Definition>,
    pub(crate) position: Position,
    pub(crate) respawn: u32,
    pub(crate) quest: Option<PlacedQuest>,
}

/// What someone who takes it did, and how long they have to wait.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlacedQuest {
    pub(crate) name: String,
    pub(crate) wait: u32,
}

impl PlacementRecord {
    /// `None` if it makes no sense. That includes an item of an unknown quest, which
    /// everyone could take without waiting.
    pub(crate) fn placement(
        &self,
        definitions: &HashMap<u32, Arc<Definition>>,
    ) -> Option<Placement> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        let definition = definitions.get(&self.class)?.clone();
        let quest = match &definition.quest {
            Some(name) => Some(PlacedQuest {
                name: name.clone(),
                wait: self.min_delta?,
            }),
            None => None,
        };
        Some(Placement {
            definition,
            position,
            respawn: self.respawn,
            quest,
        })
    }
}

/// Brogord's Axe, and Letter to Ryndya.
///
/// TODO: These are temporary. In retail, both were in the Cave of Alabree near
/// Holtburg, at 0x0162018C (89.5741, -162.328, 6) and 0x0162013D (32.8556, -152.551,
/// 6.079). Nobody can get there yet, so they lie a few steps from where
/// new characters start in Holtburg. They came back 25 seconds after someone took them.
pub fn temporary() -> [PlacementRecord; 2] {
    let axe = PlacementRecord {
        id: 1,
        class: 5027,
        cell: 0xA9B4_0019,
        x: 87.0,
        y: 8.1,
        z: 94.005,
        qw: 0.917711,
        qz: -0.397248,
        respawn: 25,
        min_delta: stamps::temporary_wait(stamps::AXE_QUEST),
    };
    let letter = PlacementRecord {
        id: 2,
        class: 30492,
        y: 6.1,
        qw: 0.408488,
        qz: -0.912764,
        min_delta: stamps::temporary_wait(stamps::LETTER_QUEST),
        ..axe.clone()
    };
    [axe, letter]
}

/// The columns of `item_placements`, apart from `temporary`.
const COLUMNS: [(&str, Column); 9] = [
    ("id", ANY),
    ("class", ANY),
    ("cell", ANY),
    ("x", LENGTH),
    ("y", LENGTH),
    ("z", LENGTH),
    ("qw", LENGTH),
    ("qz", LENGTH),
    ("respawn", Column::Number(1, u32::MAX)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let rows = temporary().map(|item| {
        let place = [item.x, item.y, item.z, item.qw, item.qz];
        let place = place.map(|number| format!("{number:?}")).join(", ");
        format!(
            "{}, {}, {}, {place}, {}",
            item.id, item.class, item.cell, item.respawn
        )
    });
    table(&table_name(prefix, "item_placements"), &COLUMNS, 1, &rows)
}

/// Selects `placement`: a `PlacementRecord` as JSON.
pub fn list(prefix: Option<&str>) -> String {
    let [placements, items, quests] = ["item_placements", "item_definitions", "quest_definitions"]
        .map(|name| table_name(prefix, name));
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', p.{name}"));
    let fields = fields.join(", ");
    format!(
        "SELECT json_object({fields}, 'min_delta', q.min_delta) AS placement FROM {placements} p LEFT JOIN {items} i ON i.class = p.class LEFT JOIN {quests} q ON q.name = i.quest ORDER BY p.id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{by_class, temporary as definitions};

    #[test]
    fn the_temporary_items_are_in_sight_of_new_characters() {
        let definitions = by_class(definitions().into());
        for record in temporary() {
            let placement = record.placement(&definitions).unwrap();
            assert_eq!(placement.position.cell, Position::HOLTBURG.cell);
            assert!(Position::HOLTBURG.can_see(&placement.position, false));
            assert_eq!(placement.quest.unwrap().wait, 72_000);
        }
    }

    #[test]
    fn items_without_a_quest_need_no_wait() {
        let definitions = by_class(definitions().into());
        let [axe, _] = temporary();
        let apple = PlacementRecord {
            class: 258,
            min_delta: None,
            ..axe
        };
        assert_eq!(apple.placement(&definitions).unwrap().quest, None);
    }
}
