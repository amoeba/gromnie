//! How stores keep items: the SQL that both database adapters use, and the same
//! in memory.
//!
//! As in `store::shard_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use std::collections::BTreeMap;

use super::{FIRST_ITEM_ID, GiveItem, ItemRecord, LAST_ITEM_ID, MAX_PACK_ITEMS, NewItem, Stack};
use crate::store::StoreError;

pub(super) fn table(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

/// AUTOINCREMENT never uses an ID again. It starts after the highest one that
/// there ever was, so the first statement after the table adds one just before
/// the range, once, and the last takes it away. Only that one can be there, with
/// nobody as its owner. The other checks keep out rows that a store couldn't
/// read, as one of those would hide everything that its owner has.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [items, sequence] = ["items", "sqlite_sequence"].map(|name| table(prefix, name));
    let before = FIRST_ITEM_ID - 1;
    let max = u32::MAX;
    format!(
        "CREATE TABLE IF NOT EXISTS {items} (id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN {FIRST_ITEM_ID} AND {LAST_ITEM_ID} OR (id = {before} AND owner = 0)), class INTEGER NOT NULL CHECK (typeof(class) = 'integer' AND class BETWEEN 0 AND {max}), amount INTEGER NOT NULL CHECK (typeof(amount) = 'integer' AND amount BETWEEN 1 AND {max}), owner INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS {items}_by_owner ON items (owner); INSERT INTO {items} (id, class, amount, owner) SELECT {before}, 0, 1, 0 WHERE NOT EXISTS (SELECT 1 FROM {sequence} WHERE name = 'items'); DELETE FROM {items} WHERE id = {before};"
    )
}

/// Parameter: the character's ID. Selects the fields of `ItemRecord`, in their
/// order.
pub fn list_items(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!("SELECT id, class, amount FROM {items} WHERE owner = ?1 ORDER BY id")
}

/// Parameters: the character's name, in any case, the class and the amount.
/// Returns the item's `id`, or nothing if there's no such character or their
/// pack is full. Older databases can have the same name more than once; the
/// first of them counts.
pub fn give_item(prefix: Option<&str>) -> String {
    let [items, characters] = ["items", "characters"].map(|name| table(prefix, name));
    format!(
        "INSERT INTO {items} (class, amount, owner) SELECT ?2, ?3, c.id FROM {characters} c WHERE c.name = ?1 COLLATE NOCASE AND (SELECT COUNT(*) FROM {items} WHERE owner = c.id) < {MAX_PACK_ITEMS} AND NOT EXISTS (SELECT 1 FROM {characters} o WHERE o.name = c.name COLLATE NOCASE AND o.id < c.id) RETURNING id"
    )
}

/// Gives a new character their first items. This has to run in the transaction
/// that adds them, and only if it did. Parameters: account, name, and the items
/// from `new_items`.
pub fn add_starting_items(prefix: Option<&str>) -> String {
    let [items, characters] = ["items", "characters"].map(|name| table(prefix, name));
    // CROSS JOIN keeps the order of the items.
    format!(
        "INSERT INTO {items} (class, amount, owner) SELECT json_extract(n.value, '$[0]'), json_extract(n.value, '$[1]'), c.id FROM json_each(?3) n CROSS JOIN {characters} c WHERE c.account = ?1 AND c.name = ?2"
    )
}

/// As JSON, for `add_starting_items`.
pub fn new_items(items: &[NewItem]) -> String {
    let items = items
        .iter()
        .map(|item| format!("[{},{}]", item.class, item.amount));
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

/// The items in memory, by ID, with their owners.
#[derive(Debug, Default)]
pub(crate) struct Items {
    items: BTreeMap<u32, (u32, ItemRecord)>,
    /// How many there ever were.
    created: u32,
}

impl Items {
    pub(crate) fn list(&self, owner: u32) -> Vec<ItemRecord> {
        let items = self.items.values().filter(|(other, _)| *other == owner);
        items.map(|(_, item)| *item).collect()
    }

    pub(crate) fn give(&mut self, owner: u32, stack: Stack) -> Result<GiveItem, StoreError> {
        if self.list(owner).len() >= MAX_PACK_ITEMS.into() {
            return Ok(GiveItem::PackFull);
        }
        let item = NewItem {
            class: stack.class(),
            amount: stack.amount,
        };
        let first = self.add(owner, &[item])?;
        Ok(GiveItem::Given(first))
    }

    /// Create all of `items`, or none. Returns the ID of the first.
    pub(crate) fn add(&mut self, owner: u32, items: &[NewItem]) -> Result<u32, StoreError> {
        let first = u64::from(FIRST_ITEM_ID) + u64::from(self.created);
        let ids = first..=u64::from(LAST_ITEM_ID);
        let ids: Vec<u32> = ids.take(items.len()).map(|id| id as u32).collect();
        if ids.len() < items.len() {
            return Err(StoreError::new("no item IDs are left"));
        }
        self.created += ids.len() as u32;
        for (id, item) in ids.into_iter().zip(items) {
            let record = ItemRecord {
                id,
                class: item.class,
                amount: item.amount.into(),
            };
            self.items.insert(id, (owner, record));
        }
        Ok(first as u32)
    }

    pub(crate) fn remove_owners(&mut self, owners: &[u32]) {
        self.items.retain(|_, (owner, _)| !owners.contains(owner));
    }
}
