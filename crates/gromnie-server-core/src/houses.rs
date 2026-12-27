//! Houses: which there are, and what they cost.
//!
//! In the world database, `houses` says which house a crystal sells. Crystals of
//! the same class sell on the same terms: `house_terms` and `house_costs`. See
//! `fixtures` for where the crystals and the houses are.
//!
//! `house_objects` says which object stands for which house, and where those go who
//! have to leave it. `house_cells` has the cells that belong to it: its rooms and its
//! yard. See `ownership` for who owns them.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::HouseType;
use serde::Deserialize;

use crate::fixtures::FixtureRecord;
use crate::items::definitions::Definition;
use crate::movement::Position;
use crate::npcs::{ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, LENGTH, table, table_name};

/// The crystals of cottages that cost an Iron Heart.
pub(crate) const CRYSTAL_CLASS: u32 = 11711;

/// The house that a crystal sells, as it's stored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct HouseRecord {
    /// Retail's number for the house.
    pub number: u32,
    /// `HouseType`
    pub kind: u32,
    /// The level that a buyer needs.
    pub min_level: u32,
    /// In the order in which the client shows them.
    pub costs: Vec<CostRecord>,
}

/// Something that has to be paid for a house.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CostRecord {
    /// 0 for buying the house, 1 for its rent.
    pub rent: u32,
    /// The class of the item.
    pub item: u32,
    pub amount: u32,
}

/// The house that an object stands for, as it's stored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct GroundsRecord {
    /// As in `HouseRecord::number`.
    pub house: u32,
    /// Those that the client's data reserves for the house: only its owner and guests
    /// can go in. Outdoors, a cell is 24 m wide.
    pub cells: Vec<u32>,
    /// Where others go who are in there, in the same way as a fixture's place.
    pub cell: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub qw: f32,
    pub qz: f32,
}

/// What belongs to a house.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grounds {
    pub(crate) house: u32,
    pub(crate) cells: Vec<u32>,
    pub(crate) exit: Position,
}

impl GroundsRecord {
    /// `None` if nobody could go to the place outside, or if it's inside.
    pub(crate) fn grounds(self) -> Option<Grounds> {
        let turn = [self.qw, 0.0, 0.0, self.qz];
        let exit = Position::new(self.cell, [self.x, self.y, self.z], turn)?;
        let is_outside = !self.cells.contains(&exit.cell);
        is_outside.then_some(Grounds {
            house: self.house,
            cells: self.cells,
            exit,
        })
    }
}

/// What a crystal sells, and for what.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Offer {
    pub(crate) number: u32,
    pub(crate) kind: HouseType,
    pub(crate) min_level: u32,
    pub(crate) price: Vec<Cost>,
    /// For `ownership::PERIOD`.
    ///
    /// TODO: villas and mansions also took Writs of Refuge.
    pub(crate) rent: Cost,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cost {
    pub(crate) item: u32,
    pub(crate) amount: u32,
    pub(crate) name: String,
    pub(crate) plural: Option<String>,
}

impl HouseRecord {
    /// `None` if there's no such kind of house, if it costs something that isn't in
    /// `definitions`, or if its rent isn't exactly one kind of item.
    pub(crate) fn offer(self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Offer> {
        let costs = |rent| -> Option<Vec<Cost>> {
            let costs = self.costs.iter().filter(|cost| cost.rent == rent);
            let costs = costs.map(|cost| {
                let definition = definitions.get(&cost.item)?;
                Some(Cost {
                    item: cost.item,
                    amount: cost.amount,
                    name: definition.name.clone(),
                    plural: definition.plural.clone(),
                })
            });
            costs.collect()
        };
        let [rent] = <[Cost; 1]>::try_from(costs(1)?).ok()?;
        Some(Offer {
            number: self.number,
            kind: HouseType::try_from(self.kind).ok()?,
            min_level: self.min_level,
            price: costs(0)?,
            rent,
        })
    }
}

/// What all crystals of `CRYSTAL_CLASS` asked for in retail.
pub(crate) fn temporary(number: u32) -> HouseRecord {
    let cost = |rent, item, amount| CostRecord { rent, item, amount };
    HouseRecord {
        number,
        kind: HouseType::Cottage as u32,
        min_level: 20,
        costs: vec![
            cost(0, 273, 300_000), // Pyreals
            cost(0, 11710, 1),     // Writ of Refuge
            cost(0, 3672, 1),      // Iron Heart
            cost(1, 273, 30_000),
        ],
    }
}

/// What belongs to one of Evensong Settlement's cottages.
///
/// The cells are those that the last client's `client_cell_1.dat` reserves for each: the
/// table of landblock 0xB2B3 for the yards, and the rooms' own entries. The place
/// outside is that of the settlement's boot spot in ACE-World-Database, 0x7B2B30AA. In
/// Verdantine's captures, someone was put on the boot spot of their landblock.
pub(crate) fn temporary_grounds(number: u32) -> GroundsRecord {
    let (yard, first, last) = match number {
        127 => (0x0B, 0x130, 0x137),
        128 => (0x0D, 0x138, 0x13E),
        129 => (0x0F, 0x100, 0x108),
        130 => (0x1F, 0x109, 0x111),
        131 => (0x2F, 0x112, 0x118),
        132 => (0x2D, 0x119, 0x11F),
        133 => (0x2B, 0x120, 0x126),
        134 => (0x1B, 0x127, 0x12F),
        _ => unreachable!("there's no such cottage"),
    };
    let cells = std::iter::once(yard).chain(first..=last);
    GroundsRecord {
        house: number,
        cells: cells.map(|cell| 0xB2B3_0000 | cell).collect(),
        cell: 0xB2B3_001D,
        x: 76.5724,
        y: 118.478,
        z: 116.079,
        qw: 0.976042,
        qz: 0.217582,
    }
}

// The columns of the tables, apart from `temporary`.
const HOUSES: [(&str, Column); 2] = [
    ("crystal", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("number", ANY),
];
const OBJECTS: [(&str, Column); 8] = [
    ("object", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("house", ANY),
    ("cell", ANY),
    ("x", LENGTH),
    ("y", LENGTH),
    ("z", LENGTH),
    ("qw", LENGTH),
    ("qz", LENGTH),
];
const CELLS: [(&str, Column); 2] = [
    ("cell", ANY),
    ("object", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
];
const TERMS: [(&str, Column); 3] = [
    ("class", CLASS),
    (
        "kind",
        Column::Number(HouseType::Cottage as u32, HouseType::Apartment as u32),
    ),
    ("min_level", ANY),
];
const COSTS: [(&str, Column); 5] = [
    ("class", CLASS),
    ("rent", Column::Number(0, 1)),
    ("place", ANY),
    ("item", CLASS),
    ("amount", Column::Number(1, u32::MAX)),
];

pub(crate) fn schema(prefix: Option<&str>, fixtures: &[FixtureRecord]) -> String {
    let houses = fixtures
        .iter()
        .filter_map(|it| it.house.as_ref().map(|house| (it, house)));
    let (mut numbers, mut terms, mut costs) = (Vec::new(), Vec::new(), Vec::new());
    for (crystal, house) in houses {
        numbers.push(format!("{}, {}", crystal.id, house.number));
        let class = crystal.class;
        let row = format!("{class}, {}, {}", house.kind, house.min_level);
        if terms.contains(&row) {
            continue;
        }
        terms.push(row);
        for (place, cost) in house.costs.iter().enumerate() {
            let CostRecord { rent, item, amount } = cost;
            costs.push(format!("{class}, {rent}, {place}, {item}, {amount}"));
        }
    }
    let grounds = fixtures
        .iter()
        .filter_map(|it| Some((it.id, it.grounds.as_ref()?)));
    let (mut objects, mut cells) = (Vec::new(), Vec::new());
    for (id, it) in grounds {
        let place = [it.x, it.y, it.z, it.qw, it.qz].map(|number| format!("{number:?}"));
        objects.push(format!(
            "{id}, {}, {}, {}",
            it.house,
            it.cell,
            place.join(", ")
        ));
        cells.extend(it.cells.iter().map(|cell| format!("{cell}, {id}")));
    }
    [
        table(&table_name(prefix, "house_objects"), &OBJECTS, 1, &objects),
        table(&table_name(prefix, "house_cells"), &CELLS, 1, &cells),
        table(&table_name(prefix, "houses"), &HOUSES, 1, &numbers),
        table(&table_name(prefix, "house_terms"), &TERMS, 1, &terms),
        table(&table_name(prefix, "house_costs"), &COSTS, 3, &costs),
    ]
    .join(" ")
}

/// An expression: the `GroundsRecord` of the object with the ID `id`, as JSON, or null.
pub(crate) fn select_grounds(prefix: Option<&str>, id: &str) -> String {
    let [objects, cells] = ["house_objects", "house_cells"].map(|name| table_name(prefix, name));
    let fields = OBJECTS[1..].iter();
    let fields: Vec<_> = fields
        .map(|(name, _)| format!("'{name}', {name}"))
        .collect();
    let fields = fields.join(", ");
    format!(
        "json((SELECT json_object({fields}, 'cells', json((SELECT json_group_array(cell) FROM (SELECT cell FROM {cells} WHERE object = {id} ORDER BY cell)))) FROM {objects} WHERE object = {id}))"
    )
}

/// An expression: the `HouseRecord` of the crystal with the ID `id` and the class
/// `class`, as JSON, or null.
pub(crate) fn select(prefix: Option<&str>, id: &str, class: &str) -> String {
    let [houses, terms, costs] =
        ["houses", "house_terms", "house_costs"].map(|name| table_name(prefix, name));
    format!(
        "json((SELECT json_object('number', h.number, 'kind', t.kind, 'min_level', t.min_level, 'costs', json((SELECT json_group_array(json_object('rent', rent, 'item', item, 'amount', amount)) FROM (SELECT rent, item, amount FROM {costs} WHERE class = {class} ORDER BY rent, place)))) FROM {houses} h JOIN {terms} t ON t.class = {class} WHERE h.crystal = {id}))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions;

    #[test]
    fn people_can_only_leave_to_a_place_outside() {
        let known = temporary_grounds(130);
        assert_eq!(known.clone().grounds().unwrap().house, 130);
        let mut inside = known.clone();
        inside.cells.push(inside.cell);
        assert_eq!(inside.grounds(), None);
        let nowhere = GroundsRecord { cell: 0, ..known };
        assert_eq!(nowhere.grounds(), None);
    }

    #[test]
    fn an_offer_needs_a_kind_and_known_items() {
        let items = definitions::by_class(definitions::temporary().to_vec());
        let offer = temporary(127).offer(&items).unwrap();
        assert_eq!((offer.price.len(), offer.rent.amount), (3, 30_000));
        let odd = HouseRecord {
            kind: 5,
            ..temporary(127)
        };
        assert_eq!(odd.offer(&items), None);
        let mut unknown = temporary(127);
        unknown.costs[3].item = 1;
        assert_eq!(unknown.offer(&items), None);
    }
}
