//! What players sold to a vendor, who sells it again.
//!
//! It's in the store, as items whose owner is the vendor, so nobody can buy the same one
//! twice, whatever happens in between. Their places say in which order the vendor took them.
//!
//! In the captures, vendors took what a player sold at once from last to first: 343 of 343 times.
//! What's as good as new joins others of its class that are there already, and they're shown
//! as one, with the ID of the first. Here, that's only so in the window: each stays an item of its
//! own in the store.

use std::collections::HashSet;

use super::Item;

/// Whether it's the same as any other of its class. `written` are the IDs of the items that players
/// wrote something on. Those stay apart, so that buyers get what they examined, and nothing that
/// somebody wrote is lost. That's our own choice: in the captures, an inscribed Pocket Watch still
/// had its inscription at the vendor, but no vendor had an inscribed thing and another of its class.
pub(super) fn is_as_new(item: &Item, written: &HashSet<u32>) -> bool {
    let stack = &item.stack;
    !written.contains(&item.id)
        && stack.own.is_none()
        && stack.uses().is_none_or(|(left, max)| left == max)
}

/// What the window shows as one thing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ware {
    /// The one that the window shows.
    pub(crate) shown: Item,
    /// Those that joined it, in order.
    pub(crate) others: Vec<Item>,
}

impl Ware {
    /// How many there are.
    pub(crate) fn amount(&self) -> u32 {
        self.items().map(|it| u32::from(it.stack.amount)).sum()
    }

    /// The items, in the order in which the vendor parts with them. The one that's shown is the
    /// last, so that the others keep their ID in the window.
    pub(super) fn items(&self) -> impl Iterator<Item = &Item> {
        self.others.iter().chain([&self.shown])
    }
}

/// All wares, in the order of the window. `items` are in the order of their places, and `written`
/// is as for `is_as_new`.
pub(super) fn wares(items: &[Item], written: &HashSet<u32>) -> Vec<Ware> {
    let mut wares: Vec<Ware> = Vec::new();
    for item in items {
        let joins = |ware: &&mut Ware| {
            let shown = &ware.shown;
            shown.stack.class() == item.stack.class() && is_as_new(shown, written)
        };
        let ware = is_as_new(item, written).then(|| wares.iter_mut().find(joins));
        match ware.flatten() {
            Some(ware) => ware.others.push(item.clone()),
            None => wares.push(Ware {
                shown: item.clone(),
                others: Vec::new(),
            }),
        }
    }
    wares
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Stack;
    use crate::items::definitions::{by_class, temporary};

    /// In the captures, that's how it was for 46 things that came later, and a used essence.
    #[test]
    fn only_what_is_as_new_joins_others_of_its_class() {
        const KIT: u32 = 629;
        const PIE: u32 = 4709;
        let known = by_class(temporary());
        let item = |id, class: u32, amount, uses| Item {
            id,
            stack: Stack::with_own(&known[&class], amount, uses, None).unwrap(),
            container: 0,
            place: id,
        };
        let items = [
            item(1, KIT, 1, Some(20)),
            item(2, PIE, 20, None),
            item(3, KIT, 1, None),
            item(4, KIT, 1, Some(20)),
            // That's all of them.
            item(5, KIT, 1, Some(25)),
            item(6, PIE, 5, None),
            // Someone wrote on it.
            item(7, KIT, 1, None),
            item(8, KIT, 1, None),
        ];
        let wares = wares(&items, &HashSet::from([7]));
        let shown = wares.iter().map(|ware| (ware.shown.id, ware.amount()));
        let shown: Vec<_> = shown.collect();
        assert_eq!(shown, [(1, 1), (2, 25), (3, 3), (4, 1), (7, 1)]);
        let order: Vec<_> = wares[1].items().map(|item| item.id).collect();
        assert_eq!(order, [6, 2]);
    }
}
