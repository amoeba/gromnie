//! What players have in their hands, as others see it.

use std::collections::{BTreeMap, HashMap, HashSet};

use asheron_rs::enums::{EquipMask, ParentLocation, Placement};

use super::fights::Fight;
use super::item_spells::OnItem;
use super::{Delivery, Presence, Session, Sighting, State};
use crate::armor::Armor;
use crate::bows::Launcher;
use crate::enchantments::WeaponAura;
use crate::items::{Item, NOCKED, Stack, hand};
use crate::movement::Position;
use crate::skills::QUICKNESS;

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

/// Someone is in the stance for what they hold next, but doesn't hold it yet.
#[derive(Debug)]
pub(super) struct Changing {
    /// What they still have in their hands.
    held: Vec<Item>,
    /// They can't attack until then.
    pub(super) until: f64,
}

/// Which items these are, and where. Fewer arrows are still the same ones.
fn places(items: &[Item]) -> HashSet<(u32, u32)> {
    items.iter().map(|item| (item.id, item.place)).collect()
}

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
    let held = session.still_held().iter();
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

impl Session {
    /// What the character has in its hands now.
    pub(super) fn still_held(&self) -> &[Item] {
        let changing = self.changing.as_ref();
        changing.map_or(&self.held, |changing| &changing.held)
    }

    /// Something about an item changed, but not where it is.
    pub(super) fn update_held(&mut self, item: &Item) {
        let changing = self.changing.iter_mut().flat_map(|it| &mut it.held);
        let held = self.held.iter_mut().chain(changing);
        for held in held.filter(|held| held.id == item.id) {
            held.stack = item.stack.clone();
        }
    }

    /// The stance for these instead of what the character holds, how long it takes to stand like
    /// that, and how long until these are in its hands. `None` if it isn't ready to fight, or if
    /// the stance stays the same.
    ///
    /// In the retail captures of January 2017, 334 of 398 such changes fit that within 0.15
    /// seconds, and most of the others are late because of something else.
    fn time_to_hold(&mut self, held: &[Item]) -> Option<(f64, f64)> {
        let old = self.body.state().motion.stance;
        if !old.fights() || self.changing.is_some() || self.is_falling() || self.threw_last() {
            return None;
        }
        let before = std::mem::replace(&mut self.held, held.to_vec());
        let new = self.stance_with_held();
        let bow = self.bow_time();
        self.held = before;
        if new == old {
            return None;
        }
        let stands_in = old.raising_time() + new.raising_time();
        let loads_in = match new.launcher() {
            // They get the first arrow ready before the bow is in their hand, which isn't so
            // with an atlatl.
            Some(launcher @ (Launcher::Bow | Launcher::Crossbow)) => {
                let quickness = self.details.traits.attributes[QUICKNESS];
                let (_, seconds) = launcher.load(quickness, bow.unwrap_or(0));
                seconds + launcher.standing_time()
            }
            _ => 0.0,
        };
        Some((stands_in, stands_in + loads_in))
    }
}

impl State {
    /// A swap took these items from someone, who may have held or worn some of them.
    pub(super) fn take_off(&mut self, player: u32, gave: &[Item]) {
        if let Some(session) = self.sessions.get_mut(&player) {
            let is_left = |id: &u32| gave.iter().all(|item| item.id != *id);
            session.armor.retain(|id, _| is_left(id));
            session.item_spells.retain(|id, _| is_left(id));
            session.cloak.take_if(|cloak| !is_left(&cloak.id()));
            session.enchanted.retain(|id, _| is_left(id));
            session.vestments.retain(is_left);
            if let Some(changing) = &mut session.changing {
                changing.held.retain(|item| is_left(&item.id));
            }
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
            self.show_hands(player);
        }
    }

    /// Have everyone near look at what someone holds.
    fn show_hands(&mut self, player: u32) {
        if let Some(session) = self.sessions.get(&player) {
            let places = [*session.body.announced(), *session.body.position()];
            self.tell_near(places, Some(player));
        }
    }

    /// Someone has these `items` while they change what they hold, and `held` of them in their
    /// hands now.
    fn go_on_changing(&mut self, player: u32, items: &[Item], held: Vec<Item>) {
        let Some(session) = self.sessions.get_mut(&player) else {
            return;
        };
        if let Some(changing) = &mut session.changing {
            changing.held = held;
        }
        // Something can be gone since.
        self.change_held(player, |session| {
            let is_left = |held: &&Item| items.iter().any(|item| item.id == held.id);
            session.held.iter().filter(is_left).cloned().collect()
        });
        self.show_hands(player);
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
        session.hold_cloak(&left);
        session.enchanted = left.iter().filter_map(OnItem::of).collect();
        // The player hears next of what else came, and may have given it away again.
        for (gave, came) in session.deliveries.iter().map(Delivery::changes) {
            for item in gave {
                session.enchanted.remove(&item.id);
            }
            session.enchanted.extend(came.iter().filter_map(OnItem::of));
        }
        let worn = left.iter().filter(|item| item.worn_in().is_some());
        let vestments = worn.filter(|item| item.stack.definition.is_vestment());
        session.vestments = vestments.map(|item| item.id).collect();
        let held: Vec<Item> = for_fights(&left).cloned().collect();
        if session.changing.is_some() {
            if places(&held) != places(&session.held) {
                state.go_on_changing(self.character, &left, held);
                return;
            }
            session.changing = None;
            state.show_hands(self.character);
        }
        state.change_held(self.character, |_| held);
    }

    /// Get in the stance for holding what's in the character's hands with these `items`.
    /// Returns how many seconds later it has them there, which `hold` tells. `None` if there's
    /// nothing to wait for.
    pub(crate) fn change_hands(&self, now: f64, items: &[Item]) -> Option<f64> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let held: Vec<Item> = for_fights(items).cloned().collect();
        let (stands_in, holds_in) = session.time_to_hold(&held)?;
        let before = session.held.clone();
        state.change_held(self.character, |_| held);
        let session = state.sessions.get_mut(&self.character)?;
        session.changing = Some(Changing {
            held: before,
            until: now + holds_in,
        });
        session.raise_bow_until(now + stands_in);
        Some(holds_in)
    }

    /// The character doesn't change what it holds after all, if it hasn't yet.
    pub(crate) fn keep_hands(&self) {
        let Some(mut state) = self.world() else {
            return;
        };
        let session = state.sessions.get_mut(&self.character);
        if let Some(changing) = session.and_then(|session| session.changing.take()) {
            state.change_held(self.character, |_| changing.held);
        }
    }

    /// Whether this is in the character's hands, or ammunition that it wears.
    pub(crate) fn holds(&self, id: u32) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        session.is_some_and(|session| session.still_held().iter().any(|item| item.id == id))
    }

    /// The same, but only for what it doesn't hold anymore. Do this before anyone
    /// can see where that is now: a client has one place for an item.
    pub(crate) fn let_go(&self, items: &[Item]) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get(&self.character) else {
            return;
        };
        // Fewer arrows are still the same ones.
        let stays = |held: &&Item| {
            let mut items = items.iter();
            items.any(|item| item.id == held.id && item.worn_in() == held.worn_in())
        };
        let held = session.still_held().iter().filter(stays).cloned().collect();
        if session.changing.is_some() {
            state.go_on_changing(self.character, items, held);
        } else {
            state.change_held(self.character, |_| held);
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
            let mut held = session.still_held().iter().filter(|_| is_there);
            Some((session, &held.find(|item| item.id == id)?.stack))
        })
    }

    /// What another player in sight has in their hand, if the client was told about it.
    pub(super) fn in_a_hand(&self, state: &State, here: &Position, id: u32) -> Option<Held> {
        let (session, _) = self.held_in_sight(&state.sessions, here, id)?;
        let held = in_hands(session).find(|(item, ..)| item.id == id)?;
        Some(held_by(session, held))
    }

    /// What spells change about a weapon or a wand that the character or someone in sight
    /// holds.
    pub(crate) fn weapon_aura(&self, id: u32) -> WeaponAura {
        let Some(state) = self.world() else {
            return WeaponAura::default();
        };
        let Some(own) = state.sessions.get(&self.character) else {
            return WeaponAura::default();
        };
        let holder = if own.still_held().iter().any(|item| item.id == id) {
            Some(own)
        } else {
            let held = self.held_in_sight(&state.sessions, own.body.position(), id);
            held.map(|(holder, _)| holder)
        };
        holder.map_or_else(WeaponAura::default, |it| it.details.traits.aura)
    }
}
