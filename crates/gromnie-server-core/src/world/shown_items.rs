//! Where an item is that a client knows, if it asks about that item again.

use super::Presence;
use super::holding::Held;
use crate::items::Item;
use crate::movement::Position;

/// An item that a client was told about, and that the character doesn't have.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ShownItem {
    Lying(Item, Position),
    Held(Held),
    /// It's in the container that the player looks into.
    Inside {
        container: u32,
        item: Item,
        /// The burden of everything in the item.
        contents: u32,
    },
}

impl Presence {
    /// The item with this ID, if the client was told about it and the player still sees it.
    pub(crate) fn shown_item(&self, id: u32) -> Option<ShownItem> {
        let state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        if let Some((item, spot)) = state.ground.shown(&here, &self.seen_items, id) {
            return Some(ShownItem::Lying(item, spot));
        }
        let held = self.in_a_hand(&state, &here, id);
        let held = held.or_else(|| self.in_a_monsters_hand(&state, &here, id));
        if let Some(held) = held {
            return Some(ShownItem::Held(held));
        }
        let item = self.item_inside(&state, id)?.clone();
        let (container, contents) = self.weigh_inside(id)?;
        Some(ShownItem::Inside {
            container,
            item,
            contents,
        })
    }
}
