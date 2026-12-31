//! Buying from vendors, selling to them, handing items to NPCs and getting some from
//! them, crafting and salvaging.
//!
//! Unlike a `Move`, a `Deal` creates items out of nothing. So only `Inventory`
//! makes these, and works out the price itself: whatever a client asks for,
//! nobody ever has more value after a deal with a vendor than before. What's crafted
//! can be worth more, and is whatever the recipe in the database says. The store
//! applies a deal as it does a move, completely or not at all, and only if the
//! character still has exactly what it was planned with.

use std::collections::HashSet;
use std::sync::Arc;

use asheron_rs::enums::EquipMask;

use super::moves::{ChangedItem, Dealer, Inventory};
use super::stock::{Ware, is_as_new};
use super::{Definition, Item, MAX_PACK_ITEMS, MAX_SIDE_PACKS, Move, Stack};
use crate::bows::is_thrown;
use crate::experience::VITALS_COUNT;
use crate::recipes::Outcome;

/// The class of coins, each of which is worth 1. Nothing else counts as money.
pub const PYREAL: u32 = 273;

/// How much of their value trade notes cost, and how much vendors pay for them, whatever
/// their other rates are. In the captures, that's so for 360 of 362 purchases, and the
/// client works it out the same way (`ShopSystem::SellPrice` and `BuyPrice` in 2013's).
/// ACE has the same numbers (`GetSellCost` and `GetBuyCost` in `Vendor.cs`).
const NOTE_SELL_RATE: f32 = 1.15;
const NOTE_BUY_RATE: f32 = 1.0;

/// Why a deal isn't possible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoDeal {
    /// It makes no sense, such as buying nothing.
    BadRequest,
    TooExpensive,
    /// More than one of the same service.
    TooMany,
    /// Too much for the main pack.
    NoRoom,
    /// There's something in that pack.
    NotEmpty,
    /// Someone else bought it, or the vendor doesn't have it anymore.
    SoldOut,
}

/// Why a vendor doesn't take an item that a player wants to sell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unsold {
    /// No vendor buys it.
    NotForSale,
    /// This vendor doesn't buy it, or it's worth nothing.
    Unwanted,
    /// It can't be spent now: see `Inventory::keep`.
    Kept,
    /// There's something in that pack.
    NotEmpty,
}

/// What becomes of a sale. The vendor takes what it can, whatever else is offered.
#[derive(Debug, PartialEq)]
pub struct Sale {
    /// One for each item that the vendor doesn't take, in the player's order.
    pub unsold: Vec<Unsold>,
    /// The rest. It's a `BadRequest` if there's nothing left.
    pub exchange: Result<Exchange, NoDeal>,
}

/// What a vendor buys, and for how much.
#[derive(Clone, Copy, Debug)]
pub struct Terms {
    /// How much of an item's value the vendor pays.
    pub rate: f32,
    /// `ItemType`
    pub kinds: u32,
    /// Of one item, not of all in a stack. Trade notes can be worth more.
    pub min_value: u32,
    pub max_value: u32,
}

/// A planned deal.
#[derive(Clone, Debug, PartialEq)]
pub struct Deal {
    change: Move,
    vitals: Option<[u32; VITALS_COUNT]>,
}

impl Deal {
    /// What changes, for `Store::make_deal`. Unlike other moves, this one changes
    /// how many items there are.
    pub fn change(&self) -> &Move {
        &self.change
    }

    /// The vitals that the character has after it, if it changes them: what they eat
    /// is used up and restores them at once.
    pub fn vitals(&self) -> Option<[u32; VITALS_COUNT]> {
        self.vitals
    }

    /// The same deal, but the character has these vitals after it. Only `Store::make_deal`
    /// stores them.
    pub fn restoring(self, vitals: [u32; VITALS_COUNT]) -> Self {
        Self {
            vitals: Some(vitals),
            ..self
        }
    }
}

/// A planned deal, and what players are told about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Exchange {
    pub deal: Deal,
    /// What the player gives away, with what's left of each, which can be 0.
    pub taken: Vec<Item>,
    /// What they get. New items have no IDs yet, so that's 0. Each is in front of the ones
    /// before it.
    pub given: Vec<Item>,
}

impl Exchange {
    /// Everything there is after it. `new_ids` are the IDs of what
    /// was given.
    pub(crate) fn after(&self, inventory: &Inventory, new_ids: &[u32]) -> Vec<Item> {
        // What's taken can stay with other values, as when it's tinkered.
        let others = [&self.given[..], &self.taken].concat();
        inventory.after_with(self.deal.change(), new_ids, &others)
    }
}

/// What this many of an item cost, each of which is worth `value`, or `None` if that's nothing
/// that anyone could pay.
///
/// As in the client's window, that's rounded up for all of what stacks together, and for each of
/// what doesn't: its list has a line for each of those (`AdoptAsContents` and
/// `UpdateTransactionValue` in 2013's `gmVendorUI` and `VendorBuyUI`). ACE rounds for each thing
/// that doesn't stack too, but also for each full stack (`GetSellCost` in `Vendor.cs`).
///
/// In the captures, 3,654 of 3,674 purchases fit this. They don't show whether retail rounded for
/// each thing: 13 purchases had several of a kind that don't stack, and the price was the same
/// either way.
fn cost(definition: &Definition, value: u32, amount: u32, rate: f32) -> Option<u32> {
    let rate = if definition.is_note() {
        NOTE_SELL_RATE
    } else {
        rate
    };
    if definition.max_stack > 1 {
        return price(value, amount, rate);
    }
    price(value, amount.min(1), rate)?.checked_mul(amount)
}

/// What this many cost together, rounded up once.
fn price(value: u32, amount: u32, rate: f32) -> Option<u32> {
    // Below 1, others could sell it for more.
    if amount == 0 || !rate.is_finite() || rate < 1.0 {
        return None;
    }
    // Small enough for a float to be exact
    let value = value.checked_mul(amount)?;
    let price = (f64::from(value) * f64::from(rate) - 0.1).ceil().max(1.0);
    (price <= f64::from(u32::MAX)).then_some(price as u32)
}

/// What a vendor pays for this many of an item, or `None` if there's no such
/// deal. It's never more than their value.
///
/// Retail rounded it down like this for each item that was sold: that fits 200 of 203 captured sales
/// of several, and rounding once for all of them only 66. The client's window (`VendorBuyPrice`) and
/// ACE (`GetBuyCost`) do the same, and ACE also pays at least 1.
fn payout(value: u32, amount: u32, rate: f32) -> Option<u32> {
    // Above 1, others could buy it for less.
    if value == 0 || amount == 0 || !(0.0..=1.0).contains(&rate) {
        return None;
    }
    let value = value.checked_mul(amount)?;
    let payout = (f64::from(value) * f64::from(rate) + 0.1).floor().max(1.0);
    Some(value.min(payout as u32))
}

/// How many of it fit in one place. A pack is always on its own.
fn per_stack(definition: &Definition) -> u16 {
    match definition.items_capacity {
        Some(_) => 1,
        None => definition.max_stack.max(1),
    }
}

/// These many of each, in full stacks and what's left.
fn new_stacks(wanted: &[(Arc<Definition>, u32)]) -> Result<Vec<Stack>, NoDeal> {
    // Before making them, as something could cost next to nothing
    let stacks = wanted
        .iter()
        .map(|(definition, amount)| u64::from(amount.div_ceil(per_stack(definition).into())));
    if stacks.sum::<u64>() > (MAX_PACK_ITEMS + MAX_SIDE_PACKS).into() {
        return Err(NoDeal::NoRoom);
    }
    let mut stacks = Vec::new();
    for (definition, amount) in wanted {
        let new = Stack {
            definition: definition.clone(),
            amount: 0,
            uses: None,
            own: None,
        };
        stacks.extend(split(&new, *amount));
    }
    Ok(stacks)
}

/// This many that are like it, in full stacks and what's left.
fn split(like: &Stack, amount: u32) -> Vec<Stack> {
    let max = per_stack(&like.definition);
    let mut left = amount;
    let mut stacks = Vec::new();
    while left > 0 {
        let amount = u16::try_from(left).unwrap_or(max).min(max);
        left -= u32::from(amount);
        stacks.push(Stack {
            amount,
            ..like.clone()
        });
    }
    stacks
}

/// It gets its ID and place later.
fn new_item(stack: Stack) -> Item {
    Item {
        id: 0,
        stack,
        container: 0,
        place: 0,
    }
}

impl Dealer {
    /// Whether it sells this again. In the captures, vendors didn't do that with what's
    /// `destroyed_on_sale` or attuned (6 of 6), or what they never run out of.
    fn keeps(&self, item: &Item) -> bool {
        let definition = &item.stack.definition;
        let is_destroyed = definition.destroyed_on_sale.is_some_and(|it| it > 0);
        let has_anyway = is_as_new(item, &self.written) && self.goods.contains(&definition.class);
        !is_destroyed && !definition.is_attuned() && !has_anyway
    }
}

/// What a vendor gives away of what players sold to it.
#[derive(Default)]
struct Parted {
    given: Vec<Item>,
    /// What's left of each other item that changes, which can be 0.
    left: Vec<ChangedItem>,
}

impl Parted {
    /// Take this much of a ware that has as much: a whole item with that amount, if there is one, and
    /// else the first ones. Whole items keep their IDs, also several that don't stack. If it takes
    /// several stacks or a part of one, the player gets new ones, and what's left of a stack keeps
    /// its ID, as when a player splits one. No capture shows either.
    ///
    /// Also what doesn't stack can have a larger amount, if its definition changed.
    fn take(&mut self, ware: &Ware, amount: u32) -> Result<(), NoDeal> {
        let is_all = |item: &&Item| u32::from(item.stack.amount) == amount;
        if let Some(item) = ware.items().find(is_all) {
            self.given.push(item.clone());
            return Ok(());
        }
        let like = &ware.shown.stack;
        let max = per_stack(&like.definition);
        let mut missing = amount;
        let mut parts = 0;
        for item in ware.items() {
            let had = u32::from(item.stack.amount);
            let taken = missing.min(had);
            if taken == 0 {
                break;
            }
            missing -= taken;
            if max == 1 && taken == had {
                self.given.push(item.clone());
                continue;
            }
            parts += taken;
            self.left.push(ChangedItem {
                amount: had - taken,
                theirs: true,
                ..item.into()
            });
        }
        // Before making them, as in `new_stacks`
        if parts.div_ceil(max.into()) > (MAX_PACK_ITEMS + MAX_SIDE_PACKS).into() {
            return Err(NoDeal::NoRoom);
        }
        self.given
            .extend(split(like, parts).into_iter().map(new_item));
        Ok(())
    }
}

impl Inventory {
    /// Buy this many of each, at `rate` times their value, apart from trade notes.
    ///
    /// Everything goes to the main pack, in new stacks. Services only cost something. As in ACE
    /// (`BuyItems_ValidateTransaction` in `Vendor.cs`), nobody can buy the same one twice at once.
    ///
    /// TODO: undecided: ACE uses the other packs when the main one is full.
    pub fn buy(&self, rate: f32, wanted: &[(Arc<Definition>, u32)]) -> Result<Exchange, NoDeal> {
        self.buy_with(PYREAL, rate, wanted, &[])
    }

    /// The same, and this much of each of these things that players sold to the vendor, by the IDs
    /// that its window shows. It's all or nothing: no capture shows what retail did if something
    /// was gone.
    ///
    /// It's paid with things of the class `currency`, each of which counts as one, whatever its value.
    /// As in ACE (`GetNumInventoryItemsOfWCID` in `Container.cs`), what the player wears doesn't pay.
    pub fn buy_with(
        &self,
        currency: u32,
        rate: f32,
        wanted: &[(Arc<Definition>, u32)],
        resold: &[(u32, u32)],
    ) -> Result<Exchange, NoDeal> {
        let amounts = wanted.iter().map(|(_, amount)| *amount);
        let mut amounts = amounts.chain(resold.iter().map(|(_, amount)| *amount));
        if (wanted.is_empty() && resold.is_empty()) || amounts.any(|amount| amount == 0) {
            return Err(NoDeal::BadRequest);
        }
        let is_service = |(definition, _): &&(Arc<Definition>, u32)| definition.is_service();
        let mut services = HashSet::new();
        let mut bought = wanted.iter().filter(is_service);
        if bought.any(|(service, amount)| *amount > 1 || !services.insert(service.class)) {
            return Err(NoDeal::TooMany);
        }
        let mut total: u32 = 0;
        let mut charge = |definition: &Definition, value, amount| {
            total = total.checked_add(cost(definition, value, amount, rate)?)?;
            Some(())
        };
        for (definition, amount) in wanted {
            charge(definition, definition.value, *amount).ok_or(NoDeal::TooExpensive)?;
        }
        let mut parted = Parted::default();
        let wares = self.wares();
        let mut seen = HashSet::new();
        for &(id, amount) in resold {
            let ware = wares.iter().find(|ware| ware.shown.id == id);
            let ware = ware.filter(|ware| amount <= ware.amount());
            let ware = ware.ok_or(NoDeal::SoldOut)?;
            if !seen.insert(id) {
                return Err(NoDeal::BadRequest);
            }
            let stack = &ware.shown.stack;
            charge(&stack.definition, stack.unit_value(), amount).ok_or(NoDeal::TooExpensive)?;
            parted.take(ware, amount)?;
        }
        let goods: Vec<_> = wanted
            .iter()
            .filter(|it| !is_service(it))
            .cloned()
            .collect();
        let new = new_stacks(&goods)?.into_iter().map(new_item);
        let given = new.chain(parted.given).collect();
        let in_pack = |id| self.items.iter().any(|it| it.id == id && it.is_in_pack());
        let paid = self.take_class(currency, total, in_pack)?;
        self.exchange_items(paid, given, parted.left)
    }

    /// Sell this many of each of these items, by their IDs, for `coins`.
    ///
    /// The vendor takes everything but what it can't buy, as in retail. Captures don't show
    /// what happens to entries that make no sense, such as what the player doesn't have, so
    /// they're left out without a word, as in ACE (`VerifySellItems`). Neither do they show
    /// which reason counts if there are several.
    ///
    /// The coins need room in the main pack, and what's sold makes some. That fits all 75
    /// sales that retail refused for this. How much the player carries doesn't matter: 21
    /// times, the same or a bigger sale worked soon after, with as many coins, and as much
    /// burden wherever that's known.
    pub fn sell(&self, terms: &Terms, wanted: &[(u32, u32)], coins: &Arc<Definition>) -> Sale {
        let mut total: Option<u32> = Some(0);
        let mut sold: Vec<Item> = Vec::new();
        let mut unsold = Vec::new();
        let mut seen = HashSet::new();
        for &(id, amount) in wanted {
            let Ok(item) = self.carried(id) else {
                continue;
            };
            let left = u32::from(item.stack.amount).checked_sub(amount);
            let left = left.and_then(|left| u16::try_from(left).ok());
            let Some(left) = left.filter(|_| amount > 0 && seen.insert(id)) else {
                continue;
            };
            match self.payout_for(terms, item, amount) {
                Ok(payout) => {
                    total = total.and_then(|total| total.checked_add(payout));
                    let mut item = item.clone();
                    item.stack.amount = left;
                    sold.push(item);
                }
                Err(reason) => unsold.push(reason),
            }
        }
        let exchange = match total {
            _ if sold.is_empty() || coins.class != PYREAL => Err(NoDeal::BadRequest),
            None => Err(NoDeal::NoRoom),
            Some(total) => new_stacks(&[(coins.clone(), total)]).and_then(|coins| {
                let coins = coins.into_iter().map(new_item).collect();
                let resold = self.resold(&sold);
                self.exchange_items(sold, coins, resold)
            }),
        };
        Sale { unsold, exchange }
    }

    /// What the vendor sells again of this, which has what's left of each. It takes the last one
    /// first, as in retail. The rest is gone, as it always was in the captures if the vendor never
    /// runs out of it anyway.
    ///
    /// The part of a stack is a new item, as when a player splits one. No capture shows its ID.
    fn resold(&self, sold: &[Item]) -> Vec<ChangedItem> {
        let Some(dealer) = &self.dealer else {
            return Vec::new();
        };
        let had = |item: &Item| self.carried(item.id).map_or(0, |it| it.stack.amount);
        let kept = sold.iter().rev().filter(|item| dealer.keeps(item));
        let kept = (dealer.next_place..).zip(kept).map(|(place, item)| {
            let left = item.stack.amount;
            ChangedItem {
                id: (left == 0).then_some(item.id),
                amount: had(item).saturating_sub(left).into(),
                container: 0,
                place,
                theirs: true,
                ..item.into()
            }
        });
        kept.collect()
    }

    /// What a vendor pays for this many of an item.
    fn payout_for(&self, terms: &Terms, item: &Item, amount: u32) -> Result<u32, Unsold> {
        let definition = &item.stack.definition;
        if definition.sellable == Some(0) {
            return Err(Unsold::NotForSale);
        }
        let value = item.stack.unit_value();
        // The client offers notes of any value, unless it's too low (`InqAcceptability` in
        // 2013's `VendorProfile`). In the captures, vendors took 87 that were worth more
        // than their maximum, and refused none for that.
        let (rate, max_value) = if definition.is_note() {
            (NOTE_BUY_RATE, u32::MAX)
        } else {
            (terms.rate, terms.max_value)
        };
        let is_wanted = definition.class != PYREAL
            && definition.kind & terms.kinds != 0
            && (terms.min_value..=max_value).contains(&value);
        let payout = payout(value, amount, rate).filter(|_| is_wanted);
        let payout = payout.ok_or(Unsold::Unwanted)?;
        if self.kept.contains(&item.id) {
            return Err(Unsold::Kept);
        }
        // Also what nobody sees now
        if self
            .records
            .iter()
            .any(|record| record.container == item.id)
        {
            return Err(Unsold::NotEmpty);
        }
        Ok(payout)
    }

    /// Hand one of a stack to an NPC, if there's an ID, and get these from the NPC. Each
    /// of them stays a stack of its own. The store must only apply this as part of a
    /// `HandIn`.
    pub fn hand_in(&self, id: Option<u32>, gifts: &[Stack]) -> Result<Exchange, NoDeal> {
        self.hand_over(id, &[], gifts)
    }

    /// The same, but the NPC also takes these amounts of these classes, first from the main
    /// pack. It's `TooExpensive` if the character has less, or is about to trade it away.
    pub fn hand_over(
        &self,
        id: Option<u32>,
        costs: &[(u32, u32)],
        gifts: &[Stack],
    ) -> Result<Exchange, NoDeal> {
        let mut taken: Vec<Item> = Vec::new();
        if let Some(id) = id {
            let mut item = self.carried(id).map_err(|_| NoDeal::BadRequest)?.clone();
            let left = item.stack.amount.checked_sub(1);
            item.stack.amount = left.ok_or(NoDeal::BadRequest)?;
            // Also what nobody sees now
            if self.records.iter().any(|record| record.container == id) {
                return Err(NoDeal::NotEmpty);
            }
            taken.push(item);
        }
        for &(class, amount) in costs {
            // Without what's taken already
            let mut left = self.clone();
            for item in &mut left.items {
                if let Some(other) = taken.iter().find(|other| other.id == item.id) {
                    item.stack.amount = other.stack.amount;
                }
            }
            left.items.retain(|item| item.stack.amount > 0);
            for item in left.take_class(class, amount, |_| true)? {
                match taken.iter_mut().find(|other| other.id == item.id) {
                    Some(other) => *other = item,
                    None => taken.push(item),
                }
            }
        }
        // Also what nobody sees now
        let is_gone = |id| taken.iter().any(|it| it.id == id && it.stack.amount == 0);
        if self.records.iter().any(|it| is_gone(it.container)) {
            return Err(NoDeal::NotEmpty);
        }
        self.exchange_stacks(taken, gifts.to_vec())
    }

    /// Use one of an item for what it gives. An essence for a pet loses a charge, and all others
    /// are gone then.
    pub(crate) fn use_one(&self, id: u32) -> Result<Exchange, NoDeal> {
        let item = self.carried(id).map_err(|_| NoDeal::BadRequest)?;
        match item.stack.definition.pet {
            Some(_) => self.use_charge(id),
            None => self.hand_in(Some(id), &[]),
        }
    }

    /// Use a charge of an item, which stays when it has none left.
    pub fn use_charge(&self, id: u32) -> Result<Exchange, NoDeal> {
        let mut item = self.carried(id).map_err(|_| NoDeal::BadRequest)?.clone();
        let (left, _) = item.stack.uses().ok_or(NoDeal::BadRequest)?;
        // All in a stack have the same number of charges.
        if item.stack.amount != 1 {
            return Err(NoDeal::BadRequest);
        }
        let left = left.checked_sub(1).ok_or(NoDeal::BadRequest)?;
        item.stack.uses = Some(left);
        self.exchange(vec![item], &[])
    }

    /// Use an item once that's used up bit by bit. After the last time, it's gone.
    pub fn use_once(&self, id: u32) -> Result<Exchange, NoDeal> {
        let mut item = self.carried(id).map_err(|_| NoDeal::BadRequest)?.clone();
        let (left, _) = item.stack.uses().ok_or(NoDeal::BadRequest)?;
        // All in a stack have the same number of uses left.
        if item.stack.amount != 1 {
            return Err(NoDeal::BadRequest);
        }
        match left.saturating_sub(1) {
            0 => item.stack.amount = 0,
            left => item.stack.uses = Some(left),
        }
        self.exchange(vec![item], &[])
    }

    /// Shoot one of the arrows with this ID, which the character wears, or throw one of what
    /// it holds.
    pub(crate) fn shoot(&self, id: u32) -> Result<Exchange, NoDeal> {
        let worn = self.items.iter().find(|item| item.id == id);
        let worn = worn.filter(|item| match item.worn_in() {
            Some(EquipMask::AMMUNITION) => true,
            Some(EquipMask::MISSILE_WEAPON) => is_thrown(&item.stack.definition),
            _ => false,
        });
        let mut item = worn.ok_or(NoDeal::BadRequest)?.clone();
        let left = item.stack.amount.checked_sub(1);
        item.stack.amount = left.ok_or(NoDeal::BadRequest)?;
        self.exchange(vec![item], &[])
    }

    /// Use up as much of both items as this says, by their IDs, for what it makes, if
    /// anything. That's always a new item, as in retail.
    pub(crate) fn craft(
        &self,
        source: u32,
        target: u32,
        outcome: &Outcome,
    ) -> Result<Exchange, NoDeal> {
        if source == target {
            return Err(NoDeal::BadRequest);
        }
        let mut taken = Vec::new();
        for (id, used) in [(source, outcome.source_used), (target, outcome.target_used)] {
            let mut item = self.carried(id).map_err(|_| NoDeal::BadRequest)?.clone();
            let left = item.stack.amount.checked_sub(used);
            item.stack.amount = left.ok_or(NoDeal::BadRequest)?;
            // Also what nobody sees now
            let is_empty = self.records.iter().all(|record| record.container != id);
            if item.stack.amount == 0 && !is_empty {
                return Err(NoDeal::NotEmpty);
            }
            if used > 0 {
                taken.push(item);
            }
        }
        let stacks = match &outcome.result {
            // It isn't in stacks then.
            Some(made) if made.own.is_some() => vec![made.clone()],
            Some(made) => new_stacks(&[(made.definition.clone(), made.amount.into())])?,
            None => Vec::new(),
        };
        self.exchange_stacks(taken, stacks)
    }

    /// Use up a bag of salvage on an item, by their IDs, which becomes this, or is destroyed.
    pub(crate) fn tinker(
        &self,
        bag: u32,
        target: u32,
        improved: Option<Stack>,
    ) -> Result<Exchange, NoDeal> {
        if bag == target {
            return Err(NoDeal::BadRequest);
        }
        let carried = |id| self.carried(id).cloned().map_err(|_| NoDeal::BadRequest);
        let (mut bag, mut target) = (carried(bag)?, carried(target)?);
        bag.stack.amount = 0;
        match improved {
            Some(improved) => target.stack = improved,
            None => target.stack.amount = 0,
        }
        let is_gone = |id| id == bag.id || (id == target.id && target.stack.amount == 0);
        // Also what nobody sees now
        if self.records.iter().any(|it| is_gone(it.container)) {
            return Err(NoDeal::NotEmpty);
        }
        self.exchange(vec![bag, target], &[])
    }

    /// Use up a pot of dye, by its ID, on an item, which is as it is after it, and get the empty
    /// pot back.
    pub(crate) fn dye(
        &self,
        pot: u32,
        dyed: Item,
        empty: &Arc<Definition>,
    ) -> Result<Exchange, NoDeal> {
        let pot = self.carried(pot).map_err(|_| NoDeal::BadRequest)?;
        let mut pot = pot.clone();
        let left = pot.stack.amount.checked_sub(1);
        pot.stack.amount = left.ok_or(NoDeal::BadRequest)?;
        if pot.id == dyed.id {
            return Err(NoDeal::BadRequest);
        }
        self.exchange(vec![pot, dyed], &[(empty.clone(), 1)])
    }

    /// Use a mana stone or a mana charge for more mana in these items, which are as they are after
    /// it. One that doesn't break is empty then.
    pub(crate) fn charge(
        &self,
        stone: u32,
        breaks: bool,
        filled: Vec<Item>,
    ) -> Result<Exchange, NoDeal> {
        let stone = self.carried(stone).map_err(|_| NoDeal::BadRequest)?;
        let stone = match breaks {
            true => {
                let mut stone = stone.clone();
                let left = stone.stack.amount.checked_sub(1);
                stone.stack.amount = left.ok_or(NoDeal::BadRequest)?;
                stone
            }
            false => self.with_charge(stone, 0)?,
        };
        if filled.iter().any(|item| item.id == stone.id) {
            return Err(NoDeal::BadRequest);
        }
        self.exchange([vec![stone], filled].concat(), &[])
    }

    /// Destroy an item, so that a mana stone has this much mana.
    pub(crate) fn drain(&self, stone: u32, item: u32, mana: u32) -> Result<Exchange, NoDeal> {
        let [stone, item] = [stone, item].map(|id| self.carried(id));
        let stone = self.with_charge(stone.map_err(|_| NoDeal::BadRequest)?, mana)?;
        let mut item = item.map_err(|_| NoDeal::BadRequest)?.clone();
        if item.id == stone.id || item.stack.amount != 1 {
            return Err(NoDeal::BadRequest);
        }
        // Also what nobody sees now
        if self.records.iter().any(|it| it.container == item.id) {
            return Err(NoDeal::NotEmpty);
        }
        item.stack.amount = 0;
        self.exchange(vec![item, stone], &[])
    }

    /// The same mana stone with this much mana. It has to be a single one, or all of them would
    /// have that.
    fn with_charge(&self, stone: &Item, mana: u32) -> Result<Item, NoDeal> {
        let stack = stone.stack.with_charge(mana);
        let stack = stack.filter(|stack| stack.amount == 1);
        Ok(Item {
            stack: stack.ok_or(NoDeal::BadRequest)?,
            ..stone.clone()
        })
    }

    /// Have this instead of the same item as it was.
    pub(crate) fn update(&self, item: Item) -> Result<Exchange, NoDeal> {
        self.exchange(vec![item], &[])
    }

    /// Salvage all of these, by their IDs, for one bag.
    pub fn salvage(&self, ids: &[u32], bag: Stack) -> Result<Exchange, NoDeal> {
        let mut taken: Vec<Item> = Vec::new();
        for &id in ids {
            let mut item = self.carried(id).map_err(|_| NoDeal::BadRequest)?.clone();
            if taken.iter().any(|other| other.id == id) {
                return Err(NoDeal::BadRequest);
            }
            // Also what nobody sees now
            if self.records.iter().any(|record| record.container == id) {
                return Err(NoDeal::NotEmpty);
            }
            item.stack.amount = 0;
            taken.push(item);
        }
        if taken.is_empty() {
            return Err(NoDeal::BadRequest);
        }
        self.exchange_stacks(taken, vec![bag])
    }

    /// Take these, which have what's left of each, and give the others instead.
    fn exchange(
        &self,
        taken: Vec<Item>,
        wanted: &[(Arc<Definition>, u32)],
    ) -> Result<Exchange, NoDeal> {
        self.exchange_stacks(taken, new_stacks(wanted)?)
    }

    /// The same, but each of the others stays as it is.
    fn exchange_stacks(&self, taken: Vec<Item>, stacks: Vec<Stack>) -> Result<Exchange, NoDeal> {
        let given = stacks.into_iter().map(new_item).collect();
        self.exchange_items(taken, given, Vec::new())
    }

    /// The same, but what's given can also be what a vendor had, with its ID. `theirs` is what the
    /// vendor has then, and what it doesn't have anymore, if that's nobody's.
    fn exchange_items(
        &self,
        taken: Vec<Item>,
        mut given: Vec<Item>,
        theirs: Vec<ChangedItem>,
    ) -> Result<Exchange, NoDeal> {
        let mut left = self.clone();
        for item in &taken {
            if item.stack.amount == 0 {
                left.items.retain(|other| other.id != item.id);
                left.records.retain(|other| other.id != item.id);
            } else if let Some(other) = left.items.iter_mut().find(|other| other.id == item.id) {
                *other = item.clone();
            }
        }

        let mut changed: Vec<ChangedItem> = taken.iter().map(Into::into).collect();
        for is_pack in [false, true] {
            let mut new: Vec<&mut Item> = given
                .iter_mut()
                .filter(|item| item.stack.takes_pack_slot() == is_pack)
                .collect();
            let room = left.room_in_front(new.len(), is_pack);
            let (places, moved) = room.ok_or(NoDeal::NoRoom)?;
            for (item, place) in new.iter_mut().zip(places) {
                item.place = place;
            }
            // What's left of a stack could be among those that make room.
            for moved in moved {
                match changed.iter_mut().find(|other| other.id == moved.id) {
                    Some(other) => *other = moved,
                    None => changed.push(moved),
                }
            }
        }
        changed.extend(given.iter().map(|item| ChangedItem {
            id: (item.id != 0).then_some(item.id),
            ..item.into()
        }));
        // These come last, as the IDs of the new items are in this order.
        for theirs in theirs {
            let same = |other: &&mut ChangedItem| theirs.id.is_some() && other.id == theirs.id;
            match changed.iter_mut().find(same) {
                Some(other) => *other = theirs,
                None => changed.push(theirs),
            }
        }
        Ok(Exchange {
            deal: Deal {
                change: self.plan(changed),
                vitals: None,
            },
            taken,
            given,
        })
    }

    /// Pay these amounts of these classes, for nothing in return here. Only the items
    /// with these IDs are used, and only as much of them as it takes.
    pub fn spend(&self, offered: &[u32], costs: &[(u32, u32)]) -> Result<Exchange, NoDeal> {
        if costs.is_empty() || offered.iter().any(|id| self.carried(*id).is_err()) {
            return Err(NoDeal::BadRequest);
        }
        let mut taken: Vec<Item> = Vec::new();
        for (class, amount) in costs {
            if taken.iter().any(|item| item.stack.class() == *class) {
                return Err(NoDeal::BadRequest);
            }
            taken.extend(self.take_class(*class, *amount, |id| offered.contains(&id))?);
        }
        // Also what nobody sees now
        let is_used_up = |id| taken.iter().any(|it| it.id == id && it.stack.amount == 0);
        if self.records.iter().any(|it| is_used_up(it.container)) {
            return Err(NoDeal::NotEmpty);
        }
        self.exchange(taken, &[])
    }

    /// How much of this class the character has, and isn't about to give away.
    pub(crate) fn usable_amount(&self, class: u32) -> u32 {
        self.amount_of(class, |_| true)
    }

    fn amount_of(&self, class: u32, may_use: impl Fn(u32) -> bool) -> u32 {
        let usable = self.usable(class, may_use);
        usable.map(|item| u32::from(item.stack.amount)).sum()
    }

    /// Use up one for each time that a class is in this list, or as many as the character has.
    /// `None` if that's nothing. Also returns the part of the list that was used up.
    pub(crate) fn use_up(&self, classes: &[u32]) -> Option<(Exchange, Vec<u32>)> {
        let mut costs: Vec<(u32, u32)> = Vec::new();
        let mut used = Vec::new();
        for class in classes {
            let before = costs.iter().position(|(other, _)| other == class);
            let amount = before.map_or(0, |index| costs[index].1);
            if amount == self.usable_amount(*class) {
                continue;
            }
            match before {
                Some(index) => costs[index].1 += 1,
                None => costs.push((*class, 1)),
            }
            used.push(*class);
        }
        let all: Vec<u32> = self
            .items
            .iter()
            .filter(|it| it.is_carried())
            .map(|it| it.id)
            .collect();
        Some((self.spend(&all, &costs).ok()?, used))
    }

    /// Pay up to this many of a class, for nothing in return here, as `spend` does.
    /// Returns how many it was, too.
    pub fn spend_up_to(
        &self,
        offered: &[u32],
        class: u32,
        max: u32,
    ) -> Result<(Exchange, u32), NoDeal> {
        let amount = self.amount_of(class, |id| offered.contains(&id)).min(max);
        if amount == 0 {
            return Err(NoDeal::BadRequest);
        }
        Ok((self.spend(offered, &[(class, amount)])?, amount))
    }

    /// The items of a class that the player can pay with, if their IDs may be used.
    fn usable(&self, class: u32, may_use: impl Fn(u32) -> bool) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(move |item| item.stack.class() == class && item.is_carried())
            .filter(move |item| !self.kept.contains(&item.id) && may_use(item.id))
    }

    /// Take this much of a class, first from the main pack, from the items whose IDs
    /// may be used. Returns what's left of those stacks.
    fn take_class(
        &self,
        class: u32,
        amount: u32,
        may_use: impl Fn(u32) -> bool,
    ) -> Result<Vec<Item>, NoDeal> {
        let usable = self.usable(class, may_use);
        let (main, rest): (Vec<_>, Vec<_>) = usable.partition(|item| item.container == 0);
        let mut missing = amount;
        let mut paid = Vec::new();
        for item in main.into_iter().chain(rest) {
            if missing == 0 {
                break;
            }
            let mut item = item.clone();
            let taken = u16::try_from(missing)
                .unwrap_or(u16::MAX)
                .min(item.stack.amount);
            item.stack.amount -= taken;
            missing -= u32::from(taken);
            paid.push(item);
        }
        if missing > 0 {
            return Err(NoDeal::TooExpensive);
        }
        Ok(paid)
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::ItemType;

    use super::*;
    use crate::enchantments::Enchantment;
    use crate::items::definitions::{by_class, temporary};
    use crate::items::enchanted::Enchanted;
    use crate::items::own::{Own, Values};
    use crate::items::store::Items;
    use crate::items::{ItemRecord, NewItem};

    const OWNER: u32 = 7;
    const SACK: u32 = 166;
    const APPLE: u32 = 258;
    const BREAD: u32 = 259;

    fn definition(class: u32) -> Arc<Definition> {
        by_class(temporary())[&class].clone()
    }

    fn has(items: &Items) -> Inventory {
        let (inventory, _) = Inventory::new(items.list(OWNER), &by_class(temporary()));
        inventory
    }

    fn stack(class: u32, amount: u16) -> Stack {
        Stack {
            definition: definition(class),
            amount,
            uses: None,
            own: None,
        }
    }

    fn with(stacks: &[(u32, u16)]) -> Items {
        let mut items = Items::default();
        for (class, amount) in stacks {
            items.give(OWNER, stack(*class, *amount)).unwrap();
        }
        items
    }

    fn buy(items: &Items, rate: f32, wanted: &[(u32, u32)]) -> Result<Exchange, NoDeal> {
        let wanted = wanted.iter().map(|(class, n)| (definition(*class), *n));
        has(items).buy(rate, &wanted.collect::<Vec<_>>())
    }

    fn contents(items: &Items) -> Vec<(u32, u16)> {
        let inventory = has(items);
        let contents = inventory.contents(0);
        contents
            .map(|item| (item.stack.class(), item.stack.amount))
            .collect()
    }

    /// Of a spell that someone cast on an item, the time goes on by the clock at the vendor, as it
    /// does when it lies on the ground.
    #[test]
    fn a_spell_on_an_item_goes_on_at_the_vendor() {
        const VENDOR: u32 = 9;
        const NEXT: u32 = 8;
        const BUCKLER: u32 = 44;
        let bane = crate::spells::temporary();
        let bane = bane.into_iter().find(|it| it.id == 51).unwrap();
        let cast = Enchantment::cast(&bane, OWNER, 500);
        let (spells, ..) = Enchanted::add(None, cast, Vec::new(), 500, true);
        let own = Own::new(Values {
            spells: Some(spells),
            ..Values::default()
        });
        let mut items = Items::default();
        let buckler = NewItem {
            own,
            ..NewItem::new(BUCKLER, 1)
        };
        let id = items.add(OWNER, &[buckler]).unwrap()[0];
        items.give(NEXT, stack(PYREAL, 10_000)).unwrap();
        let known = by_class(temporary());
        let of = |items: &Items, owner, age, now| {
            let mut inventory = Inventory::new(items.list(owner), &known).0;
            if owner != VENDOR {
                let stock = Inventory::new(items.list(VENDOR), &known).0;
                inventory.count_down(age, now);
                inventory.deal_with(VENDOR, Vec::new(), &stock, &[]);
            }
            inventory
        };
        let left = |inventory: &Inventory, at| {
            let item = inventory.items().iter().find(|it| it.id == id).unwrap();
            let spells = item.stack.own.as_ref().unwrap().values().spells.as_ref();
            spells.unwrap().at(at).len()
        };
        let terms = Terms {
            rate: 0.9,
            kinds: u32::MAX,
            min_value: 0,
            max_value: u32::MAX,
        };
        // It lasts 1800 seconds, and 800 of them are left.
        let seller = of(&items, OWNER, 1500, 70_000.0);
        let sale = seller.sell(&terms, &[(id, 1)], &definition(PYREAL));
        let sale = sale.exchange.unwrap();
        let moved = items.change(OWNER, sale.deal.change()).unwrap().unwrap();
        let wares = seller.wares_after(sale.deal.change(), &moved.new_ids);
        assert_eq!((wares.len(), wares[0].shown.id), (1, id));
        let vendor = of(&items, VENDOR, 0, 0.0);
        assert_eq!((left(&vendor, 70_799), left(&vendor, 70_800)), (1, 0));

        let buyer = of(&items, NEXT, 9000, 70_300.0);
        let purchase = buyer.buy_with(PYREAL, 1.0, &[], &[(id, 1)]).unwrap();
        items.change(NEXT, purchase.deal.change()).unwrap().unwrap();
        let buyer = Inventory::new(items.list(NEXT), &known).0;
        assert_eq!((left(&buyer, 9499), left(&buyer, 9500)), (1, 0));
    }

    /// What a vendor has of a class that doesn't stack (anymore), and someone who can pay for it.
    fn at_vendor(class: u32, stock: &[(u32, u32)], own: Option<Arc<str>>) -> Inventory {
        let mut definitions = temporary();
        let definition = definitions.iter_mut().find(|it| it.class == class);
        definition.unwrap().max_stack = 1;
        let known = by_class(definitions);
        let record = |(id, amount): &(u32, u32)| ItemRecord {
            id: *id,
            class,
            amount: *amount,
            container: 0,
            place: *id,
            uses: None,
            own: own.clone(),
        };
        let stock = Inventory::new(stock.iter().map(record).collect(), &known).0;
        let buyer = with(&[(PYREAL, 25_000)]).list(OWNER);
        let mut buyer = Inventory::new(buyer, &known).0;
        buyer.deal_with(9, Vec::new(), &stock, &[]);
        buyer
    }

    /// An item can have a larger amount than fits in one place, if its definition changed.
    #[test]
    fn nobody_gets_more_than_they_pay_for() {
        for class in [APPLE, SACK] {
            // The first one is shown, and goes last.
            let buyer = at_vendor(class, &[(1, 5), (2, 2), (3, 1)], None);
            let value = definition(class).value;
            for (wanted, given, left) in [
                (1, vec![(3, 1)], vec![(1, 7)]),
                (2, vec![(2, 2)], vec![(1, 6)]),
                (3, vec![(2, 2), (3, 1)], vec![(1, 5)]),
                (4, vec![(2, 2), (3, 1), (0, 1)], vec![(1, 4)]),
                (
                    6,
                    vec![(2, 2), (3, 1), (0, 1), (0, 1), (0, 1)],
                    vec![(1, 2)],
                ),
                (8, vec![(2, 2), (3, 1), (1, 5)], vec![]),
            ] {
                let bought = buyer.buy_with(PYREAL, 1.0, &[], &[(1, wanted)]).unwrap();
                let got = bought.given.iter();
                let got: Vec<_> = got.map(|it| (it.id, it.stack.amount)).collect();
                assert_eq!(got, given, "{wanted} of {class}");
                let paid = 25_000 - u32::from(bought.taken[0].stack.amount);
                assert_eq!(paid, value * wanted);
                let wares = buyer.wares_after(bought.deal.change(), &[101, 102, 103]);
                let wares: Vec<_> = wares.iter().map(|it| (it.shown.id, it.amount())).collect();
                assert_eq!(wares, left, "{wanted} of {class}");
            }
        }
    }

    #[test]
    fn a_part_keeps_what_its_item_has_of_its_own() {
        let own = Own::new(Values {
            value: Some(7),
            ..Values::default()
        });
        let text = own.unwrap().text().clone();
        let buyer = at_vendor(APPLE, &[(1, 5)], Some(text.clone()));
        let bought = buyer.buy_with(PYREAL, 1.0, &[], &[(1, 2)]).unwrap();
        assert_eq!(bought.given.len(), 2);
        for item in &bought.given {
            assert_eq!(item.stack.own_text(), Some(text.clone()));
        }
        assert_eq!(bought.taken[0].stack.amount, 25_000 - 14);
    }

    #[test]
    fn a_large_amount_that_doesnt_stack_has_no_room() {
        let own = Own::new(Values {
            value: Some(1),
            ..Values::default()
        });
        let text = own.unwrap().text().clone();
        let buyer = at_vendor(APPLE, &[(1, 60_000)], Some(text));
        let bought = buyer.buy_with(PYREAL, 1.0, &[], &[(1, 25_000)]);
        assert_eq!(bought, Err(NoDeal::NoRoom));
    }

    /// A spell can use up several tapers.
    #[test]
    fn components_are_used_up_as_far_as_there_are_any() {
        const TAPER: u32 = 20631;
        const SCARAB: u32 = 691;
        let use_up = |tapers: u16, classes: &[u32]| {
            let items = with(&[(TAPER, tapers), (SCARAB, 5)]);
            let (exchange, used) = has(&items).use_up(classes)?;
            let left = exchange.taken.iter();
            let left: Vec<_> = left.map(|it| (it.stack.class(), it.stack.amount)).collect();
            Some((left, used))
        };
        let all = [SCARAB, TAPER, TAPER, TAPER];
        let left = vec![(SCARAB, 4), (TAPER, 7)];
        assert_eq!(use_up(10, &all), Some((left, all.to_vec())));
        let left = vec![(SCARAB, 4), (TAPER, 0)];
        assert_eq!(use_up(2, &all), Some((left, all[..3].to_vec())));
        assert_eq!(use_up(10, &[]), None);
        assert_eq!(use_up(10, &[APPLE]), None);
    }

    /// The first is what the client's window says for three Usts.
    #[test]
    fn what_does_not_stack_is_rounded_up_one_by_one() {
        const UST: u32 = 20646;
        const NOTE: u32 = 2621; // 100
        for (class, value, amount, rate, paid) in [
            (UST, 10, 3, 1.35, Some(42)),
            (UST, 10, 1, 1.35, Some(14)),
            (UST, 9, 2, 1.35, Some(26)), // Partly used, 12.15 each
            (SACK, 0, 4, 1.0, Some(4)),
            (UST, 10, 0, 1.35, None),
            (UST, 10, u32::MAX, 1.35, None),
            (APPLE, 7, 3, 1.35, Some(29)),      // 28.35
            (APPLE, 7, 250, 1.35, Some(2_363)), // 2,362.5, also if it's several stacks
            (NOTE, 101, 3, 1.35, Some(349)),    // 348.45
        ] {
            let paid_for = cost(&definition(class), value, amount, rate);
            assert_eq!(paid_for, paid, "{amount} of {class}");
        }
    }

    /// The prices are those that retail players paid.
    #[test]
    fn prices_are_rounded_up_once() {
        for (value, amount, rate, paid) in [
            (7, 3, 1.0, Some(21)),
            (7, 3, 1.4, Some(30)), // 29.4
            (5, 1, 1.02, Some(5)), // 5.1, which is close enough to 5
            (0, 4, 1.0, Some(1)),
            (u32::MAX, 1, 1.0, Some(u32::MAX)),
            (u32::MAX, 1, 1.1, None),
            (u32::MAX, u32::MAX, 1.0, None),
            (7, 0, 1.0, None),
            (7, 3, 0.99, None),
            (7, 3, f32::NAN, None),
            (7, 3, f32::INFINITY, None),
        ] {
            assert_eq!(price(value, amount, rate), paid, "{value} {amount} {rate}");
        }
    }

    #[test]
    fn a_purchase_costs_its_price_and_goes_to_the_front() {
        let mut items = with(&[(PYREAL, 10), (BREAD, 2), (PYREAL, 100)]);
        let purchase = buy(&items, 1.0, &[(APPLE, 3), (SACK, 1)]).unwrap();
        let paid = purchase.taken.iter().map(|item| item.stack.amount);
        assert_eq!(paid.collect::<Vec<_>>(), [0, 24]);
        let ids = items.change(OWNER, purchase.deal.change());
        let ids = ids.unwrap().unwrap().new_ids;
        let after = has(&items);
        let bought = after.items().iter().filter(|item| ids.contains(&item.id));
        assert_eq!(bought.count(), 2);
        assert_eq!(after.contents(0).count(), 4);
        let (packs, rest): (Vec<_>, Vec<_>) = contents(&items)
            .into_iter()
            .partition(|(class, _)| *class == SACK);
        assert_eq!(packs, [(SACK, 1)]);
        assert_eq!(rest, [(APPLE, 3), (BREAD, 2), (PYREAL, 24)]);
    }

    #[test]
    fn what_does_not_fit_in_a_stack_becomes_more_of_them() {
        let mut items = with(&[(PYREAL, 25_000)]);
        let purchase = buy(&items, 1.0, &[(APPLE, 250), (SACK, 2)]).unwrap();
        let bought = purchase.given.iter();
        let bought: Vec<_> = bought
            .map(|item| (item.stack.class(), item.stack.amount))
            .collect();
        let expected = [
            (APPLE, 100),
            (APPLE, 100),
            (APPLE, 50),
            (SACK, 1),
            (SACK, 1),
        ];
        assert_eq!(bought, expected);
        items
            .change(OWNER, purchase.deal.change())
            .unwrap()
            .unwrap();
        let mut now = contents(&items);
        now.retain(|(class, _)| *class == APPLE);
        // The client puts each new one in front.
        assert_eq!(now, [(APPLE, 50), (APPLE, 100), (APPLE, 100)]);
    }

    #[test]
    fn impossible_purchases_are_refused() {
        let items = with(&[(PYREAL, 100)]);
        for (wanted, reason) in [
            (vec![], NoDeal::BadRequest),
            (vec![(APPLE, 0)], NoDeal::BadRequest),
            (vec![(APPLE, 1), (BREAD, 0)], NoDeal::BadRequest),
            (vec![(APPLE, 15)], NoDeal::TooExpensive),
            // The sum counts, not only each.
            (vec![(APPLE, 10), (BREAD, 10)], NoDeal::TooExpensive),
            (vec![(APPLE, u32::MAX)], NoDeal::TooExpensive),
            (vec![(APPLE, u32::MAX / 7); 5000], NoDeal::TooExpensive),
        ] {
            assert_eq!(buy(&items, 1.0, &wanted), Err(reason));
        }
        assert!(buy(&items, 1.0, &[(APPLE, 10), (BREAD, 6)]).is_ok());
    }

    #[test]
    fn a_purchase_needs_room_and_spent_coins_make_some() {
        let mut items = with(&[(PYREAL, 25_000), (PYREAL, 5)]);
        for _ in 0..MAX_PACK_ITEMS - 2 {
            items.give(OWNER, stack(BREAD, 1)).unwrap();
        }
        assert_eq!(buy(&items, 1.0, &[(APPLE, 1)]), Err(NoDeal::NoRoom));
        // Both stacks are gone then, but that's not enough.
        assert_eq!(buy(&items, 1.0, &[(BREAD, 5_001)]), Err(NoDeal::NoRoom));
        let mut items = with(&[(PYREAL, 5), (PYREAL, 25_000)]);
        for _ in 0..MAX_PACK_ITEMS - 2 {
            items.give(OWNER, stack(BREAD, 1)).unwrap();
        }
        // The first stack is gone then, and exactly one fits.
        assert!(buy(&items, 1.0, &[(BREAD, 1)]).is_ok());
        assert_eq!(buy(&items, 1.0, &[(BREAD, 101)]), Err(NoDeal::NoRoom));
        // Packs have room of their own.
        assert!(buy(&items, 1.0, &[(SACK, 7)]).is_ok());
        assert_eq!(buy(&items, 1.0, &[(SACK, 8)]), Err(NoDeal::NoRoom));
        // What casters focus with takes the place of one.
        const FOCI_OF_STRIFE: u32 = 15271;
        assert!(buy(&items, 1.0, &[(SACK, 6), (FOCI_OF_STRIFE, 1)]).is_ok());
        let too_many = buy(&items, 1.0, &[(SACK, 7), (FOCI_OF_STRIFE, 1)]);
        assert_eq!(too_many, Err(NoDeal::NoRoom));
    }

    /// They could be back later, with a definition.
    #[test]
    fn hidden_items_and_coins_count_for_room_but_not_as_money() {
        let mut records = vec![ItemRecord {
            id: 1,
            class: PYREAL,
            amount: 70_000,
            container: 0,
            place: 1,
            uses: None,
            own: None,
        }];
        let (inventory, _) = Inventory::new(records.clone(), &by_class(temporary()));
        let one = [(definition(APPLE), 1)];
        assert_eq!(inventory.buy(1.0, &one), Err(NoDeal::TooExpensive));
        let coins = ItemRecord {
            id: 2,
            amount: 50,
            ..records[0].clone()
        };
        records.push(coins.clone());
        records.extend((3..103).map(|id| ItemRecord {
            id,
            class: 12_345,
            ..coins.clone()
        }));
        let (inventory, _) = Inventory::new(records, &by_class(temporary()));
        assert_eq!(inventory.buy(1.0, &one), Err(NoDeal::NoRoom));
    }

    /// A vendor pays for what an item is worth, whatever others of its class are.
    #[test]
    fn an_items_own_value_counts() {
        let known = by_class(temporary());
        let coins = |own: Option<&str>| {
            let shield = ItemRecord {
                id: 1,
                class: 44, // Buckler
                amount: 1,
                container: 0,
                place: 1,
                uses: None,
                own: own.map(Into::into),
            };
            let (inventory, _) = Inventory::new(vec![shield], &known);
            let terms = Terms {
                kinds: ItemType::ARMOR.bits(),
                max_value: 10_000,
                ..terms(1.0)
            };
            let sale = inventory.sell(&terms, &[(1, 1)], &definition(PYREAL));
            sale.exchange.unwrap().given[0].stack.amount
        };
        let usual = definition(44).value;
        assert_eq!(coins(None), usual as u16);
        assert_eq!(coins(Some("armor=1")), usual as u16);
        assert_eq!(coins(Some("value=697")), 697);
    }

    #[test]
    fn coins_in_other_packs_pay_too() {
        let mut items = with(&[(SACK, 1), (PYREAL, 5), (PYREAL, 20)]);
        let inventory = has(&items);
        let [sack, _, coins] = [0, 1, 2].map(|index| inventory.items()[index].id);
        let (planned, _) = inventory.put(coins, sack, 0).unwrap();
        items.change(OWNER, &planned).unwrap().unwrap();
        let purchase = buy(&items, 1.0, &[(APPLE, 3)]).unwrap();
        items
            .change(OWNER, purchase.deal.change())
            .unwrap()
            .unwrap();
        let left = has(&items);
        let left: Vec<u16> = left.contents(sack).map(|item| item.stack.amount).collect();
        assert_eq!(left, [4]);
    }

    /// Putting things in front again and again uses up the room there.
    #[test]
    fn the_order_stays_after_many_purchases() {
        let mut items = with(&[(PYREAL, 25_000)]);
        let mut expected = Vec::new();
        for amount in 1..=90 {
            let purchase = buy(&items, 1.0, &[(BREAD, amount)]).unwrap();
            items
                .change(OWNER, purchase.deal.change())
                .unwrap()
                .unwrap();
            expected.insert(0, (BREAD, amount as u16));
            let mut now = contents(&items);
            assert_eq!(now.pop().unwrap().0, PYREAL);
            assert_eq!(now, expected);
        }
    }

    #[test]
    fn what_there_is_after_a_purchase_is_what_the_store_has() {
        let mut items = with(&[(PYREAL, 5), (PYREAL, 400)]);
        let inventory = has(&items);
        let purchase = buy(&items, 1.0, &[(BREAD, 60), (SACK, 1)]).unwrap();
        let moved = items
            .change(OWNER, purchase.deal.change())
            .unwrap()
            .unwrap();
        let mut after = purchase.after(&inventory, &moved.new_ids);
        after.sort_by_key(|item| (item.place, item.id));
        assert_eq!(after, has(&items).items());
    }

    fn terms(rate: f32) -> Terms {
        Terms {
            rate,
            kinds: (ItemType::FOOD | ItemType::CONTAINER | ItemType::MONEY).bits(),
            min_value: 1,
            max_value: 65,
        }
    }

    fn offer(items: &Items, terms: Terms, wanted: &[(u32, u32)]) -> Sale {
        has(items).sell(&terms, wanted, &definition(PYREAL))
    }

    /// The same, if the vendor takes everything.
    fn sell(items: &Items, terms: Terms, wanted: &[(u32, u32)]) -> Result<Exchange, NoDeal> {
        let sale = offer(items, terms, wanted);
        assert_eq!(sale.unsold, []);
        sale.exchange
    }

    /// If it takes nothing.
    fn unsold(items: &Items, terms: Terms, wanted: &[(u32, u32)]) -> Vec<Unsold> {
        let sale = offer(items, terms, wanted);
        assert_eq!(sale.exchange, Err(NoDeal::BadRequest));
        sale.unsold
    }

    /// The first is what retail players got.
    #[test]
    fn payouts_are_rounded_down_for_each_entry() {
        for (value, amount, rate, got) in [
            (65, 1, 0.9, Some(58)),  // 58.5
            (99, 1, 0.9, Some(89)),  // 89.1
            (10, 1, 0.895, Some(9)), // 8.95, which is close enough to 9
            (7, 3, 0.5, Some(10)),   // 10.5
            (1, 1, 0.1, Some(1)),
            (0, 5, 0.9, None),
            (7, 0, 0.9, None),
            (7, 3, 1.1, None),
            (7, 3, -0.5, None),
            (7, 3, f32::NAN, None),
            (u32::MAX, 1, 1.0, Some(u32::MAX)),
            (u32::MAX, 2, 1.0, None),
        ] {
            assert_eq!(payout(value, amount, rate), got, "{value} {amount} {rate}");
        }
    }

    /// Whatever it's worth, each piece of the currency counts as one.
    #[test]
    fn other_things_than_pyreals_can_pay() {
        const NOTE: u32 = 20630;
        let mut items = with(&[(PYREAL, 25_000), (NOTE, 2)]);
        let buy = |items: &Items, currency, amount| {
            has(items).buy_with(currency, 1.5, &[(definition(APPLE), amount)], &[])
        };
        // An apple of 7 costs 11, and two cost 21.
        assert_eq!(buy(&items, NOTE, 1), Err(NoDeal::TooExpensive));
        items.give(OWNER, stack(NOTE, 9)).unwrap();
        let bought = buy(&items, NOTE, 1).unwrap();
        let paid = bought.taken.iter().map(|it| it.stack.class());
        assert!(paid.eq(bought.taken.iter().map(|_| NOTE)));
        assert!(bought.taken.iter().all(|it| it.stack.amount == 0));
        assert_eq!(buy(&items, NOTE, 2), Err(NoDeal::TooExpensive));
        assert!(buy(&items, PYREAL, 2).is_ok());
    }

    /// Notes have rates of their own, whatever those of the vendor are.
    #[test]
    fn notes_cost_and_bring_the_same_everywhere() {
        const NOTE: u32 = 2623; // 1,000
        let items = with(&[(PYREAL, 25_000), (NOTE, 10)]);
        for rate in [1.0, 1.35, 50.0] {
            let purchase = buy(&items, rate, &[(NOTE, 3)]).unwrap();
            assert_eq!(purchase.taken[0].stack.amount, 25_000 - 3_450, "{rate}");
        }
        let mixed = buy(&items, 2.0, &[(NOTE, 1), (APPLE, 1)]).unwrap();
        assert_eq!(mixed.taken[0].stack.amount, 25_000 - 1_150 - 14);

        let notes = has(&items).items()[1].id;
        for rate in [0.0, 0.5, 1.0] {
            let terms = Terms {
                kinds: ItemType::PROMISSORY_NOTE.bits(),
                ..terms(rate)
            };
            // This vendor buys nothing else that's worth more than 65.
            let sale = sell(&items, terms, &[(notes, 4)]).unwrap();
            assert_eq!(sale.given[0].stack.amount, 4_000, "{rate}");
            // But notes can be worth too little.
            let picky = Terms {
                min_value: 1_001,
                max_value: 100_000,
                ..terms
            };
            assert_eq!(unsold(&items, picky, &[(notes, 1)]), [Unsold::Unwanted]);
        }
        // Not every vendor takes them.
        assert_eq!(
            unsold(&items, terms(0.9), &[(notes, 1)]),
            [Unsold::Unwanted]
        );
    }

    #[test]
    fn a_sale_takes_items_and_gives_coins() {
        let mut items = with(&[(APPLE, 5), (SACK, 1), (PYREAL, 10)]);
        let ids: Vec<u32> = has(&items).items().iter().map(|item| item.id).collect();
        let [apples, sack] = [ids[0], ids[1]];
        let sale = sell(&items, terms(0.9), &[(sack, 1), (apples, 2)]).unwrap();
        let taken: Vec<_> = sale
            .taken
            .iter()
            .map(|item| (item.id, item.stack.amount))
            .collect();
        assert_eq!(taken, [(sack, 0), (apples, 3)]);
        let inventory = has(&items);
        let moved = items.change(OWNER, sale.deal.change()).unwrap().unwrap();
        // 58.5 and 12.6, each rounded down
        assert_eq!(contents(&items), [(PYREAL, 70), (APPLE, 3), (PYREAL, 10)]);
        let mut after = sale.after(&inventory, &moved.new_ids);
        after.sort_by_key(|item| (item.place, item.id));
        assert_eq!(after, has(&items).items());
    }

    #[test]
    fn impossible_sales_are_refused() {
        let items = with(&[(APPLE, 5), (SACK, 1), (PYREAL, 10), (SACK, 1), (BREAD, 2)]);
        let ids: Vec<u32> = has(&items).items().iter().map(|item| item.id).collect();
        let [apples, sack, coins, full, bread] = ids[..] else {
            panic!("{ids:?}")
        };
        let mut items = items;
        let (planned, _) = has(&items).put(bread, full, 0).unwrap();
        items.change(OWNER, &planned).unwrap().unwrap();
        for (wanted, reason) in [
            (vec![], vec![]),
            (vec![(apples, 0)], vec![]),
            (vec![(apples, 6)], vec![]),
            (vec![(apples, 65_537)], vec![]),
            (vec![(12_345, 1)], vec![]),
            (vec![(coins, 1)], vec![Unsold::Unwanted]),
            (vec![(full, 1)], vec![Unsold::NotEmpty]),
            // Only one answer for each item
            (
                vec![(full, 1), (coins, 1), (full, 1)],
                vec![Unsold::NotEmpty, Unsold::Unwanted],
            ),
        ] {
            assert_eq!(unsold(&items, terms(0.9), &wanted), reason, "{wanted:?}");
        }
        for other in [
            Terms {
                kinds: ItemType::FOOD.bits(),
                ..terms(0.9)
            },
            Terms {
                max_value: 64,
                ..terms(0.9)
            },
            Terms {
                min_value: 66,
                ..terms(0.9)
            },
        ] {
            assert_eq!(unsold(&items, other, &[(sack, 1)]), [Unsold::Unwanted]);
        }
        assert_eq!(unsold(&items, terms(1.1), &[(sack, 1)]), [Unsold::Unwanted]);
        // What's in a pack can be sold too.
        assert!(sell(&items, terms(0.9), &[(bread, 2), (sack, 1)]).is_ok());
    }

    #[test]
    fn a_vendor_takes_everything_that_it_can() {
        const FOCUS: u32 = 15271;
        let mut items = with(&[(APPLE, 5), (FOCUS, 1), (SACK, 1), (BREAD, 2), (SACK, 1)]);
        let ids: Vec<u32> = has(&items).items().iter().map(|item| item.id).collect();
        let [apples, focus, full, bread, offered] = ids[..] else {
            panic!("{ids:?}")
        };
        let (planned, _) = has(&items).put(bread, full, 0).unwrap();
        items.change(OWNER, &planned).unwrap().unwrap();
        let mut inventory = has(&items);
        inventory.keep(vec![offered]);
        let wanted = [
            (full, 1),
            // What's in that pack still counts for it.
            (bread, 2),
            (focus, 1),
            (12_345, 1),
            (offered, 1),
            (apples, 2),
            // Not twice, not even in parts
            (apples, 2),
        ];
        let sale = inventory.sell(&terms(0.9), &wanted, &definition(PYREAL));
        let reasons = [Unsold::NotEmpty, Unsold::NotForSale, Unsold::Kept];
        assert_eq!(sale.unsold, reasons);
        let taken: Vec<_> = sale
            .exchange
            .unwrap()
            .taken
            .iter()
            .map(|item| (item.id, item.stack.amount))
            .collect();
        assert_eq!(taken, [(bread, 0), (apples, 3)]);
    }

    /// It could hold something that nobody sees now.
    #[test]
    fn a_pack_with_something_hidden_is_not_empty() {
        let sack = ItemRecord {
            id: 1,
            class: SACK,
            amount: 1,
            container: 0,
            place: 1,
            uses: None,
            own: None,
        };
        let hidden = ItemRecord {
            id: 2,
            class: 12_345,
            container: 1,
            ..sack.clone()
        };
        let (inventory, _) = Inventory::new(vec![sack, hidden], &by_class(temporary()));
        let sale = inventory.sell(&terms(0.9), &[(1, 1)], &definition(PYREAL));
        assert_eq!(sale.unsold, [Unsold::NotEmpty]);
    }

    #[test]
    fn coins_need_room_and_what_is_sold_makes_some() {
        let mut items = with(&[(APPLE, 5), (BREAD, 1)]);
        for _ in 0..MAX_PACK_ITEMS - 2 {
            items.give(OWNER, stack(BREAD, 1)).unwrap();
        }
        let apples = has(&items).items()[0].id;
        assert_eq!(
            sell(&items, terms(0.9), &[(apples, 4)]),
            Err(NoDeal::NoRoom)
        );
        assert!(sell(&items, terms(0.9), &[(apples, 5)]).is_ok());
    }

    fn recipe(source_used: u16, target_used: u16, class: u32, amount: u16) -> Outcome {
        Outcome {
            source_used,
            target_used,
            result: Some(stack(class, amount)),
            text: "You make it.".into(),
        }
    }

    #[test]
    fn crafting_uses_up_what_the_recipe_says_and_puts_the_result_in_front() {
        let mut items = with(&[(APPLE, 5), (SACK, 1), (BREAD, 2)]);
        let ids: Vec<u32> = has(&items).items().iter().map(|item| item.id).collect();
        let [apples, sack, bread] = ids[..] else {
            panic!("{ids:?}")
        };
        for (recipe, expected) in [
            (recipe(2, 1, BREAD, 3), [(BREAD, 3), (APPLE, 3), (BREAD, 1)]),
            // It keeps one of them, even if there's nothing to take.
            (
                recipe(3, 0, PYREAL, 7),
                [(PYREAL, 7), (BREAD, 3), (BREAD, 1)],
            ),
        ] {
            let inventory = has(&items);
            let crafted = inventory.craft(apples, bread, &recipe).unwrap();
            let moved = items.change(OWNER, crafted.deal.change()).unwrap().unwrap();
            let mut now = contents(&items);
            now.retain(|(class, _)| *class != SACK);
            assert_eq!(now, expected);
            let mut after = crafted.after(&inventory, &moved.new_ids);
            after.sort_by_key(|item| (item.place, item.id));
            assert_eq!(after, has(&items).items());
        }
        assert!(has(&items).has(sack));
    }

    #[test]
    fn impossible_crafts_are_refused() {
        let mut items = with(&[(APPLE, 5), (SACK, 1), (BREAD, 2), (BREAD, 1)]);
        let ids: Vec<u32> = has(&items).items().iter().map(|item| item.id).collect();
        let [apples, sack, bread, other] = ids[..] else {
            panic!("{ids:?}")
        };
        let (planned, _) = has(&items).put(other, sack, 0).unwrap();
        items.change(OWNER, &planned).unwrap().unwrap();
        for (source, target, recipe, reason) in [
            (apples, 12_345, recipe(1, 1, BREAD, 1), NoDeal::BadRequest),
            (12_345, apples, recipe(1, 1, BREAD, 1), NoDeal::BadRequest),
            (apples, apples, recipe(1, 1, BREAD, 1), NoDeal::BadRequest),
            (apples, bread, recipe(6, 1, BREAD, 1), NoDeal::BadRequest),
            (apples, bread, recipe(1, 3, BREAD, 1), NoDeal::BadRequest),
            // There's still something in it.
            (apples, sack, recipe(1, 1, BREAD, 1), NoDeal::NotEmpty),
        ] {
            let crafted = has(&items).craft(source, target, &recipe);
            assert_eq!(crafted, Err(reason));
        }
        // It's fine if it stays.
        assert!(
            has(&items)
                .craft(apples, sack, &recipe(1, 0, BREAD, 1))
                .is_ok()
        );
    }

    #[test]
    fn many_coins_become_several_stacks() {
        let dear = Arc::new(Definition {
            value: 60_000,
            ..(*definition(APPLE)).clone()
        });
        let record = ItemRecord {
            id: 1,
            class: APPLE,
            amount: 1,
            container: 0,
            place: 1,
            uses: None,
            own: None,
        };
        let definitions = [(APPLE, dear)].into();
        let (inventory, _) = Inventory::new(vec![record], &definitions);
        let terms = Terms {
            max_value: u32::MAX,
            ..terms(1.0)
        };
        let sale = inventory
            .sell(&terms, &[(1, 1)], &definition(PYREAL))
            .exchange
            .unwrap();
        let coins = sale.given.iter().map(|item| item.stack.amount);
        assert_eq!(coins.collect::<Vec<_>>(), [25_000, 25_000, 10_000]);
    }

    #[test]
    fn a_price_is_paid_only_with_what_was_offered() {
        let (writ, heart) = (11710, 3672);
        let items = with(&[(PYREAL, 200), (PYREAL, 200), (writ, 2), (heart, 1)]);
        let mut inventory = has(&items);
        let id = |class, nth| {
            let mut all: Vec<u32> = items.list(OWNER).iter().map(|it| it.id).collect();
            all.sort_unstable();
            let first = [PYREAL, PYREAL, writ, heart]
                .iter()
                .position(|it| *it == class);
            all[first.unwrap() + nth]
        };
        let coins = [id(PYREAL, 0), id(PYREAL, 1)];
        let (writs, hearts) = (id(writ, 0), id(heart, 0));
        let price = [(PYREAL, 300), (writ, 1), (heart, 1)];
        let offered = [hearts, coins[0], coins[1], writs];

        let paid = inventory.spend(&offered, &price).unwrap();
        let left = |class| -> Vec<u16> {
            let taken = paid.taken.iter().filter(|it| it.stack.class() == class);
            taken.map(|it| it.stack.amount).collect()
        };
        assert_eq!(left(PYREAL), [0, 100]);
        assert_eq!((left(writ), left(heart)), (vec![1], vec![0]));
        assert!(paid.given.is_empty());

        let spend = |inventory: &Inventory, ids: &[u32]| inventory.spend(ids, &price).err();
        // The player has more coins, but didn't offer them.
        let fewer = [hearts, coins[0], writs];
        assert_eq!(spend(&inventory, &fewer), Some(NoDeal::TooExpensive));
        let twice = [hearts, coins[0], coins[0], writs];
        assert_eq!(spend(&inventory, &twice), Some(NoDeal::TooExpensive));
        let unknown = [&offered[..], &[1]].concat();
        assert_eq!(spend(&inventory, &unknown), Some(NoDeal::BadRequest));
        // Someone else may be about to get this one.
        inventory.keep(vec![hearts]);
        assert_eq!(spend(&inventory, &offered), Some(NoDeal::TooExpensive));
    }
}
