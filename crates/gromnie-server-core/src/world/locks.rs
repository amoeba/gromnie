//! The locks of doors and chests, for those who pick them. See `chests` for keys.

use asheron_rs::enums::{Sound, WeenieError};

use super::fights::Fight;
use super::healing::STAMINA;
use super::{Presence, State};
use crate::experience::VITALS_COUNT;
use crate::fixtures::{Fixture, Kind};

/// A lock that someone can try to pick now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lock {
    /// How hard that is.
    pub(crate) resistance: u32,
    pub(crate) is_locked: bool,
}

impl State {
    /// Let everyone else near hear that this is locked. The client of whoever tried to open it
    /// is told by its connection, in order with the rest.
    pub(super) fn show_locked(&mut self, character: u32, fixture: &Fixture) {
        let sound = Sound::OpenFailDueToLock;
        let by = fixture.id;
        self.show_fight(
            &fixture.position,
            Some(character),
            &Fight::Sound { by, sound },
        );
    }
}

impl Presence {
    /// The lock of this, or why nobody can pick it now. Those reasons are in the captures, and
    /// their order is ACE's (`Lock.cs`).
    pub(crate) fn lock_of(&self, id: u32) -> Result<Lock, WeenieError> {
        let state = self.world().ok_or(WeenieError::ActionCancelled)?;
        let session = state.sessions.get(&self.character);
        let here = session.map(|session| *session.body.position());
        let fixture = here.and_then(|here| self.fixture_in_sight(&here, id));
        let lock = fixture.and_then(|it| Some((it.lock()?, it)));
        let (resistance, fixture) = lock.ok_or(WeenieError::YouCannotLockOrUnlockThat)?;
        let door = state.doors.of(&fixture, &state.chests);
        if door.is_open || state.opened.has(id) {
            return Err(WeenieError::YouCannotLockWhatIsOpen);
        }
        Ok(Lock {
            resistance,
            is_locked: door.is_locked,
        })
    }

    /// The vitals that the character has after something that takes this much stamina, or as
    /// much as there is.
    pub(crate) fn vitals_without(&self, stamina: u32) -> Option<[u32; VITALS_COUNT]> {
        let mut vitals = self.vitals()?;
        vitals[STAMINA] = vitals[STAMINA].saturating_sub(stamina);
        Some(vitals)
    }

    /// Take this much stamina from the character.
    pub(crate) fn tire(&self, now: f64, stamina: u32) {
        if let Some(mut state) = self.world() {
            state.spend(now, self.character, STAMINA, stamina);
        }
    }

    /// The character used a lockpick on this. `is_locked` is how that leaves the lock, or `None`
    /// if it failed. Returns what everyone near hears, and from whom: the character's own client
    /// is told by its connection.
    pub(crate) fn pick(&self, now: f64, id: u32, is_locked: Option<bool>) -> (u32, Sound) {
        let (by, sound) = match is_locked {
            Some(_) => (self.character, Sound::Lockpicking),
            None => (id, Sound::PicklockFail),
        };
        // Even if another connection plays the character now
        let mut state = self.world.lock();
        if let Some(fixture) = self.world.fixture(id) {
            if let Some(is_locked) = is_locked {
                match fixture.kind {
                    Kind::Door => {
                        state.doors.set_lock(id, is_locked);
                        state.tell_near([fixture.position; 2], None);
                    }
                    _ => state.pick_chest(now, self.character, id, is_locked),
                }
            }
            let heard = Fight::Sound {
                by,
                sound: sound.clone(),
            };
            state.show_fight(&fixture.position, Some(self.character), &heard);
        }
        (by, sound)
    }
}
