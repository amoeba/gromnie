//! What a player can do with the items that they carry: put them elsewhere,
//! merge stacks and split them.
//!
//! This only plans a move. The store applies it completely or not at all, and
//! only if the character still has exactly what it was planned with. So whatever
//! happens in between, no item gets lost or doubled.

use std::collections::HashMap;
use std::sync::Arc;

use super::{Definition, Item, ItemRecord, MAX_PACK_ITEMS, MAX_SIDE_PACKS, Stack};

/// How far apart items at the end of a pack are, in `ItemRecord::place`. The
/// room between them is for others, so that a move rarely changes more than one
/// row.
const PLACE_GAP: u32 = 1 << 20;

/// Why a move isn't possible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    /// The character doesn't have that item.
    NotCarried,
    /// That isn't one of the character's packs, it's full, or it can't hold
    /// this kind of item.
    BadContainer,
    /// There aren't that many, or they don't fit in the other stack.
    BadAmount,
    DifferentStacks,
}

/// How one item changes. Where it's new, it has no ID yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChangedItem {
    pub(crate) id: Option<u32>,
    pub(crate) class: u32,
    /// 0 if the item is gone.
    pub(crate) amount: u32,
    pub(crate) container: u32,
    pub(crate) place: u32,
}

/// A planned move. Only `Inventory` makes these, and they never change how many
/// of each item a character has.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    /// Everything that the character has, before the move.
    pub(crate) before: Vec<ItemRecord>,
    pub(crate) changed: Vec<ChangedItem>,
}

/// Where the client has to show an item that was put somewhere: how many others
/// of its kind are in front of it.
pub type Position = usize;

/// What a character carries.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    records: Vec<ItemRecord>,
    /// The records that make sense, by place.
    items: Vec<Item>,
}

impl Inventory {
    /// Also returns the records that don't make sense, such as an item without a
    /// definition, or what's in a pack without one. They stay in the store, but
    /// nobody sees them.
    pub fn new(
        records: Vec<ItemRecord>,
        definitions: &HashMap<u32, Arc<Definition>>,
    ) -> (Self, Vec<ItemRecord>) {
        let packs: Vec<u32> = records
            .iter()
            .filter(|record| record.container == 0)
            .filter_map(|record| record.item(definitions))
            .filter(|item| item.stack.capacity().is_some())
            .map(|item| item.id)
            .collect();
        let mut items = Vec::new();
        let mut wrong = Vec::new();
        for record in &records {
            let item = record.item(definitions).filter(|item| {
                item.container == 0
                    || (item.stack.capacity().is_none() && packs.contains(&item.container))
            });
            match item {
                Some(item) => items.push(item),
                None => wrong.push(*record),
            }
        }
        items.sort_by_key(|item| (item.place, item.id));
        (Self { records, items }, wrong)
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// What's in a pack, in order, or in the main one if it's 0.
    pub fn contents(&self, container: u32) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(move |item| item.container == container)
    }

    fn get(&self, id: u32) -> Result<&Item, Refusal> {
        let mut items = self.items.iter();
        items.find(|item| item.id == id).ok_or(Refusal::NotCarried)
    }

    fn plan(&self, changed: Vec<ChangedItem>) -> Move {
        Move {
            before: self.records.clone(),
            changed,
        }
    }

    /// Put an item in a pack, in front of the one at `position` there. The end
    /// is fine too, and so is everything after it.
    pub fn put(&self, id: u32, container: u32, position: u32) -> Result<(Move, Position), Refusal> {
        let item = self.get(id)?.clone();
        let (place, position, mut changed) =
            self.make_room(Some(id), &item.stack, container, position)?;
        if (item.container, item.place) != (container, place) {
            changed.push(ChangedItem {
                container,
                place,
                ..(&item).into()
            });
        }
        Ok((self.plan(changed), position))
    }

    /// Move some of a stack to another one. Returns how many both have then.
    pub fn merge(&self, from: u32, to: u32, amount: u32) -> Result<(Move, [Item; 2]), Refusal> {
        let [mut from, mut to] = [self.get(from)?.clone(), self.get(to)?.clone()];
        let max = to.stack.definition.max_stack;
        if from.stack.class() != to.stack.class() || max == 1 || to.stack.capacity().is_some() {
            return Err(Refusal::DifferentStacks);
        }
        let amount = u16::try_from(amount).map_err(|_| Refusal::BadAmount)?;
        let left = from.stack.amount.checked_sub(amount);
        let left = left.ok_or(Refusal::BadAmount)?;
        // It can have more than fit if the definition changed.
        let room = max.saturating_sub(to.stack.amount);
        if from.id == to.id || amount == 0 || amount > room {
            return Err(Refusal::BadAmount);
        }
        from.stack.amount = left;
        to.stack.amount += amount;
        let changed = vec![(&to).into(), (&from).into()];
        Ok((self.plan(changed), [from, to]))
    }

    /// Move some of a stack to a new one, but not all. Returns what's left, and
    /// the new one, without its ID.
    pub fn split(
        &self,
        id: u32,
        container: u32,
        position: u32,
        amount: u32,
    ) -> Result<(Move, Item, Item, Position), Refusal> {
        let mut item = self.get(id)?.clone();
        let amount = u16::try_from(amount).map_err(|_| Refusal::BadAmount)?;
        let max = match item.stack.capacity() {
            Some(_) => 0, // Nobody could tell which one has what's in it.
            None => item.stack.definition.max_stack,
        };
        if amount == 0 || amount >= item.stack.amount || amount > max {
            return Err(Refusal::BadAmount);
        }
        let stack = Stack {
            amount,
            ..item.stack.clone()
        };
        let (place, position, mut changed) = self.make_room(None, &stack, container, position)?;
        item.stack.amount -= amount;
        // It could be one of those that made room.
        if let Some(moved) = changed.iter_mut().find(|other| other.id == Some(id)) {
            item.place = moved.place;
            *moved = (&item).into();
        } else {
            changed.push((&item).into());
        }
        let new = Item {
            id: 0,
            stack,
            container,
            place,
        };
        changed.push(ChangedItem {
            id: None,
            ..(&new).into()
        });
        Ok((self.plan(changed), item, new, position))
    }

    /// Find a place for `stack` in a pack, in front of what's at `position`.
    /// `moving` is the item that goes there, if it isn't new. Returns the place,
    /// the position that it has then, and how others move to make room.
    fn make_room(
        &self,
        moving: Option<u32>,
        stack: &Stack,
        container: u32,
        position: u32,
    ) -> Result<(u32, Position, Vec<ChangedItem>), Refusal> {
        let is_pack = stack.capacity().is_some();
        let capacity = match container {
            0 if is_pack => MAX_SIDE_PACKS,
            0 => MAX_PACK_ITEMS,
            _ => {
                let pack = self.get(container).map_err(|_| Refusal::BadContainer)?;
                let capacity = pack.stack.capacity().filter(|_| !is_pack);
                capacity.ok_or(Refusal::BadContainer)?
            }
        };
        let others: Vec<&Item> = self
            .contents(container)
            .filter(|item| item.stack.capacity().is_some() == is_pack)
            .filter(|item| Some(item.id) != moving)
            .collect();
        let was_there = moving
            .and_then(|id| self.get(id).ok())
            .is_some_and(|item| item.container == container);
        // Those that nobody sees now could be back later, and need room then.
        let hidden = self.records.iter().filter(|record| {
            record.container == container && self.items.iter().all(|item| item.id != record.id)
        });
        if !was_there && others.len() + hidden.count() >= usize::from(capacity) {
            return Err(Refusal::BadContainer);
        }
        let position = others.len().min(position as usize);
        let before = position.checked_sub(1).map(|index| others[index].place);
        let after = others.get(position).map(|item| item.place);
        if let Some(place) = place_between(before, after) {
            return Ok((place, position, Vec::new()));
        }
        // No room left there, so spread them all out again.
        let place = |index: usize| (index as u32 + 1) * PLACE_GAP;
        let moved = others.iter().enumerate().map(|(index, item)| ChangedItem {
            place: place(index + usize::from(index >= position)),
            ..(*item).into()
        });
        let moved = moved
            .zip(&others)
            .filter(|(moved, item)| moved.place != item.place);
        let moved = moved.map(|(moved, _)| moved).collect();
        Ok((place(position), position, moved))
    }
}

/// A place after one item and before another, if there's room.
fn place_between(before: Option<u32>, after: Option<u32>) -> Option<u32> {
    match (before, after) {
        (None, None) => Some(PLACE_GAP),
        (Some(before), None) => before.checked_add(PLACE_GAP),
        (before, Some(after)) => {
            let place = before.unwrap_or(0).midpoint(after);
            (place > before.unwrap_or(0) && place < after).then_some(place)
        }
    }
}

impl From<&Item> for ChangedItem {
    fn from(item: &Item) -> Self {
        Self {
            id: Some(item.id),
            class: item.stack.class(),
            amount: item.stack.amount.into(),
            container: item.container,
            place: item.place,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::items::definitions::{by_class, temporary};
    use crate::items::store::Items;

    const OWNER: u32 = 1;
    const SACK: u32 = 166;
    const APPLE: u32 = 258;
    const BREAD: u32 = 259;

    fn has(items: &Items) -> Inventory {
        let (inventory, wrong) = Inventory::new(items.list(OWNER), &by_class(temporary().into()));
        assert_eq!(wrong, []);
        inventory
    }

    fn stack(class: u32, amount: u32) -> Stack {
        let definition = temporary().into_iter().find(|d| d.class == class);
        Stack::new(definition.unwrap(), amount).unwrap()
    }

    fn totals(items: &Items) -> BTreeMap<u32, u32> {
        let mut totals = BTreeMap::new();
        for item in items.list(OWNER) {
            *totals.entry(item.class).or_default() += item.amount;
        }
        totals
    }

    /// The same pseudorandom numbers every time.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: u32) -> u32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005) + 1;
            ((self.0 >> 33) % u64::from(limit)) as u32
        }
    }

    /// Whatever a client asks for, everything stays where it can be, and there's
    /// as much of it as before.
    #[test]
    fn no_moves_lose_or_create_anything() {
        let mut items = Items::default();
        for (class, amount) in [
            (SACK, 1),
            (SACK, 1),
            (APPLE, 100),
            (APPLE, 60),
            (BREAD, 90),
            (BREAD, 1),
        ] {
            items.give(OWNER, stack(class, amount)).unwrap();
        }
        let before = totals(&items);
        let mut random = Random(7);
        let mut done = [0; 3];
        for _ in 0..5_000 {
            let inventory = has(&items);
            let ids: Vec<u32> = inventory.items().iter().map(|item| item.id).collect();
            let any = |random: &mut Random| match random.below(20) {
                0 => 12_345,
                _ => ids[random.below(ids.len() as u32) as usize],
            };
            let [id, other] = [any(&mut random), any(&mut random)];
            let container = if random.below(3) == 0 { 0 } else { other };
            let position = random.below(30);
            let kind = random.below(3) as usize;
            let planned = match kind {
                0 => inventory
                    .put(id, container, position)
                    .map(|(planned, _)| planned),
                1 => inventory
                    .merge(id, other, random.below(12))
                    .map(|(planned, _)| planned),
                _ => inventory
                    .split(id, container, position, random.below(8))
                    .map(|(planned, ..)| planned),
            };
            if let Ok(planned) = planned {
                items.change(OWNER, &planned).unwrap().unwrap();
                done[kind] += 1;
            }
            assert_eq!(totals(&items), before);
            let after = has(&items);
            for container in std::iter::once(0).chain(ids) {
                let (packs, rest): (Vec<&Item>, Vec<&Item>) = after
                    .contents(container)
                    .partition(|item| item.stack.capacity().is_some());
                let max = if container == 0 { 102 } else { 24 };
                assert!(rest.len() <= max && packs.len() <= 7);
            }
        }
        assert!(done.iter().all(|done| *done > 50), "{done:?}");
    }

    #[test]
    fn a_place_is_between_its_neighbors_or_there_is_none() {
        for (before, after, place) in [
            (None, None, Some(PLACE_GAP)),
            (Some(5), None, Some(PLACE_GAP + 5)),
            (Some(u32::MAX - 5), None, None),
            (None, Some(2), Some(1)),
            (None, Some(1), None),
            (None, Some(0), None),
            (Some(4), Some(6), Some(5)),
            (Some(4), Some(5), None),
            (Some(4), Some(4), None),
        ] {
            assert_eq!(place_between(before, after), place, "{before:?} {after:?}");
        }
    }

    /// Always putting something at the same position uses up the room there.
    #[test]
    fn the_order_survives_when_places_run_out() {
        let mut items = Items::default();
        for amount in 1..=5 {
            items.give(OWNER, stack(APPLE, amount)).unwrap();
        }
        let mut rows = 0;
        for _ in 0..200 {
            let inventory = has(&items);
            let mut order: Vec<u32> = inventory.contents(0).map(|item| item.id).collect();
            let last = *order.last().unwrap();
            let (planned, position) = inventory.put(last, 0, 1).unwrap();
            assert_eq!(position, 1);
            rows += planned.changed.len();
            items.change(OWNER, &planned).unwrap().unwrap();
            order.pop();
            order.insert(1, last);
            let now: Vec<u32> = has(&items).contents(0).map(|item| item.id).collect();
            assert_eq!(now, order);
        }
        assert!((200..300).contains(&rows), "{rows}");
    }

    #[test]
    fn items_in_places_that_cannot_be_are_left_out() {
        let record = |id, class, container| ItemRecord {
            id,
            class,
            amount: 1,
            container,
            place: id,
        };
        let [sack, inner, apple] = [record(1, SACK, 0), record(2, SACK, 1), record(3, APPLE, 0)];
        let inside = record(4, APPLE, 1);
        let wrong = [
            record(5, APPLE, 3),
            record(6, APPLE, 9),
            record(7, APPLE, 2),
        ];
        let all = [vec![inside, sack, inner, apple], wrong.to_vec()].concat();
        let (inventory, left_out) = Inventory::new(all.clone(), &by_class(temporary().into()));
        let ids: Vec<u32> = inventory.items().iter().map(|item| item.id).collect();
        assert_eq!(ids, [1, 3, 4]);
        assert_eq!(left_out, [vec![inner], wrong.to_vec()].concat());
        // The store has to compare all of it.
        assert_eq!(inventory.put(3, 1, 0).unwrap().0.before, all);
    }

    /// It's hidden as long as there's no definition of it, but still needs room.
    #[test]
    fn hidden_items_keep_their_room() {
        let record = |id, class, container| ItemRecord {
            id,
            class,
            amount: 1,
            container,
            place: id,
        };
        let mut all = vec![record(1, SACK, 0), record(2, APPLE, 0)];
        all.extend((10..33).map(|id| record(id, APPLE, 1)));
        let definitions = by_class(temporary().into());
        let (inventory, _) = Inventory::new(all.clone(), &definitions);
        assert!(inventory.put(2, 1, 0).is_ok());
        all.push(record(33, 12_345, 1));
        let (inventory, hidden) = Inventory::new(all, &definitions);
        assert_eq!(hidden.len(), 1);
        assert_eq!(inventory.put(2, 1, 0), Err(Refusal::BadContainer));
        assert!(inventory.put(10, 1, 5).is_ok(), "it's there already");
    }

    /// Otherwise, what's in one that's gone would be nowhere.
    #[test]
    fn packs_are_not_stacks_even_if_their_definition_says_so() {
        let mut definitions = temporary();
        let sack = definitions.iter_mut().find(|d| d.class == SACK);
        sack.unwrap().max_stack = 10;
        let record = |id, class, amount, container| ItemRecord {
            id,
            class,
            amount,
            container,
            place: id,
        };
        let all = vec![
            record(1, SACK, 2, 0),
            record(2, SACK, 1, 0),
            record(3, APPLE, 5, 2),
        ];
        let (inventory, _) = Inventory::new(all, &by_class(definitions.into()));
        assert_eq!(inventory.merge(2, 1, 1), Err(Refusal::DifferentStacks));
        let split = inventory.split(1, 0, 0, 1);
        assert_eq!(split.map(|_| ()), Err(Refusal::BadAmount));
    }

    #[test]
    fn stacks_that_are_too_large_can_only_get_smaller() {
        let record = |id, amount| ItemRecord {
            id,
            class: APPLE,
            amount,
            container: 0,
            place: id,
        };
        let all = vec![record(1, 150), record(2, 1)];
        let (inventory, _) = Inventory::new(all, &by_class(temporary().into()));
        assert_eq!(inventory.merge(2, 1, 1), Err(Refusal::BadAmount));
        assert!(inventory.merge(1, 2, 99).is_ok());
        let split = |amount| inventory.split(1, 0, 0, amount).map(|_| ());
        assert_eq!(split(100), Ok(()));
        assert_eq!(split(101), Err(Refusal::BadAmount));
    }
}
