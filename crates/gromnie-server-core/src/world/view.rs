//! Whether a client still knows about an object that it was told about.
//!
//! In dungeons, that depends on which rooms can be seen from which. Retail
//! servers sent an object when its room came into view, and again when that
//! happened after the client had dropped it. The client does that on its own, and
//! doesn't tell anyone. Everywhere else, and without the lists of rooms, what's
//! near is in view. Clients aren't left to drop these: they're told that an
//! object is gone when it's too far away.
//!
//! This only decides what clients are told about. It doesn't say whether there's
//! a wall in the way of a fight.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use super::{Presence, Sighting, World};
use crate::movement::Position;
use crate::rooms::Rooms;
use crate::store::{Store, StoreError};

/// How long an object can be out of view before it's sent again, in seconds.
///
/// It's when retail servers began to do that in the captures of January 2017: 1% of
/// the objects that came back a little earlier were sent again, and 73 to 94% of
/// those that came back later. The rest isn't explained, and the times are those of
/// the positions that players reported. Clients drop objects after 25 seconds, in
/// 2015 and according to ACE. One that still has an object only updates it.
const KEPT_FOR: f64 = 21.0;
/// How long to wait before reading the rooms of a landblock again if that failed,
/// in seconds.
const RETRY_AFTER: f64 = 30.0;

/// How many fixtures a client is told about at once, and how long until there can be
/// more, in seconds. A whole settlement can come into sight at the same time.
///
/// In the busiest of the 5 captures from January 2017 in which somebody came through
/// Evensong Settlement, retail sent 49 of its objects within 0.1 seconds, which were
/// 6.7 kB. This is about 6 kB.
const FIXTURES_AT_ONCE: usize = 45;
const PAUSE: f64 = 0.1;

/// What a client can know about an object that it was told about.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shown {
    /// Whether it was in view according to the lists of rooms, the last time that
    /// it was.
    by_rooms: bool,
    /// Since when it hasn't been in view.
    hidden_since: Option<f64>,
}

impl Shown {
    pub(super) fn is_forgotten(&self, now: f64) -> bool {
        // The clock may have been set back.
        let is_recent = |since: f64| (0.0..KEPT_FOR).contains(&(now - since));
        self.hidden_since.is_some_and(|since| !is_recent(since))
    }
}

/// What to do about an object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Outlook {
    /// Nothing, as it isn't in view.
    Unseen,
    /// Tell the client about it.
    New,
    /// The same, although it was told before.
    Again,
    /// Only tell it what changed.
    Known,
    /// Nothing for now, as the client has dropped it.
    Forgotten,
    /// Tell the client that it's gone.
    Gone,
}

/// Someone who looks around.
pub(super) struct Viewer {
    pub(super) here: Position,
    pub(super) now: f64,
    /// Those of the landblock, if they're known.
    rooms: Option<Arc<Rooms>>,
}

impl Viewer {
    /// Whether the lists say that something at `there` is in view. `None` if
    /// they don't matter.
    fn by_rooms(&self, there: &Position) -> Option<bool> {
        let rooms = self.rooms.as_ref()?;
        let ((block, from), (other, to)) = (self.here.room(), there.room());
        if block != other {
            // The lists only have rooms of the same landblock.
            return rooms.is_closed(from).then_some(false);
        }
        rooms.sees(from, to)
    }

    /// What to do about an object at `there`. `shown` is what the client knows
    /// about it, and is kept up to date.
    pub(super) fn look(&self, there: &Position, shown: &mut Option<Shown>) -> Outlook {
        let by_rooms = self.by_rooms(there);
        let is_near = self.here.can_see(there, shown.is_some());
        let in_view = by_rooms.unwrap_or(is_near);
        let Some(before) = shown else {
            if !in_view {
                return Outlook::Unseen;
            }
            *shown = Some(Shown {
                by_rooms: by_rooms.is_some(),
                hidden_since: None,
            });
            return Outlook::New;
        };
        if in_view {
            // The client may have dropped what only seemed to be in view.
            let is_uncertain = by_rooms.is_some() && !before.by_rooms;
            let again = is_uncertain || before.is_forgotten(self.now);
            // Nothing is shown from as far away as it stays in sight. The client may
            // still have it.
            if again && by_rooms.is_none() && !self.here.can_see(there, false) {
                *shown = None;
                return Outlook::Gone;
            }
            *before = Shown {
                by_rooms: by_rooms.is_some(),
                hidden_since: None,
            };
            return if again {
                Outlook::Again
            } else {
                Outlook::Known
            };
        }
        if !is_near {
            *shown = None;
            return Outlook::Gone;
        }
        before.hidden_since.get_or_insert(self.now);
        match before.is_forgotten(self.now) {
            true => Outlook::Forgotten,
            false => Outlook::Known,
        }
    }

    /// The same for an object that never changes, among those that the client was
    /// told about, by their IDs.
    pub(super) fn look_at(
        &self,
        id: u32,
        there: &Position,
        seen: &mut BTreeMap<u32, Shown>,
        appeared: impl FnOnce() -> Sighting,
    ) -> Option<Sighting> {
        let mut shown = seen.remove(&id);
        let outlook = self.look(there, &mut shown);
        seen.extend(shown.map(|shown| (id, shown)));
        match outlook {
            Outlook::New | Outlook::Again => Some(appeared()),
            Outlook::Gone => Some(Sighting::Left(id)),
            Outlook::Unseen | Outlook::Known | Outlook::Forgotten => None,
        }
    }
}

/// Spreads the fixtures that come into sight, so that a client doesn't get too many at
/// once. Nothing else has to wait: not what moves, and not those who are there.
#[derive(Debug, Default)]
pub(super) struct Pace {
    /// How many can still come before `more_at`.
    left: usize,
    more_at: f64,
    /// Whether some are left out until then.
    is_waiting: bool,
}

impl Pace {
    /// Those of `new` that the client can be told about now: the nearest ones. Each comes
    /// with how far away it is.
    pub(super) fn admit<T>(&mut self, now: f64, mut new: Vec<(f64, T)>) -> Vec<T> {
        if self.time_left(now).is_zero() {
            self.left = FIXTURES_AT_ONCE;
            self.more_at = now + PAUSE;
        }
        // Those that are as far away as each other keep their order.
        new.sort_by(|(one, _), (other, _)| one.total_cmp(other));
        self.is_waiting = new.len() > self.left;
        new.truncate(self.left);
        self.left -= new.len();
        new.into_iter().map(|(_, it)| it).collect()
    }

    /// Nothing waits anymore.
    pub(super) fn stop(&mut self) {
        self.is_waiting = false;
    }

    /// How long until the client can be told about more, if there are any.
    pub(super) fn wakes_in(&self, now: f64) -> Option<Duration> {
        self.is_waiting.then(|| self.time_left(now))
    }

    fn time_left(&self, now: f64) -> Duration {
        // A clock in seconds only has so many digits.
        const ROUNDING: f64 = 1e-3;
        let left = self.more_at - now;
        // If it's more, someone set the clock back.
        let is_possible = (0.0..=PAUSE + ROUNDING).contains(&left);
        Duration::from_secs_f64(if is_possible { left } else { 0.0 })
    }
}

/// The rooms of a landblock, from when someone went into one of them.
#[derive(Default)]
struct Block {
    /// `None` if nobody imported any.
    rooms: OnceLock<Option<Arc<Rooms>>>,
    /// When reading them failed. Whoever reads them holds this.
    failed_at: tokio::sync::Mutex<Option<f64>>,
}

/// The rooms that the world has read. It keeps them: those of all landblocks are
/// about 20 MB in the store.
#[derive(Default)]
pub(super) struct Blocks(Mutex<HashMap<u16, Arc<Block>>>);

impl Blocks {
    fn block(&self, number: u16) -> Arc<Block> {
        let mut blocks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        blocks.entry(number).or_default().clone()
    }

    fn rooms(&self, number: u16) -> Option<Arc<Rooms>> {
        let blocks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        blocks.get(&number)?.rooms.get()?.clone()
    }
}

impl World {
    /// Someone at `here`, who looks around at `now`.
    pub(super) fn viewer(&self, here: Position, now: f64) -> Viewer {
        let rooms = self.blocks.rooms(here.room().0);
        Viewer { here, now, rooms }
    }

    /// Read the rooms of a landblock, unless that was done before or failed a moment
    /// ago. Those who come at the same time wait for the same read.
    pub(super) async fn load_rooms(
        &self,
        store: &dyn Store,
        number: u16,
        now: f64,
    ) -> Result<(), StoreError> {
        let block = self.blocks.block(number);
        if block.rooms.get().is_some() {
            return Ok(());
        }
        let mut failed_at = block.failed_at.lock().await;
        let waits = failed_at.is_some_and(|at| (0.0..RETRY_AFTER).contains(&(now - at)));
        // Someone else may have read them in the meantime.
        if waits || block.rooms.get().is_some() {
            return Ok(());
        }
        match store.rooms(number).await {
            Ok(rooms) => {
                block.rooms.get_or_init(|| rooms.map(Arc::new));
                Ok(())
            }
            Err(err) => {
                *failed_at = Some(now);
                Err(err)
            }
        }
    }
}

impl Presence {
    /// Have the world know the rooms around the character, if it's in one. Do this
    /// before the client is told what it sees there. Returns the landblock if that
    /// fails, and players see what's near.
    pub(crate) async fn load_rooms(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), (u16, StoreError)> {
        let place = self.position().filter(Position::is_indoors);
        let Some((block, _)) = place.map(|place| place.room()) else {
            return Ok(());
        };
        let loaded = self.world.load_rooms(store, block, now).await;
        loaded.map_err(|err| (block, err))
    }
}
