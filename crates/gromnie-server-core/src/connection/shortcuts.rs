//! Changing the shortcut bar. Like ACE, this never answers the client.

use asheron_rs::gameactions::{CharacterAddShortCut, CharacterRemoveShortCut};
use asheron_rs::types::{LayeredSpellId, ObjectId, PackableList, ShortCutData, SpellId};

use super::Connection;
use super::items::parse;
use crate::shortcuts::{SLOTS, Shortcuts};

/// Every shortcut to an item has this.
const NO_SPELL: LayeredSpellId = LayeredSpellId {
    id: SpellId(0),
    layer: 0,
};

/// The list in Login_PlayerDescription, or `None` if it's empty. Then it's left
/// out, as in ACE.
pub(super) fn to_client(shortcuts: &Shortcuts) -> Option<PackableList<ShortCutData>> {
    let entry = |(index, id)| ShortCutData {
        index,
        object_id: ObjectId(id),
        spell_id: NO_SPELL,
    };
    let list: Vec<_> = shortcuts.iter().map(entry).collect();
    let count = list.len() as u32;
    (count > 0).then_some(PackableList { count, list })
}

impl Connection {
    pub(super) async fn handle_add_shortcut(&mut self, action_data: &[u8]) {
        let Some(CharacterAddShortCut { shortcut }) = parse(action_data) else {
            self.log(&format!("UNPARSEABLE_SHORTCUT size={}", action_data.len()));
            return;
        };
        let (slot, id) = (shortcut.index, shortcut.object_id.0);
        let (player, name) = self.actor_identity();
        self.log(&format!(
            "Shortcut of {name} ({player}) in slot {slot}: {id}"
        ));
        // Spells have a bar of their own, which isn't supported.
        let is_possible = slot < SLOTS
            && shortcut.spell_id == NO_SPELL
            && (id == player || self.flow.load.has(id));
        if !is_possible {
            self.log(&format!("Ignoring an impossible shortcut: {shortcut:?}"));
        } else if self.may_change_shortcuts() {
            self.change_shortcuts(|shortcuts| shortcuts.set(slot, id))
                .await;
        }
    }

    pub(super) async fn handle_remove_shortcut(&mut self, action_data: &[u8]) {
        let Some(CharacterRemoveShortCut { index }) = parse(action_data) else {
            self.log(&format!("UNPARSEABLE_SHORTCUT size={}", action_data.len()));
            return;
        };
        let (player, name) = self.actor_identity();
        self.log(&format!(
            "Shortcut of {name} ({player}) in slot {index} to be removed"
        ));
        if index < SLOTS && self.may_change_shortcuts() {
            self.change_shortcuts(|shortcuts| shortcuts.clear(index))
                .await;
        }
    }

    /// Store a change, unless the player is replaced while the store is busy.
    async fn change_shortcuts(&self, change: impl Fn(&mut Shortcuts)) {
        self.save(|stats| {
            if self.has_character() {
                change(&mut stats.shortcuts);
            }
        })
        .await;
    }

    /// Whether this connection still plays the character, and hasn't changed too
    /// much lately. If not, the client shows another bar than what's stored, until
    /// it enters the world again.
    fn may_change_shortcuts(&mut self) -> bool {
        if !self.has_character() {
            return false;
        }
        let allowed = self.flow.shortcut_changes.allow((self.now_fn)(), "");
        if !allowed {
            self.log("Ignoring a shortcut, as there were too many changes");
        }
        allowed
    }
}
