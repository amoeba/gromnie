//! Houses: which there are, and what they cost.
//!
//! In the world database, `houses` says which house a crystal sells. Crystals of
//! the same class sell on the same terms: `house_terms` and `house_costs`. See
//! `fixtures` for where the crystals and the houses are.
//!
//! `house_objects` says which object stands for which house. See `ownership` for who
//! owns them.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::HouseType;
use serde::Deserialize;

use crate::fixtures::FixtureRecord;
use crate::items::definitions::Definition;
use crate::npcs::{ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, table, table_name};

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

/// What a crystal sells, and for what.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Offer {
    pub(crate) number: u32,
    pub(crate) kind: HouseType,
    pub(crate) min_level: u32,
    pub(crate) price: Vec<Cost>,
    pub(crate) rent: Vec<Cost>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cost {
    pub(crate) item: u32,
    pub(crate) amount: u32,
    pub(crate) name: String,
    pub(crate) plural: Option<String>,
}

impl HouseRecord {
    /// `None` if there's no such kind of house, or if it costs something that
    /// isn't in `definitions`.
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
        Some(Offer {
            number: self.number,
            kind: HouseType::try_from(self.kind).ok()?,
            min_level: self.min_level,
            price: costs(0)?,
            rent: costs(1)?,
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

// The columns of the tables, apart from `temporary`.
const HOUSES: [(&str, Column); 2] = [
    ("crystal", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("number", ANY),
];
const OBJECTS: [(&str, Column); 2] = [
    ("object", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("house", ANY),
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
    let objects = fixtures
        .iter()
        .filter_map(|it| Some((it.id, it.stands_for?)));
    let objects = objects.map(|(id, number)| format!("{id}, {number}"));
    let objects: Vec<_> = objects.collect();
    [
        table(&table_name(prefix, "house_objects"), &OBJECTS, 1, &objects),
        table(&table_name(prefix, "houses"), &HOUSES, 1, &numbers),
        table(&table_name(prefix, "house_terms"), &TERMS, 1, &terms),
        table(&table_name(prefix, "house_costs"), &COSTS, 3, &costs),
    ]
    .join(" ")
}

/// An expression: the number of the house that the object with the ID `id` stands for, or
/// null.
pub(crate) fn select_number(prefix: Option<&str>, id: &str) -> String {
    let objects = table_name(prefix, "house_objects");
    format!("(SELECT house FROM {objects} WHERE object = {id})")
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
    fn an_offer_needs_a_kind_and_known_items() {
        let items = definitions::by_class(definitions::temporary().to_vec());
        let offer = temporary(127).offer(&items).unwrap();
        assert_eq!((offer.price.len(), offer.rent.len()), (3, 1));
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
