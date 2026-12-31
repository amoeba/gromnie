//! What's left of monsters and players: corpses, which players can look into for a while.
//!
//! Those of monsters are only in memory, so after a restart there are none. What's in one
//! is decided when the monster dies, but only stored once somebody opens it: see
//! `containers`. Those of players are stored: see `player_corpses`. If
//! something was left in one, `World::clear_corpses` removes that.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use tokio::sync::MutexGuard;

use super::containers::{Container, Filling, Opening};
use super::deaths::Killer;
use super::examine::roll;
use super::player_deaths::Death;
use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::appearance::{Appearance, CharacterSetup};
use crate::corpses::CorpseRecord;
use crate::items::definitions::by_class;
use crate::items::{Item, Move, NewItem};
use crate::monsters::Monster;
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// The IDs that corpses of monsters can have. No other objects do. They start over with each start of
/// the server, so an earlier corpse with the same ID can have left something in the store.
const FIRST_CORPSE_ID: u32 = 0x6000_0000;
const LAST_CORPSE_ID: u32 = 0x60FF_FFFF;
/// The same for those of players. They go on after a restart, from the last one that's
/// still there.
const FIRST_PLAYER_CORPSE_ID: u32 = 0x6100_0000;
const LAST_PLAYER_CORPSE_ID: u32 = 0x61FF_FFFF;

/// How long a corpse lasts, in seconds. In the captures from Solclaim, Verdantine and
/// Morningthaw, 64,587 lasted from 300 to 320, and few of the others longer. ACE has the
/// same.
const LASTS: f64 = 300.0;
/// The same for one that's empty, from when it's closed. In those captures, 125 of the
/// 145 that players had emptied were gone 5 to 8 seconds after that, and so were those that were
/// empty from the start, once a player had looked. TODO: Nobody knows how long one of those
/// stayed that nobody opened: up to 39 seconds in the captures, but others went sooner, and
/// ACE has 15. Here, it's as long as after closing it.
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
    /// Who it was.
    pub(crate) of: Body,
    /// Where they died.
    pub(crate) position: Position,
    /// The name of whoever killed them, if they were still there. A pet doesn't have to be.
    pub(crate) killer: Option<String>,
    /// How much everything weighs that's in it.
    pub(crate) contents: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Body {
    Monster(Arc<Monster>),
    /// A player with this name. TODO: after a restart, nobody knows anymore what they
    /// wore and what their face was like.
    Player(String, Appearance),
}

impl Body {
    /// How far it reaches from its center, in meters.
    fn width(&self) -> f64 {
        match self {
            Self::Monster(monster) => monster.legs.radius,
            Self::Player(_, appearance) => appearance.width(),
        }
    }
}

impl Corpse {
    pub(crate) fn name(&self) -> String {
        let name = match &self.of {
            Body::Monster(monster) => &monster.name,
            Body::Player(name, _) => name,
        };
        format!("Corpse of {name}")
    }
}

struct Lying {
    corpse: Arc<Corpse>,
    /// Who may open it first: whoever killed the monster, themself or with a pet, or the player
    /// whose it is.
    first: Option<u32>,
    /// If a player killed a Player Killer: who may do that too.
    looter: Option<u32>,
    /// Those whom its owner let open it. They can do that again.
    shared_with: BTreeSet<u32>,
    /// How long only they may, in seconds, unless they had closed it again. `None` is for
    /// as long as it's there.
    kept_for: Option<f64>,
    /// Since when it's there.
    since: f64,
    /// When it's gone.
    until: f64,
    /// How far ahead that can be, in seconds. If it's further, the clock was set back.
    lasts: f64,
    /// Whether somebody had opened it and closed it again.
    is_looted: bool,
    /// What's in it, until that's stored.
    new: Option<Vec<NewItem>>,
    /// Whether the store can have something of it, even if nobody heard about that.
    is_in_store: bool,
}

impl Lying {
    fn is_over(&self, now: f64) -> bool {
        self.until <= now || self.until > now + self.lasts
    }
}

#[derive(Default)]
pub(super) struct Corpses {
    all: BTreeMap<u32, Lying>,
    last_id: Option<u32>,
    last_player_corpse: Option<u32>,
    /// Whether those of players that are stored are here. Only `World::corpses_known`
    /// lets someone load them.
    are_loaded: bool,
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
            position: corpse.position,
            radius: USE_RADIUS,
            width: Some(corpse.of.width()),
        })
    }

    pub(super) fn is_of_monster(&self, id: u32) -> bool {
        let corpse = self.get(id);
        corpse.is_some_and(|corpse| matches!(corpse.of, Body::Monster(_)))
    }

    /// Who killed the monster that this is the corpse of. Nobody shares what players leave.
    pub(super) fn killer(&self, id: u32) -> Option<u32> {
        let lying = self.all.get(&id)?;
        lying.first.filter(|_| self.is_of_monster(id))
    }

    /// Whether this character may open the corpse, apart from what others let them.
    pub(super) fn may_loot(&self, now: f64, character: u32, id: u32) -> Result<(), Opening> {
        let Some(lying) = self.all.get(&id) else {
            return Ok(());
        };
        let age = now - lying.since;
        let is_kept = lying
            .kept_for
            .is_none_or(|kept_for| (0.0..kept_for).contains(&age));
        let is_theirs = lying.first.is_none_or(|first| first == character)
            || lying.looter == Some(character)
            || lying.shared_with.contains(&character);
        if is_theirs || lying.is_looted || !is_kept {
            return Ok(());
        }
        let name = lying.corpse.name();
        Err(Opening::Refused(match lying.looter {
            Some(_) => format!(
                "You may not loot the {name} because the death was caused by a player killer."
            ),
            None => format!("You do not yet have the right to loot the {name}."),
        }))
    }

    /// Whose corpse this is, if they can let others loot it. As the client's help says,
    /// that's never so if a player killed a Player Killer.
    pub(super) fn can_be_shared_by(&self, id: u32) -> Option<u32> {
        let lying = self.all.get(&id)?;
        let is_player = matches!(lying.corpse.of, Body::Player(..));
        lying.first.filter(|_| is_player && lying.looter.is_none())
    }

    /// Its owner lets this character open it.
    pub(super) fn share(&mut self, id: u32, character: u32) {
        if let Some(lying) = self.all.get_mut(&id) {
            lying.shared_with.insert(character);
        }
    }

    /// `character` closed it. `is_empty` is `None` if they never saw what's in it.
    pub(super) fn closed(&mut self, now: f64, character: u32, id: u32, is_empty: Option<bool>) {
        if let Some(lying) = self.all.get_mut(&id) {
            // As a comment in ACE says (`Corpse.cs`), others still can't open it if it was
            // only someone whom its owner let.
            lying.is_looted |= !lying.shared_with.contains(&character);
            if is_empty == Some(true) {
                lying.until = lying.until.min(now + EMPTY_LASTS);
            }
        }
    }

    /// These are in it now. As in retail, clients that see it already aren't told.
    pub(super) fn has(&mut self, id: u32, items: &[Item]) {
        if let Some(lying) = self.all.get_mut(&id) {
            let burdens = items.iter().map(|item| item.stack.burden());
            let contents = burdens.fold(0, u32::saturating_add);
            Arc::make_mut(&mut lying.corpse).contents = contents;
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
            let place = &lying.corpse.position;
            let appeared = || Sighting::CorpseAppeared(lying.corpse.clone());
            viewer.look_at(*id, place, seen, appeared)
        }));
        sightings
    }
}

impl State {
    /// A monster fell, and leaves its corpse where it was. `killer` did it the most
    /// damage.
    pub(super) fn leave_corpse(&mut self, now: f64, monster: Arc<Monster>, killer: Option<Killer>) {
        let Some(id) = self.corpses.next_id() else {
            return;
        };
        let (new, contents) = monster.leaves(roll);
        let first = killer.as_ref().map(|killer| killer.player);
        let session = first.and_then(|first| self.sessions.get(&first));
        let name = session.map(|session| session.avatar.name.clone());
        let corpse = Corpse {
            id,
            killer: killer.and_then(|killer| killer.pet).or(name),
            position: monster.position,
            of: Body::Monster(monster),
            contents,
        };
        let lasts = if new.is_empty() { EMPTY_LASTS } else { LASTS };
        let lying = Lying {
            corpse: Arc::new(corpse),
            first,
            looter: None,
            shared_with: BTreeSet::new(),
            kept_for: Some(KEPT_FOR),
            since: now,
            until: now + lasts,
            lasts,
            is_looted: false,
            new: Some(new),
            is_in_store: false,
        };
        self.corpses.all.insert(id, lying);
    }

    /// The corpse of a player is there, with its items in the store.
    /// `contents` is how much those weigh.
    fn add_player_corpse(
        &mut self,
        record: &CorpseRecord,
        position: Position,
        looks: Appearance,
        contents: u32,
    ) {
        let corpse = Corpse {
            id: record.id,
            of: Body::Player(record.name.clone(), looks),
            position,
            // It's empty if nobody knows whose curse it was.
            killer: Some(record.killer.clone()).filter(|name| !name.is_empty()),
            contents,
        };
        let lying = Lying {
            corpse: Arc::new(corpse),
            first: Some(record.character_id),
            looter: record.looter,
            shared_with: BTreeSet::new(),
            // As in ACE, others can't until then.
            kept_for: None,
            since: record.since,
            until: record.until,
            // The clock can have been ahead by as long as it lasts, as with items on the
            // ground.
            lasts: 2.0 * (record.until - record.since),
            is_looted: false,
            new: None,
            is_in_store: true,
        };
        self.corpses.all.insert(record.id, lying);
        self.tell_near([position; 2], None);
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
            self.tell_near([lying.corpse.position; 2], None);
        }
    }
}

impl World {
    /// What has to be stored before the client can be told what's in this container, if
    /// anything. Call `has_stored` after that. From now on, the store counts as
    /// having some of it.
    pub(crate) fn unstored(&self, now: f64, container: u32) -> Option<Filling> {
        let mut state = self.lock();
        if let Some(items) = state.chests.unstored(now, container) {
            return Some(items);
        }
        let lying = state.corpses.all.get_mut(&container)?;
        lying.is_in_store = true;
        lying.new.clone().map(Filling::Instead)
    }

    pub(crate) fn has_stored(&self, container: u32) {
        let mut state = self.lock();
        state.chests.has_stored(container);
        if let Some(lying) = state.corpses.all.get_mut(&container) {
            lying.new = None;
        }
    }

    /// Load the corpses of players, leave those that are late, and clear away what's gone.
    pub(super) async fn go_on_with_stored_corpses(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        if !self.try_load_corpses(store).await? {
            return Ok(());
        }
        if self.has_leftovers() {
            self.clear_corpses(store).await?;
        }
        self.leave_late_corpses(store, now).await
    }

    /// Remove what was left in corpses that are gone.
    async fn clear_corpses(&self, store: &dyn Store) -> Result<(), StoreError> {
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
            if id >= FIRST_PLAYER_CORPSE_ID {
                store.remove_corpse(id).await?;
            }
            self.lock().corpses.leftovers.remove(&id);
        }
        Ok(())
    }

    /// Make sure that the world has the corpses of players that are stored, unless someone
    /// else loads them. Returns whether it has them.
    async fn try_load_corpses(&self, store: &dyn Store) -> Result<bool, StoreError> {
        if !self.lock().corpses.are_loaded {
            let Ok(turn) = self.corpses_known.try_lock() else {
                return Ok(false);
            };
            self.load_corpses(turn, store).await?;
        }
        Ok(true)
    }

    async fn load_corpses(
        &self,
        _turn: MutexGuard<'_, ()>,
        store: &dyn Store,
    ) -> Result<(), StoreError> {
        if self.lock().corpses.are_loaded {
            return Ok(());
        }
        let stored = store.corpses().await?;
        let ids: Vec<u32> = stored.iter().map(|record| record.id).collect();
        let items = match ids.is_empty() {
            true => Vec::new(),
            false => store.list_items_of(&ids).await?,
        };
        let mut classes: Vec<u32> = items.iter().map(|(_, item)| item.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = match classes.is_empty() {
            true => HashMap::new(),
            false => by_class(store.item_definitions(&classes).await?),
        };
        let mut contents: HashMap<u32, u32> = HashMap::new();
        for (corpse, record) in items {
            if let Some(item) = record.item(&definitions) {
                let burden = contents.entry(corpse).or_default();
                *burden = burden.saturating_add(item.stack.burden());
            }
        }
        let mut state = self.lock();
        state.corpses.are_loaded = true;
        state.corpses.last_player_corpse = stored.iter().map(|record| record.id).max();
        for record in stored {
            match Position::from_text(&record.place) {
                Some(position) => {
                    let setup = CharacterSetup::from_raw(record.heritage_group, record.gender);
                    let contents = contents.get(&record.id).copied().unwrap_or_default();
                    state.add_player_corpse(&record, position, setup.into(), contents);
                }
                // Nobody can get there.
                None => drop(state.corpses.leftovers.insert(record.id)),
            }
        }
        Ok(())
    }

    /// The ID for a new corpse of a player. `None` if there are none left.
    pub(crate) async fn next_player_corpse(
        &self,
        store: &dyn Store,
    ) -> Result<Option<u32>, StoreError> {
        // Nobody waits for a turn if they're loaded.
        let are_loaded = self.lock().corpses.are_loaded;
        if !are_loaded {
            let turn = self.corpses_known.lock().await;
            self.load_corpses(turn, store).await?;
        }
        let last = &mut self.lock().corpses.last_player_corpse;
        let next = last.map_or(FIRST_PLAYER_CORPSE_ID, |last| last + 1);
        let next = (FIRST_PLAYER_CORPSE_ID..=LAST_PLAYER_CORPSE_ID)
            .contains(&next)
            .then_some(next);
        *last = next.or(*last);
        Ok(next)
    }

    /// The new corpse of a player is stored, so everyone can see it now. `contents` is how
    /// much everything weighs that's in it.
    pub(crate) fn lay_out(&self, record: &CorpseRecord, death: &Death, contents: u32) {
        let looks = death.appearance.clone();
        self.lock()
            .add_player_corpse(record, death.position, looks, contents);
    }

    fn has_leftovers(&self) -> bool {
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
        let sees = self.seen_corpses.contains_key(&id) && here.can_see(&corpse.position, true);
        sees.then(|| corpse.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Waker};

    use super::*;
    use crate::store::MemoryStore;

    /// The time can be from a server whose clock was a bit ahead. Otherwise, players would
    /// lose what's in there.
    #[test]
    fn corpses_of_players_stay_if_the_clock_was_set_back() {
        let world = World::new();
        let id = FIRST_PLAYER_CORPSE_ID;
        let record = CorpseRecord {
            id,
            character_id: 1,
            name: "Ari".into(),
            heritage_group: 1,
            gender: 1,
            killer: "Tan Rat".into(),
            looter: None,
            place: Position::HOLTBURG.to_text(),
            since: 10_000.0,
            until: 13_600.0,
        };
        let looks = Appearance::default();
        let mut state = world.lock();
        state.add_player_corpse(&record, Position::HOLTBURG, looks, 0);
        for now in [9_999.0, 6_401.0, 13_599.0] {
            state.go_on_with_corpses(now);
            assert!(state.corpses.get(id).is_some(), "{now}");
            assert_eq!(state.corpses.may_loot(now, 1, id), Ok(()));
            assert!(state.corpses.may_loot(now, 2, id).is_err(), "{now}");
        }
        // But not for ages.
        state.go_on_with_corpses(6_399.0);
        assert!(state.corpses.get(id).is_none());
    }

    /// Whoever has the turn can be work of the same connection that calls this, which
    /// doesn't go on in the meantime.
    #[test]
    fn upkeep_does_not_wait_for_others_who_load_corpses() {
        let (world, store) = (World::new(), MemoryStore::new());
        let mut context = Context::from_waker(Waker::noop());
        let mut is_done = || {
            let cleared = pin!(world.clear_ground(&store, 0.0));
            cleared.poll(&mut context).is_ready()
        };
        let turn = world.corpses_known.try_lock().unwrap();
        assert!(is_done());
        drop(turn);
        assert!(is_done());
        // Someone still waits for their turn, but nobody needs it anymore.
        let turn = world.corpses_known.try_lock().unwrap();
        assert!(is_done());
        let mut next = pin!(world.next_player_corpse(&store));
        let mut context = Context::from_waker(Waker::noop());
        assert!(next.as_mut().poll(&mut context).is_ready());
        drop(turn);
    }
}
