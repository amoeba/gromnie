//! How stores keep items: the SQL that both database adapters use, and the same
//! in memory.
//!
//! As in `store::shard_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::books::{Page, PageChange};
use super::definitions::REQUIRES_PACK_SLOT;
use super::inscriptions::Inscription;
use super::moves::{ChangedItem, Recipient};
use super::{
    FIRST_ITEM_ID, GROUND, GiveItem, GroundRow, ItemRecord, LAST_ITEM_ID, MAX_PACK_ITEMS,
    MAX_SIDE_PACKS, Move, NewItem, ON_GROUND, Stack, WORN, definitions,
};
use crate::contracts::Tracked;
use crate::stamps::{Stamp, StampChange};
use crate::store::StoreError;

/// A move that was made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    /// The IDs of the items that are new, in the order of the plan.
    pub new_ids: Vec<u32>,
}

/// An item that changed, as the first statement of `move_items` returns it.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct MovedRow {
    pub id: u32,
    pub class: u32,
    pub container: u32,
    pub place: u32,
}

/// Text in SQL. D1 needs each statement to be on one line.
pub(super) fn quote(text: &str) -> String {
    let text = text.replace('\'', "''").replace('\n', "' || char(10) || '");
    format!("'{text}'")
}

pub(super) fn table(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

/// AUTOINCREMENT never uses an ID again. It starts after the highest one that
/// there ever was, so the first statement after the table adds one just before
/// the range, once, and the last takes it away. Only that one can be there, with
/// nobody as its owner. The other checks keep out rows that a store couldn't
/// read, as one of those would hide everything that its owner has. A new item is
/// the last one in the main pack.
///
/// Only items on the ground have a location and a time when they were dropped, and
/// nobody has those. `uses` is how often an item can still be used, or NULL if that's as
/// often as a new one. `own_values` is from `own`, or NULL if the item is as its
/// definition says.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [items, sequence] = ["items", "sqlite_sequence"].map(|name| table(prefix, name));
    let before = FIRST_ITEM_ID - 1;
    let max = u32::MAX;
    let max_uses = u16::MAX;
    format!(
        "CREATE TABLE IF NOT EXISTS {items} (id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN {FIRST_ITEM_ID} AND {LAST_ITEM_ID} OR (id = {before} AND owner = 0)), class INTEGER NOT NULL CHECK (typeof(class) = 'integer' AND class BETWEEN 0 AND {max}), amount INTEGER NOT NULL CHECK (typeof(amount) = 'integer' AND amount BETWEEN 1 AND {max}), owner INTEGER NOT NULL, container INTEGER NOT NULL DEFAULT 0 CHECK (typeof(container) = 'integer' AND container BETWEEN 0 AND {max}), place INTEGER NOT NULL DEFAULT {max} CHECK (typeof(place) = 'integer' AND place BETWEEN 0 AND {max}), location TEXT CHECK ((owner = {GROUND}) = (location IS NOT NULL) AND (owner = {GROUND}) = (container = {ON_GROUND})), dropped_at REAL CHECK ((owner = {GROUND}) = (dropped_at IS NOT NULL) AND typeof(dropped_at) IN ('real', 'null')), uses INTEGER CHECK (uses IS NULL OR (typeof(uses) = 'integer' AND uses BETWEEN 0 AND {max_uses})), own_values TEXT CHECK (own_values IS NULL OR (typeof(own_values) = 'text' AND amount = 1))); CREATE INDEX IF NOT EXISTS {items}_by_owner ON items (owner); INSERT INTO {items} (id, class, amount, owner) SELECT {before}, 0, 1, 0 WHERE NOT EXISTS (SELECT 1 FROM {sequence} WHERE name = 'items'); DELETE FROM {items} WHERE id = {before};"
    )
}

/// Selects `count`: how many of the shard database's five tables that changed later
/// are as they should be, those of items, of what characters have played, of owned
/// houses, of the corpses of players and of stamps, which can be at zero.
/// Older ones don't change.
pub fn count_tables(prefix: Option<&str>) -> String {
    let tables = table(prefix, "sqlite_master");
    format!(
        "SELECT COUNT(*) AS count FROM {tables} WHERE type = 'table' AND ((name = 'items' AND sql LIKE '% container INTEGER %' AND sql LIKE '% location TEXT %' AND sql LIKE '% dropped_at REAL %' AND sql LIKE '%uses BETWEEN 0 AND %' AND sql LIKE '% own_values TEXT %') OR (name = 'character_played' AND sql LIKE '% vitals TEXT%' AND sql LIKE '% lifestone TEXT%' AND sql LIKE '% ties TEXT%') OR (name = 'owned_houses' AND sql LIKE '% access TEXT %') OR (name = 'player_corpses' AND sql LIKE '% looter INTEGER%') OR (name = 'character_stamps' AND sql LIKE '%times BETWEEN 0 AND %'))"
    )
}

/// Refuse a database where they aren't.
pub fn check_tables(count: u32) -> Result<(), StoreError> {
    if count == 5 {
        return Ok(());
    }
    Err(StoreError::new(
        "the shard database is from an older version: some of its tables have changed since. Delete that database to start with an empty one",
    ))
}

/// Parameter: the character's ID. Selects the fields of `ItemRecord`, in their
/// order.
pub fn list_items(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!(
        "SELECT id, class, amount, container, place, uses, own_values FROM {items} WHERE owner = ?1 ORDER BY id"
    )
}

/// An item, and the ID of the container or character that has it.
pub type ContainedItem = (u32, ItemRecord);

/// Parameter: the IDs of the containers, as a JSON array. Selects the container and then
/// the same as `list_items`.
pub fn list_items_of(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!(
        "SELECT owner, id, class, amount, container, place, uses, own_values FROM {items} WHERE owner IN (SELECT value FROM json_each(?1)) ORDER BY owner, id"
    )
}

/// Parameters: the character's name, in any case, the class, the amount, whether it takes the
/// place of a pack, and the text of its own values or NULL. Returns the item's `id`, or nothing if there's no such
/// character or their main pack is full. Older databases can have the same name
/// more than once; the first of them counts.
///
/// `world` is the alias of the world database. D1 can't use this, as its
/// databases are apart.
pub fn give_item(shard: &str, world: &str) -> String {
    format!(
        "INSERT INTO {shard}.items (class, amount, own_values, owner) SELECT ?2, ?3, ?5, c.id FROM {shard}.characters c WHERE c.name = ?1 COLLATE NOCASE AND (SELECT COUNT(*) FROM {shard}.items WHERE owner = c.id AND container = 0 AND (class IN (SELECT class FROM {world}.item_definitions WHERE items_capacity IS NOT NULL OR behavior & {REQUIRES_PACK_SLOT})) = ?4) < CASE WHEN ?4 THEN {MAX_SIDE_PACKS} ELSE {MAX_PACK_ITEMS} END AND NOT EXISTS (SELECT 1 FROM {shard}.characters o WHERE o.name = c.name COLLATE NOCASE AND o.id < c.id) RETURNING id"
    )
}

/// Gives a new character their first items. This has to run in the transaction
/// that adds them, and only if it did. Parameters: account, name, and the items
/// from `new_items`.
pub fn add_starting_items(prefix: Option<&str>) -> String {
    let [items, characters] = ["items", "characters"].map(|name| table(prefix, name));
    // CROSS JOIN keeps the order of the items.
    format!(
        "INSERT INTO {items} (class, amount, container, place, own_values, owner) SELECT json_extract(n.value, '$[0]'), json_extract(n.value, '$[1]'), json_extract(n.value, '$[2]'), json_extract(n.value, '$[3]'), json_extract(n.value, '$[4]'), c.id FROM json_each(?3) n CROSS JOIN {characters} c WHERE c.account = ?1 AND c.name = ?2"
    )
}

/// The container of a new item, and its place there: the last one in the main pack, unless
/// someone wears it.
fn first_place(item: &NewItem) -> (u32, u32) {
    let worn = item.worn_in.map(|slots| (WORN, slots.bits()));
    worn.unwrap_or((0, u32::MAX))
}

/// As JSON, for `add_starting_items`.
pub fn new_items(items: &[NewItem]) -> String {
    let items = items.iter().map(|item| {
        let (container, place) = first_place(item);
        let own = item.own.as_ref();
        let own = own.map_or("null".into(), |own| json_text(own.text()));
        format!("[{},{},{container},{place},{own}]", item.class, item.amount)
    });
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

/// Selects the fields of `GroundRow`, in their order.
pub fn ground_items(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!(
        "SELECT id, class, amount, location, dropped_at, uses, own_values FROM {items} WHERE owner = {GROUND} ORDER BY id"
    )
}

/// Parameter: the IDs, as a JSON array. Items that aren't on the ground anymore
/// stay.
pub fn remove_ground_items(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!(
        "DELETE FROM {items} WHERE owner = {GROUND} AND id IN (SELECT value FROM json_each(?1))"
    )
}

/// Statements that have to run in one transaction, in this order. Parameters of
/// the first: what `move_parameters` returns. It changes everything or nothing, and
/// returns a `MovedRow` for each item that changed. It
/// does nothing if someone who takes part doesn't have exactly what they had
/// before, or if an item isn't where it was on the ground. The second is
/// `remove_gone`.
///
/// A move that comes with a stamp needs `stamps::move_items` instead.
pub fn move_items(prefix: Option<&str>) -> [String; 2] {
    [
        change_items(prefix, ["?1", "?2", "?3"], "TRUE"),
        remove_gone(prefix),
    ]
}

/// Removes what's gone: `change_items` gives it nobody as its owner. So even if
/// this did run alone, nothing that someone has would be lost.
pub(crate) fn remove_gone(prefix: Option<&str>) -> String {
    let items = table(prefix, "items");
    format!("DELETE FROM {items} WHERE owner = 0")
}

/// The fields of an item in `move_parameters`.
fn fields() -> [String; 10] {
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9].map(|index| format!("json_extract(value, '$[{index}]')"))
}

/// A condition: those who take part have exactly what they had before, and what's on the
/// ground is as it was. `owners` and `before` are the parameters with that.
///
/// D1 counts every row that a statement reads, also those of `json_each`. So this goes
/// through the items once, and looks each one up by its ID in `before`.
pub(crate) fn has_all(prefix: Option<&str>, owners: &str, before: &str) -> String {
    let items = table(prefix, "items");
    let [
        id,
        class,
        amount,
        container,
        place,
        location,
        _,
        owner,
        uses,
        own,
    ] = fields();
    // The same text as `held_text`
    let text = "owner || ',' || class || ',' || amount || ',' || container || ',' || place || ',' || COALESCE(uses, '') || COALESCE('=' || own_values, '')";
    format!(
        "(SELECT COUNT(*), COUNT(CASE WHEN {text} = json_extract({before}, '$.held.\"' || id || '\"') THEN 1 END) FROM {items} WHERE owner IN (SELECT value FROM json_each({owners}))) = (json_extract({before}, '$.count'), json_extract({before}, '$.count')) AND (SELECT COUNT(*) FROM json_each({before}, '$.ground') JOIN {items} i ON i.id = {id} WHERE i.owner = {owner} AND i.class = {class} AND i.amount = {amount} AND i.container = {container} AND i.place = {place} AND i.location IS {location} AND i.uses IS {uses} AND i.own_values IS {own}) = json_array_length({before}, '$.ground')"
    )
}

/// Everything about an item that someone has, except for its ID. Two texts are only equal if
/// all of it is: `own` comes last, and before it are only numbers.
fn held_text(owner: u32, item: &ItemRecord) -> String {
    let ItemRecord {
        id: _,
        class,
        amount,
        container,
        place,
        uses,
        own,
    } = item;
    let uses = uses.map_or(String::new(), |uses| uses.to_string());
    let own = own
        .as_deref()
        .map_or(String::new(), |own| format!("={own}"));
    format!("{owner},{class},{amount},{container},{place},{uses}{own}")
}

/// The first statement of `move_items`, with these as its parameters, if
/// `condition` is also met.
pub(crate) fn change_items(
    prefix: Option<&str>,
    [owners, before, changed]: [&str; 3],
    condition: &str,
) -> String {
    let items = table(prefix, "items");
    let had_all = has_all(prefix, owners, before);
    let [
        id,
        class,
        amount,
        container,
        place,
        location,
        since,
        owner,
        uses,
        own,
    ] = fields();
    format!(
        "INSERT INTO {items} (id, class, amount, container, place, location, dropped_at, owner, uses, own_values) SELECT {id}, {class}, {amount}, {container}, {place}, {location}, {since}, {owner}, {uses}, {own} FROM json_each({changed}) WHERE {had_all} AND {condition} ON CONFLICT (id) DO UPDATE SET amount = excluded.amount, container = excluded.container, place = excluded.place, location = excluded.location, dropped_at = excluded.dropped_at, owner = excluded.owner, uses = excluded.uses, own_values = excluded.own_values RETURNING id, class, container, place"
    )
}

fn json_text(text: &str) -> String {
    let escaped = text.chars().map(|c| match c {
        '"' | '\\' => format!("\\{c}"),
        c if c.is_control() => format!("\\u{:04x}", u32::from(c)),
        c => c.into(),
    });
    format!("\"{}\"", escaped.collect::<String>())
}

/// Who takes part, what there was before and what changes, as JSON. What there was is an
/// object: `held` has the `held_text` of each item that someone had, by its ID, `count` is
/// how many those are, and `ground` lists what was on the ground, like what changes.
pub fn move_parameters(character_id: u32, planned: &Move) -> [String; 3] {
    // The location, and since when it's there.
    let spot = planned.spot;
    let spot = spot.map(|spot| format!("\"{}\",{}", spot.position.to_text(), spot.since));
    let location = |container| match (container, &spot) {
        (ON_GROUND, Some(spot)) => spot.clone(),
        _ => "null,null".into(),
    };
    let row = |id: Option<u32>, class, amount, container, place, owner| {
        let id = id.map_or("null".into(), |id: u32| id.to_string());
        let location = location(container);
        format!("{id},{class},{amount},{container},{place},{location},{owner}")
    };
    let with = |row, uses: Option<u16>, own: &Option<Arc<str>>| {
        let uses = uses.map_or("null".into(), |uses| uses.to_string());
        let own = own.as_deref().map_or("null".into(), json_text);
        format!("[{row},{uses},{own}]")
    };
    let before = planned.before.iter().map(|item| (character_id, item));
    let to = planned.to.iter();
    let theirs = to.flat_map(|to| to.before.iter().map(|item| (to.id, item)));
    let (ground, held): (Vec<_>, Vec<_>) = before
        .chain(theirs)
        .partition(|(_, item)| item.container == ON_GROUND);
    let ground = ground.into_iter().map(|(_, item)| {
        let ItemRecord {
            id,
            class,
            amount,
            container,
            place,
            ..
        } = *item;
        let row = row(Some(id), class, amount, container, place, GROUND);
        with(row, item.uses, &item.own)
    });
    let count = held.len();
    let held = held.into_iter().map(|(owner, item)| {
        let text = json_text(&held_text(owner, item));
        format!("\"{}\":{text}", item.id)
    });
    let held = held.collect::<Vec<_>>().join(",");
    let changed = planned.changed.iter().map(|item| {
        let ChangedItem {
            id, class, place, ..
        } = *item;
        // The table has no items with an amount of 0, not even for a moment, and
        // nobody has a location.
        if item.amount == 0 {
            return with(row(id, class, 1, 0, place, 0), None, &None);
        }
        let owner = owner_of(item.container, planned.owner(character_id, item));
        let row = row(id, class, item.amount, item.container, place, owner);
        with(row, item.uses, &item.own)
    });
    let json = |rows: Vec<String>| format!("[{}]", rows.join(","));
    let to = planned.to.iter().map(|to| to.id);
    let owners = std::iter::once(character_id).chain(to);
    [
        json(owners.map(|id| id.to_string()).collect()),
        format!(
            "{{\"held\":{{{held}}},\"count\":{count},\"ground\":{}}}",
            json(ground.collect())
        ),
        json(changed.collect()),
    ]
}

/// Who has an item in this container of `character`.
fn owner_of(container: u32, character: u32) -> u32 {
    if container == ON_GROUND {
        GROUND
    } else {
        character
    }
}

/// What came of a move, from what the first statement of `move_items` returned,
/// in any order. `None` if that was nothing.
pub fn moved(planned: &Move, rows: &[MovedRow]) -> Result<Option<Moved>, StoreError> {
    if rows.is_empty() && !planned.changed.is_empty() {
        return Ok(None);
    }
    let wrong = || StoreError::new("a move changed other items than it should have");
    if rows.len() != planned.changed.len() {
        return Err(wrong());
    }
    let is_new = |row: &&MovedRow| planned.changed.iter().all(|item| item.id != Some(row.id));
    let rows: Vec<&MovedRow> = rows.iter().filter(is_new).collect();
    let new = planned.changed.iter().filter(|item| item.id.is_none());
    let new_ids = new.map(|new| {
        // No two new items are in the same place, except for a pack and something
        // else, as those have an order of their own.
        let mut same = rows.iter().filter(|row| {
            (row.class, row.container, row.place) == (new.class, new.container, new.place)
        });
        match (same.next(), same.next()) {
            (Some(row), None) => Ok(row.id),
            _ => Err(wrong()),
        }
    });
    Ok(Some(Moved {
        new_ids: new_ids.collect::<Result<_, _>>()?,
    }))
}

/// The items in memory, by ID, with their owners.
#[derive(Debug, Default)]
pub(crate) struct Items {
    items: BTreeMap<u32, (u32, ItemRecord)>,
    /// Where those are that lie on the ground.
    locations: BTreeMap<u32, (String, f64)>,
    /// How many there ever were.
    created: u32,
    inscriptions: BTreeMap<u32, Inscription>,
    /// What players wrote in books, by the ID of the book.
    pages: BTreeMap<u32, Vec<Page>>,
    /// By character and quest.
    stamps: BTreeMap<(u32, String), Stamp>,
    /// By character and number.
    contracts: BTreeSet<(u32, u32)>,
}

impl Items {
    pub(crate) fn list(&self, owner: u32) -> Vec<ItemRecord> {
        let items = self.items.values().filter(|(other, _)| *other == owner);
        items.map(|(_, item)| item.clone()).collect()
    }

    pub(crate) fn on_ground(&self) -> Vec<GroundRow> {
        let row = |item: ItemRecord| {
            let (location, dropped_at) = self.locations.get(&item.id)?.clone();
            Some(GroundRow {
                id: item.id,
                class: item.class,
                amount: item.amount,
                location,
                dropped_at,
                uses: item.uses,
                own: item.own.as_deref().map(Into::into),
            })
        };
        self.list(GROUND).into_iter().filter_map(row).collect()
    }

    pub(crate) fn remove_from_ground(&mut self, ids: &[u32]) {
        for id in ids {
            if self
                .items
                .get(id)
                .is_some_and(|(owner, _)| *owner == GROUND)
            {
                self.items.remove(id);
                self.locations.remove(id);
            }
        }
        self.remove_lost_texts();
    }

    pub(crate) fn give(&mut self, owner: u32, stack: Stack) -> Result<GiveItem, StoreError> {
        let is_pack = stack.takes_pack_slot();
        let is_pack_class = |class| {
            let mut all = definitions::temporary().into_iter();
            all.any(|other| other.class == class && other.takes_pack_slot())
        };
        let max = if is_pack {
            MAX_SIDE_PACKS
        } else {
            MAX_PACK_ITEMS
        };
        let has = self.list(owner).into_iter();
        let same = has.filter(|item| item.container == 0 && is_pack_class(item.class) == is_pack);
        if same.count() >= max.into() {
            return Ok(GiveItem::PackFull);
        }
        let item = NewItem {
            own: stack.own.clone(),
            ..NewItem::new(stack.class(), stack.amount)
        };
        let ids = self.add(owner, &[item])?;
        Ok(GiveItem::Given(ids[0]))
    }

    /// Use up this many IDs, or none if there aren't that many.
    fn next_ids(&mut self, count: usize) -> Result<Vec<u32>, StoreError> {
        let first = u64::from(FIRST_ITEM_ID) + u64::from(self.created);
        let ids = first..=u64::from(LAST_ITEM_ID);
        let ids: Vec<u32> = ids.take(count).map(|id| id as u32).collect();
        if ids.len() < count {
            return Err(StoreError::new("no item IDs are left"));
        }
        self.created += ids.len() as u32;
        Ok(ids)
    }

    /// Create all of `items`, or none. Returns their IDs.
    pub(crate) fn add(&mut self, owner: u32, items: &[NewItem]) -> Result<Vec<u32>, StoreError> {
        let ids = self.next_ids(items.len())?;
        for (&id, item) in ids.iter().zip(items) {
            let (container, place) = first_place(item);
            let record = ItemRecord {
                id,
                class: item.class,
                amount: item.amount.into(),
                container,
                place,
                uses: None,
                own: item.own.as_ref().map(|own| own.text().clone()),
            };
            self.items.insert(id, (owner, record));
        }
        Ok(ids)
    }

    pub(crate) fn change(
        &mut self,
        owner: u32,
        planned: &Move,
    ) -> Result<Option<Moved>, StoreError> {
        let spot = planned.spot;
        let spot = spot.map(|spot| (spot.position.to_text(), spot.since));
        let mut before = planned.before.clone();
        before.sort_by_key(|item| item.id);
        let (lying, carried): (Vec<_>, Vec<_>) = before
            .into_iter()
            .partition(|item| item.container == ON_GROUND);
        let is_there = |item: &ItemRecord| {
            let there = self.items.get(&item.id);
            there.is_some_and(|(owner, there)| *owner == GROUND && there == item)
                && self.locations.get(&item.id).map(|at| &at.0) == spot.as_ref().map(|at| &at.0)
        };
        let has_all = |to: &Recipient| {
            let mut before = to.before.clone();
            before.sort_by_key(|item| item.id);
            to.id != owner && self.list(to.id) == before
        };
        if self.list(owner) != carried
            || !lying.iter().all(is_there)
            || !planned.to.iter().all(has_all)
            || !self.has_stamp(owner, planned)
        {
            return Ok(None);
        }
        // First, as it's the only thing that can fail.
        let new = planned.changed.iter().filter(|item| item.id.is_none());
        let new_ids = self.next_ids(new.count())?;
        let mut unused = new_ids.iter().copied();
        if let Some(stamp) = &planned.stamp {
            self.add_stamp(owner, stamp);
        }
        for change in &planned.changed {
            let ChangedItem {
                id,
                class,
                amount,
                container,
                place,
                uses,
                ..
            } = *change;
            let Some(id) = id.or_else(|| unused.next()) else {
                continue;
            };
            self.locations.remove(&id);
            if amount == 0 {
                self.items.remove(&id);
                continue;
            }
            let owner = owner_of(container, planned.owner(owner, change));
            if let Some(spot) = spot.clone().filter(|_| owner == GROUND) {
                self.locations.insert(id, spot);
            }
            let item = ItemRecord {
                id,
                class,
                amount,
                container,
                place,
                uses,
                own: change.own.clone(),
            };
            self.items.insert(id, (owner, item));
        }
        self.remove_lost_texts();
        Ok(Some(Moved { new_ids }))
    }

    fn has_stamp(&self, character: u32, planned: &Move) -> bool {
        let stamp = planned.stamp.as_ref();
        stamp.is_none_or(|stamp| self.stamp(character, &stamp.quest) == stamp.before)
    }

    pub(crate) fn add_stamp(&mut self, character: u32, stamp: &StampChange) {
        let key = (character, stamp.quest.clone());
        match stamp.after {
            Some(after) => self.stamps.insert(key, after),
            None => self.stamps.remove(&key),
        };
    }

    pub(crate) fn count_kill(
        &mut self,
        character: u32,
        quest: &str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> Option<u32> {
        let key = (character, quest.into());
        let none = Stamp {
            times: 0,
            stamped_at: now,
        };
        let stamp = match begins {
            true => self.stamps.entry(key).or_insert(none),
            false => self.stamps.get_mut(&key)?,
        };
        *stamp = Stamp {
            times: stamp.times.saturating_add(1).min(goal),
            stamped_at: now,
        };
        Some(stamp.times)
    }

    pub(crate) fn stamp(&self, character: u32, quest: &str) -> Option<Stamp> {
        self.stamps.get(&(character, quest.into())).copied()
    }

    pub(crate) fn tracked(&self, character: u32) -> Tracked {
        let contracts = self.contracts.iter();
        let quests = self.stamps.iter();
        let is_theirs = |other: u32| other == character;
        Tracked {
            contracts: contracts
                .filter(|(other, _)| is_theirs(*other))
                .map(|(_, contract)| *contract)
                .collect(),
            quests: quests
                .filter(|((other, _), _)| is_theirs(*other))
                .map(|((_, quest), stamp)| (quest.clone(), *stamp))
                .collect(),
        }
    }

    pub(crate) fn give_contract(&mut self, character: u32, contract: u32) {
        self.contracts.insert((character, contract));
    }

    pub(crate) fn abandon_contract(&mut self, character: u32, contract: u32) {
        self.contracts.remove(&(character, contract));
    }

    pub(crate) fn remove_owners(&mut self, owners: &[u32]) {
        self.items.retain(|_, (owner, _)| !owners.contains(owner));
        self.stamps
            .retain(|(character, _), _| !owners.contains(character));
        self.contracts
            .retain(|(character, _)| !owners.contains(character));
        self.remove_lost_texts();
    }

    /// What's written on an item goes with it.
    fn remove_lost_texts(&mut self) {
        self.inscriptions
            .retain(|id, _| self.items.contains_key(id));
        self.pages.retain(|id, _| self.items.contains_key(id));
    }

    pub(crate) fn inscription(&self, item: u32) -> Option<Inscription> {
        self.inscriptions.get(&item).cloned()
    }

    pub(crate) fn written(&self, owners: &[u32]) -> Vec<u32> {
        let is_written = |id: &u32| {
            let has_pages = self.pages.get(id).is_some_and(|pages| !pages.is_empty());
            has_pages || self.inscriptions.contains_key(id)
        };
        let items = self.items.iter();
        let items = items.filter(|(id, (owner, _))| owners.contains(owner) && is_written(id));
        items.map(|(id, _)| *id).collect()
    }

    pub(crate) fn inscribe(&mut self, item: u32, inscription: &Inscription) -> bool {
        let scribe = inscription.scribe_id;
        let before = self.inscriptions.get(&item);
        let has = self
            .items
            .get(&item)
            .is_some_and(|(owner, _)| *owner == scribe);
        if !has || before.is_some_and(|before| before.scribe_id != scribe) {
            return false;
        }
        if inscription.text.is_empty() {
            return self.inscriptions.remove(&item).is_some();
        }
        self.inscriptions.insert(item, inscription.clone());
        true
    }

    pub(crate) fn pages(&self, item: u32) -> Vec<Page> {
        self.pages.get(&item).cloned().unwrap_or_default()
    }

    pub(crate) fn change_page(
        &mut self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange,
    ) -> bool {
        if self.items.get(&item).is_none_or(|(has, _)| *has != owner) {
            return false;
        }
        let pages = self.pages.entry(item).or_default();
        let index = page as usize;
        if let PageChange::Add { author } = change {
            if index != pages.len() {
                return false;
            }
            pages.push(Page {
                author_id: Some(owner),
                author: author.into(),
                text: String::new(),
            });
            return true;
        }
        let page = pages.get_mut(index);
        let Some(page) = page.filter(|page| page.author_id == Some(owner)) else {
            return false;
        };
        if let PageChange::Write { text } = change {
            page.text = text.into();
        } else {
            pages.remove(index);
        }
        true
    }
}
