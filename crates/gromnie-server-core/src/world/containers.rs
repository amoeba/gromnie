//! Looking into containers that aren't a player's own, such as corpses, chests and hooks.
//!
//! What's in one is in the store, as items whose owner is the ID of the container, in the
//! main pack. So nobody can take the same item twice, whatever happens in between. The
//! world only knows who looks into it: that's one player at a time, as in retail, and
//! only they can take something out.
//!
//! To add another kind of container, extend these:
//! - `State::container`: which ones there are, where, and how near someone has to be
//! - `State::may_open`: who can open it, and what the others are told
//! - `State::closed`: what happens when nobody looks into it anymore
//! - `Presence::container_in_sight`: which ones the client was told about
//! - `World::unstored` and `World::has_stored`: what has to be put into it first

use std::collections::BTreeMap;

use super::errands::Manner;
use super::ground::OutOfReach;
use super::{Presence, State};
use crate::chests::Capacity;
use crate::hooks::{self, Hook};
use crate::items::{Item, ItemRecord, Move, NewItem};
use crate::movement::{Position, TOUCHING};

/// A container in the world, whatever it is.
pub(super) struct Container {
    pub(super) name: String,
    pub(super) position: Position,
    /// How near someone has to be to use it, in meters: that's the space between them.
    pub(super) radius: f32,
    /// How far it reaches from its center, in meters, if that's known.
    pub(super) width: Option<f64>,
}

impl Container {
    /// How far the center of a player who reaches `width` meters from there can be from the
    /// container's. The client closes the container if it's any further, which it checks
    /// about once a second (`gmExternalContainerUI` of the client from September 2013, in
    /// Mag-nus/acclient-AI-RE).
    ///
    /// In the retail captures, players never opened one from further away without a walk.
    /// They were even told to walk when their center was further than the use radius from
    /// the container's, which was over right away. TODO: do that too: they turn to it then.
    ///
    /// If nobody knows how wide the container is, this is the most that it can be.
    fn reach(&self, width: f64) -> f64 {
        let widths = self.width.map_or(TOUCHING, |own| own + width);
        f64::from(self.radius) + widths
    }

    /// The same, but near enough for the client to keep it open, however wide it is. From
    /// further away, players are walked up to it.
    fn sure_reach(&self, width: f64) -> f64 {
        f64::from(self.radius) + self.width.unwrap_or(0.0) + width
    }

    /// Whether the client could keep it open if this player stops walking here. It closes one
    /// that isn't in reach, but only the client knows that if nobody knows how wide it is.
    pub(super) fn may_stay_open(&self, here: &Position, width: f64) -> bool {
        self.width.is_none() && here.is_within(self.reach(width), &self.position)
    }

    /// Whether someone here is near enough for what's in it. That's further than to open it:
    /// see `errands`. They may have taken a step back since.
    fn is_near(&self, here: &Position, width: f64) -> bool {
        here.can_reach(&self.position) || here.is_within(self.reach(width), &self.position)
    }
}

/// What has to be put into a container before someone looks into it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Filling {
    /// Exactly this, instead of what the store has in it.
    Instead(Vec<NewItem>),
    /// This, if the store has nothing in it.
    IfEmpty(Vec<NewItem>),
    /// This too, as far as there's room.
    More(Vec<NewItem>, Capacity),
}

impl Filling {
    /// The move that does it, or `None` if there's nothing to do. The store has what's
    /// `before` in it.
    pub(crate) fn plan(self, before: Vec<ItemRecord>) -> Option<Move> {
        let items = match self {
            Self::Instead(items) => {
                let is_same = before.is_empty() && items.is_empty();
                return (!is_same).then(|| Move::fill(before, &items));
            }
            Self::IfEmpty(items) if before.is_empty() => items,
            Self::IfEmpty(_) => return None,
            Self::More(mut items, capacity) => {
                items.truncate(usize::from(capacity.items).saturating_sub(before.len()));
                items
            }
        };
        (!items.is_empty()).then(|| Move::fill_up(before, &items))
    }
}

/// What came of using a container.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Opening {
    /// The player looks into it now, and not into this other one anymore.
    Opened {
        instead_of: Option<u32>,
    },
    /// The player already looked into it, so they closed it.
    Closed,
    /// They can't look into it now, for this reason.
    Refused(String),
    /// The same, as it's locked.
    Locked(String),
    /// The same, as it's in someone else's house.
    Denied(String),
    /// It's a hook that isn't at their house, and that has this on it.
    NotTheirs(Option<String>),
    /// It's a hook at their house, with this on it, but its empty hooks are hidden.
    Hidden(Option<String>),
    TooFar,
}

impl Opening {
    /// It's what retail said about corpses. For some with treasure, it had the name of
    /// whoever looked into them.
    pub(super) fn in_use(name: &str) -> Self {
        Self::Refused(format!("The {name} is already in use by someone else!"))
    }
}

/// A container that a player looks into and can reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reached {
    pub(crate) container: u32,
    /// Whether the world put everything there that's in it: it's the corpse of a monster, or a
    /// chest that isn't in a house. Whoever takes a quest item from it gets a stamp. In ACE,
    /// that's also so for the corpses of other players.
    pub(crate) is_loot: bool,
    /// How much fits in, if the player can put something there.
    pub(crate) room: Option<Capacity>,
    /// What it is, if it's a hook, and how many more items the house can have on them.
    pub(crate) hook: Option<(Hook, usize)>,
}

/// Who looks into a container: a character, and the token of its connection.
type Viewer = (u32, u64);

struct Look {
    viewer: Viewer,
    /// Whether the viewer saw that there's nothing left in it, or `None` if they never
    /// saw what's in it.
    is_empty: Option<bool>,
}

/// The containers that somebody looks into, by ID. Nobody looks into two.
#[derive(Default)]
pub(super) struct Opened(BTreeMap<u32, Look>);

impl Opened {
    pub(super) fn has(&self, container: u32) -> bool {
        self.0.contains_key(&container)
    }

    fn by(&self, viewer: Viewer) -> Option<u32> {
        let mut opened = self.0.iter();
        let found = opened.find(|(_, look)| look.viewer == viewer);
        found.map(|(container, _)| *container)
    }

    fn is_by(&self, container: u32, viewer: Viewer) -> bool {
        let look = self.0.get(&container);
        look.is_some_and(|look| look.viewer == viewer)
    }

    /// The viewer sees that this container is empty, or that it isn't.
    fn shows(&mut self, container: u32, viewer: Viewer, is_empty: bool) {
        let look = self.0.get_mut(&container);
        if let Some(look) = look.filter(|look| look.viewer == viewer) {
            look.is_empty = Some(is_empty);
        }
    }
}

/// What the client was told is in the container that the player looks into.
#[derive(Debug)]
pub(super) struct Contents {
    container: u32,
    items: Vec<Item>,
}

impl State {
    /// The container with this ID, if there's one.
    fn container(&self, id: u32) -> Option<Container> {
        let corpse = self.corpses.container(id);
        let corpse = corpse.or_else(|| self.chests.container(id));
        corpse.or_else(|| self.hooks.container(id))
    }

    /// Whether this character may open a container that nobody else looks into, or what
    /// they're told if not. Fellows can loot each other's kills if both share loot. This uses
    /// up the permission of a corpse's owner, if they need that.
    fn may_open(&mut self, now: f64, character: u32, id: u32) -> Result<(), Opening> {
        let may_loot = self.corpses.may_loot(now, character, id);
        may_loot.or_else(|refused| {
            let killer = self.corpses.killer(id);
            let shares = killer.is_some_and(|it| self.fellowships.share_loot(it, character));
            let is_let = shares || self.use_permit(now, character, id);
            if is_let { Ok(()) } else { Err(refused) }
        })?;
        self.chests.may_open(now, character, id)?;
        Ok(())
    }

    /// What this character is told if they use a chest or a hook of a house that they have
    /// no right to use, or a hook while empty ones are hidden. In the captures, owners had
    /// to show those first.
    fn denies(&self, character: u32, id: u32) -> Option<Opening> {
        let is_hook = self.hooks.hook(id).is_some();
        let name = || Some(self.hooks.get(id).stack()?.definition.name.clone());
        if self.may_store(character, id) != Some(false) {
            let is_hidden = is_hook && self.hides_hooks(id);
            return is_hidden.then(|| Opening::Hidden(name()));
        }
        if is_hook {
            return Some(Opening::NotTheirs(name()));
        }
        let name = self.container(id)?.name;
        let text = format!("You do not have permission to access {name}");
        Some(Opening::Denied(text))
    }

    /// Whether this character may use a chest or a hook of a house. `None` if it isn't
    /// one. Hooks are only for the owner's account, as in ACE (`Hook.cs`).
    fn may_store(&self, character: u32, id: u32) -> Option<bool> {
        let hook = self.hooks.hook(id);
        let house = match hook {
            Some(hook) => hook.house,
            None => self.chests.storage(id)?.0,
        };
        let session = self.sessions.get(&character);
        let known = session.zip(self.homes.get(house).home);
        Some(known.is_some_and(|(it, home)| match hook {
            Some(_) => home.house.account == it.account,
            None => home.shares_storage(&it.account, character),
        }))
    }

    /// How much fits into a container, if players can put something there.
    fn room(&self, id: u32) -> Option<Capacity> {
        let hook = self.hooks.hook(id).map(|_| hooks::CAPACITY);
        hook.or_else(|| Some(self.chests.storage(id)?.1))
    }

    /// Nobody looks into this container anymore.
    fn closed(&mut self, now: f64, id: u32, last: &Look) {
        self.corpses.closed(now, last.viewer.0, id, last.is_empty);
        self.chest_closed(id);
    }

    fn close(&mut self, now: f64, id: u32) {
        if let Some(look) = self.opened.0.remove(&id) {
            self.closed(now, id, &look);
        }
    }

    /// Close what someone looked into who left, fell, went out of sight or may not use it
    /// anymore. Clients close
    /// it by themselves when the player walks away, and say so.
    pub(super) fn close_deserted(&mut self, now: f64) {
        if self.opened.0.is_empty() {
            return;
        }
        let is_there = |container: &u32, look: &Look| {
            let (character, token) = &look.viewer;
            let id = *container;
            let container = self.container(id);
            let session = self.sessions.get(character);
            let session = session.filter(|it| it.token == *token && it.leaves_at.is_none());
            container.zip(session).is_some_and(|(container, session)| {
                !session.is_falling() && session.body.position().can_see(&container.position, true)
            }) && self.may_store(*character, id) != Some(false)
        };
        let opened = self.opened.0.iter();
        let deserted = opened.filter(|(id, look)| !is_there(id, look));
        let deserted: Vec<u32> = deserted.map(|(id, _)| *id).collect();
        for id in deserted {
            self.close(now, id);
        }
    }
}

impl Presence {
    /// The container with this ID, if the client was told about it and someone who's
    /// `here` sees it.
    pub(super) fn container_in_sight(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<Container> {
        let container = state.container(id)?;
        let is_known = self.seen_corpses.contains_key(&id) || self.seen_fixtures.contains_key(&id);
        let sees = is_known && here.can_see(&container.position, true);
        sees.then_some(container)
    }

    pub(super) fn way_to_container(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<(Position, Manner, f64)> {
        let container = self.container_in_sight(state, here, id)?;
        let session = state.sessions.get(&self.character)?;
        let reach = container.sure_reach(session.avatar.appearance.width());
        Some((container.position, Manner::Use(container.radius), reach))
    }

    /// Open a container, or close it if the player looks into it already. Then tell the
    /// client what's in it, and `look_into` it. `None` if there's no such container.
    pub(crate) fn open(&mut self, now: f64, id: u32) -> Option<Opening> {
        let contents = self.contents.take();
        let mut state = self.world.lock();
        let session = state.sessions.get(&self.character);
        let session = session.filter(|session| session.token == self.token)?;
        let here = *session.body.position();
        let width = session.avatar.appearance.width();
        let container = self.container_in_sight(&state, &here, id);
        let Some(container) = container else {
            self.contents = contents;
            return None;
        };
        let viewer = (self.character, self.token);
        // Whoever walked away can still close it.
        if state.opened.is_by(id, viewer) {
            state.close(now, id);
            return Some(Opening::Closed);
        }
        let refusal = if !container.is_near(&here, width) {
            Some(Opening::TooFar)
        } else if let Some(denied) = state.denies(self.character, id) {
            Some(denied)
        } else if state.opened.has(id) {
            Some(Opening::in_use(&container.name))
        } else {
            state.may_open(now, self.character, id).err()
        };
        if let Some(refusal) = refusal {
            if let (Opening::Locked(_), Some(fixture)) = (&refusal, self.world.fixture(id)) {
                state.show_locked(self.character, fixture);
            }
            drop(state);
            self.contents = contents;
            return Some(refusal);
        }
        let instead_of = state.opened.by(viewer);
        if let Some(other) = instead_of {
            state.close(now, other);
        }
        let look = Look {
            viewer,
            is_empty: None,
        };
        state.opened.0.insert(id, look);
        Some(Opening::Opened { instead_of })
    }

    /// Whether this is the container that the player looks into, from wherever they are now.
    pub(crate) fn looks_into(&self, id: u32) -> bool {
        let state = self.world();
        state.is_some_and(|state| state.opened.is_by(id, (self.character, self.token)))
    }

    /// The player doesn't look into this container anymore, if they did.
    pub(crate) fn close(&mut self, now: f64, id: u32) {
        let viewer = (self.character, self.token);
        self.contents.take_if(|it| it.container == id);
        let mut state = self.world.lock();
        if state.opened.is_by(id, viewer) {
            state.close(now, id);
        }
    }

    /// The player couldn't look into it after all. That doesn't count as closing it.
    pub(crate) fn give_up_opening(&self, id: u32) {
        let mut state = self.world.lock();
        if state.opened.is_by(id, (self.character, self.token)) {
            state.opened.0.remove(&id);
        }
    }

    /// The client is told that this is in the container which the player opened.
    pub(crate) fn look_into(&mut self, now: f64, container: u32, items: Vec<Item>) {
        let viewer = (self.character, self.token);
        let is_empty = items.is_empty();
        let mut state = self.world.lock();
        if state.opened.is_by(container, viewer) {
            state.opened.shows(container, viewer, is_empty);
            state.chest_opened(container);
            if is_empty {
                state.chests.has_less(now, container);
            }
            state.corpses.has(container, &items);
            state.hang(container, items.first());
        }
        drop(state);
        self.contents = Some(Contents { container, items });
    }

    pub(crate) fn name_of_container(&self, id: u32) -> Option<String> {
        Some(self.world.lock().container(id)?.name)
    }

    /// The container that this is, or that this item is in, if the player looks into that
    /// and can reach it.
    pub(crate) fn reach_into(&self, target: u32) -> Option<Result<Reached, OutOfReach>> {
        let contents = self.contents.as_ref()?;
        let id = contents.container;
        if id != target && contents.items.iter().all(|it| it.id != target) {
            return None;
        }
        let state = self.world()?;
        if !state.opened.is_by(id, (self.character, self.token))
            || state.may_store(self.character, id) == Some(false)
        {
            // It was closed since then, so the item can be anywhere.
            return None;
        }
        let session = state.sessions.get(&self.character)?;
        let width = session.avatar.appearance.width();
        let is_near = state.container(id)?.is_near(session.body.position(), width);
        let reached = Reached {
            container: id,
            is_loot: state.corpses.is_of_monster(id) || state.chests.has_loot(id),
            room: state.room(id),
            hook: state
                .hooks
                .hook(id)
                .map(|hook| (hook, state.hooks.left(id))),
        };
        Some(is_near.then_some(reached).ok_or(OutOfReach::TooFar))
    }

    /// How many more items the hooks of a house can have, if the player looks at one.
    pub(crate) fn hooks_left(&self) -> Option<usize> {
        let id = self.contents.as_ref()?.container;
        let state = self.world()?;
        state.hooks.hook(id)?;
        Some(state.hooks.left(id))
    }

    /// The player took something out of a container, or put something in. It has `items`
    /// now.
    pub(crate) fn has_changed(&mut self, now: f64, container: u32, items: Vec<Item>) {
        // Even if they closed it since then
        let mut state = self.world.lock();
        state.hang(container, items.first());
        state.corpses.has(container, &items);
        state.chests.has_less(now, container);
        drop(state);
        let contents = self.contents.as_mut();
        let Some(contents) = contents.filter(|it| it.container == container) else {
            return;
        };
        contents.items = items;
        let viewer = (self.character, self.token);
        let is_empty = contents.items.is_empty();
        self.world.lock().opened.shows(container, viewer, is_empty);
    }

    /// The container that the player looks into, and the burden of what's in this pack there.
    pub(super) fn weigh_inside(&self, pack: u32) -> Option<(u32, u32)> {
        let contents = self.contents.as_ref()?;
        let inside = contents.items.iter().filter(|it| it.container == pack);
        let burdens = inside.map(|it| it.stack.burden());
        Some((contents.container, burdens.fold(0, u32::saturating_add)))
    }

    /// An item in the container that the player looks into.
    pub(super) fn item_inside(&self, state: &State, id: u32) -> Option<&Item> {
        let contents = self.contents.as_ref()?;
        let viewer = (self.character, self.token);
        let looks = state.opened.is_by(contents.container, viewer);
        let mut items = contents.items.iter().filter(|_| looks);
        items.find(|item| item.id == id)
    }
}
