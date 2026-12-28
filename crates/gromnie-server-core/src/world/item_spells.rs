//! The items whose spells work, as someone wears them.

use super::Presence;

/// What the spells of an item do to the item itself while someone wears it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ItemSpells {
    /// How much they add to the level of its armor.
    pub(crate) armor: u32,
    /// Their numbers.
    pub(crate) spells: Vec<u16>,
}

impl Presence {
    /// The spells of an item that the character wears work from now on, until it takes the
    /// item off.
    pub(crate) fn begin_item_spells(&self, id: u32, spells: ItemSpells) {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        if let Some(session) = sessions.and_then(|it| it.get_mut(&self.character)) {
            session.item_spells.insert(id, spells);
        }
    }

    /// What the spells of an item do to it, if the character wears it, or if someone in
    /// sight has it in their hand. `None` if they don't work.
    pub(crate) fn item_spells(&self, id: u32) -> Option<ItemSpells> {
        let state = self.world()?;
        let own = state.sessions.get(&self.character)?;
        let own_spells = own.item_spells.get(&id);
        let theirs = || {
            let held = self.held_in_sight(&state.sessions, own.body.position(), id);
            held.and_then(|(holder, _)| holder.item_spells.get(&id))
        };
        own_spells.or_else(theirs).cloned()
    }
}
