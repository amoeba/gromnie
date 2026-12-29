//! Chests: what they hold, and who can open them.
//!
//! Those with a lock always have the same in them. Those in houses have no lock, and
//! keep what players put in: nobody but the players may ever change that.
//!
//! They're fixtures, and in the world database too: `chests` has the lock of each class,
//! and `chest_contents` what's in one. See `world::chests` for who opens them.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;

use crate::fixtures::FixtureRecord;
use crate::items::NewItem;
use crate::items::definitions::Definition;
use crate::npcs::{ANY, CLASS, Column, table, table_name};

/// How many items and packs fit into a chest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capacity {
    pub items: u8,
    pub packs: u8,
}

/// What retail said to clients about the chest in Holtburg.
const TREASURE: Capacity = Capacity {
    items: 120,
    packs: 10,
};
/// The same for those in houses. In the captures, none of them had more in it.
const STORAGE: Capacity = Capacity {
    items: 26,
    packs: 1,
};

/// What the key for the Pathwardens' chests has to be for. It's ACE's name.
pub(crate) const PATHWARDEN_LOCK: &str = "pathwardenchestkey";

/// What makes a fixture a chest, as it's stored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ChestRecord {
    /// It opens with keys for the same, see `Definition::unlocks`, or with a lockpick. It always
    /// locks again.
    pub lock: String,
    /// How hard it is to pick the lock.
    pub resistance: u32,
    /// In the order in which the client is told.
    pub contents: Vec<ContentRecord>,
}

/// Something that's in a chest whenever someone unlocks it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ContentRecord {
    /// The class of the item.
    pub item: u32,
    pub amount: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Chest {
    Treasure(Treasure),
    Storage {
        /// Where it stands: see `ownership` for who may use it. Nobody may if it isn't in
        /// a house.
        house: Option<u32>,
    },
}

impl Chest {
    pub(crate) fn capacity(&self) -> Capacity {
        match self {
            Self::Treasure(_) => TREASURE,
            Self::Storage { .. } => STORAGE,
        }
    }

    pub(crate) fn treasure(&self) -> Option<&Treasure> {
        match self {
            Self::Treasure(treasure) => Some(treasure),
            Self::Storage { .. } => None,
        }
    }
}

/// A chest that has the same in it whenever someone unlocks it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Treasure {
    lock: String,
    pub(crate) resistance: u32,
    pub(crate) contents: Vec<NewItem>,
}

impl Treasure {
    /// Whether a key for this fits, as in ACE.
    pub(crate) fn opens_with(&self, key: &str) -> bool {
        self.lock.eq_ignore_ascii_case(key)
    }
}

impl ChestRecord {
    /// `None` if it has no lock, or if what's in it isn't in `definitions` or doesn't fit.
    pub(crate) fn chest(self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Treasure> {
        let contents = self.contents.iter().map(|it| {
            let definition = definitions.get(&it.item)?;
            let amount = u16::try_from(it.amount).ok()?;
            let fits = (1..=definition.max_stack).contains(&amount);
            fits.then_some(NewItem::new(it.item, amount))
        });
        let contents: Vec<_> = contents.collect::<Option<_>>()?;
        let fits = !self.lock.is_empty() && contents.len() <= TREASURE.items.into();
        fits.then_some(Treasure {
            lock: self.lock,
            resistance: self.resistance,
            contents,
        })
    }
}

/// The chest beside Pathwarden Thorolf. Every time that it was opened in the captures, it
/// had all of this.
pub(crate) fn temporary() -> ChestRecord {
    let one = |item| ContentRecord { item, amount: 1 };
    ChestRecord {
        lock: PATHWARDEN_LOCK.into(),
        resistance: 9999,
        contents: vec![
            one(33597), // Hauberk
            one(33601), // Leggings
            one(33605), // Sollerets
            one(33606), // Gauntlets
            one(33607), // Helm
            one(4616),  // Great Mana Charge
            one(40439), // Robe
            one(41513), // Trinket
        ],
    }
}

/// The sarcophagus in the Holtburg Dungeon. No key is for that name, which is ACE's.
///
/// TODO: Retail filled it with random treasure. This is what was in it one time in the captures.
pub(crate) fn temporary_sarcophagus() -> ChestRecord {
    ChestRecord {
        lock: "nokey".into(),
        resistance: 20,
        contents: vec![
            ContentRecord {
                item: 273, // Pyreal
                amount: 19,
            },
            ContentRecord {
                item: 2596, // Doublet
                amount: 1,
            },
        ],
    }
}

const CHESTS: [(&str, Column); 3] = [
    ("class", CLASS),
    ("lock", Column::Name),
    ("resistance", ANY),
];
const CONTENTS: [(&str, Column); 4] = [
    ("class", CLASS),
    ("place", ANY),
    ("item", CLASS),
    ("amount", Column::Number(1, u16::MAX as u32)),
];

pub(crate) fn schema(prefix: Option<&str>, fixtures: &[FixtureRecord]) -> String {
    let (mut chests, mut contents) = (Vec::new(), Vec::new());
    for (class, chest) in fixtures
        .iter()
        .filter_map(|it| Some((it.class, it.chest.as_ref()?)))
    {
        let lock = chest.lock.replace('\'', "''");
        let row = format!("{class}, '{lock}', {}", chest.resistance);
        if chests.contains(&row) {
            continue;
        }
        chests.push(row);
        let items = chest.contents.iter().enumerate();
        contents.extend(
            items.map(|(place, it)| format!("{class}, {place}, {}, {}", it.item, it.amount)),
        );
    }
    [
        table(&table_name(prefix, "chests"), &CHESTS, 1, &chests),
        table(
            &table_name(prefix, "chest_contents"),
            &CONTENTS,
            2,
            &contents,
        ),
    ]
    .join(" ")
}

/// An expression: the `ChestRecord` of the class `class`, as JSON, or null.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let [chests, contents] = ["chests", "chest_contents"].map(|name| table_name(prefix, name));
    format!(
        "json((SELECT json_object('lock', lock, 'resistance', resistance, 'contents', json((SELECT json_group_array(json_object('item', item, 'amount', amount)) FROM (SELECT item, amount FROM {contents} WHERE class = {class} ORDER BY place)))) FROM {chests} WHERE class = {class}))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions;

    #[test]
    fn a_chest_needs_a_lock_and_known_items() {
        let items = definitions::by_class(definitions::temporary());
        let chest = temporary().chest(&items).unwrap();
        assert_eq!(chest.contents.len(), 8);
        assert!(chest.opens_with("PathwardenChestKey"));
        assert!(!chest.opens_with(""));
        let changes: [fn(&mut ChestRecord); 5] = [
            |it| it.lock = String::new(),
            |it| it.contents[0].item = 1,
            |it| it.contents[0].amount = 0,
            |it| it.contents[0].amount = 2, // More than a stack
            |it| it.contents = vec![it.contents[0].clone(); 121],
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = temporary();
            change(&mut bad);
            assert_eq!(bad.chest(&items), None, "change {i}");
        }
    }
}
