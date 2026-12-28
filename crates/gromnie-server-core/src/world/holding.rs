//! What players have in their hands, as others see it.

use std::collections::{BTreeMap, HashMap, HashSet};

use asheron_rs::enums::{EquipMask, ParentLocation, Placement};

use super::fights::Fight;
use super::{Presence, Session, Sighting, State};
use crate::armor::Armor;
use crate::items::{Item, NOCKED, Stack, hand};
use crate::movement::Position;

/// An item in someone's hand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Held {
    pub(crate) item: Item,
    pub(crate) by: u32,
    pub(crate) slots: EquipMask,
    pub(crate) hand: (ParentLocation, Placement),
    /// Where they are.
    pub(crate) position: Position,
}

/// The items in someone's hands that a client was told about, by ID, and where
/// they hold them.
pub(super) type SeenHeld = BTreeMap<u32, EquipMask>;

/// What someone fights with: what's in their hands, and ammunition.
fn for_fights(items: &[Item]) -> impl Iterator<Item = &Item> {
    let is_for_fights = |slots| hand(slots).is_some() || slots == EquipMask::AMMUNITION;
    let items = items.iter();
    items.filter(move |item| item.worn_in().is_some_and(is_for_fights))
}

/// What others see in someone's hands: each item, its slots, and which hand it's in. While
/// someone takes the next one to throw, the stack isn't there.
fn in_hands(
    session: &Session,
) -> impl Iterator<Item = (&Item, EquipMask, (ParentLocation, Placement))> {
    let nocked = session.nocked();
    let out_of_hand = session.out_of_hand();
    let held = session.held.iter();
    let held = held.filter(move |item| Some(item.id) != out_of_hand);
    held.filter_map(move |item| {
        let slots = item.worn_in()?;
        let nocked = (nocked == Some(item.id)).then_some(NOCKED);
        Some((item, slots, item.hand().or(nocked)?))
    })
}

/// Bring `seen` up to date with what `session` holds. Returns the IDs of what
/// they put away, and what they hold now.
pub(super) fn look(session: &Session, seen: &mut SeenHeld) -> (Vec<u32>, Vec<Sighting>) {
    let now: SeenHeld = in_hands(session)
        .map(|(item, slots, _)| (item.id, slots))
        .collect();
    let before = std::mem::replace(seen, now);
    let is_new = |id: u32, slots: EquipMask| before.get(&id) != Some(&slots);
    let gone = before
        .iter()
        .filter(|(id, slots)| seen.get(id) != Some(slots));
    let gone = gone.map(|(id, _)| *id).collect();
    let new = in_hands(session).filter(|(item, slots, _)| is_new(item.id, *slots));
    let new = new.map(|it| Sighting::Holds(held_by(session, it)));
    (gone, new.collect())
}

fn held_by(
    session: &Session,
    (item, slots, hand): (&Item, EquipMask, (ParentLocation, Placement)),
) -> Held {
    Held {
        item: item.clone(),
        by: session.avatar.id,
        slots,
        hand,
        position: *session.body.position(),
    }
}

impl State {
    /// A swap took these items from someone, who may have held or worn some of them.
    pub(super) fn take_off(&mut self, player: u32, gave: &[Item]) {
        if let Some(session) = self.sessions.get_mut(&player) {
            let is_left = |id: &u32| gave.iter().all(|item| item.id != *id);
            session.armor.retain(|id, _| is_left(id));
            session.item_spells.retain(|id, _| is_left(id));
        }
        self.change_held(player, |session| {
            let is_left = |held: &&Item| gave.iter().all(|item| item.id != held.id);
            session.held.iter().filter(is_left).cloned().collect()
        });
    }

    fn change_held(&mut self, player: u32, held: impl FnOnce(&Session) -> Vec<Item>) {
        let Some(session) = self.sessions.get_mut(&player) else {
            return;
        };
        let held = held(session);
        if session.held != held {
            // Fewer arrows are still the same ones.
            let places = |items: &[Item]| -> HashSet<_> {
                let places = items.iter().map(|item| (item.id, item.place));
                places.collect()
            };
            let is_other = places(&session.held) != places(&held);
            session.held = held;
            let mut approaches = false;
            // Whoever threw the last one is about to stop.
            let is_other = is_other && !session.threw_last();
            if is_other && session.body.state().motion.stance.fights() {
                approaches = session.is_approaching();
                session.give_up();
            }
            session.fight_with_what_is_held();
            // Another stance ends the walk by itself.
            if approaches && session.body.walks_on() {
                let state = session.body.halt();
                session.tell_own(Fight::Stance {
                    state,
                    is_forced: false,
                });
            }
            let places = [*session.body.announced(), *session.body.position()];
            self.tell_near(places, Some(player));
        }
    }
}

impl Presence {
    /// The character has these items now, of which others see those in its hands. What it
    /// wears protects it. The spells of what it doesn't wear anymore end.
    pub(crate) fn hold(&self, items: &[Item]) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        // A swap can have taken something since, which the player hears of next.
        let taken = |id| {
            let mut gave = session.deliveries.iter().flat_map(|news| news.changes().0);
            gave.any(|item| item.id == id)
        };
        let left: Vec<Item> = items.iter().filter(|it| !taken(it.id)).cloned().collect();
        session.armor = Armor::worn(left.iter());
        let is_worn = |id: u32| {
            let mut items = left.iter();
            items.any(|item| item.id == id && item.worn_in().is_some())
        };
        session.item_spells.retain(|id, _| is_worn(*id));
        let held = for_fights(&left).cloned().collect();
        state.change_held(self.character, |_| held);
    }

    /// The same, but only for what it doesn't hold anymore. Do this before anyone
    /// can see where that is now: a client has one place for an item.
    pub(crate) fn let_go(&self, items: &[Item]) {
        self.change_held(|session| {
            // Fewer arrows are still the same ones.
            let stays = |held: &&Item| {
                let mut items = items.iter();
                items.any(|item| item.id == held.id && item.worn_in() == held.worn_in())
            };
            session.held.iter().filter(stays).cloned().collect()
        });
    }

    fn change_held(&self, held: impl FnOnce(&Session) -> Vec<Item>) {
        if let Some(mut state) = self.world() {
            state.change_held(self.character, held);
        }
    }

    /// What someone in sight holds, if the client was told about it, and who.
    pub(super) fn held_in_sight<'a>(
        &self,
        sessions: &'a HashMap<u32, Session>,
        here: &Position,
        id: u32,
    ) -> Option<(&'a Session, &'a Stack)> {
        let mut holders = self.seen.iter().filter(|(_, seen)| {
            let is_told = seen.held.contains_key(&id);
            is_told && seen.gone_at.is_none()
        });
        holders.find_map(|(holder, seen)| {
            let session = sessions.get(holder)?;
            let is_there =
                session.token == seen.token && here.can_see(session.body.position(), true);
            let mut held = session.held.iter().filter(|_| is_there);
            Some((session, &held.find(|item| item.id == id)?.stack))
        })
    }

    /// What another player in sight has in their hand, if the client was told about it.
    pub(super) fn in_a_hand(&self, state: &State, here: &Position, id: u32) -> Option<Held> {
        let (session, _) = self.held_in_sight(&state.sessions, here, id)?;
        let held = in_hands(session).find(|(item, ..)| item.id == id)?;
        Some(held_by(session, held))
    }

    /// What spells add to the damage of a weapon that the character or someone in sight
    /// holds.
    pub(crate) fn weapon_bonus(&self, id: u32) -> f32 {
        let Some(state) = self.world() else {
            return 0.0;
        };
        let Some(own) = state.sessions.get(&self.character) else {
            return 0.0;
        };
        let holder = if own.held.iter().any(|item| item.id == id) {
            Some(own)
        } else {
            let held = self.held_in_sight(&state.sessions, own.body.position(), id);
            held.map(|(holder, _)| holder)
        };
        holder.map_or(0.0, |holder| holder.details.traits.weapon_damage)
    }
}
