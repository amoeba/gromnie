//! Chests that players look into: see `containers`. Some have to be unlocked with a key or a
//! lockpick first (see `locks` for that), and in those in houses, players keep their things.
//!
//! In the captures, the chest in Holtburg locked again whenever somebody closed it, and
//! had everything in it again the next time.
//!
//! Those without a lock fill up with random treasure. In the captures:
//! - One that nobody took anything from still had the same things up to a week later.
//! - Once something was taken, there was more at some later time. The new things came first, and
//!   what was left was still there behind them.
//! - Three of them had more at most 158, 417 and 690 seconds after someone took something,
//!   and others had nothing new after 280, 429 and 533 seconds.
//!
//! So it isn't a fixed time after that. It fits a clock that each chest has, which goes round
//! every 600 seconds, as `RegenerationInterval` is in ACE World. That's a conclusion: no
//! capture shows the clock. Here, it's the same clock for all chests. ACE does it differently,
//! see `docs/server/ace-differences.md`.
//!
//! How they are is only in memory: after a restart, all with a lock are locked. What's in one
//! is stored when someone opens it for the first time after it was locked, or after it was time
//! for more. After a restart, those without a lock keep what they have, and get something new if
//! they're empty.

use std::collections::BTreeMap;
use std::sync::Arc;

use asheron_rs::enums::WeenieError;

use super::containers::{Container, Filling, Opening};
use super::examine::roll;
use super::fixtures::Door;
use super::{Presence, State};
use crate::chests::{Capacity, Chest, Treasure};
use crate::fixtures::{Fixture, Kind};

/// For how many seconds only whoever unlocked a chest can open it. It's ACE's
/// `unlocker_window` (`Chest.cs`), and not in the captures.
const KEPT_FOR: f64 = 10.0;

struct Placed {
    fixture: Arc<Fixture>,
    /// Who unlocked it, and when. `None` if it's locked. Those in houses never are.
    unlocked: Option<(u32, f64)>,
    is_open: bool,
    /// How often it was opened or closed.
    moves: u16,
    /// How often it was locked or unlocked.
    turns: u16,
    /// `Door::has_key`
    has_key: bool,
    /// Whether the store has what's in it. If not, it can have something of what was in it
    /// before.
    is_filled: bool,
    /// If it fills up again: when something was taken for the first time since it did, when
    /// someone saw it empty, or when it was time for more and it got nothing.
    less_since: Option<f64>,
}

impl Placed {
    /// `None` if it's in a house.
    fn treasure(&self) -> Option<&Treasure> {
        match &self.fixture.kind {
            Kind::Chest(chest) => chest.treasure(),
            _ => None,
        }
    }

    fn turn(&mut self, unlocked: Option<(u32, f64)>, has_key: bool) {
        self.unlocked = unlocked;
        self.has_key = has_key;
        self.turns = self.turns.wrapping_add(1);
    }
}

/// All chests, by ID.
#[derive(Default)]
pub(super) struct Chests(BTreeMap<u32, Placed>);

impl Chests {
    pub(super) fn new<'a>(fixtures: impl Iterator<Item = &'a Arc<Fixture>>) -> Self {
        let chests = fixtures.filter(|it| matches!(it.kind, Kind::Chest(_)));
        let placed = chests.map(|fixture| {
            let placed = Placed {
                fixture: fixture.clone(),
                unlocked: None,
                is_open: false,
                moves: 0,
                turns: 0,
                has_key: false,
                is_filled: false,
                less_since: None,
            };
            (fixture.id, placed)
        });
        Self(placed.collect())
    }

    pub(super) fn get(&self, id: u32) -> Option<Door> {
        let placed = self.0.get(&id)?;
        Some(Door {
            is_open: placed.is_open,
            moves: placed.moves,
            is_locked: placed.treasure().is_some() && placed.unlocked.is_none(),
            turns: placed.turns,
            has_key: placed.has_key,
        })
    }

    pub(super) fn container(&self, id: u32) -> Option<Container> {
        let fixture = &self.0.get(&id)?.fixture;
        Some(Container {
            name: fixture.name.clone(),
            position: fixture.position,
            radius: fixture.kind.use_radius()?,
            width: Some(fixture.chest_width()),
        })
    }

    /// The house that a chest is in, if players keep their things in it, or `None` within
    /// that if it isn't in one.
    pub(super) fn storage(&self, id: u32) -> Option<(Option<u32>, Capacity)> {
        match &self.0.get(&id)?.fixture.kind {
            Kind::Chest(chest @ Chest::Storage { house }) => Some((*house, chest.capacity())),
            _ => None,
        }
    }

    /// Whether it's a chest with something for players to take, and not one for their things.
    pub(super) fn has_loot(&self, id: u32) -> bool {
        self.0.contains_key(&id) && self.storage(id).is_none()
    }

    /// Whether its lock lets them.
    pub(super) fn may_open(&self, now: f64, character: u32, id: u32) -> Result<(), Opening> {
        let placed = self.0.get(&id).filter(|it| it.treasure().is_some());
        let Some(placed) = placed else {
            return Ok(());
        };
        let name = &placed.fixture.name;
        match placed.unlocked {
            None => Err(Opening::Locked(format!("The {name} is locked!"))),
            Some((by, at)) if by != character && (0.0..KEPT_FOR).contains(&(now - at)) => {
                Err(Opening::in_use(name))
            }
            Some(_) => Ok(()),
        }
    }

    /// What it should get, unless the store has it already. What's in a house is always
    /// only in the store.
    pub(super) fn unstored(&mut self, now: f64, id: u32) -> Option<Filling> {
        let placed = self.0.get_mut(&id)?;
        let Kind::Chest(chest) = &placed.fixture.kind else {
            return None;
        };
        match chest {
            Chest::Treasure(treasure) if !placed.is_filled => {
                Some(Filling::Instead(treasure.contents.clone()))
            }
            Chest::Refilling(refill) if !placed.is_filled => {
                Some(Filling::IfEmpty(refill.roll(roll)))
            }
            Chest::Refilling(refill) => {
                if !refill.is_due(placed.less_since?, now) {
                    return None;
                }
                let items = refill.roll(roll);
                if items.is_empty() {
                    // It has another chance the next time.
                    placed.less_since = Some(now);
                    return None;
                }
                Some(Filling::More(items, chest.capacity()))
            }
            Chest::Treasure(_) | Chest::Storage { .. } => None,
        }
    }

    pub(super) fn has_stored(&mut self, id: u32) {
        if let Some(placed) = self.0.get_mut(&id) {
            placed.is_filled = true;
            placed.less_since = None;
        }
    }

    /// Something was taken out of it, if it's a chest, or it's empty.
    pub(super) fn has_less(&mut self, now: f64, id: u32) {
        if let Some(placed) = self.0.get_mut(&id) {
            placed.less_since.get_or_insert(now);
        }
    }
}

impl State {
    pub(super) fn set_chests(&mut self, chests: Chests) {
        self.chests = chests;
    }

    /// Change a chest, if this is one, and tell those near it.
    fn change_chest(&mut self, id: u32, change: impl FnOnce(&mut Placed)) {
        if let Some(placed) = self.chests.0.get_mut(&id) {
            change(placed);
            let place = placed.fixture.position;
            self.tell_near([place; 2], None);
        }
    }

    /// Someone picked its lock, and it's locked now, or not. If they unlocked it, it's theirs
    /// for a moment, as with a key.
    pub(super) fn pick_chest(&mut self, now: f64, by: u32, id: u32, is_locked: bool) {
        self.change_chest(id, |chest| {
            // It may have locked in the meantime, after someone looked into it.
            if chest.unlocked.is_none() != is_locked {
                chest.turn((!is_locked).then_some((by, now)), false);
            }
        });
    }

    /// Someone sees what's in it.
    pub(super) fn chest_opened(&mut self, id: u32) {
        self.change_chest(id, |chest| {
            chest.is_open = true;
            chest.moves = chest.moves.wrapping_add(1);
        });
    }

    /// Nobody looks into it anymore. If they never saw what's in it, it isn't locked yet.
    pub(super) fn chest_closed(&mut self, id: u32) {
        self.change_chest(id, |chest| {
            if chest.is_open {
                chest.is_open = false;
                chest.moves = chest.moves.wrapping_add(1);
                if chest.treasure().is_some() {
                    chest.is_filled = false;
                    chest.turn(None, false);
                }
            }
        });
    }
}

impl Presence {
    /// Why this key can't unlock that, if so. The reasons and their order are ACE's
    /// (`Lock.cs`): in the captures, all 23 keys worked.
    pub(crate) fn refuses_key(&self, id: u32, key: &str) -> Option<WeenieError> {
        let Some(state) = self.world() else {
            return Some(WeenieError::ActionCancelled);
        };
        let session = state.sessions.get(&self.character);
        let here = session.map(|session| *session.body.position());
        let seen = here.and_then(|here| self.fixture_in_sight(&here, id));
        let placed = state.chests.0.get(&id).filter(|_| seen.is_some());
        let placed = placed.and_then(|it| Some((it, it.treasure()?)));
        let Some((placed, treasure)) = placed else {
            return Some(WeenieError::YouCannotLockOrUnlockThat);
        };
        if placed.is_open || state.opened.has(id) {
            Some(WeenieError::YouCannotLockWhatIsOpen)
        } else if !treasure.opens_with(key) {
            Some(WeenieError::KeyDoesntFitThisLock)
        } else if placed.unlocked.is_some() {
            Some(WeenieError::LockAlreadyUnlocked)
        } else {
            None
        }
    }

    /// The player's key was used up for this.
    pub(crate) fn unlock(&self, now: f64, id: u32) {
        // Even if another connection plays the character now
        let by = self.character;
        let mut state = self.world.lock();
        state.change_chest(id, |chest| chest.turn(Some((by, now)), true));
    }
}

#[cfg(test)]
mod tests {
    use crate::store::MemoryStore;
    use crate::world::World;

    #[tokio::test]
    async fn a_chest_that_locked_while_someone_locked_it_stays_locked() {
        const SARCOPHAGUS: u32 = 0x701F_609B;
        let store = MemoryStore::new().with_fixtures(crate::fixtures::temporary());
        let world = World::new();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        world.load_portals(&store).await.unwrap();
        assert!(world.load_fixtures(&store).await.unwrap().is_empty());
        let mut state = world.lock();
        let lock = |state: &super::State| {
            let chest = state.chests.get(SARCOPHAGUS).unwrap();
            (chest.is_locked, chest.turns)
        };
        state.pick_chest(1.0, 1, SARCOPHAGUS, false);
        assert_eq!(lock(&state), (false, 1));
        // Someone looked into it in the meantime.
        state.chest_opened(SARCOPHAGUS);
        state.chest_closed(SARCOPHAGUS);
        assert_eq!(lock(&state), (true, 2));
        state.pick_chest(2.0, 1, SARCOPHAGUS, true);
        assert_eq!(lock(&state), (true, 2));
    }
}
