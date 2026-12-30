//! Chests: what they hold, and who can open them.
//!
//! Those with a lock always have the same in them. Some have none, and fill up with random
//! treasure again after someone took something. Those in houses have no lock either, and
//! keep what players put in: nobody but the players may ever change that.
//!
//! They're fixtures, and in the world database too: `chests` has the lock of each class,
//! `chest_contents` what's in one, and `chest_refills` the treasure type of those without a
//! lock, see `treasure`. See `world::chests` for who opens them.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;

use crate::fixtures::FixtureRecord;
use crate::items::definitions::Definition;
use crate::items::{GLASS_SPHERULE, NewItem};
use crate::npcs::{ANY, CLASS, Column, table, table_name};
use crate::treasure::{self, AllDetails, TreasureRecord};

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
/// The same for the chest in the Asuger Temple.
pub(crate) const STORAGE_LOCK: &str = "keyregicide1";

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

/// What makes a fixture a chest without a lock, as it's stored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RefillRecord {
    /// The number of its treasure type.
    pub treasure: u32,
    /// How often it's filled again, in seconds, if someone took something since the last time.
    pub every: u32,
    /// What the mundane part of its treasure can be.
    pub mundane: TreasureRecord,
    /// The same for the plain items.
    pub plain: TreasureRecord,
    /// The same for the magic items.
    pub magic: TreasureRecord,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Chest {
    Treasure(Treasure),
    Refilling(Refill),
    Storage {
        /// Where it stands: see `ownership` for who may use it. Nobody may if it isn't in
        /// a house.
        house: Option<u32>,
    },
}

impl Chest {
    pub(crate) fn capacity(&self) -> Capacity {
        match self {
            Self::Treasure(_) | Self::Refilling(_) => TREASURE,
            Self::Storage { .. } => STORAGE,
        }
    }

    pub(crate) fn treasure(&self) -> Option<&Treasure> {
        match self {
            Self::Treasure(treasure) => Some(treasure),
            Self::Refilling(_) | Self::Storage { .. } => None,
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

/// A chest without a lock, which fills up with random treasure.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Refill {
    every: u32,
    parts: [treasure::Treasure; 3],
}

impl Refill {
    /// What it gets when it's filled. `roll` gives numbers from 0 to 1, without 1.
    pub(crate) fn roll(&self, mut roll: impl FnMut() -> f64) -> Vec<NewItem> {
        let things = self.parts.iter().flat_map(|part| part.roll(&mut roll));
        things.map(|(item, _)| item).collect()
    }

    /// Whether its clock moved on between these two moments, in seconds. The host can have
    /// set its own clock back in the meantime.
    pub(crate) fn is_due(&self, since: f64, now: f64) -> bool {
        let turn = |at: f64| (at / f64::from(self.every)).floor();
        turn(since) != turn(now)
    }
}

impl RefillRecord {
    /// Every item that it can have.
    pub(crate) fn items(&self) -> impl Iterator<Item = u32> {
        let parts = [&self.mundane, &self.plain, &self.magic];
        let items = parts.into_iter().flat_map(|part| &part.items);
        items.map(|it| it.item)
    }

    /// `None` if it makes no sense.
    pub(crate) fn refill(
        self,
        definitions: &HashMap<u32, Arc<Definition>>,
        details: &AllDetails,
    ) -> Option<Refill> {
        let mut parts = [
            self.mundane.treasure()?,
            self.plain.treasure()?,
            self.magic.magic()?,
        ];
        for part in &mut parts {
            part.weigh(definitions, details);
        }
        (self.every > 0).then_some(Refill {
            every: self.every,
            parts,
        })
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

/// The chest in the Asuger Temple. What's in it is from the captures, and that this is always
/// so is ACE World's, as is how hard its lock is.
pub(crate) fn temporary_storage() -> ChestRecord {
    ChestRecord {
        lock: STORAGE_LOCK.into(),
        resistance: 9999,
        contents: vec![ContentRecord {
            item: GLASS_SPHERULE,
            amount: 1,
        }],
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

/// The chest in the Cave of Alabree. Of the four that retail had there, players opened this one
/// most often in the captures.
///
/// How often it's filled is ACE World's `RegenerationInterval`, which fits the captures: see
/// `world::chests`. The treasure type there is 457. It has the same lists as 459, but is of tier 2.
/// In 78 chests of the three classes with that type, there were always as many things, of the same
/// kinds, as those lists say.
///
/// TODO: Tier 2. Retail's had some better things: Gifted Healing Kits, Good Lockpicks, Iron
/// Peas, up to 107 pyreals, and items with a workmanship of 2 to 6.
pub(crate) fn temporary_refill() -> RefillRecord {
    const TYPE: u32 = 459;
    RefillRecord {
        treasure: TYPE,
        every: 600,
        mundane: treasure::mundane(TYPE),
        plain: treasure::plain(TYPE),
        magic: treasure::magic(TYPE),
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
const REFILLS: [(&str, Column); 3] = [
    ("class", CLASS),
    ("treasure", Column::Number(1, u32::MAX)),
    ("every", Column::Number(1, u32::MAX)),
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
    let refills = fixtures
        .iter()
        .filter_map(|it| Some((it.class, it.refill.as_ref()?)));
    let refills = refills.map(|(class, it)| format!("{class}, {}, {}", it.treasure, it.every));
    let refills: Vec<_> = refills.collect();
    [
        table(&table_name(prefix, "chests"), &CHESTS, 1, &chests),
        table(
            &table_name(prefix, "chest_contents"),
            &CONTENTS,
            2,
            &contents,
        ),
        table(&table_name(prefix, "chest_refills"), &REFILLS, 1, &refills),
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

/// The same for the `RefillRecord`.
pub(crate) fn select_refill(prefix: Option<&str>, class: &str) -> String {
    let refills = table_name(prefix, "chest_refills");
    let [mundane, plain, magic] =
        ["mundane", "plain", "magic"].map(|part| treasure::part_of(prefix, "f.treasure", part));
    format!(
        "json((SELECT json_object('treasure', f.treasure, 'every', f.every, 'mundane', {mundane}, 'plain', {plain}, 'magic', {magic}) FROM {refills} f WHERE f.class = {class}))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions;

    #[test]
    fn a_chest_that_fills_up_needs_treasure_and_a_time() {
        let items = definitions::by_class(definitions::temporary());
        let refill = |record: RefillRecord| record.refill(&items, &AllDetails::new());
        let good = refill(temporary_refill()).unwrap();
        for (since, now, is_due) in [
            (600.0, 1199.9, false),
            (1199.9, 1200.0, true),
            (600.0, 100_000.0, true),
            (1200.0, 1199.0, true), // The host set its clock back.
        ] {
            assert_eq!(good.is_due(since, now), is_due, "{since} to {now}");
        }
        let changes: [fn(&mut RefillRecord); 4] = [
            |it| it.every = 0,
            |it| it.mundane = TreasureRecord::default(),
            |it| it.plain.amounts[0].chance = 2.0,
            |it| it.magic.kinds.clear(),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = temporary_refill();
            change(&mut bad);
            assert_eq!(refill(bad), None, "change {i}");
        }
    }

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
