//! The locks of doors and chests, for those who pick them or cast spells on them. See `chests` for
//! keys.

use std::collections::BTreeMap;

use asheron_rs::enums::{Sound, WeenieError};

use super::enchantments::clock;
use super::fights::Fight;
use super::healing::STAMINA;
use super::{Presence, State, World};
use crate::enchantments::{Enchantment, Enchantments, Standing};
use crate::experience::VITALS_COUNT;
use crate::fixtures::{Fixture, Kind};
use crate::spells::SpellRecord;

/// A lock that someone can try to pick now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lock {
    /// How hard that is.
    pub(crate) resistance: u32,
    pub(crate) is_locked: bool,
}

/// The spells on doors and chests, by ID. They're gone after a restart, like everything else about
/// how these are.
#[derive(Default)]
pub(super) struct LockSpells(BTreeMap<u32, Enchantments>);

impl LockSpells {
    /// Put a spell on this that `caster` cast. Returns how that gets along with the others.
    pub(super) fn enchant(
        &mut self,
        now: f64,
        id: u32,
        spell: &SpellRecord,
        caster: u32,
    ) -> Standing {
        self.0.retain(|_, spells| {
            *spells = spells.at(clock(now));
            spells.spells().next().is_some()
        });
        // It never ends too early.
        let new = Enchantment::cast(spell, caster, clock(now.ceil()));
        self.0.entry(id).or_default().add_to_thing(new)
    }

    /// How hard it is to pick the lock of this now. `None` if it has none.
    fn resistance(&self, now: f64, fixture: &Fixture) -> Option<u32> {
        let resistance = fixture.lock()?;
        let spells = self.0.get(&fixture.id);
        Some(spells.map_or(resistance, |it| it.at(clock(now)).lock(resistance)))
    }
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
    pub(crate) fn lock_of(&self, now: f64, id: u32) -> Result<Lock, WeenieError> {
        let state = self.world().ok_or(WeenieError::ActionCancelled)?;
        let session = state.sessions.get(&self.character);
        let here = session.map(|session| *session.body.position());
        let fixture = here.and_then(|here| self.fixture_in_sight(&here, id));
        let lock = fixture.and_then(|it| Some((state.lock_spells.resistance(now, &it)?, it)));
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

    /// How hard it is to pick the lock of this now. `None` if it has none.
    pub(crate) fn resistance_of(&self, now: f64, fixture: &Fixture) -> Option<u32> {
        self.world()?.lock_spells.resistance(now, fixture)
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
}

impl World {
    /// The character used a lockpick on this. `is_locked` is how that leaves the lock, or `None`
    /// if it failed. Returns what everyone near hears, and from whom: the character's own client
    /// is told by its connection.
    pub(crate) fn pick(
        &self,
        now: f64,
        character: u32,
        id: u32,
        is_locked: Option<bool>,
    ) -> (u32, Sound) {
        let (by, sound) = match is_locked {
            Some(_) => (character, Sound::Lockpicking),
            None => (id, Sound::PicklockFail),
        };
        let mut state = self.lock();
        if let Some(fixture) = self.fixture(id) {
            if let Some(is_locked) = is_locked {
                match fixture.kind {
                    Kind::Door => {
                        state.doors.set_lock(id, is_locked);
                        state.tell_near([fixture.position; 2], None);
                    }
                    _ => state.pick_chest(now, character, id, is_locked),
                }
            }
            let heard = Fight::Sound {
                by,
                sound: sound.clone(),
            };
            state.show_fight(&fixture.position, Some(character), &heard);
        }
        (by, sound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spells::temporary;

    #[test]
    fn a_stronger_spell_surpasses_one_that_is_cast_again() {
        const WEAKEN_LOCK: u16 = 1581;
        const WEAKEN_LOCK_VI: u16 = 1586;
        let spell = |id| temporary().into_iter().find(|it| it.id == id).unwrap();
        let [weaken, stronger] = [WEAKEN_LOCK, WEAKEN_LOCK_VI].map(spell);
        let mut spells = LockSpells::default();
        let casts = [&weaken, &stronger, &weaken, &stronger];
        let standings = casts.map(|it| spells.enchant(0.0, 1, it, 9));
        let expected = [
            Standing::Alone,
            Standing::Surpasses(WEAKEN_LOCK),
            Standing::SurpassedBy(WEAKEN_LOCK_VI),
            Standing::Refreshes,
        ];
        assert_eq!(standings, expected);
        assert_eq!(spells.0[&1].spells().count(), 2);
    }

    #[test]
    fn spells_that_ran_out_are_forgotten() {
        let spell = |id| temporary().into_iter().find(|it| it.id == id).unwrap();
        let [weaken, strengthen] = [1581, 1575].map(spell);
        let mut spells = LockSpells::default();
        spells.enchant(0.5, 1, &weaken, 9);
        spells.enchant(0.5, 2, &strengthen, 9);
        assert_eq!(spells.enchant(50.0, 1, &weaken, 9), Standing::Refreshes);
        assert_eq!(spells.0.len(), 2);
        assert_eq!(spells.enchant(200.0, 3, &weaken, 9), Standing::Alone);
        assert_eq!(spells.0.keys().copied().collect::<Vec<_>>(), [2, 3]);
        // Someone set the clock back.
        assert_eq!(spells.enchant(100.0, 3, &weaken, 8), Standing::Alone);
    }
}
