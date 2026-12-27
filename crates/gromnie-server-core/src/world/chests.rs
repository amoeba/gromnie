//! Chests that players unlock with a key, and then look into: see `containers`.
//!
//! In the captures, the chest in Holtburg locked again whenever somebody closed it, and
//! had everything in it again the next time.
//!
//! How they are is only in memory: after a restart, all of them are locked. What's in one
//! is stored when someone opens it for the first time after it was locked.

use std::collections::BTreeMap;
use std::sync::Arc;

use asheron_rs::enums::WeenieError;

use super::containers::{Container, Opening};
use super::fixtures::Door;
use super::{Presence, State};
use crate::chests::Chest;
use crate::fixtures::{Fixture, Kind};
use crate::items::NewItem;

/// For how many seconds only whoever unlocked a chest can open it. It's ACE's
/// `unlocker_window` (`Chest.cs`), and not in the captures.
const KEPT_FOR: f64 = 10.0;

struct Placed {
    fixture: Arc<Fixture>,
    /// Who unlocked it, and when. `None` if it's locked.
    unlocked: Option<(u32, f64)>,
    is_open: bool,
    /// How often it was opened or closed.
    moves: u16,
    /// How often it was locked or unlocked.
    turns: u16,
    /// Whether the store has what's in it. If not, it can have something of what was in it
    /// before.
    is_filled: bool,
}

impl Placed {
    fn chest(&self) -> Option<&Chest> {
        match &self.fixture.kind {
            Kind::Chest(chest) => Some(chest),
            _ => None,
        }
    }

    fn turn(&mut self, unlocked: Option<(u32, f64)>) {
        self.unlocked = unlocked;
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
                is_filled: false,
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
            is_locked: placed.unlocked.is_none(),
            turns: placed.turns,
        })
    }

    pub(super) fn container(&self, id: u32) -> Option<Container> {
        let fixture = &self.0.get(&id)?.fixture;
        Some(Container {
            name: fixture.name.clone(),
            position: fixture.position,
            radius: fixture.kind.use_radius()?,
        })
    }

    pub(super) fn may_open(&self, now: f64, character: u32, id: u32) -> Result<(), Opening> {
        let Some(placed) = self.0.get(&id) else {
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

    /// What it should have, unless the store has it already.
    pub(super) fn unstored(&self, id: u32) -> Option<Vec<NewItem>> {
        let placed = self.0.get(&id).filter(|it| !it.is_filled)?;
        Some(placed.chest()?.contents.clone())
    }

    pub(super) fn has_stored(&mut self, id: u32) {
        if let Some(placed) = self.0.get_mut(&id) {
            placed.is_filled = true;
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
                chest.is_filled = false;
                chest.turn(None);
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
        let Some(placed) = state.chests.0.get(&id).filter(|_| seen.is_some()) else {
            return Some(WeenieError::YouCannotLockOrUnlockThat);
        };
        if placed.is_open || state.opened.has(id) {
            Some(WeenieError::YouCannotLockWhatIsOpen)
        } else if !placed.chest().is_some_and(|chest| chest.opens_with(key)) {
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
        state.change_chest(id, |chest| chest.turn(Some((by, now))));
    }
}
