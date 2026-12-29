//! What lies on the ground.
//!
//! The store is what counts, as with the oaths in `oaths`: the world has a copy,
//! which only changes after the store did. One lock covers both steps, so
//! everything that's dropped or picked up happens one after the other. If the
//! store fails, nobody knows what it did, so the copy is loaded again before
//! anything else changes.
//!
//! Some items are there because the world has them in that place. The store doesn't
//! know that: it's any item of the same class in exactly that place. So the world
//! never adds a second one, whatever happened before. See `items::placements`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use tokio::sync::MutexGuard;

use super::view::{Outlook, Shown, Viewer};
use super::{Presence, State, World};
use crate::items::placements::Placement;
use crate::items::{GroundRow, Item, Move, ON_GROUND, Spot, Stack, definitions};
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// How long an item stays on the ground, in seconds.
///
/// Turbine's development notes mention that items disappear, but not when. In
/// retail captures, those that were worth more than `CHEAP` disappeared after 600 to
/// 645 seconds. ACE and GDLE only leave them for 300.
const LASTS: f64 = 600.0;

/// Cheaper ones stay for this long, and a second for each pyreal that all of a stack is
/// worth. In 443 of 469 cases in the captures, they disappeared then or up to 45 seconds
/// later.
const CHEAP_LASTS: f64 = 30.0;

/// Up to which value that is. In the captures, this was the highest one that surely
/// disappeared sooner, and one of 260 was still there after 458 seconds.
const CHEAP: u32 = 250;

/// How long this item stays.
///
/// TODO: Of those without a value, 13 of 39 stayed as long as valuable ones in the captures,
/// of 11 kinds. The rest was gone after 20 to 63 seconds, mostly two kinds. Nothing shows
/// why, so all of them stay here.
pub(crate) fn lasts(stack: &Stack) -> f64 {
    match stack.value() {
        value @ 1..=CHEAP => CHEAP_LASTS + f64::from(value),
        _ => LASTS,
    }
}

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
    /// Why the world has it there. Then it stays until someone takes it.
    placement: Option<Arc<Placement>>,
}

impl Lying {
    fn is_old(&self, now: f64) -> bool {
        self.placement.is_none() && is_old(&self.item, &self.spot, now)
    }
}

fn is_old(item: &Item, spot: &Spot, now: f64) -> bool {
    // It can be from a server whose clock is a bit ahead, so it only counts as old
    // before its time if the clock went back a lot.
    !(-LASTS..lasts(&item.stack)).contains(&(now - spot.since))
}

/// A place where the world has an item, or will have one.
struct Placed {
    placement: Arc<Placement>,
    /// When the next one appears, if someone took the last.
    due_at: Option<f64>,
}

impl Placed {
    fn is_due(&self, now: f64) -> bool {
        // It never takes longer than this, even if the clock went back.
        let wait = f64::from(self.placement.respawn);
        self.due_at
            .is_some_and(|at| !(0.0..=wait).contains(&(at - now)) || at <= now)
    }
}

#[derive(Default)]
pub(super) struct Ground {
    items: BTreeMap<u32, Lying>,
    last_token: u64,
    failed_at: Option<f64>,
    /// `None` until they're loaded.
    placed: Option<Vec<Placed>>,
}

impl Ground {
    /// Returns the item's token.
    pub(super) fn put(&mut self, item: Item, spot: Spot) -> u64 {
        self.last_token += 1;
        let id = item.id;
        let lying = Lying {
            item,
            spot,
            token: self.last_token,
            placement: None,
        };
        self.items.insert(id, lying);
        self.last_token
    }

    fn old(&self, now: f64) -> Vec<u32> {
        let old = self.items.iter().filter(|(_, lying)| lying.is_old(now));
        old.map(|(id, _)| *id).collect()
    }

    /// The places where another item has to appear.
    fn missing(&self, now: f64) -> Vec<Arc<Placement>> {
        let placed = self.placed.iter().flatten();
        let missing = placed.filter(|placed| placed.is_due(now));
        missing.map(|placed| placed.placement.clone()).collect()
    }

    /// Whether the store failed a moment ago.
    fn waits(&self, now: f64) -> bool {
        self.failed_at
            .is_some_and(|at| (0.0..RETRY_DELAY).contains(&(now - at)))
    }

    fn is_due(&self, now: f64) -> bool {
        let mut placed = self.placed.iter().flatten();
        placed.any(|placed| placed.is_due(now))
            || self.items.values().any(|lying| lying.is_old(now))
    }

    /// This item is the one that the world has there.
    fn settle(&mut self, id: u32, placement: &Arc<Placement>) {
        if let Some(lying) = self.items.get_mut(&id) {
            lying.placement = Some(placement.clone());
        }
        self.set_due(placement, None);
    }

    /// There's no item, and nobody knows since when. If it was missing before,
    /// that doesn't start again.
    fn miss(&mut self, placement: &Arc<Placement>, now: f64) {
        let due_at = now + f64::from(placement.respawn);
        let placed = self.placed.iter_mut().flatten();
        for placed in placed.filter(|placed| Arc::ptr_eq(&placed.placement, placement)) {
            placed.due_at.get_or_insert(due_at);
        }
    }

    fn set_due(&mut self, placement: &Arc<Placement>, at: Option<f64>) {
        let placed = self.placed.iter_mut().flatten();
        for placed in placed.filter(|placed| Arc::ptr_eq(&placed.placement, placement)) {
            placed.due_at = at;
        }
    }

    /// The item with this ID, if it's among those `seen` before and someone who's
    /// `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, Seen>,
        id: u32,
    ) -> Option<Stack> {
        Some(self.shown(here, seen, id)?.0.stack)
    }

    /// The same, and where it lies.
    pub(super) fn shown(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, Seen>,
        id: u32,
    ) -> Option<(Item, Position)> {
        let lying = self.items.get(&id)?;
        let is_told = seen.get(&id).is_some_and(|seen| seen.token == lying.token);
        let sees = is_told && here.can_see(&lying.spot.position, true);
        sees.then(|| (lying.item.clone(), lying.spot.position))
    }

    /// The items that `viewer` sees changed. `seen` has those that they saw
    /// before.
    pub(super) fn look(&self, viewer: &Viewer, seen: &mut BTreeMap<u32, Seen>) -> Changed {
        let mut gone = Vec::new();
        let mut again = Vec::new();
        seen.retain(|id, seen| {
            let lying = self.items.get(id);
            let lying = lying.filter(|lying| lying.token == seen.token);
            let outlook = lying.map(|lying| {
                let mut shown = Some(seen.shown);
                let outlook = viewer.look(&lying.spot.position, &mut shown);
                seen.shown = shown.unwrap_or(seen.shown);
                outlook
            });
            match outlook {
                // It's as new as the others.
                Some(Outlook::Again) => {
                    again.push(*id);
                    false
                }
                None | Some(Outlook::Gone) => {
                    gone.push(*id);
                    false
                }
                Some(_) => true,
            }
        });
        let unseen = self.items.iter().filter(|(id, _)| !seen.contains_key(id));
        let mut new: Vec<(&Lying, Shown)> = unseen
            .filter_map(|(_, lying)| {
                let mut shown = None;
                viewer.look(&lying.spot.position, &mut shown);
                Some((lying, shown?))
            })
            .collect();
        // The nearest first
        new.sort_by(|(a, _), (b, _)| {
            let distance = |lying: &Lying| viewer.here.distance(&lying.spot.position);
            distance(a).total_cmp(&distance(b))
        });
        let has = |seen: &&Seen| !seen.shown.is_forgotten(viewer.now);
        new.truncate(MAX_SEEN.saturating_sub(seen.values().filter(has).count()));
        let new = new.into_iter().map(|(lying, shown)| {
            let token = lying.token;
            seen.insert(lying.item.id, Seen { token, shown });
            (lying.item.clone(), lying.spot.position)
        });
        let new = new.collect();
        // The client may still have those that don't fit anymore.
        gone.extend(again.into_iter().filter(|id| !seen.contains_key(id)));
        Changed { gone, new }
    }
}

/// What a client knows about an item on the ground.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    token: u64,
    shown: Shown,
}

impl Seen {
    pub(super) fn shown(&self) -> &Shown {
        &self.shown
    }
}

pub(super) struct Changed {
    pub(super) gone: Vec<u32>,
    pub(super) new: Vec<(Item, Position)>,
}

pub(crate) type Found = (Item, Spot, Option<Arc<Placement>>);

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
    /// The placements that make no sense, by their IDs, if they were just loaded.
    pub(crate) unusable: Vec<u32>,
    now: f64,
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
        let mut tokens = Vec::new();
        let mut state = self.world.lock();
        state.remove(gone, self.now);
        for item in new {
            tokens.push((item.id, state.ground.put(item, spot)));
        }
        if let Some(presence) = by {
            presence.seen_items.retain(|id, _| !gone.contains(id));
            let mut shown = None;
            let viewer = self.world.viewer(spot.position, self.now);
            viewer.look(&spot.position, &mut shown);
            let seen = shown.into_iter().flat_map(|shown| {
                let tokens = tokens.iter();
                tokens.map(move |(id, token)| {
                    (
                        *id,
                        Seen {
                            token: *token,
                            shown,
                        },
                    )
                })
            });
            presence.seen_items.extend(seen);
        }
        state.tell_near([spot.position; 2], None);
        drop(state);
        *self.known = true;
    }

    /// The store has this item on the ground with another spell on it now. That's nothing that
    /// clients see, so they aren't told about the item again.
    pub(crate) fn finish_spell(mut self, item: Item) {
        if let Some(lying) = self.world.lock().ground.items.get_mut(&item.id) {
            lying.item = item;
        }
        *self.known = true;
    }
}

impl State {
    fn remove(&mut self, items: &[u32], now: f64) {
        for id in items {
            if let Some(lying) = self.ground.items.remove(id) {
                if let Some(placement) = &lying.placement {
                    let due_at = now + f64::from(placement.respawn);
                    self.ground.set_due(placement, Some(due_at));
                }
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

    /// Whether someone changes what's on the ground right now, and the world knows what was
    /// there before. The store may take long, so whoever enters the world doesn't wait for
    /// that. They see the change when it's done.
    pub(crate) fn is_changing_ground(&self) -> bool {
        self.lock().ground.placed.is_some() && self.ground_known.try_lock().is_err()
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
            unusable: Vec::new(),
            now,
        };
        if *turn.known {
            return Ok(turn);
        }
        let is_first = self.lock().ground.placed.is_none();
        let new = match is_first {
            true => Some(store.item_placements().await?),
            false => None,
        };
        let rows = store.ground_items().await?;
        let mut classes: Vec<u32> = rows.iter().map(|row| row.class).collect();
        classes.extend(new.iter().flatten().map(|record| record.class));
        classes.sort_unstable();
        classes.dedup();
        let definitions = store.item_definitions(&classes).await?;
        let definitions = definitions::by_class(definitions);
        let new = new.map(|records| {
            let mut placements = Vec::new();
            for record in records {
                match record.placement(&definitions) {
                    Some(placement) => placements.push(Arc::new(placement)),
                    None => turn.unusable.push(record.id),
                }
            }
            placements
        });
        let placements = new.clone().unwrap_or_else(|| {
            let state = self.lock();
            let placed = state.ground.placed.iter().flatten();
            placed.map(|placed| placed.placement.clone()).collect()
        });
        let mut lying = Vec::new();
        let mut old = Vec::new();
        // Which item is in each of those places.
        let mut found: Vec<Option<u32>> = vec![None; placements.len()];
        for row in rows {
            let Some((item, spot)) = row.item(&definitions) else {
                turn.unreadable.push(row);
                continue;
            };
            let place = placements.iter().zip(&mut found).find(|(place, found)| {
                found.is_none()
                    && item.stack.amount == 1
                    && item.stack.class() == place.definition.class
                    && spot.position == place.position
            });
            if let Some((_, found)) = place {
                *found = Some(item.id);
            } else if is_old(&item, &spot, now) {
                old.push(item.id);
                continue;
            }
            lying.push((item, spot));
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
        if let Some(placements) = new {
            let placed = placements.into_iter().map(|placement| Placed {
                placement,
                due_at: Some(now),
            });
            state.ground.placed = Some(placed.collect());
        }
        for (placement, found) in placements.iter().zip(found) {
            match found {
                Some(id) => state.ground.settle(id, placement),
                None => state.ground.miss(placement, now),
            }
        }
        for session in state.sessions.values_mut() {
            session.tell_about_players();
        }
        drop(state);
        *turn.known = true;
        Ok(turn)
    }

    /// Remove the items that have been on the ground for too long, and put those
    /// back that the world has there. Also load the corpses of players, leave those of
    /// players who were killed while they logged off, and remove what was left in corpses
    /// that are gone. A host should call this as often as `expire`.
    /// It only uses the store if there's something to do.
    pub async fn clear_ground(&self, store: &dyn Store, now: f64) -> Result<(), StoreError> {
        let waits = self.lock().ground.waits(now);
        if !waits {
            let result = self.go_on_with_stored_corpses(store, now).await;
            if result.is_err() {
                self.lock().ground.failed_at = Some(now);
                return result;
            }
        }
        // Whoever has the turn doesn't need long, and this comes again soon.
        let Ok(known) = self.ground_known.try_lock() else {
            return Ok(());
        };
        let is_due = {
            let ground = &self.lock().ground;
            // After a failure, an item that the world has can be gone.
            let is_unclear = !*known && ground.placed.as_ref().is_some_and(|p| !p.is_empty());
            !ground.waits(now) && (is_unclear || ground.is_due(now))
        };
        if !is_due {
            return Ok(());
        }
        let result = self.renew_ground(known, store, now).await;
        self.lock().ground.failed_at = result.is_err().then_some(now);
        result
    }

    async fn renew_ground(
        &self,
        known: MutexGuard<'_, bool>,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        let mut turn = self.load_ground(known, store, now).await?;
        let (old, missing) = {
            let ground = &self.lock().ground;
            (ground.old(now), ground.missing(now))
        };
        turn.start();
        if !old.is_empty() {
            store.remove_ground_items(&old).await?;
            self.lock().remove(&old, now);
        }
        for placement in missing {
            let spot = Spot {
                position: placement.position,
                since: now,
            };
            let planned = Move::place(placement.definition.class, spot);
            let moved = store.move_items(0, &planned).await?;
            let id = moved.and_then(|moved| moved.new_ids.first().copied());
            let id = id.ok_or_else(|| StoreError::new("an item has no ID"))?;
            let item = Item {
                id,
                stack: Stack {
                    definition: placement.definition.clone(),
                    amount: 1,
                    uses: None,
                    own: None,
                },
                container: ON_GROUND,
                place: 0,
            };
            let mut state = self.lock();
            state.ground.put(item, spot);
            state.ground.settle(id, &placement);
            state.tell_near([spot.position; 2], None);
        }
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

    fn lying<'a>(&self, state: &'a State, id: u32) -> Option<&'a Lying> {
        let seen = self.seen_items.get(&id)?;
        let lying = state.ground.items.get(&id)?;
        (seen.token == lying.token).then_some(lying)
    }

    /// Where an item lies that the client was told about.
    pub(super) fn lying_in_sight(&self, state: &State, id: u32) -> Option<Spot> {
        self.lying(state, id).map(|lying| lying.spot)
    }

    /// An item on the ground that the client was told about, and where it lies.
    pub(crate) fn lying_item(&self, id: u32) -> Option<(Item, Spot)> {
        let state = self.world()?;
        let lying = self.lying(&state, id)?;
        Some((lying.item.clone(), lying.spot))
    }

    /// An item on the ground that the character can pick up, where it lies, and why
    /// if the world has it there. Do this during a `Turn`.
    pub(crate) fn reach_for(&self, id: u32) -> Result<Found, OutOfReach> {
        let state = self.world().ok_or(OutOfReach::Unknown)?;
        let session = state.sessions.get(&self.character);
        let here = session.ok_or(OutOfReach::Unknown)?.body.position();
        let lying = self.lying(&state, id).ok_or(OutOfReach::Unknown)?;
        if !here.can_reach(&lying.spot.position) {
            return Err(OutOfReach::TooFar);
        }
        Ok((lying.item.clone(), lying.spot, lying.placement.clone()))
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
        let apple = temporary().swap_remove(0);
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
        let viewer = World::new().viewer(Position::HOLTBURG, 0.0);
        let changed = ground.look(&viewer, &mut seen);
        let ids: Vec<u32> = changed.new.iter().map(|(item, _)| item.id).collect();
        assert_eq!(ids, Vec::from_iter(0..200));

        // The next one has its turn when one is gone.
        ground.items.remove(&7);
        let changed = ground.look(&viewer, &mut seen);
        assert_eq!(changed.gone, [7]);
        assert_eq!(changed.new[0].0.id, 200);
        assert_eq!(seen.len(), MAX_SEEN);
    }

    /// The client may still have it, so it has to hear that it's gone.
    #[tokio::test]
    async fn an_item_that_no_longer_fits_when_it_comes_back_is_gone() {
        use super::super::tests::{in_room, in_two_rooms};
        let world = in_two_rooms().await;
        let mut ground = Ground::default();
        let mut far = in_room(0x101);
        far.origin[0] = 5.0;
        ground.put(item(1000), at(far, 0.0));
        let mut seen = BTreeMap::new();
        let mut look = |ground: &Ground, now: f64, room: u32| {
            let changed = ground.look(&world.viewer(in_room(room), now), &mut seen);
            (changed.gone, changed.new.len())
        };
        assert_eq!(look(&ground, 0.0, 0x100), (vec![], 1));
        assert_eq!(look(&ground, 1.0, 0x102), (vec![], 0));
        for id in 0..MAX_SEEN as u32 {
            ground.put(item(id), at(in_room(0x101), 1.0));
        }
        assert_eq!(look(&ground, 23.0, 0x100), (vec![1000], MAX_SEEN));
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
            world.enter(
                0.0,
                fellow,
                CharacterSetup::default(),
                String::new(),
                stats,
                crate::store::Played::default(),
            )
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
    fn an_item_comes_back_in_time_even_if_the_clock_goes_back() {
        let definitions = definitions::by_class(temporary());
        let [axe, _] = crate::items::placements::temporary();
        let mut placed = Placed {
            placement: Arc::new(axe.placement(&definitions).unwrap()),
            due_at: Some(1025.0),
        };
        for (now, is_due) in [
            (1000.0, false),
            (1024.9, false),
            (1025.0, true),
            (9999.0, true),
            (999.0, true),
            (f64::NAN, true),
        ] {
            assert_eq!(placed.is_due(now), is_due, "{now}");
        }
        placed.due_at = None;
        assert!(!placed.is_due(9999.0));
    }

    #[test]
    fn items_get_old_even_if_the_clock_goes_back_a_lot() {
        let mut ground = Ground::default();
        let mut valuable = item(1);
        valuable.stack.amount = 100;
        ground.put(valuable, at(Position::HOLTBURG, 1000.0));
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
