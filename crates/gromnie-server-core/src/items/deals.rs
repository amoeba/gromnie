//! Buying from vendors.
//!
//! Unlike a `Move`, a `Deal` creates items out of nothing. So only `Inventory`
//! makes these, and works out the price itself: whatever a client asks for,
//! nobody ever has more value after a deal than before. The store applies it as
//! it does a move, completely or not at all, and only if the character still has
//! exactly what it was planned with.

use std::sync::Arc;

use super::moves::{ChangedItem, Inventory};
use super::{Definition, Item, MAX_PACK_ITEMS, MAX_SIDE_PACKS, Move, ON_GROUND, Stack};

/// The class of coins, each of which is worth 1. Nothing else counts as money.
pub const PYREAL: u32 = 273;

/// Why a deal isn't possible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoDeal {
    /// It makes no sense, such as buying nothing.
    BadRequest,
    TooExpensive,
    /// Too much for the main pack.
    NoRoom,
}

/// A planned deal.
#[derive(Clone, Debug, PartialEq)]
pub struct Deal(Move);

impl Deal {
    /// What changes, for stores.
    pub fn change(&self) -> &Move {
        &self.0
    }
}

/// What a player would have bought.
#[derive(Clone, Debug, PartialEq)]
pub struct Purchase {
    pub deal: Deal,
    /// The stacks that pay for it, with what's left of them, which can be 0.
    pub paid: Vec<Item>,
    /// New items, without their IDs. Each is in front of the ones before it.
    pub bought: Vec<Item>,
}

impl Purchase {
    /// Everything there is after it. `new_ids` are the IDs of what was bought.
    #[cfg_attr(not(test), expect(dead_code, reason = "the next commit uses it"))]
    pub(crate) fn after(&self, inventory: &Inventory, new_ids: &[u32]) -> Vec<Item> {
        inventory.after_with(self.deal.change(), new_ids, &self.bought)
    }
}

/// What this many of an item cost together, or `None` if that's nothing that
/// anyone could pay.
///
/// Retail rounded it up like this for 116 of 121 purchases in the captures from
/// WintersEbb. ACE does it for each stack (`Vendor.GetSellCost`).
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

/// How many of it fit in one place. A pack is always on its own.
fn per_stack(definition: &Definition) -> u16 {
    match definition.items_capacity {
        Some(_) => 1,
        None => definition.max_stack.max(1),
    }
}

impl Inventory {
    /// Buy this many of each, at `rate` times their value.
    ///
    /// Everything goes to the main pack, in new stacks.
    ///
    /// TODO: undecided: ACE uses the other packs when the main one is full.
    pub fn buy(&self, rate: f32, wanted: &[(Arc<Definition>, u32)]) -> Result<Purchase, NoDeal> {
        if wanted.is_empty() || wanted.iter().any(|(_, amount)| *amount == 0) {
            return Err(NoDeal::BadRequest);
        }
        let mut total: u32 = 0;
        for (definition, amount) in wanted {
            let price = price(definition.value, *amount, rate).ok_or(NoDeal::TooExpensive)?;
            total = total.checked_add(price).ok_or(NoDeal::TooExpensive)?;
        }
        let (left, paid) = self.pay(total)?;

        // Before making them, as something could cost next to nothing
        let stacks = wanted
            .iter()
            .map(|(definition, amount)| u64::from(amount.div_ceil(per_stack(definition).into())));
        if stacks.sum::<u64>() > (MAX_PACK_ITEMS + MAX_SIDE_PACKS).into() {
            return Err(NoDeal::NoRoom);
        }
        let mut bought = Vec::new();
        for (definition, amount) in wanted {
            let mut amount = *amount;
            while amount > 0 {
                let max = per_stack(definition);
                let one = u16::try_from(amount).unwrap_or(max).min(max);
                amount -= u32::from(one);
                bought.push(Item {
                    id: 0,
                    stack: Stack {
                        definition: definition.clone(),
                        amount: one,
                    },
                    container: 0,
                    place: 0,
                });
            }
        }

        let mut changed: Vec<ChangedItem> = paid.iter().map(Into::into).collect();
        for is_pack in [false, true] {
            let mut new: Vec<&mut Item> = bought
                .iter_mut()
                .filter(|item| item.stack.capacity().is_some() == is_pack)
                .collect();
            let room = left.room_in_front(new.len(), is_pack);
            let (places, moved) = room.ok_or(NoDeal::NoRoom)?;
            for (item, place) in new.iter_mut().zip(places) {
                item.place = place;
            }
            // Coins could be among those that make room.
            for moved in moved {
                match changed.iter_mut().find(|other| other.id == moved.id) {
                    Some(other) => *other = moved,
                    None => changed.push(moved),
                }
            }
        }
        changed.extend(bought.iter().map(|item| ChangedItem {
            id: None,
            ..item.into()
        }));
        Ok(Purchase {
            deal: Deal(self.plan(changed)),
            paid,
            bought,
        })
    }

    /// Take this many coins, first from the main pack. Returns what's left of
    /// everything, and the stacks that changed.
    fn pay(&self, price: u32) -> Result<(Self, Vec<Item>), NoDeal> {
        let coins = self
            .items
            .iter()
            .filter(|item| item.stack.class() == PYREAL && item.container != ON_GROUND);
        let (main, rest): (Vec<_>, Vec<_>) = coins.partition(|item| item.container == 0);
        let mut missing = price;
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
        let mut left = self.clone();
        for item in &paid {
            if item.stack.amount == 0 {
                left.items.retain(|other| other.id != item.id);
                left.records.retain(|other| other.id != item.id);
            } else if let Some(other) = left.items.iter_mut().find(|other| other.id == item.id) {
                *other = item.clone();
            }
        }
        Ok((left, paid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::ItemRecord;
    use crate::items::definitions::{by_class, temporary};
    use crate::items::store::Items;

    const OWNER: u32 = 7;
    const SACK: u32 = 166;
    const APPLE: u32 = 258;
    const BREAD: u32 = 259;

    fn definition(class: u32) -> Arc<Definition> {
        by_class(temporary().into())[&class].clone()
    }

    fn has(items: &Items) -> Inventory {
        let (inventory, _) = Inventory::new(items.list(OWNER), &by_class(temporary().into()));
        inventory
    }

    fn stack(class: u32, amount: u16) -> Stack {
        Stack {
            definition: definition(class),
            amount,
        }
    }

    fn with(stacks: &[(u32, u16)]) -> Items {
        let mut items = Items::default();
        for (class, amount) in stacks {
            items.give(OWNER, stack(*class, *amount)).unwrap();
        }
        items
    }

    fn buy(items: &Items, rate: f32, wanted: &[(u32, u32)]) -> Result<Purchase, NoDeal> {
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

    /// The prices are those that retail players paid.
    #[test]
    fn prices_are_rounded_up_for_all_of_a_kind_together() {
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
        let paid = purchase.paid.iter().map(|item| item.stack.amount);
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
        let bought = purchase.bought.iter();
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
        }];
        let (inventory, _) = Inventory::new(records.clone(), &by_class(temporary().into()));
        let one = [(definition(APPLE), 1)];
        assert_eq!(inventory.buy(1.0, &one), Err(NoDeal::TooExpensive));
        let coins = ItemRecord {
            id: 2,
            amount: 50,
            ..records[0]
        };
        records.push(coins);
        records.extend((3..103).map(|id| ItemRecord {
            id,
            class: 12_345,
            ..coins
        }));
        let (inventory, _) = Inventory::new(records, &by_class(temporary().into()));
        assert_eq!(inventory.buy(1.0, &one), Err(NoDeal::NoRoom));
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
}
