//! What's left of monsters: corpses, which players can look into for a while.
//!
//! They're only in memory, so after a restart there are none. What's in one is decided
//! when the monster dies, but only stored once somebody opens it: see `containers`. If
//! something was left in it, `World::clear_corpses` removes that.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::containers::{Container, Opening};
use super::examine::roll;
use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::items::{Move, NewItem};
use crate::monsters::Monster;
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// The IDs that corpses can have. No other objects do. They start over with each start of
/// the server, so an earlier corpse with the same ID can have left something in the store.
const FIRST_CORPSE_ID: u32 = 0x6000_0000;
const LAST_CORPSE_ID: u32 = 0x60FF_FFFF;

/// How long a corpse lasts, in seconds. In the captures from Solclaim, Verdantine and
/// Morningthaw, 64,587 lasted from 300 to 320, and few of the others longer. ACE has the
/// same.
const LASTS: f64 = 300.0;
/// The same for one that's empty, from when it's closed. In those captures, 125 of the
/// 145 that players had emptied were gone 5 to 8 seconds after that. TODO: ACE leaves
/// one that was empty from the start for 15, and nothing else is known about those.
const EMPTY_LASTS: f64 = 6.0;
/// How long only whoever killed it may open it, as in ACE (`Corpse.HalfLife`, which is
/// how much time is left then). In the captures, players were refused mostly within
/// this time.
const KEPT_FOR: f64 = 120.0;
/// How close players have to be to use one, as retail said to clients.
pub(crate) const USE_RADIUS: f32 = 2.0;

/// What everyone near can see of a corpse.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Corpse {
    pub(crate) id: u32,
    /// The monster that it was, where it died.
    pub(crate) monster: Arc<Monster>,
    /// The name of whoever killed it, if they were still there.
    pub(crate) killer: Option<String>,
}

impl Corpse {
    pub(crate) fn name(&self) -> String {
        format!("Corpse of {}", self.monster.name)
    }
}

struct Lying {
    corpse: Arc<Corpse>,
    /// Who may open it first.
    killer: Option<u32>,
    /// Since when it's there.
    since: f64,
    /// When it's gone.
    until: f64,
    /// Whether somebody had opened it and closed it again.
    is_looted: bool,
    /// What's in it, until that's stored.
    new: Option<Vec<NewItem>>,
    /// Whether the store can have something of it, even if nobody heard about that.
    is_in_store: bool,
}

impl Lying {
    fn is_over(&self, now: f64) -> bool {
        // It's never further ahead, unless the clock was set back.
        self.until <= now || self.until > now + LASTS
    }
}

#[derive(Default)]
pub(super) struct Corpses {
    all: BTreeMap<u32, Lying>,
    last_id: Option<u32>,
    /// Those that are gone, and that the store can still have items of.
    leftovers: BTreeSet<u32>,
}

impl Corpses {
    fn next_id(&mut self) -> Option<u32> {
        let next = match self.last_id {
            Some(last) if last < LAST_CORPSE_ID => last + 1,
            _ => FIRST_CORPSE_ID,
        };
        // Only after millions of others, so whoever is there can't be old.
        if self.all.contains_key(&next) || self.leftovers.contains(&next) {
            return None;
        }
        self.last_id = Some(next);
        self.last_id
    }

    pub(super) fn get(&self, id: u32) -> Option<&Arc<Corpse>> {
        self.all.get(&id).map(|lying| &lying.corpse)
    }

    pub(super) fn container(&self, id: u32) -> Option<Container> {
        let corpse = self.get(id)?;
        Some(Container {
            name: corpse.name(),
            position: corpse.monster.position,
            radius: USE_RADIUS,
        })
    }

    /// TODO: Members of the killer's fellowship may too, if it shares its loot.
    pub(super) fn may_loot(&self, now: f64, character: u32, id: u32) -> Result<(), Opening> {
        let Some(lying) = self.all.get(&id) else {
            return Ok(());
        };
        let is_kept = (0.0..KEPT_FOR).contains(&(now - lying.since));
        let is_theirs = lying.killer.is_none_or(|killer| killer == character);
        if is_theirs || lying.is_looted || !is_kept {
            return Ok(());
        }
        let name = lying.corpse.name();
        Err(Opening::Refused(format!(
            "You do not yet have the right to loot the {name}."
        )))
    }

    pub(super) fn closed(&mut self, now: f64, id: u32, is_empty: Option<bool>) {
        if let Some(lying) = self.all.get_mut(&id) {
            lying.is_looted = true;
            if is_empty == Some(true) {
                lying.until = lying.until.min(now + EMPTY_LASTS);
            }
        }
    }

    /// What changed in what `viewer` sees, who saw `seen` before.
    pub(super) fn look(&self, viewer: &Viewer, seen: &mut BTreeMap<u32, Shown>) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        seen.retain(|id, _| {
            let is_there = self.all.contains_key(id);
            if !is_there {
                sightings.push(Sighting::Left(*id));
            }
            is_there
        });
        sightings.extend(self.all.iter().filter_map(|(id, lying)| {
            let place = &lying.corpse.monster.position;
            let appeared = || Sighting::CorpseAppeared(lying.corpse.clone());
            viewer.look_at(*id, place, seen, appeared)
        }));
        sightings
    }
}

impl State {
    /// A monster fell, and leaves its corpse where it was. `killer` did it the most
    /// damage.
    pub(super) fn leave_corpse(&mut self, now: f64, monster: Arc<Monster>, killer: Option<u32>) {
        let Some(id) = self.corpses.next_id() else {
            return;
        };
        let new = monster.leaves(roll);
        let session = killer.and_then(|killer| self.sessions.get(&killer));
        let corpse = Corpse {
            id,
            killer: session.map(|session| session.avatar.name.clone()),
            monster,
        };
        let lasts = if new.is_empty() { EMPTY_LASTS } else { LASTS };
        let lying = Lying {
            corpse: Arc::new(corpse),
            killer,
            since: now,
            until: now + lasts,
            is_looted: false,
            new: Some(new),
            is_in_store: false,
        };
        self.corpses.all.insert(id, lying);
    }

    /// Take away the corpses that were there for long enough. One that somebody looks into
    /// stays until they close it, as in ACE.
    pub(super) fn go_on_with_corpses(&mut self, now: f64) {
        let opened = &self.opened;
        let is_over = |(id, lying): &(&u32, &mut Lying)| lying.is_over(now) && !opened.has(**id);
        let over: Vec<u32> = self
            .corpses
            .all
            .iter_mut()
            .filter(is_over)
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            let Some(lying) = self.corpses.all.remove(&id) else {
                continue;
            };
            if lying.is_in_store {
                self.corpses.leftovers.insert(id);
            }
            self.tell_near([lying.corpse.monster.position; 2], None);
        }
    }
}

impl World {
    /// What has to be stored before the client can be told what's in this container, if
    /// anything. Call `has_stored` after that. From now on, the store counts as
    /// having some of it.
    pub(crate) fn unstored(&self, container: u32) -> Option<Vec<NewItem>> {
        let mut state = self.lock();
        if let Some(items) = state.chests.unstored(container) {
            return Some(items);
        }
        let lying = state.corpses.all.get_mut(&container)?;
        lying.is_in_store = true;
        lying.new.clone()
    }

    pub(crate) fn has_stored(&self, container: u32) {
        let mut state = self.lock();
        state.chests.has_stored(container);
        if let Some(lying) = state.corpses.all.get_mut(&container) {
            lying.new = None;
        }
    }

    /// Remove what was left in corpses that are gone.
    pub(super) async fn clear_corpses(&self, store: &dyn Store) -> Result<(), StoreError> {
        let next = || self.lock().corpses.leftovers.first().copied();
        while let Some(id) = next() {
            let items = store.list_items(id).await?;
            if !items.is_empty() {
                let planned = Move::fill(items, &[]);
                if store.move_items(id, &planned).await?.is_none() {
                    // Someone just took something out. This comes again soon.
                    return Ok(());
                }
            }
            self.lock().corpses.leftovers.remove(&id);
        }
        Ok(())
    }

    pub(super) fn has_leftovers(&self) -> bool {
        !self.lock().corpses.leftovers.is_empty()
    }
}

impl Presence {
    /// The corpse with this ID, if the client was told about it and someone who's `here`
    /// sees it.
    pub(super) fn corpse_in_sight(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<Arc<Corpse>> {
        let corpse = state.corpses.get(id)?;
        let sees =
            self.seen_corpses.contains_key(&id) && here.can_see(&corpse.monster.position, true);
        sees.then(|| corpse.clone())
    }
}
