//! What lies on the ground.
//!
//! The store is what counts, as with the oaths in `oaths`: the world has a copy,
//! which only changes after the store did. One lock covers both steps, so
//! everything that's dropped or picked up happens one after the other. If the
//! store fails, nobody knows what it did, so the copy is loaded again before
//! anything else changes.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use tokio::sync::MutexGuard;

use super::{Presence, State, World};
use crate::items::{GroundRow, Item, Spot, Stack, definitions};
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// How long an item stays on the ground, in seconds.
///
/// Turbine's development notes mention that items disappear, but not when. In
/// retail captures, those that were worth 400 or more disappeared after 600 to
/// 645 seconds. ACE and GDLE only leave them for 300.
///
/// TODO: In the captures, items that were worth less disappeared earlier: after
/// about 60 seconds for a value of 10, and 150 for one of 100.
const LASTS: f64 = 600.0;

/// How many items there can be in sight of a place for another one to fit there.
///
/// TODO: undecided, as are the next two. Nothing is known about limits in retail.
const MAX_NEAR: usize = 100;

/// How many items can be on the ground in the whole world.
const MAX_ITEMS: usize = 2000;

/// How many items a client is shown at once. More than `MAX_NEAR` can be in
/// sight of someone who stands between them.
const MAX_SEEN: usize = 200;

/// How many seconds to wait after the store failed to remove old items.
const RETRY_DELAY: f64 = 10.0;

struct Lying {
    item: Item,
    spot: Spot,
    /// Every time that an item is dropped or changes, it gets a new one. Clients
    /// that see it have to be told.
    token: u64,
}

impl Lying {
    fn is_old(&self, now: f64) -> bool {
        is_old(&self.spot, now)
    }
}

fn is_old(spot: &Spot, now: f64) -> bool {
    // It can be from a server whose clock is a bit ahead, so it only counts as old
    // before its time if the clock went back a lot.
    !(-LASTS..LASTS).contains(&(now - spot.since))
}

#[derive(Default)]
pub(super) struct Ground {
    items: BTreeMap<u32, Lying>,
    last_token: u64,
    failed_at: Option<f64>,
}

impl Ground {
    /// Returns the item's token.
    fn put(&mut self, item: Item, spot: Spot) -> u64 {
        self.last_token += 1;
        let id = item.id;
        let lying = Lying {
            item,
            spot,
            token: self.last_token,
        };
        self.items.insert(id, lying);
        self.last_token
    }

    fn old(&self, now: f64) -> Vec<u32> {
        let old = self.items.iter().filter(|(_, lying)| lying.is_old(now));
        old.map(|(id, _)| *id).collect()
    }

    fn is_due(&self, now: f64) -> bool {
        let waits = self
            .failed_at
            .is_some_and(|at| (0.0..RETRY_DELAY).contains(&(now - at)));
        !waits && self.items.values().any(|lying| lying.is_old(now))
    }

    /// The item with this ID, if it's among those `seen` before and someone who's
    /// `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, u64>,
        id: u32,
    ) -> Option<Stack> {
        let lying = self.items.get(&id)?;
        let sees = seen.get(&id) == Some(&lying.token) && here.can_see(&lying.spot.position, true);
        sees.then(|| lying.item.stack.clone())
    }

    /// The items that someone who's `here` sees changed. `seen` has the tokens
    /// of those that they saw before.
    pub(super) fn look(&self, here: &Position, seen: &mut BTreeMap<u32, u64>) -> Changed {
        let mut gone = Vec::new();
        seen.retain(|id, token| {
            let lying = self.items.get(id);
            let stays = lying.is_some_and(|lying| {
                lying.token == *token && here.can_see(&lying.spot.position, true)
            });
            if !stays {
                gone.push(*id);
            }
            stays
        });
        let mut new: Vec<&Lying> = self
            .items
            .iter()
            .filter(|(id, lying)| {
                !seen.contains_key(id) && here.can_see(&lying.spot.position, false)
            })
            .map(|(_, lying)| lying)
            .collect();
        // The nearest first
        new.sort_by(|a, b| {
            let distance = |lying: &Lying| here.distance(&lying.spot.position);
            distance(a).total_cmp(&distance(b))
        });
        new.truncate(MAX_SEEN.saturating_sub(seen.len()));
        let new = new.into_iter().map(|lying| {
            seen.insert(lying.item.id, lying.token);
            (lying.item.clone(), lying.spot.position)
        });
        let new = new.collect();
        Changed { gone, new }
    }
}

pub(super) struct Changed {
    pub(super) gone: Vec<u32>,
    pub(super) new: Vec<(Item, Position)>,
}

/// Why someone can't pick an item up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum OutOfReach {
    /// It isn't there, or the client doesn't see it.
    Unknown,
    TooFar,
}

/// The turn to change what's on the ground. Its value is whether the world knows
/// what the store has.
pub(crate) struct Turn<'a> {
    world: &'a World,
    known: MutexGuard<'a, bool>,
    /// What was just loaded and makes no sense. It stays in the store, but nobody
    /// sees it.
    pub(crate) unreadable: Vec<GroundRow>,
}

impl Turn<'_> {
    /// Whether another item fits at `spot`.
    pub(crate) fn has_room(&self, spot: &Position) -> bool {
        let state = self.world.lock();
        let items = &state.ground.items;
        let near = items
            .values()
            .filter(|lying| spot.can_see(&lying.spot.position, false));
        items.len() < MAX_ITEMS && near.count() < MAX_NEAR
    }

    /// The store is about to change. Unless `finish` follows, everything is loaded
    /// again before the next change.
    pub(crate) fn start(&mut self) {
        *self.known = false;
    }

    /// The store doesn't have the items with the IDs in `gone` on the ground
    /// anymore, but it has `new` ones at `spot`. The client of whoever did it is
    /// told about that, but not about what others do from then on. So what it has
    /// seen must be known before anyone else has their turn.
    pub(crate) fn finish(
        mut self,
        gone: &[u32],
        new: Vec<Item>,
        spot: Spot,
        by: Option<&mut Presence>,
    ) {
        let mut seen = BTreeMap::new();
        let mut state = self.world.lock();
        state.remove(gone);
        for item in new {
            let id = item.id;
            seen.insert(id, state.ground.put(item, spot));
        }
        if let Some(presence) = by {
            presence.seen_items.retain(|id, _| !gone.contains(id));
            presence.seen_items.extend(seen);
        }
        state.tell_near([spot.position; 2], None);
        drop(state);
        *self.known = true;
    }
}

impl State {
    fn remove(&mut self, items: &[u32]) {
        for id in items {
            if let Some(lying) = self.ground.items.remove(id) {
                self.tell_near([lying.spot.position; 2], None);
            }
        }
    }
}

impl World {
    /// Wait for the turn to change what's on the ground, and make sure that the
    /// world knows what's there.
    pub(crate) async fn ground(&self, store: &dyn Store, now: f64) -> Result<Turn<'_>, StoreError> {
        let known = self.ground_known.lock().await;
        self.load_ground(known, store, now).await
    }

    async fn load_ground<'a>(
        &'a self,
        known: MutexGuard<'a, bool>,
        store: &dyn Store,
        now: f64,
    ) -> Result<Turn<'a>, StoreError> {
        let mut turn = Turn {
            world: self,
            known,
            unreadable: Vec::new(),
        };
        if *turn.known {
            return Ok(turn);
        }
        let rows = store.ground_items().await?;
        let mut classes: Vec<u32> = rows.iter().map(|row| row.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = store.item_definitions(&classes).await?;
        let definitions = definitions::by_class(definitions);
        let mut lying = Vec::new();
        let mut old = Vec::new();
        for row in rows {
            match row.item(&definitions) {
                Some((item, spot)) if is_old(&spot, now) => old.push(item.id),
                Some(found) => lying.push(found),
                None => turn.unreadable.push(row),
            }
        }
        // Their time was up while no server was there, so nobody sees them again.
        if !old.is_empty() {
            store.remove_ground_items(&old).await?;
        }
        let mut state = self.lock();
        let mut before = std::mem::take(&mut state.ground.items);
        for (item, spot) in lying {
            match before.entry(item.id) {
                // Clients know it already.
                Entry::Occupied(old) if old.get().item == item && old.get().spot == spot => {
                    state.ground.items.insert(item.id, old.remove());
                }
                _ => {
                    state.ground.put(item, spot);
                }
            }
        }
        for session in state.sessions.values_mut() {
            session.tell_about_players();
        }
        drop(state);
        *turn.known = true;
        Ok(turn)
    }

    /// Remove the items that have been on the ground for too long. A host should
    /// call this as often as `expire`. It only uses the store if there are any.
    pub async fn clear_ground(&self, store: &dyn Store, now: f64) -> Result<(), StoreError> {
        if !self.lock().ground.is_due(now) {
            return Ok(());
        }
        // Whoever has the turn doesn't need long, and this comes again soon.
        let Ok(known) = self.ground_known.try_lock() else {
            return Ok(());
        };
        let result = self.remove_old_items(known, store, now).await;
        self.lock().ground.failed_at = result.is_err().then_some(now);
        result
    }

    async fn remove_old_items(
        &self,
        known: MutexGuard<'_, bool>,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        let mut turn = self.load_ground(known, store, now).await?;
        let old = self.lock().ground.old(now);
        turn.start();
        store.remove_ground_items(&old).await?;
        self.lock().remove(&old);
        *turn.known = true;
        Ok(())
    }
}

impl Presence {
    /// Where the character stands, or stood before it jumped. `None` if another
    /// connection plays it now.
    pub(crate) fn footing(&self) -> Option<Position> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        Some(session.body.footing())
    }

    /// An item on the ground that the character can pick up, and where it lies.
    /// Do this during a `Turn`.
    pub(crate) fn reach_for(&self, id: u32) -> Result<(Item, Spot), OutOfReach> {
        let state = self.world().ok_or(OutOfReach::Unknown)?;
        let session = state.sessions.get(&self.character);
        let here = session.ok_or(OutOfReach::Unknown)?.body.position();
        let lying = state.ground.items.get(&id);
        let lying = lying
            .filter(|lying| self.seen_items.get(&id) == Some(&lying.token))
            .ok_or(OutOfReach::Unknown)?;
        if !here.can_reach(&lying.spot.position) {
            return Err(OutOfReach::TooFar);
        }
        Ok((lying.item.clone(), lying.spot))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::Sighting;
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::Stack;
    use crate::items::definitions::temporary;

    fn item(id: u32) -> Item {
        let [apple, ..] = temporary();
        Item {
            id,
            stack: Stack::new(apple, 1).unwrap(),
            container: 0,
            place: 0,
        }
    }

    fn at(position: Position, since: f64) -> Spot {
        Spot { position, since }
    }

    fn east(meters: f32) -> Position {
        let mut position = Position::HOLTBURG;
        position.origin[0] += meters;
        position
    }

    #[test]
    fn someone_between_full_areas_is_shown_the_nearest_items() {
        let mut ground = Ground::default();
        for id in 0..300 {
            ground.put(item(id), at(east(-0.25 * id as f32), 0.0));
        }
        let mut seen = BTreeMap::new();
        let changed = ground.look(&Position::HOLTBURG, &mut seen);
        let ids: Vec<u32> = changed.new.iter().map(|(item, _)| item.id).collect();
        assert_eq!(ids, Vec::from_iter(0..200));

        // The next one has its turn when one is gone.
        ground.items.remove(&7);
        let changed = ground.look(&Position::HOLTBURG, &mut seen);
        assert_eq!(changed.gone, [7]);
        assert_eq!(changed.new[0].0.id, 200);
        assert_eq!(seen.len(), MAX_SEEN);
    }

    /// Right after someone's turn, another player can have theirs, before the
    /// first one does anything else.
    #[tokio::test]
    async fn nobody_misses_what_others_do_right_after_them() {
        let world = Arc::new(World::new());
        let store = crate::store::MemoryStore::new();
        let enter = |id: u32| {
            let stats = CharacterStats::new();
            let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
            world.enter(0.0, fellow, CharacterSetup::default(), String::new(), stats)
        };
        let [mut first, mut second] = [2, 3].map(enter);
        let items = |sightings: Vec<Sighting>| {
            let about_item = |sighting| match sighting {
                Sighting::ItemAppeared(item, _) => Some((item.id, true)),
                Sighting::ItemLeft(id) => Some((id, false)),
                _ => None,
            };
            Vec::from_iter(sightings.into_iter().filter_map(about_item))
        };
        let spot = at(Position::HOLTBURG, 0.0);

        let turn = world.ground(&store, 0.0).await.unwrap();
        turn.finish(&[], vec![item(5), item(6)], spot, Some(&mut first));
        assert_eq!(items(first.look(0.0)), [], "it was told already");
        assert_eq!(items(second.look(0.0)), [(5, true), (6, true)]);

        let turn = world.ground(&store, 0.0).await.unwrap();
        turn.finish(&[5], vec![item(6)], spot, Some(&mut first));
        let turn = world.ground(&store, 0.0).await.unwrap();
        turn.finish(&[], vec![item(6)], spot, Some(&mut second));
        assert_eq!(items(first.look(0.0)), [(6, false), (6, true)]);
        assert_eq!(items(second.look(0.0)), [(5, false)]);
    }

    #[tokio::test]
    async fn the_whole_world_only_holds_so_much() {
        let world = World::new();
        let store = crate::store::MemoryStore::new();
        let turn = world.ground(&store, 0.0).await.unwrap();
        for id in 0..MAX_ITEMS as u32 {
            assert!(turn.has_room(&Position::HOLTBURG));
            // None of them are near.
            let mut far = Position::HOLTBURG;
            far.cell = 0x1010_0001;
            world.lock().ground.put(item(id), at(far, 0.0));
        }
        assert!(!turn.has_room(&Position::HOLTBURG));
    }

    #[test]
    fn items_get_old_even_if_the_clock_goes_back_a_lot() {
        let mut ground = Ground::default();
        ground.put(item(1), at(Position::HOLTBURG, 1000.0));
        for (now, is_due) in [
            (1000.0, false),
            (1599.0, false),
            (1600.0, true),
            (999.0, false),
            (399.0, true),
        ] {
            assert_eq!(ground.is_due(now), is_due, "{now}");
        }
    }
}
