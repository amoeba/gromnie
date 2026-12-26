//! The shortcut bar: 18 slots for what a player uses often.
//!
//! The client removes a shortcut itself once the player doesn't have the item
//! anymore, and says so. It also moves the shortcut when a stack is merged with
//! another one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How many slots there are, as in the client (`ShortCutManager`). It never used
/// more in the retail captures, either.
pub const SLOTS: u32 = 18;

/// The ID in each slot that has one. It's an item that the player carries, or the
/// player.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcuts(BTreeMap<u32, u32>);

impl Shortcuts {
    /// Put something in a slot, in place of what's there. Like in the client, it
    /// leaves the slot that it was in before.
    pub fn set(&mut self, slot: u32, id: u32) {
        if slot < SLOTS {
            self.0.retain(|_, other| *other != id);
            self.0.insert(slot, id);
        }
    }

    pub fn clear(&mut self, slot: u32) {
        self.0.remove(&slot);
    }

    /// Remove those to everything else.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.0.retain(|_, id| keep(*id));
    }

    /// Slots and IDs, in the order of the slots.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (u32, u32)> {
        self.0.iter().map(|(slot, id)| (*slot, *id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(shortcuts: &Shortcuts) -> Vec<(u32, u32)> {
        shortcuts.iter().collect()
    }

    #[test]
    fn a_slot_has_one_item_and_an_item_one_slot() {
        let mut shortcuts = Shortcuts::default();
        shortcuts.set(17, 1);
        shortcuts.set(0, 2);
        shortcuts.set(SLOTS, 1);
        assert_eq!(all(&shortcuts), [(0, 2), (17, 1)]);
        shortcuts.set(0, 1);
        assert_eq!(all(&shortcuts), [(0, 1)]);
        shortcuts.set(0, 1);
        shortcuts.clear(17);
        assert_eq!(all(&shortcuts), [(0, 1)]);
        shortcuts.clear(0);
        assert_eq!(all(&shortcuts), []);
    }

    #[test]
    fn they_can_be_stored() {
        let mut shortcuts = Shortcuts::default();
        shortcuts.set(12, u32::MAX);
        let json = serde_json::to_string(&shortcuts).unwrap();
        assert_eq!(json, r#"{"12":4294967295}"#);
        assert_eq!(serde_json::from_str::<Shortcuts>(&json).unwrap(), shortcuts);
    }
}
