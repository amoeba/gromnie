//! What players have in their hands, as others see it.

use std::collections::{BTreeMap, HashMap};

use asheron_rs::enums::EquipMask;

use super::{Presence, Session, Sighting};
use crate::items::{Item, Stack, hand};
use crate::movement::Position;

/// An item in someone's hand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Held {
    pub(crate) item: Item,
    pub(crate) by: u32,
    pub(crate) slots: EquipMask,
    /// Where they are.
    pub(crate) position: Position,
}

/// The items in someone's hands that a client was told about, by ID, and where
/// they hold them.
pub(super) type SeenHeld = BTreeMap<u32, EquipMask>;

fn in_hands(items: &[Item]) -> impl Iterator<Item = (&Item, EquipMask)> {
    let worn = items
        .iter()
        .filter_map(|item| Some((item, item.worn_in()?)));
    worn.filter(|(_, slots)| hand(*slots).is_some())
}

/// Bring `seen` up to date with what `session` holds. Returns the IDs of what
/// they put away, and what they hold now.
pub(super) fn look(session: &Session, seen: &mut SeenHeld) -> (Vec<u32>, Vec<Sighting>) {
    let now: SeenHeld = in_hands(&session.held)
        .map(|(item, slots)| (item.id, slots))
        .collect();
    let before = std::mem::replace(seen, now);
    let is_new = |id: u32, slots: EquipMask| before.get(&id) != Some(&slots);
    let gone = before
        .iter()
        .filter(|(id, slots)| seen.get(id) != Some(slots));
    let gone = gone.map(|(id, _)| *id).collect();
    let new = in_hands(&session.held).filter(|(item, slots)| is_new(item.id, *slots));
    let new = new.map(|(item, slots)| {
        Sighting::Holds(Held {
            item: item.clone(),
            by: session.avatar.id,
            slots,
            position: *session.body.position(),
        })
    });
    (gone, new.collect())
}

impl Presence {
    /// The character has these items now, of which others see those in its hands.
    pub(crate) fn hold(&self, items: &[Item]) {
        let held = in_hands(items).map(|(item, _)| item.clone()).collect();
        self.change_held(held);
    }

    /// The same, but only for what it doesn't hold anymore. Do this before anyone
    /// can see where that is now: a client has one place for an item.
    pub(crate) fn let_go(&self, items: &[Item]) {
        let held = self.world().and_then(|state| {
            let session = state.sessions.get(&self.character)?;
            let mut held = session.held.clone();
            held.retain(|item| items.contains(item));
            Some(held)
        });
        self.change_held(held.unwrap_or_default());
    }

    fn change_held(&self, held: Vec<Item>) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        if session.held != held {
            session.held = held;
            let places = [*session.body.announced(), *session.body.position()];
            state.tell_near(places, Some(self.character));
        }
    }

    /// What someone in sight holds, if the client was told about it.
    pub(super) fn held_in_sight(
        &self,
        sessions: &HashMap<u32, Session>,
        here: &Position,
        id: u32,
    ) -> Option<Stack> {
        let mut holders = self.seen.iter().filter(|(_, seen)| {
            let is_told = seen.held.contains_key(&id);
            is_told && seen.gone_at.is_none()
        });
        holders.find_map(|(holder, seen)| {
            let session = sessions.get(holder)?;
            let is_there =
                session.token == seen.token && here.can_see(session.body.position(), true);
            let mut held = session.held.iter().filter(|_| is_there);
            Some(held.find(|item| item.id == id)?.stack.clone())
        })
    }
}
