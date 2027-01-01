//! What a player can do with the items that they carry: put them elsewhere,
//! merge stacks, split them, drop them, and wear or hold them. An item on the ground can take part
//! too.
//!
//! This only plans a move. The store applies it completely or not at all, and
//! only if the character still has exactly what it was planned with. So whatever
//! happens in between, no item gets lost or doubled.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use asheron_rs::enums::EquipMask;

use super::deals::PYREAL;
use super::enchanted::Time;
use super::losses::Losses;
use super::own::Own;
use super::stock::{Ware, wares};
use super::{
    Definition, ELSEWHERE, Item, ItemRecord, MAX_PACK_ITEMS, MAX_SIDE_PACKS, NewItem, ON_GROUND,
    Spot, Stack, WORN, grouped, hand, is_for_one_hand, needs_same_hand,
};
use crate::bows::is_thrown;
use crate::chests::Capacity;
use crate::stamps::StampChange;
use crate::world::ground::lasts;

/// Rings and bracelets, which go on one of two sides.
const PAIRS: [EquipMask; 2] = [
    EquipMask::LEFT_RING.union(EquipMask::RIGHT_RING),
    EquipMask::LEFT_BRACELET.union(EquipMask::RIGHT_BRACELET),
];

/// Whether this can be worn or held in exactly these slots. In the captures,
/// clients asked for all of an item's slots, or for one side of a pair, or for the slot for
/// shields for a second weapon. Only ammunition and things to throw can be a stack.
fn fits(stack: &Stack, slots: EquipMask) -> bool {
    let Some(all) = stack.definition.slots.map(EquipMask::from_bits_retain) else {
        return false;
    };
    let is_there = match PAIRS.contains(&all) {
        true => all.contains(slots) && slots.bits().count_ones() == 1,
        false if slots == EquipMask::SHIELD && is_for_one_hand(&stack.definition) => true,
        false => slots == all && !all.is_empty(),
    };
    let fits_whole = slots == EquipMask::AMMUNITION || is_thrown(&stack.definition);
    (stack.amount == 1 || fits_whole) && is_there
}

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
    /// There's something in that pack.
    NotEmpty,
    /// Whoever should get it has no room.
    TheirsFull,
    /// It can't be worn or held there.
    WrongSlots,
    /// Something else is.
    SlotsInUse,
    /// It has to stay with the character.
    Attuned,
}

/// How one item changes. Where it's new, it has no ID yet.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedItem {
    pub(crate) id: Option<u32>,
    pub(crate) class: u32,
    /// 0 if the item is gone.
    pub(crate) amount: u32,
    pub(crate) container: u32,
    pub(crate) place: u32,
    /// It belongs to `Move::to` then.
    pub(crate) theirs: bool,
    /// `Stack::uses`
    pub(crate) uses: Option<u16>,
    /// `ItemRecord::own`
    pub(crate) own: Option<Arc<str>>,
}

/// Another character who takes part in a move, or a container that something is taken
/// out of or put into.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipient {
    pub(crate) id: u32,
    /// Everything that they have before the move.
    pub(crate) before: Vec<ItemRecord>,
}

/// A planned move. Those that `Inventory` makes never change how many of each item
/// there are. The one in a `Deal` does, so that has a type of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    /// Everything that the character has before the move, and the item on the
    /// ground that takes part.
    pub(crate) before: Vec<ItemRecord>,
    /// Where on the ground everything is that's `ON_GROUND`, now or then.
    pub(crate) spot: Option<Spot>,
    pub(crate) to: Option<Recipient>,
    pub(crate) changed: Vec<ChangedItem>,
    /// What the character did for a quest with it.
    pub(crate) stamp: Option<StampChange>,
}

impl Move {
    /// Have the world put a new item on the ground, for `items::placements`. Nobody
    /// makes this move, so the character is 0.
    pub fn place(class: u32, spot: Spot) -> Self {
        let item = ChangedItem {
            id: None,
            class,
            amount: 1,
            container: ON_GROUND,
            place: 0,
            theirs: false,
            uses: None,
            own: None,
        };
        Self {
            before: Vec::new(),
            spot: Some(spot),
            to: None,
            changed: vec![item],
            stamp: None,
        }
    }

    /// Have a container that isn't a character's hold exactly these new items, instead
    /// of what it had `before`. The container makes this move.
    pub fn fill(before: Vec<ItemRecord>, items: &[NewItem]) -> Self {
        let gone = before.iter().map(|old| ChangedItem {
            id: Some(old.id),
            class: old.class,
            amount: 0,
            container: old.container,
            place: old.place,
            theirs: false,
            uses: old.uses,
            own: None,
        });
        let new = (0..).zip(items).map(|(place, item)| ChangedItem {
            id: None,
            class: item.class,
            amount: item.amount.into(),
            container: 0,
            place,
            theirs: false,
            uses: None,
            own: item.own.as_ref().map(|own| own.text().clone()),
        });
        Self {
            changed: gone.chain(new).collect(),
            before,
            spot: None,
            to: None,
            stamp: None,
        }
    }

    /// Have a container that isn't a character's hold these new items too, in front of what
    /// it had `before`, as in the captures of retail's chests. All of that is in its main
    /// pack. The container makes this move.
    pub fn fill_up(before: Vec<ItemRecord>, items: &[NewItem]) -> Self {
        let mut planned = Self::fill(Vec::new(), items);
        let mut left: Vec<_> = before.iter().collect();
        left.sort_by_key(|it| (it.place, it.id));
        let behind = (planned.changed.len() as u32..).zip(left);
        let behind = behind.map(|(place, old)| ChangedItem {
            id: Some(old.id),
            class: old.class,
            amount: old.amount,
            container: old.container,
            place,
            theirs: false,
            uses: old.uses,
            own: old.own.clone(),
        });
        planned.changed.extend(behind);
        planned.before = before;
        planned
    }

    /// The stamp that comes with it.
    pub fn stamp(&self) -> Option<&StampChange> {
        self.stamp.as_ref()
    }

    /// Who has a changed item then, unless it's on the ground, if `character`
    /// makes the move.
    pub(crate) fn owner(&self, character: u32, item: &ChangedItem) -> u32 {
        match &self.to {
            Some(to) if item.theirs => to.id,
            _ => character,
        }
    }
}

/// Where the client has to show an item that was put somewhere: how many others
/// of its kind are in front of it.
pub type Position = usize;

/// What a character loses to its corpse.
#[derive(Debug)]
pub(crate) struct Lost {
    pub(crate) planned: Move,
    /// The items that are in the corpse then.
    pub(crate) whole: Vec<u32>,
    /// The stacks of coins that are gone. The corpse has new ones.
    pub(crate) spent: Vec<u32>,
    /// The stacks that got smaller.
    pub(crate) left: Vec<Item>,
    /// As retail told it to the player.
    pub(crate) message: String,
}

/// The vendor that a character deals with.
#[derive(Clone, Debug)]
pub(super) struct Dealer {
    /// The classes of what it never runs out of.
    pub(super) goods: Vec<u32>,
    /// What players sold to it, by place.
    pub(super) stock: Vec<Item>,
    /// Where the next thing goes that a player sells to it.
    pub(super) next_place: u32,
    /// The IDs of the items that players wrote something on, see `Store::written_items`.
    pub(super) written: HashSet<u32>,
}

/// What a character carries.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub(super) records: Vec<ItemRecord>,
    /// The records that make sense, by place.
    pub(super) items: Vec<Item>,
    /// Where on the ground something can come from or go to.
    spot: Option<Spot>,
    /// What has the items that are `ELSEWHERE`.
    from: Option<Recipient>,
    /// How much fits into that, if something can be put there.
    room: Option<Capacity>,
    /// Who sells what the character sold, if someone does.
    pub(super) dealer: Option<Dealer>,
    /// The packs that nothing new can go into.
    closed: Vec<u32>,
    /// What can't be spent.
    pub(super) kept: Vec<u32>,
    /// What comes with every move, if one takes an item of a quest.
    stamp: Option<StampChange>,
    /// What the time is for the character's items, if it's in the world.
    time: Option<Time>,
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
                [0, WORN].contains(&item.container)
                    || (!item.stack.takes_pack_slot() && packs.contains(&item.container))
            });
            match item {
                Some(item) => items.push(item),
                None => wrong.push(record.clone()),
            }
        }
        items.sort_by_key(|item| (item.place, item.id));
        let inventory = Self {
            records,
            items,
            spot: None,
            from: None,
            room: None,
            dealer: None,
            closed: Vec::new(),
            kept: Vec::new(),
            stamp: None,
            time: None,
        };
        (inventory, wrong)
    }

    /// The character has been played for `age` seconds at `now`. Have everything that it wears
    /// show the mana that's left. The time of the spells that someone cast on its items goes by
    /// as it's played.
    pub(crate) fn count_down(&mut self, age: u32, now: f64) {
        let now = now as u32;
        let time = Time { age, now };
        self.time = Some(time);
        for item in &mut self.items {
            item.stack.change_enchanted(|spells| spells.begun(time));
        }
        let worn = self.items.iter_mut().filter(|it| it.container == WORN);
        for item in worn {
            if let Some(counted) = item.stack.counted(age) {
                item.stack = counted;
            }
        }
    }

    /// The character has earned this much, as `CharacterStats::item_experience`. Have the cloak that it
    /// wears show the experience that it got from that.
    pub(crate) fn grow_cloak(&mut self, earned: u64) {
        let worn = self.items.iter_mut().filter(|it| it.container == WORN);
        for item in worn {
            if let Some(grown) = item.stack.grown(earned) {
                item.stack = grown;
            }
        }
    }

    /// Don't pay with any of these.
    pub(crate) fn keep(&mut self, items: Vec<u32>) {
        self.kept = items;
    }

    /// Don't put gifts into any of these.
    pub(crate) fn close(&mut self, packs: Vec<u32>) {
        self.closed = packs;
    }

    /// Also use this item, which lies on the ground at `spot`.
    pub fn reach_for(&mut self, item: Item, spot: Spot) {
        self.records.push(ItemRecord {
            id: item.id,
            class: item.stack.class(),
            amount: item.stack.amount.into(),
            container: ON_GROUND,
            place: item.place,
            uses: item.stack.uses,
            own: item.stack.own_text(),
        });
        self.items.push(Item {
            container: ON_GROUND,
            ..item
        });
        self.spot = Some(spot);
    }

    /// Also use what's in the container `id`. That isn't the character's, and has
    /// `contents`. Something can be put there if it has `room`: `ELSEWHERE` for `put` and
    /// `split`.
    pub fn reach_into(&mut self, id: u32, contents: &Self, room: Option<Capacity>) {
        // What's in a pack there stays in that.
        let inside = contents.items.iter().cloned();
        self.items.extend(inside.map(|item| Item {
            container: match item.container {
                0 => ELSEWHERE,
                pack => pack,
            },
            ..item
        }));
        self.room = room;
        self.from = Some(Recipient {
            id,
            before: contents.records.clone(),
        });
    }

    /// Deal with a vendor, who never runs out of the classes `goods`, and also has the `stock` that
    /// players sold to it. Players wrote something on those of its and the character's items whose
    /// IDs are in `written`.
    pub fn deal_with(&mut self, vendor: u32, goods: Vec<u32>, stock: &Self, written: &[u32]) {
        // Also what nobody sees now
        let last = stock.records.iter().map(|record| record.place).max();
        self.dealer = Some(Dealer {
            goods,
            stock: stock.contents(0).cloned().collect(),
            next_place: last.map_or(0, |last| last.saturating_add(1)),
            written: written.iter().copied().collect(),
        });
        self.from = Some(Recipient {
            id: vendor,
            before: stock.records.clone(),
        });
    }

    /// What players sold to the vendor, as its window shows it.
    pub(crate) fn wares(&self) -> Vec<Ware> {
        let dealer = self.dealer.as_ref();
        dealer.map_or_else(Vec::new, |dealer| wares(&dealer.stock, &dealer.written))
    }

    /// The same, after a deal. `new_ids` are the IDs of the items that are new, in their order.
    pub(crate) fn wares_after(&self, planned: &Move, new_ids: &[u32]) -> Vec<Ware> {
        let Some(dealer) = &self.dealer else {
            return Vec::new();
        };
        let is_same = |item: &&Item| planned.changed.iter().all(|new| new.id != Some(item.id));
        let mut stock: Vec<Item> = dealer.stock.iter().filter(is_same).cloned().collect();
        stock.extend(self.changed(planned, new_ids, &dealer.stock, true));
        stock.sort_by_key(|item| (item.place, item.id));
        wares(&stock, &dealer.written)
    }

    /// Everything that's stored for the character, also if it doesn't make sense.
    pub(crate) fn records(&self) -> &[ItemRecord] {
        &self.records
    }

    /// Stamp the character if this happens, such as when they take the item of a quest off the
    /// ground or out of a corpse or chest, or when an NPC does something for them.
    pub fn stamp_with(&mut self, change: StampChange) {
        self.stamp = Some(change);
    }

    /// Whether this is stored for the character, also if it doesn't make sense
    /// and nobody sees it.
    pub(crate) fn is_stored(&self, id: u32) -> bool {
        self.records.iter().any(|record| record.id == id)
    }

    /// Whether the character has this item.
    pub(crate) fn has(&self, id: u32) -> bool {
        self.carried(id).is_ok()
    }

    /// Everything there is after a move, also on the ground. `new_ids` are the
    /// IDs of the items that are new, in their order.
    pub(crate) fn after(&self, planned: &Move, new_ids: &[u32]) -> Vec<Item> {
        self.after_with(planned, new_ids, &[])
    }

    /// What has the items that are `ELSEWHERE`.
    pub(crate) fn reached(&self) -> Option<u32> {
        self.from.as_ref().map(|from| from.id)
    }

    /// The same, and those items after a move.
    pub(crate) fn elsewhere_after(
        &self,
        planned: &Move,
        new_ids: &[u32],
    ) -> Option<(u32, Vec<Item>)> {
        let id = self.reached()?;
        let is_same = |item: &&Item| planned.changed.iter().all(|new| new.id != Some(item.id));
        let there = self.items.iter();
        let there = there.filter(|item| self.is_elsewhere(item.container));
        let stay = there.filter(is_same).map(|item| Item {
            container: match item.container {
                ELSEWHERE => 0,
                pack => pack,
            },
            ..item.clone()
        });
        let mut items: Vec<Item> = stay.collect();
        items.extend(self.changed(planned, new_ids, &[], true));
        items.sort_by_key(|item| (item.place, item.id));
        Some((id, items))
    }

    /// The same, if some of them are of kinds that there weren't before, but that
    /// `others` have.
    pub(super) fn after_with(&self, planned: &Move, new_ids: &[u32], others: &[Item]) -> Vec<Item> {
        let is_same = |item: &&Item| planned.changed.iter().all(|new| new.id != Some(item.id));
        let mut items: Vec<Item> = self.items.iter().filter(is_same).cloned().collect();
        items.extend(self.changed(planned, new_ids, others, false));
        items
    }

    /// The changed items that aren't gone: the character's, or `theirs`.
    fn changed(&self, planned: &Move, new_ids: &[u32], others: &[Item], theirs: bool) -> Vec<Item> {
        let mut items = Vec::new();
        let mut new_ids = new_ids.iter().copied();
        for new in &planned.changed {
            let mut known = self.items.iter().chain(others);
            // Its definition is that of its class, with its own values. The name of a bag of
            // salvage says how many units it has, too.
            let same = known.clone().find(|item| {
                let stack = &item.stack;
                stack.class() == new.class
                    && stack.own_text() == new.own
                    && (stack.salvaged_items().is_none() || stack.uses == new.uses)
            });
            // Or it's as it was apart from what depends on who has it.
            let mut same = same.map(|item| item.stack.clone());
            if same.is_none() {
                let lasting = |own: Option<&Arc<str>>| own.and_then(Own::lasting);
                same = known
                    .find(|item| {
                        let stack = &item.stack;
                        stack.class() == new.class
                            && stack.own.is_some()
                            && lasting(stack.own_text().as_ref()) == lasting(new.own.as_ref())
                    })
                    .and_then(|item| {
                        let own = match &new.own {
                            Some(text) => Some(Own::parse(text)?),
                            None => None,
                        };
                        let definition = &item.stack.definition;
                        Stack::with_own(definition, new.amount, new.uses, own)
                    });
            }
            let id = new.id.or_else(|| new_ids.next());
            let (Some(known), Some(id), true) = (same, id, new.theirs == theirs) else {
                continue;
            };
            let Some(amount) = u16::try_from(new.amount).ok().filter(|n| *n > 0) else {
                continue;
            };
            items.push(Item {
                id,
                stack: Stack {
                    amount,
                    uses: new.uses,
                    ..known
                },
                container: new.container,
                place: new.place,
            });
        }
        items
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

    /// Where an item is among those in the same pack, as the client counts: packs and what
    /// takes the place of one apart from everything else. `None` if it's worn.
    pub(crate) fn position(&self, item: &Item) -> Option<Position> {
        if item.container == WORN {
            return None;
        }
        let is_pack = item.stack.takes_pack_slot();
        self.contents(item.container)
            .filter(|other| other.stack.takes_pack_slot() == is_pack)
            .position(|other| other.id == item.id)
    }

    fn get(&self, id: u32) -> Result<&Item, Refusal> {
        let mut items = self.items.iter();
        items.find(|item| item.id == id).ok_or(Refusal::NotCarried)
    }

    /// The same, but not if it's on the ground or `ELSEWHERE`.
    pub(crate) fn carried(&self, id: u32) -> Result<&Item, Refusal> {
        let item = self.get(id)?;
        let is_carried = item.is_carried() && !self.is_elsewhere(item.container);
        is_carried.then_some(item).ok_or(Refusal::NotCarried)
    }

    /// Whether what's in this container isn't the character's: it's `ELSEWHERE`, or a pack
    /// there.
    pub(crate) fn is_elsewhere(&self, container: u32) -> bool {
        super::is_elsewhere(&self.items, container)
    }

    /// The same, but only if the character can part with it.
    pub(crate) fn loose(&self, id: u32) -> Result<&Item, Refusal> {
        let item = self.carried(id)?;
        match item.stack.definition.is_attuned() {
            true => Err(Refusal::Attuned),
            false => Ok(item),
        }
    }

    /// Whether the character can put this somewhere else. It doesn't matter for what's
    /// there already.
    fn check_put(&self, item: &Item, container: u32) -> Result<(), Refusal> {
        let [from, to] = [item.container, container].map(|it| self.is_elsewhere(it));
        if from == to {
            return Ok(());
        }
        // Nobody would find what isn't known if its pack was somewhere else.
        if self.hidden(item.id) > 0 {
            return Err(Refusal::NotEmpty);
        }
        if to {
            self.loose(item.id)?;
            let mut inside = self.contents(item.id);
            inside.try_for_each(|item| self.loose(item.id).map(|_| ()))?;
        }
        Ok(())
    }

    /// Where on the ground something is, with a time that has what's left of a stack
    /// disappear when all of it would have.
    fn spot_after(&self, changed: &[ChangedItem]) -> Option<Spot> {
        let mut spot = self.spot?;
        let mut lying = self.items.iter().filter(|it| it.container == ON_GROUND);
        let left = lying.find_map(|old| {
            let is_left = |new: &&ChangedItem| {
                new.id == Some(old.id) && new.container == ON_GROUND && new.amount > 0
            };
            let new = changed.iter().find(is_left)?;
            let amount = u16::try_from(new.amount).ok()?;
            Some((&old.stack, amount))
        });
        if let Some((old, amount)) = left {
            let new = Stack {
                amount,
                ..old.clone()
            };
            spot.since += lasts(old) - lasts(&new);
        }
        Some(spot)
    }

    pub(super) fn plan(&self, changed: Vec<ChangedItem>) -> Move {
        // Only what the character wears uses up mana or gains experience, and the time of the
        // spells that someone cast on an item only depends on the character while it has the item.
        let counted = |item: ChangedItem| ChangedItem {
            own: item.own.as_ref().and_then(|own| {
                Own::change(own, |values| {
                    if item.container != WORN || item.theirs {
                        values.since = None;
                        values.since_experience = None;
                    }
                    let Some(time) = self.time else {
                        return;
                    };
                    let has_it = !item.theirs && item.container != ON_GROUND;
                    values.spells = values.spells.take().and_then(|spells| match has_it {
                        true => spells.begun(time),
                        false => spells.stopped(time),
                    });
                })
            }),
            ..item
        };
        // A pack can move with what's in it.
        let moved: Vec<_> = changed.iter().map(|it| (it.id, it.container)).collect();
        let is_elsewhere = |container: u32| {
            let moved = moved.iter().find(|(id, _)| *id == Some(container));
            match moved {
                Some((_, goes_to)) => *goes_to == ELSEWHERE,
                None => self.is_elsewhere(container),
            }
        };
        // What's left there stays where it was.
        let stored = |item: ChangedItem| match item.container {
            ELSEWHERE => ChangedItem {
                container: 0,
                theirs: true,
                ..item
            },
            container => ChangedItem {
                theirs: item.theirs || is_elsewhere(container),
                ..item
            },
        };
        Move {
            before: self.records.clone(),
            spot: self.spot_after(&changed),
            to: self.from.clone(),
            changed: changed.into_iter().map(stored).map(counted).collect(),
            stamp: self.stamp.clone(),
        }
    }

    /// Put an item in a pack, in front of the one at `position` there. The end
    /// is fine too, and so is everything after it. What's in a pack comes along.
    pub fn put(&self, id: u32, container: u32, position: u32) -> Result<(Move, Position), Refusal> {
        let item = self.get(id)?.clone();
        self.check_put(&item, container)?;
        let (place, position, mut changed) =
            self.make_room(Some(id), &item.stack, container, position)?;
        if (item.container, item.place) != (container, place) {
            changed.push(ChangedItem {
                container,
                place,
                ..(&item).into()
            });
        }
        if self.is_elsewhere(item.container) != self.is_elsewhere(container) {
            // It stays in there, but someone else has it.
            changed.extend(self.contents(id).map(ChangedItem::from));
        }
        Ok((self.plan(changed), position))
    }

    /// Move some of a stack to another one. Returns how many both have then.
    pub fn merge(&self, from: u32, to: u32, amount: u32) -> Result<(Move, [Item; 2]), Refusal> {
        let [mut from, mut to] = [self.get(from)?.clone(), self.get(to)?.clone()];
        if self.is_elsewhere(to.container) && self.room.is_some() {
            self.check_put(&from, to.container)?;
        } else if from.id != to.id {
            self.carried(to.id)?;
        }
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
        let (mut item, stack) = self.take(id, amount)?;
        self.check_put(&item, container)?;
        let (place, position, mut changed) = self.make_room(None, &stack, container, position)?;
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

    /// What's left of a stack if this many are taken, but not all, and those.
    fn take(&self, id: u32, amount: u32) -> Result<(Item, Stack), Refusal> {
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
        item.stack.amount -= amount;
        Ok((item, stack))
    }

    /// Wear an item, or hold it in a hand. What's there has to go first, which
    /// the client asks for by itself.
    pub fn wear(&self, id: u32, slots: EquipMask) -> Result<(Move, Item), Refusal> {
        let mut item = self.get(id)?.clone();
        if !fits(&item.stack, slots) {
            return Err(Refusal::WrongSlots);
        }
        let covers = |item: &Item| item.stack.definition.coverage.filter(|bits| *bits != 0);
        // Also what nobody sees now
        let mut worn = self.records.iter();
        let is_used = worn.any(|other| {
            if other.container != WORN || other.id == id {
                return false;
            }
            // Shirts and trousers both take the abdomen's slot, but can be worn
            // together. In retail captures, what players wore together never
            // covered the same.
            let known = self.items.iter().find(|item| item.id == other.id);
            match (covers(&item), known.and_then(covers)) {
                (Some(new), Some(there)) => new & there != 0,
                _ => {
                    let there = EquipMask::from_bits_retain(other.place);
                    // What's in the left hand, and what else there is
                    let (left, others, right) = match (slots, there) {
                        (EquipMask::SHIELD, _) => (Some(&item), there, known),
                        (_, EquipMask::SHIELD) => (known, slots, Some(&item)),
                        _ => (None, there, None),
                    };
                    // As in ACE, a second weapon only goes with another one for one hand.
                    if left.is_some_and(|it| is_for_one_hand(&it.stack.definition)) {
                        return others != EquipMask::MELEE_WEAPON && hand(others).is_some();
                    }
                    // Things can be thrown past a shield.
                    let is_missile = others == EquipMask::MISSILE_WEAPON;
                    if is_missile && right.is_some_and(|it| is_thrown(&it.stack.definition)) {
                        return false;
                    }
                    needs_same_hand(slots, there) || there.intersects(slots)
                }
            }
        });
        if is_used {
            return Err(Refusal::SlotsInUse);
        }
        let changed = Item {
            container: WORN,
            place: slots.bits(),
            ..item.clone()
        };
        let is_new = item != changed;
        item = changed;
        let changed = is_new.then(|| (&item).into()).into_iter().collect();
        Ok((self.plan(changed), item))
    }

    /// Have the next move leave an item different, such as with less mana.
    pub(crate) fn replace(&mut self, id: u32, stack: Stack) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.stack = stack;
        }
    }

    /// What the character wears as a shield, or all of its armor, clothes and shields.
    pub(crate) fn vestments(&self, only_shield: bool) -> Vec<u32> {
        let worn = self.items.iter().filter(|item| {
            let definition = &item.stack.definition;
            let is_shield = item.worn_in() == Some(EquipMask::SHIELD);
            item.worn_in().is_some() && definition.is_vestment() && (is_shield || !only_shield)
        });
        worn.map(|item| item.id).collect()
    }

    /// Store these items as they are now, after `replace`.
    pub(crate) fn change(&self, ids: &[u32]) -> Move {
        let changed = self.items.iter().filter(|item| ids.contains(&item.id));
        self.plan(changed.map(ChangedItem::from).collect())
    }

    /// The same if nobody had these items: the spells that someone cast on them end by the clock.
    fn stopped(&self) -> Self {
        let mut stopped = self.clone();
        if let Some(time) = self.time {
            for item in &mut stopped.items {
                item.stack.change_enchanted(|spells| spells.stopped(time));
            }
        }
        stopped
    }

    /// What someone gets in this move, who has `self`, becomes theirs, and the time of its
    /// spells goes by as they're played.
    fn begin_theirs(&self, planned: &mut Move) {
        let Some(time) = self.time else {
            return;
        };
        for item in planned.changed.iter_mut().filter(|item| item.theirs) {
            item.own = item.own.as_ref().and_then(|own| {
                Own::change(own, |values| {
                    values.spells = values.spells.take().and_then(|spells| spells.begun(time));
                })
            });
        }
    }

    /// Put an item on the ground.
    ///
    /// TODO: undecided: a pack has to be empty. In retail, it could have
    /// something in it, but then others have to be able to look into it.
    pub fn drop(mut self, id: u32, spot: Spot) -> Result<(Move, Item), Refusal> {
        let mut item = self.loose(id)?.clone();
        self.check_empty(id)?;
        self.spot = Some(spot);
        item.container = ON_GROUND;
        item.place = 0;
        Ok((self.plan(vec![(&item).into()]), item))
    }

    /// Have the character lose these to its new corpse `to`: coins, and one of each item.
    pub(crate) fn lose(&self, losses: &Losses, to: u32) -> Lost {
        let mut lost = Vec::new();
        let (mut whole, mut spent, mut left) = (Vec::new(), Vec::new(), Vec::new());
        let mut message = Vec::new();
        let theirs = |id: Option<u32>, item: &Item, amount: u32, place: usize| ChangedItem {
            id,
            amount,
            container: 0,
            place: place as u32,
            theirs: true,
            ..item.into()
        };

        let mut changed = Vec::new();
        let mut owed = losses.coins;
        let coins = self.items.iter().filter(|it| it.stack.class() == PYREAL);
        for item in coins.clone() {
            let paid = owed.min(item.stack.amount.into());
            owed -= paid;
            let mut item = item.clone();
            item.stack.amount -= paid as u16;
            match (paid, item.stack.amount) {
                (0, _) => continue,
                (_, 0) => spent.push(item.id),
                _ => left.push(item.clone()),
            }
            changed.push((&item).into());
        }
        if let Some(coin) = coins.clone().next() {
            let total = losses.coins - owed;
            let mut rest = total;
            while rest > 0 {
                let amount = rest.min(coin.stack.definition.max_stack.max(1).into());
                rest -= amount;
                lost.push(theirs(None, coin, amount, lost.len()));
            }
            match total {
                0 => {}
                1 => message.push(coin.stack.definition.name.clone()),
                _ => {
                    let coins = coin.stack.definition.plural();
                    message.push(format!("{} {coins}", grouped(total.into())));
                }
            }
        }

        let items = losses.items.iter().filter_map(|id| self.carried(*id).ok());
        for item in items {
            message.push(format!("your {}", item.stack.definition.name));
            if item.stack.amount == 1 {
                whole.push(item.id);
                lost.push(theirs(Some(item.id), item, 1, lost.len()));
                continue;
            }
            lost.push(theirs(None, item, 1, lost.len()));
            let mut item = item.clone();
            item.stack.amount -= 1;
            changed.push((&item).into());
            left.push(item);
        }
        changed.extend(lost);
        let mut planned = self.plan(changed);
        planned.to = Some(Recipient {
            id: to,
            before: Vec::new(),
        });
        let message = match message.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, others)) => format!("{}, and {last}", others.join(", ")),
            None => String::new(),
        };
        Lost {
            planned,
            whole,
            spent,
            left,
            message: format!("You've lost {message}!"),
        }
    }

    /// Put some of a stack on the ground, but not all. Returns the same as
    /// `split`.
    pub fn split_to_ground(
        mut self,
        id: u32,
        amount: u32,
        spot: Spot,
    ) -> Result<(Move, Item, Item), Refusal> {
        self.loose(id)?;
        let (item, stack) = self.take(id, amount)?;
        self.spot = Some(spot);
        let new = Item {
            id: 0,
            stack,
            container: ON_GROUND,
            place: 0,
        };
        let changed = vec![
            (&item).into(),
            ChangedItem {
                id: None,
                ..(&new).into()
            },
        ];
        Ok((self.plan(changed), item, new))
    }

    /// All or some of a stack, and what's left of it then.
    pub(crate) fn part(&self, id: u32, amount: u32) -> Result<(Stack, Option<Item>), Refusal> {
        let item = self.carried(id)?;
        if amount == u32::from(item.stack.amount) {
            return Ok((item.stack.clone(), None));
        }
        let (left, stack) = self.take(id, amount)?;
        Ok((stack, Some(left)))
    }

    /// Give all or some of a stack to the character `to`, who has `theirs`. It goes
    /// to the start of the first pack with room, as that's where their client shows
    /// it. Returns what's left, and what they get. That has no ID if it's new.
    ///
    /// TODO: undecided: a pack has to be empty, as in `drop`.
    pub fn give(
        &self,
        id: u32,
        amount: u32,
        to: u32,
        theirs: &Self,
    ) -> Result<(Move, Option<Item>, Item), Refusal> {
        self.loose(id)?;
        let (stack, left) = self.stopped().part(id, amount)?;
        self.check_empty(id)?;
        let room = theirs.stopped().first_room(&stack);
        let (container, place, mut changed) = room.ok_or(Refusal::TheirsFull)?;
        let mut new = Item {
            id: if left.is_some() { 0 } else { id },
            stack,
            container,
            place,
        };
        changed.push(ChangedItem {
            id: left.is_none().then_some(id),
            ..(&new).into()
        });
        for item in &mut changed {
            item.theirs = true;
        }
        changed.extend(left.as_ref().map(ChangedItem::from));
        let mut planned = self.plan(changed);
        planned.to = Some(Recipient {
            id: to,
            before: theirs.records.clone(),
        });
        theirs.begin_theirs(&mut planned);
        if let Some(time) = theirs.time {
            new.stack.change_enchanted(|spells| spells.begun(time));
        }
        Ok((planned, left, new))
    }

    /// Swap whole items with the character `to`, who has `theirs`. What each gets
    /// goes to the same place as gifts, and what they give makes room for it.
    /// Returns what both have then, the character first.
    pub fn trade(
        &self,
        gives: &[u32],
        to: u32,
        theirs: &Self,
        gets: &[u32],
    ) -> Result<(Move, [Self; 2]), Refusal> {
        let (mut own, given) = self.stopped().without(gives)?;
        let (mut others, gotten) = theirs.stopped().without(gets)?;
        let mut changed = BTreeMap::new();
        own.receive(gotten, false, &mut changed)?;
        let received = others.receive(given, true, &mut changed);
        received.map_err(|_| Refusal::TheirsFull)?;
        let mut planned = self.plan(changed.into_values().collect());
        planned.to = Some(Recipient {
            id: to,
            before: theirs.records.clone(),
        });
        theirs.begin_theirs(&mut planned);
        for inventory in [&mut own, &mut others] {
            if let Some(time) = inventory.time {
                for item in &mut inventory.items {
                    item.stack.change_enchanted(|spells| spells.begun(time));
                }
            }
        }
        Ok((planned, [own, others]))
    }

    /// Take these out. Returns what's left, and them.
    fn without(&self, ids: &[u32]) -> Result<(Self, Vec<Item>), Refusal> {
        let mut left = self.clone();
        let mut taken = Vec::new();
        for &id in ids {
            taken.push(left.loose(id)?.clone());
            self.check_empty(id)?;
            left.records.retain(|record| record.id != id);
            left.items.retain(|item| item.id != id);
        }
        Ok((left, taken))
    }

    /// Put all of these in, and add how items change to `changed`.
    fn receive(
        &mut self,
        mut items: Vec<Item>,
        theirs: bool,
        changed: &mut BTreeMap<u32, ChangedItem>,
    ) -> Result<(), Refusal> {
        // The rest can go into new packs, whatever was offered first.
        items.sort_by_key(|item| item.stack.capacity().is_none());
        for item in items {
            let room = self.first_room(&item.stack);
            let (container, place, moved) = room.ok_or(Refusal::BadContainer)?;
            for moved in moved {
                let Some(id) = moved.id else { continue };
                let items = self.items.iter_mut().filter(|item| item.id == id);
                items.for_each(|item| item.place = moved.place);
                let records = self.records.iter_mut().filter(|record| record.id == id);
                records.for_each(|record| record.place = moved.place);
                changed.insert(id, ChangedItem { theirs, ..moved });
            }
            let item = Item {
                container,
                place,
                ..item
            };
            let new = ChangedItem {
                theirs,
                ..(&item).into()
            };
            self.records.push(ItemRecord {
                id: item.id,
                class: new.class,
                amount: new.amount,
                container,
                place,
                uses: new.uses,
                own: new.own.clone(),
            });
            changed.insert(item.id, new);
            self.items.push(item);
            self.items.sort_by_key(|item| (item.place, item.id));
        }
        Ok(())
    }

    /// Nothing can be in a pack that leaves, not even something that nobody sees
    /// now.
    pub(crate) fn check_empty(&self, id: u32) -> Result<(), Refusal> {
        let mut records = self.records.iter();
        if records.any(|record| record.container == id) {
            return Err(Refusal::NotEmpty);
        }
        Ok(())
    }

    /// Room at the start of the first pack that has some: which pack and place, and
    /// how others there move.
    fn first_room(&self, stack: &Stack) -> Option<(u32, u32, Vec<ChangedItem>)> {
        let packs = self.contents(0);
        let packs = packs.filter(|item| item.stack.capacity().is_some());
        let packs = packs.map(|pack| pack.id);
        let packs = packs.filter(|id| !self.closed.contains(id));
        let mut containers = std::iter::once(0).chain(packs);
        containers.find_map(|container| {
            let room = self.make_room(None, stack, container, 0);
            room.ok().map(|(place, _, moved)| (container, place, moved))
        })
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
        let is_pack = stack.takes_pack_slot();
        let capacity = match container {
            0 if is_pack => MAX_SIDE_PACKS,
            0 => MAX_PACK_ITEMS,
            ELSEWHERE => {
                let room = self.room.ok_or(Refusal::BadContainer)?;
                if is_pack { room.packs } else { room.items }
            }
            _ => {
                let pack = self.get(container).map_err(|_| Refusal::BadContainer)?;
                if self.room.is_none() && self.carried(container).is_err() {
                    return Err(Refusal::BadContainer);
                }
                let capacity = pack.stack.capacity().filter(|_| !is_pack);
                capacity.ok_or(Refusal::BadContainer)?
            }
        };
        let others: Vec<&Item> = self
            .contents(container)
            .filter(|item| item.stack.takes_pack_slot() == is_pack)
            .filter(|item| Some(item.id) != moving)
            .collect();
        let was_there = moving
            .and_then(|id| self.get(id).ok())
            .is_some_and(|item| item.container == container);
        if !was_there && others.len() + self.hidden(container) >= usize::from(capacity) {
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

    /// How many items in a pack nobody sees now. They could be back later, and
    /// need room then.
    fn hidden(&self, container: u32) -> usize {
        let theirs = self.from.as_ref().map(|from| &from.before[..]);
        let (records, container) = match container {
            ELSEWHERE => (theirs.unwrap_or_default(), 0),
            _ if self.is_elsewhere(container) => (theirs.unwrap_or_default(), container),
            _ => (&self.records[..], container),
        };
        let hidden = records.iter().filter(|record| {
            record.container == container && self.items.iter().all(|item| item.id != record.id)
        });
        hidden.count()
    }

    /// Find places for new items or packs in front of all others in the main
    /// pack, each in front of the one before it. That's where the client puts
    /// those that it's told about. Also returns how others move to make room, or
    /// `None` if there isn't enough.
    pub(super) fn room_in_front(
        &self,
        count: usize,
        is_pack: bool,
    ) -> Option<(Vec<u32>, Vec<ChangedItem>)> {
        if count == 0 {
            return Some(Default::default());
        }
        let capacity = if is_pack {
            MAX_SIDE_PACKS
        } else {
            MAX_PACK_ITEMS
        };
        let others: Vec<&Item> = self
            .contents(0)
            .filter(|item| item.stack.takes_pack_slot() == is_pack)
            .collect();
        if others.len() + self.hidden(0) + count > usize::from(capacity) {
            return None;
        }
        // At most 102 of each, so this can't be too large.
        let count = count as u32;
        let first = others.first().map(|item| item.place);
        if let Some(first) = first.filter(|first| *first > count) {
            let place = |index| u64::from(first) * u64::from(count - index) / u64::from(count + 1);
            let places = (0..count).map(|index| place(index) as u32);
            return Some((places.collect(), Vec::new()));
        }
        let places = (0..count).map(|index| (count - index) * PLACE_GAP);
        let moved = others
            .iter()
            .zip(count + 1..)
            .map(|(item, index)| ChangedItem {
                place: index * PLACE_GAP,
                ..(*item).into()
            });
        Some((places.collect(), moved.collect()))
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
            theirs: false,
            uses: item.stack.uses,
            own: item.stack.own_text(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::items::Own;
    use crate::items::definitions::{by_class, temporary};
    use crate::items::own::Values;
    use crate::items::store::Items;
    use crate::salvage::STEEL_BAG;

    const OWNER: u32 = 7;
    const SACK: u32 = 166;
    const APPLE: u32 = 258;
    const BREAD: u32 = 259;
    const DAGGER: u32 = 314;
    const SHIRT: u32 = 130;

    fn has(items: &Items) -> Inventory {
        let (inventory, wrong) = Inventory::new(items.list(OWNER), &by_class(temporary()));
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

    /// What the character has, who reaches for the first item of the container.
    fn reaches(items: &Items, chest: u32) -> (Inventory, u32) {
        let (contents, _) = Inventory::new(items.list(chest), &by_class(temporary()));
        let (id, mut inventory) = (contents.items()[0].id, has(items));
        inventory.reach_into(chest, &contents, None);
        (inventory, id)
    }

    fn listed(items: &Items, owner: u32) -> Vec<(u32, u32)> {
        let items = items.list(owner).into_iter();
        items.map(|item| (item.class, item.amount)).collect()
    }

    const CHEST: u32 = 0x6000_0000;

    #[test]
    fn a_corpse_gets_what_its_character_loses() {
        const CORPSE: u32 = 0x6100_0000;
        let mut items = Items::default();
        for (class, amount) in [
            (PYREAL, 3),
            (PYREAL, 25_000),
            (PYREAL, 25_000),
            (PYREAL, 25_000),
            (DAGGER, 1),
            (APPLE, 5),
        ] {
            items.give(OWNER, stack(class, amount)).unwrap();
        }
        let inventory = has(&items);
        let ids: Vec<u32> = inventory.items().iter().map(|item| item.id).collect();
        let [few, full, part, rest, dagger, apples] = ids[..] else {
            panic!("{ids:?}");
        };
        let losses = Losses {
            coins: 37_502,
            items: vec![dagger, apples],
        };
        let lost = inventory.lose(&losses, CORPSE);
        let message = "You've lost 37,502 Pyreals, your Dagger, and your Apple!";
        assert_eq!(lost.message, message);
        assert_eq!((lost.whole, lost.spent), (vec![dagger], vec![few, full]));
        let left = lost.left.iter().map(|item| (item.id, item.stack.amount));
        assert!(left.eq([(part, 12_501), (apples, 4)]));
        items.change(OWNER, &lost.planned).unwrap().unwrap();
        let inside = [(PYREAL, 25_000), (PYREAL, 12_502), (DAGGER, 1), (APPLE, 1)];
        let mut in_corpse = items.list(CORPSE);
        in_corpse.sort_by_key(|item| item.place);
        let in_corpse = in_corpse.iter().map(|item| (item.class, item.amount));
        assert!(in_corpse.eq(inside));
        let left = [(part, 12_501), (rest, 25_000), (apples, 4)];
        let has = items.list(OWNER).into_iter();
        assert!(has.map(|item| (item.id, item.amount)).eq(left));

        // Someone else's items don't count, and one thing alone needs no comma.
        let losses = Losses {
            coins: 0,
            items: vec![999, apples],
        };
        let lost = inventory.lose(&losses, CORPSE);
        assert_eq!(lost.message, "You've lost your Apple!");
    }

    fn filled(new: &[(u32, u16)]) -> Items {
        let mut items = Items::default();
        let new = new
            .iter()
            .map(|(class, amount)| NewItem::new(*class, *amount));
        let planned = Move::fill(Vec::new(), &new.collect::<Vec<_>>());
        items.change(CHEST, &planned).unwrap().unwrap();
        items
    }

    #[test]
    fn a_container_is_filled_and_emptied_at_once() {
        let mut items = filled(&[(APPLE, 5), (APPLE, 5), (DAGGER, 1)]);
        assert_eq!(listed(&items, CHEST), [(APPLE, 5), (APPLE, 5), (DAGGER, 1)]);
        let bread = NewItem::new(BREAD, 2);
        let refill = Move::fill(items.list(CHEST), &[bread]);
        assert!(items.change(CHEST, &refill).unwrap().is_some());
        assert_eq!(listed(&items, CHEST), [(BREAD, 2)]);
        // Not if something else happened to it in between
        assert_eq!(items.change(CHEST, &refill).unwrap(), None);
        let clear = Move::fill(items.list(CHEST), &[]);
        assert!(items.change(CHEST, &clear).unwrap().is_some());
        assert_eq!(listed(&items, CHEST), []);
    }

    #[test]
    fn a_container_can_get_more_in_front_of_what_it_has() {
        let mut items = filled(&[(APPLE, 5), (DAGGER, 1)]);
        let before = items.list(CHEST);
        let new = [NewItem::new(BREAD, 2), NewItem::new(APPLE, 1)];
        let more = Move::fill_up(before.clone(), &new);
        assert!(items.change(CHEST, &more).unwrap().is_some());
        // Only once
        assert_eq!(items.change(CHEST, &more).unwrap(), None);
        let mut inside = items.list(CHEST);
        inside.sort_by_key(|it| it.place);
        let classes = inside.iter().map(|it| (it.class, it.amount));
        assert!(classes.eq([(BREAD, 2), (APPLE, 1), (APPLE, 5), (DAGGER, 1)]));
        let kept = inside[2..].iter().map(|it| it.id);
        assert!(kept.eq(before.iter().map(|it| it.id)));

        // Everything keeps its order the next time, too.
        let more = Move::fill_up(items.list(CHEST), &new);
        assert!(items.change(CHEST, &more).unwrap().is_some());
        let mut then = items.list(CHEST);
        then.sort_by_key(|it| it.place);
        let kept = then[2..].iter().map(|it| it.id);
        assert!(kept.eq(inside.iter().map(|it| it.id)));
    }

    #[test]
    fn what_someone_takes_out_of_a_container_keeps_its_id() {
        let mut items = filled(&[(DAGGER, 1), (APPLE, 5)]);
        let (inventory, dagger) = reaches(&items, CHEST);
        assert!(!inventory.has(dagger), "not yet");
        let (planned, position) = inventory.put(dagger, 0, 0).unwrap();
        assert_eq!(position, 0);
        assert!(items.change(OWNER, &planned).unwrap().is_some());
        assert_eq!(items.list(OWNER)[0].id, dagger);
        assert_eq!(listed(&items, CHEST), [(APPLE, 5)]);
        assert_eq!(items.change(OWNER, &planned).unwrap(), None, "only once");
        assert_eq!(listed(&items, OWNER), [(DAGGER, 1)]);
    }

    #[test]
    fn someone_can_take_a_part_out_of_a_container() {
        let mut items = filled(&[(APPLE, 5)]);
        let (inventory, apples) = reaches(&items, CHEST);
        let (planned, ..) = inventory.split(apples, 0, 0, 2).unwrap();
        items.change(OWNER, &planned).unwrap().unwrap();
        assert_eq!(listed(&items, CHEST), [(APPLE, 3)]);
        let own = items.list(OWNER)[0].id;
        for (amount, left) in [(1, vec![(APPLE, 2)]), (2, vec![])] {
            let (inventory, apples) = reaches(&items, CHEST);
            let (planned, _) = inventory.merge(apples, own, amount).unwrap();
            items.change(OWNER, &planned).unwrap().unwrap();
            assert_eq!(listed(&items, CHEST), left);
        }
        assert_eq!(listed(&items, OWNER), [(APPLE, 5)]);
    }

    #[test]
    fn what_is_in_a_container_cannot_be_used_like_something_carried() {
        let mut items = filled(&[(APPLE, 5)]);
        items.give(OWNER, stack(APPLE, 3)).unwrap();
        let (inventory, theirs) = reaches(&items, CHEST);
        let own = items.list(OWNER)[0].id;
        let spot = Spot {
            position: crate::movement::Position::HOLTBURG,
            since: 0.0,
        };
        let refused = Some(Refusal::NotCarried);
        assert_eq!(inventory.merge(own, theirs, 1).err(), refused);
        assert_eq!(inventory.clone().drop(theirs, spot).err(), refused);
        assert_eq!(inventory.give(theirs, 1, 8, &has(&items)).err(), refused);
        // Nothing can be put in there.
        let full = Some(Refusal::BadContainer);
        for container in [CHEST, ELSEWHERE] {
            assert_eq!(inventory.put(own, container, 0).err(), full);
        }
    }

    /// Whatever is moved between a character and a chest, nothing is lost or created, and
    /// both can tell what there is then.
    #[test]
    fn a_chest_with_room_loses_and_creates_nothing() {
        let room = Capacity { items: 4, packs: 1 };
        let mut items = filled(&[(APPLE, 60), (BREAD, 9), (DAGGER, 1)]);
        for (class, amount) in [(SACK, 1), (SACK, 1), (APPLE, 90), (BREAD, 90), (SHIRT, 1)] {
            items.give(OWNER, stack(class, amount)).unwrap();
        }
        let all = |items: &Items| {
            let mut sums = totals(items);
            for (class, amount) in listed(items, CHEST) {
                *sums.entry(class).or_default() += amount;
            }
            sums
        };
        let before = all(&items);
        let mut random = Random(11);
        let mut done = [0; 3];
        let (mut most_nested, mut full_packs) = (0, 0);
        for _ in 0..5_000 {
            let (contents, _) = Inventory::new(items.list(CHEST), &by_class(temporary()));
            let mut inventory = has(&items);
            inventory.reach_into(CHEST, &contents, Some(room));
            let ids: Vec<u32> = inventory.items().iter().map(|item| item.id).collect();
            let mut any = || ids[random.below(ids.len() as u32) as usize];
            let (id, other) = (any(), any());
            let pack = inventory
                .items()
                .iter()
                .filter(|it| it.stack.class() == SACK);
            let packs: Vec<u32> = pack.map(|it| it.id).collect();
            let pack = packs[random.below(packs.len() as u32) as usize];
            let to = [0, ELSEWHERE, ELSEWHERE, pack, other][random.below(5) as usize];
            let id = [id, id, id, pack][random.below(4) as usize];
            let kind = random.below(3);
            let position = random.below(5);
            let planned = match kind {
                0 => inventory.put(id, to, position).map(|it| it.0),
                1 => inventory
                    .split(id, to, position, 1 + random.below(30))
                    .map(|it| it.0),
                _ => inventory
                    .merge(id, other, 1 + random.below(30))
                    .map(|it| it.0),
            };
            let Ok(planned) = planned else { continue };
            let moved = items.change(OWNER, &planned).unwrap().unwrap();
            done[kind as usize] += 1;
            assert_eq!(all(&items), before);
            let (_, there) = inventory.elsewhere_after(&planned, &moved.new_ids).unwrap();
            let mut there: Vec<_> = there
                .iter()
                .map(|it| (it.id, u32::from(it.stack.amount), it.container, it.place))
                .collect();
            there.sort_unstable();
            let stored = items.list(CHEST);
            let known = |it: &ItemRecord| (it.id, it.amount, it.container, it.place);
            assert_eq!(there, stored.iter().map(known).collect::<Vec<_>>());
            // Everything is where it can be found, for both.
            for owner in [OWNER, CHEST] {
                let (_, wrong) = Inventory::new(items.list(owner), &by_class(temporary()));
                assert_eq!(wrong, []);
            }
            let own = inventory.after(&planned, &moved.new_ids);
            let own = crate::items::carried(&own).len();
            assert_eq!(own, items.list(OWNER).len());
            let main: Vec<_> = stored.iter().filter(|it| it.container == 0).collect();
            let packs = main.iter().filter(|it| it.class == SACK).count();
            assert!(packs <= 1 && main.len() - packs <= 4);
            most_nested = most_nested.max(stored.len() - main.len());
            let is_full = |id| inventory.contents(id).next().is_some();
            let crosses = |it: &ChangedItem| {
                let before = inventory.items().iter().find(|item| Some(item.id) == it.id);
                before.is_some_and(|item| {
                    is_full(item.id) && inventory.is_elsewhere(item.container) != it.theirs
                })
            };
            let moves_full = planned.changed.iter().any(crosses);
            full_packs += usize::from(moves_full);
        }
        assert!(
            most_nested > 2 && full_packs > 20,
            "{most_nested} {full_packs}"
        );
        assert!(done.iter().all(|done| *done > 50), "{done:?}");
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
            (DAGGER, 1),
            (DAGGER, 1),
            (SHIRT, 1),
        ] {
            items.give(OWNER, stack(class, amount)).unwrap();
        }
        let before = totals(&items);
        let mut random = Random(7);
        let mut done = [0; 4];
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
            let kind = random.below(4) as usize;
            let planned = match kind {
                0 => inventory
                    .put(id, container, position)
                    .map(|(planned, _)| planned),
                1 => inventory
                    .merge(id, other, random.below(12))
                    .map(|(planned, _)| planned),
                2 => {
                    let slots = [EquipMask::MELEE_WEAPON, EquipMask::from_bits_retain(0x1E)];
                    let slots = slots[random.below(2) as usize];
                    inventory.wear(id, slots).map(|(planned, _)| planned)
                }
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
            let mut slots: Vec<u32> = after.contents(WORN).map(|item| item.place).collect();
            let count = slots.len();
            slots.sort();
            slots.dedup();
            assert_eq!(slots.len(), count, "two in the same slots");
        }
        assert!(done.iter().all(|done| *done > 10), "{done:?}");
    }

    #[test]
    fn what_there_is_after_a_move_is_what_the_store_has() {
        let mut items = Items::default();
        items.give(OWNER, stack(APPLE, 9)).unwrap();
        items.give(OWNER, stack(BREAD, 3)).unwrap();
        let spot = Spot {
            position: crate::movement::Position::HOLTBURG,
            since: 1.0,
        };
        for step in 0..3 {
            let mut inventory = has(&items);
            for row in items.on_ground() {
                let (item, spot) = row.item(&by_class(temporary())).unwrap();
                inventory.reach_for(item, spot);
            }
            let apples = inventory.items()[0].id;
            let on_ground = items.on_ground().first().map(|row| row.id);
            let planned = match step {
                0 => {
                    inventory
                        .clone()
                        .split_to_ground(apples, 4, spot)
                        .unwrap()
                        .0
                }
                1 => inventory.merge(on_ground.unwrap(), apples, 3).unwrap().0,
                _ => inventory.merge(on_ground.unwrap(), apples, 1).unwrap().0,
            };
            let moved = items.change(OWNER, &planned).unwrap().unwrap();
            let after = inventory.after(&planned, &moved.new_ids);
            let mut after: Vec<_> = after
                .iter()
                .map(|item| (item.id, u32::from(item.stack.amount), item.container))
                .collect();
            after.sort();
            let carried = items.list(OWNER).into_iter();
            let mut stored: Vec<_> = carried
                .map(|item| (item.id, item.amount, item.container))
                .collect();
            let lying = items.on_ground().into_iter();
            stored.extend(lying.map(|row| (row.id, row.amount, ON_GROUND)));
            stored.sort();
            assert_eq!(after, stored, "{step}");
        }
        assert_eq!(items.on_ground(), []);
    }

    /// Two characters who swap things until one is full, and then some more.
    #[test]
    fn no_swaps_lose_or_create_anything() {
        const OTHER: u32 = 8;
        let mut items = Items::default();
        let definitions = by_class(temporary());
        let of = |items: &Items, id| Inventory::new(items.list(id), &definitions).0;
        for (owner, packs) in [(OWNER, 6), (OTHER, 3)] {
            for _ in 0..packs {
                items.give(owner, stack(SACK, 1)).unwrap();
            }
            for amount in 1..=90 {
                items.give(owner, stack(APPLE, amount)).unwrap();
            }
        }
        let all = |items: &Items| {
            let mut all = [items.list(OWNER), items.list(OTHER)].concat();
            all.sort_by_key(|item| item.id);
            let all = all.iter().map(|item| (item.id, item.class, item.amount));
            all.collect::<Vec<_>>()
        };
        let before = all(&items);
        let mut random = Random(11);
        let [mut done, mut full] = [0; 2];
        for _ in 0..600 {
            let [mine, theirs] = [OWNER, OTHER].map(|id| of(&items, id));
            let mut some = |from: &Inventory, most: u32| {
                let count = random.below(most);
                let ids = from.items().iter().map(|item| item.id);
                let mut ids: Vec<u32> = ids.filter(|id| from.check_empty(*id).is_ok()).collect();
                let mut some = Vec::new();
                for _ in 0..count.min(ids.len() as u32) {
                    some.push(ids.swap_remove(random.below(ids.len() as u32) as usize));
                }
                some
            };
            let [gives, gets] = [some(&mine, 40), some(&theirs, 25)];
            match mine.trade(&gives, OTHER, &theirs, &gets) {
                Ok((planned, after)) => {
                    items.change(OWNER, &planned).unwrap().unwrap();
                    for (id, after) in [(OWNER, &after[0]), (OTHER, &after[1])] {
                        let stored = of(&items, id);
                        assert_eq!(after.items(), stored.items());
                        let main = stored.contents(0);
                        let packs = main.filter(|item| item.stack.capacity().is_some());
                        assert!(packs.count() <= 7);
                    }
                    let [mine, theirs] = after;
                    assert!(gives.iter().all(|id| theirs.has(*id) && !mine.has(*id)));
                    assert!(gets.iter().all(|id| mine.has(*id) && !theirs.has(*id)));
                    done += 1;
                }
                Err(Refusal::TheirsFull | Refusal::BadContainer) => full += 1,
                Err(other) => panic!("{other:?}"),
            }
            assert_eq!(all(&items), before);
        }
        assert!(done > 50 && full > 50, "{done} {full}");
    }

    /// What comes in a new pack's company can go into it, whatever is offered first.
    #[test]
    fn new_packs_have_room_for_the_rest() {
        let mut items = Items::default();
        for _ in 0..102 {
            items.give(OWNER, stack(APPLE, 1)).unwrap();
        }
        let mut theirs = Items::default();
        theirs.give(8, stack(SACK, 1)).unwrap();
        theirs.give(8, stack(BREAD, 1)).unwrap();
        let definitions = by_class(temporary());
        let records = theirs.list(8).into_iter().map(|record| ItemRecord {
            id: record.id + 1000,
            ..record
        });
        let (theirs, _) = Inventory::new(records.collect(), &definitions);
        let [sack, bread] = [0, 1].map(|index| theirs.items()[index].id);
        for gets in [[sack, bread], [bread, sack]] {
            let (_, [mine, _]) = has(&items).trade(&[], 8, &theirs, &gets).unwrap();
            assert_eq!(mine.carried(bread).unwrap().container, sack);
        }
    }

    #[test]
    fn impossible_swaps_are_refused() {
        let record = |id, class, container| ItemRecord {
            id,
            class,
            amount: 1,
            container,
            place: id,
            uses: None,
            own: None,
        };
        let definitions = by_class(temporary());
        let of = |records| Inventory::new(records, &definitions).0;
        let mine = of(vec![
            record(1, SACK, 0),
            record(2, APPLE, 1),
            record(3, APPLE, 0),
        ]);
        // Nobody sees what's in the pack now.
        let theirs = of(vec![record(4, SACK, 0), record(5, 12_345, 4)]);
        for (gives, gets, refusal) in [
            (vec![4], vec![], Refusal::NotCarried),
            (vec![], vec![3], Refusal::NotCarried),
            (vec![3, 3], vec![], Refusal::NotCarried),
            (vec![1], vec![], Refusal::NotEmpty),
            (vec![2, 1], vec![], Refusal::NotEmpty),
            (vec![], vec![4], Refusal::NotEmpty),
        ] {
            let refused = mine.trade(&gives, 8, &theirs, &gets).map(|_| ());
            assert_eq!(refused, Err(refusal), "{gives:?} {gets:?}");
        }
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
            uses: None,
            own: None,
        };
        let [sack, inner, apple] = [
            record(11, SACK, 0),
            record(12, SACK, 11),
            record(13, APPLE, 0),
        ];
        let inside = record(14, APPLE, 11);
        let wrong = [
            record(15, APPLE, 13),
            record(16, APPLE, 19),
            record(17, APPLE, 12),
        ];
        let all = [vec![inside, sack, inner.clone(), apple], wrong.to_vec()].concat();
        let (inventory, left_out) = Inventory::new(all.clone(), &by_class(temporary()));
        let ids: Vec<u32> = inventory.items().iter().map(|item| item.id).collect();
        assert_eq!(ids, [11, 13, 14]);
        assert_eq!(left_out, [vec![inner], wrong.to_vec()].concat());
        // The store has to compare all of it.
        assert_eq!(inventory.put(13, 11, 0).unwrap().0.before, all);
    }

    /// A dagger as every other, and one with these values.
    fn two_daggers(values: Values) -> Inventory {
        let own = Own::new(values).unwrap();
        let mut items = Items::default();
        let new = [
            NewItem::new(DAGGER, 1),
            NewItem {
                own: Some(own),
                ..NewItem::new(DAGGER, 1)
            },
        ];
        items.change(OWNER, &Move::fill(Vec::new(), &new)).unwrap();
        has(&items)
    }

    #[test]
    fn an_item_has_its_own_values_and_others_of_its_class_do_not() {
        let inventory = two_daggers(Values {
            value: Some(5000),
            damage: Some(30),
            material: Some(60),
            workmanship: Some(7),
            ..Values::default()
        });
        let worth = |items: &[Item]| -> Vec<_> {
            let mut items: Vec<_> = items.iter().collect();
            items.sort_by_key(|item| item.id);
            let items = items.into_iter();
            items
                .map(|item| {
                    let weapon = item.stack.definition.any_weapon().unwrap();
                    let own = item.stack.own.as_ref().map(|own| own.values().workmanship);
                    (item.stack.value(), weapon.damage.most, own)
                })
                .collect()
        };
        let expected = [(40, 4.0, None), (5000, 30.0, Some(Some(7)))];
        assert_eq!(worth(inventory.items()), expected);
        // Whichever of them moves
        for item in inventory.items() {
            let (planned, moved) = inventory.wear(item.id, EquipMask::MELEE_WEAPON).unwrap();
            assert_eq!(moved.stack, item.stack);
            assert_eq!(worth(&inventory.after(&planned, &[])), expected);
        }
    }

    /// Two bags can be the same apart from how many units they have, which is in the name.
    #[test]
    fn a_bag_of_salvage_keeps_its_name() {
        let own = Own::new(Values {
            value: Some(11),
            workmanship: Some(3),
            items: Some(1),
            ..Values::default()
        });
        let own = own.map(|own| own.text().clone());
        let bag = |id, units| ItemRecord {
            id,
            class: STEEL_BAG,
            amount: 1,
            container: 0,
            place: id,
            uses: Some(units),
            own: own.clone(),
        };
        let known = by_class(temporary());
        let (inventory, _) = Inventory::new(vec![bag(1, 2), bag(2, 3)], &known);
        let names = |items: &[Item]| {
            let mut items: Vec<_> = items.iter().collect();
            items.sort_by_key(|item| item.id);
            let items = items.into_iter();
            let names = items.map(|item| item.stack.definition.name.clone());
            names.collect::<Vec<_>>()
        };
        let expected = ["Salvage (2)", "Salvage (3)"];
        assert_eq!(names(inventory.items()), expected);
        for id in [1, 2] {
            let (planned, _) = inventory.put(id, 0, 1).unwrap();
            assert_eq!(names(&inventory.after(&planned, &[])), expected);
        }
    }

    /// Nobody may lose an item because of what's stored with it.
    #[test]
    fn items_whose_own_values_make_no_sense_are_left_out() {
        let inventory = two_daggers(Values {
            value: Some(1),
            ..Values::default()
        });
        let known = by_class(temporary());
        for (own, class) in [
            ("", DAGGER),
            ("7", DAGGER),
            ("value=-1", DAGGER),
            ("value=1.5", DAGGER),
            ("value=1;value=2", DAGGER),
            ("value=1;", DAGGER),
            ("speed=1", DAGGER),
            ("value=1", APPLE), // Those can be in stacks.
        ] {
            let mut records = inventory.records.clone();
            records[1].own = Some(own.into());
            records[1].class = class;
            let (inventory, left_out) = Inventory::new(records.clone(), &known);
            assert_eq!(left_out, records[1..], "{own}");
            let planned = inventory.wear(records[0].id, EquipMask::MELEE_WEAPON);
            assert_eq!(planned.unwrap().0.before, records);
        }
    }

    /// Its owner can still put it anywhere that's theirs.
    #[test]
    fn an_attuned_item_stays_with_its_owner() {
        const AXE: u32 = 5027;
        let mut items = Items::default();
        items.give(OWNER, stack(SACK, 1)).unwrap();
        items.give(OWNER, stack(AXE, 1)).unwrap();
        let inventory = has(&items);
        let [sack, axe] = [0, 1].map(|index| inventory.items()[index].id);
        let spot = Spot {
            position: crate::movement::Position::HOLTBURG,
            since: 1.0,
        };
        let nobody = Inventory::default();
        let refused = Err(Refusal::Attuned);
        assert_eq!(inventory.clone().drop(axe, spot).map(|_| ()), refused);
        let split = inventory.clone().split_to_ground(axe, 1, spot);
        assert_eq!(split.map(|_| ()), refused);
        assert_eq!(inventory.give(axe, 1, 8, &nobody).map(|_| ()), refused);
        let trade = inventory.trade(&[axe], 8, &nobody, &[]);
        assert_eq!(trade.map(|_| ()), refused);
        assert!(inventory.put(axe, sack, 0).is_ok());
        assert!(inventory.wear(axe, EquipMask::MELEE_WEAPON).is_ok());
        assert!(inventory.hand_in(Some(axe), &[]).is_ok(), "NPCs take them");
    }

    /// In ACE, the time that's left belongs to the item.
    #[test]
    fn the_time_of_spells_goes_on_with_whoever_has_the_item() {
        let shirt = |id, own: &str| ItemRecord {
            id,
            class: SHIRT,
            amount: 1,
            container: 0,
            place: id,
            uses: None,
            own: Some(own.into()),
        };
        let spell = |name, until: u32| format!("{name}=51,160,1,7,1800,{until},36868,28,20");
        let known = by_class(temporary());
        let of = |records: Vec<ItemRecord>, age: Option<u32>| {
            let (mut inventory, wrong) = Inventory::new(records, &known);
            assert_eq!(wrong, []);
            if let Some(age) = age {
                inventory.count_down(age, 70_000.0);
            }
            inventory
        };
        let own = |planned: &Move, id| {
            let mut changed = planned.changed.iter();
            let item = changed.find(|it| it.id == Some(id)).unwrap();
            item.own.as_deref().map(String::from)
        };
        // 700 seconds are left of the first one, and 100 of the second.
        let mine = of(vec![shirt(1, &spell("spells", 5700))], Some(5000));
        let theirs = of(vec![shirt(2, &spell("spells", 400))], Some(300));
        let (planned, _, new) = mine.give(1, 1, OWNER, &theirs).unwrap();
        assert_eq!(own(&planned, 1), Some(spell("spells", 1000)));
        assert_eq!(new.stack.own_text(), planned.changed[0].own);
        let (planned, [now_mine, now_theirs]) = mine.trade(&[1], 8, &theirs, &[2]).unwrap();
        assert_eq!(own(&planned, 1), Some(spell("spells", 1000)));
        assert_eq!(own(&planned, 2), Some(spell("spells", 5100)));
        for (inventory, id, until) in [(now_mine, 2, 5100), (now_theirs, 1, 1000)] {
            let item = &inventory.items()[0];
            assert_eq!((item.id, inventory.items().len()), (id, 1));
            let text = item.stack.own_text();
            assert_eq!(text.as_deref(), Some(&*spell("spells", until)));
        }

        let position = crate::movement::Position::HOLTBURG;
        let spot = Spot {
            position,
            since: 10.0,
        };
        let dropped = mine.clone().drop(1, spot).unwrap().0;
        assert_eq!(own(&dropped, 1), Some(spell("clock_spells", 70_700)));
        let lying = mine.after(&dropped, &[]).remove(0);
        let mut finder = of(Vec::new(), None);
        finder.count_down(40, 70_200.0);
        finder.reach_for(lying, spot);
        let taken = finder.put(1, 0, 0).unwrap().0;
        assert_eq!(
            taken.before[0].own, dropped.changed[0].own,
            "as it's stored"
        );
        assert_eq!(own(&taken, 1), Some(spell("spells", 540)));

        // It's the same in a chest, and in a corpse.
        let mut fills = mine.clone();
        let room = Capacity { items: 9, packs: 0 };
        fills.reach_into(CHEST, &of(Vec::new(), None), Some(room));
        let stored = fills.put(1, ELSEWHERE, 0).unwrap().0;
        assert_eq!(own(&stored, 1), Some(spell("clock_spells", 70_700)));
        for (now, left) in [(70_200.0, Some(540)), (70_700.0, None)] {
            let chest = of(vec![shirt(1, &spell("clock_spells", 70_700))], None);
            let mut finder = of(Vec::new(), None);
            finder.count_down(40, now);
            finder.reach_into(CHEST, &chest, Some(room));
            let taken = finder.put(1, 0, 0).unwrap().0;
            assert_eq!(own(&taken, 1), left.map(|until| spell("spells", until)));
        }
        let losses = Losses {
            coins: 0,
            items: vec![1],
        };
        let lost = mine.lose(&losses, CHEST).planned;
        assert_eq!(own(&lost, 1), Some(spell("clock_spells", 70_700)));
        // What ran out is gone, but nothing else about the item.
        let late = of(vec![shirt(1, &spell("armor=9;spells", 5700))], Some(5700));
        let given = late.give(1, 1, OWNER, &theirs).unwrap().0;
        assert_eq!(own(&given, 1).as_deref(), Some("armor=9"));
    }

    /// Only what's worn uses mana, so what's left is stored when that ends.
    #[test]
    fn a_worn_item_keeps_the_mana_that_is_left_when_it_goes() {
        const HELM: u32 = 33607;
        let definitions = temporary().into_iter().filter(|it| it.class == HELM);
        let definitions: Vec<Definition> = definitions
            .map(|it| Definition {
                attuned: None,
                ..it
            })
            .collect();
        let known = by_class(definitions);
        let helm = |own: &str| ItemRecord {
            id: 7,
            class: HELM,
            amount: 1,
            container: WORN,
            place: EquipMask::HEAD.bits(),
            uses: None,
            own: Some(own.into()),
        };
        let nobody = Inventory::default();
        let spot = Spot {
            position: crate::movement::Position::HOLTBURG,
            since: 1.0,
        };
        for (age, own, left) in [
            (160, "mana=500;since=100", 498),
            (99, "mana=500;since=100", 500),
            (100_000, "mana=500;since=100", 0),
            (160, "mana=500", 500),
        ] {
            let (mut inventory, _) = Inventory::new(vec![helm(own)], &known);
            inventory.count_down(age, 0.0);
            let worn = inventory.items()[0].clone();
            assert_eq!(worn.stack.mana(), Some((left, 1000)), "{own} at {age}");
            let off = inventory.put(7, 0, 0).unwrap().0;
            let given = inventory.give(7, 1, 8, &nobody).unwrap().0;
            let traded = inventory.trade(&[7], 8, &nobody, &[]).unwrap().0;
            let dropped = inventory.clone().drop(7, spot).unwrap().0;
            for planned in [&off, &given, &traded, &dropped] {
                assert_eq!(planned.before, [helm(own)], "as the store has it");
                let own = planned.changed[0].own.as_deref().unwrap();
                assert_eq!(own, format!("mana={left}"));
            }
            let after = inventory.after(&off, &[]);
            assert_eq!(after[0].stack.mana(), Some((left, 1000)));
            assert!(after[0].stack.mana_in_use().is_none());
            let ring = inventory.wear(7, EquipMask::HEAD).unwrap().0;
            assert!(ring.changed.is_empty(), "it's worn there already");
        }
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
            uses: None,
            own: None,
        };
        let mut all = vec![record(1, SACK, 0), record(2, APPLE, 0)];
        all.extend((10..33).map(|id| record(id, APPLE, 1)));
        let definitions = by_class(temporary());
        let (inventory, _) = Inventory::new(all.clone(), &definitions);
        assert!(inventory.put(2, 1, 0).is_ok());
        all.push(record(33, 12_345, 1));
        let (inventory, hidden) = Inventory::new(all, &definitions);
        assert_eq!(hidden.len(), 1);
        assert_eq!(inventory.put(2, 1, 0), Err(Refusal::BadContainer));
        assert!(inventory.put(10, 1, 5).is_ok(), "it's there already");
    }

    #[test]
    fn a_ring_goes_on_one_hand() {
        let both = EquipMask::LEFT_RING | EquipMask::RIGHT_RING;
        let definition = temporary().into_iter().find(|d| d.class == DAGGER);
        let ring = Definition {
            slots: Some(both.bits()),
            ..definition.unwrap()
        };
        let record = |id, container, place| ItemRecord {
            id,
            class: DAGGER,
            amount: 1,
            container,
            place,
            uses: None,
            own: None,
        };
        let left = EquipMask::LEFT_RING;
        let worn = vec![record(11, WORN, left.bits()), record(12, 0, 0)];
        let (inventory, _) = Inventory::new(worn, &by_class(vec![ring]));
        let wear = |id, slots| {
            inventory
                .wear(id, slots)
                .map(|(planned, _)| planned.changed)
        };
        assert_eq!(wear(12, both), Err(Refusal::WrongSlots));
        assert_eq!(wear(12, EquipMask::empty()), Err(Refusal::WrongSlots));
        assert_eq!(wear(12, left), Err(Refusal::SlotsInUse));
        assert_eq!(wear(12, EquipMask::RIGHT_RING).unwrap().len(), 1);
        assert_eq!(wear(11, EquipMask::RIGHT_RING).unwrap().len(), 1);
        assert_eq!(wear(11, left), Ok(Vec::new()), "nothing changes");
    }

    /// It could come back.
    #[test]
    fn a_hidden_item_keeps_its_slots() {
        let record = |id, class, container, place| ItemRecord {
            id,
            class,
            amount: 1,
            container,
            place,
            uses: None,
            own: None,
        };
        let hand = EquipMask::MELEE_WEAPON;
        let all = vec![
            record(11, 12_345, WORN, hand.bits()),
            record(12, DAGGER, 0, 0),
        ];
        let (inventory, hidden) = Inventory::new(all, &by_class(temporary()));
        assert_eq!(hidden.len(), 1);
        assert_eq!(inventory.wear(12, hand), Err(Refusal::SlotsInUse));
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
            uses: None,
            own: None,
        };
        let all = vec![
            record(1, SACK, 2, 0),
            record(2, SACK, 1, 0),
            record(3, APPLE, 5, 2),
        ];
        let (inventory, _) = Inventory::new(all, &by_class(definitions));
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
            uses: None,
            own: None,
        };
        let all = vec![record(1, 150), record(2, 1)];
        let (inventory, _) = Inventory::new(all, &by_class(temporary()));
        assert_eq!(inventory.merge(2, 1, 1), Err(Refusal::BadAmount));
        assert!(inventory.merge(1, 2, 99).is_ok());
        let split = |amount| inventory.split(1, 0, 0, amount).map(|_| ());
        assert_eq!(split(100), Ok(()));
        assert_eq!(split(101), Err(Refusal::BadAmount));
    }
}
