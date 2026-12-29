//! What eating and drinking does to a character, and who sees and hears it.

use asheron_rs::enums::{Sound, WeenieError};

use super::fights::Fight;
use super::healing::HEALTH;
use super::{Presence, Session, State};
use crate::emotes::Pose;
use crate::experience::VITALS_COUNT;
use crate::movement::{Position, Snapshot};

impl Session {
    /// How much this vital can go up, by `amount` at most.
    fn missing(&self, vital: usize, amount: u32) -> u32 {
        let traits = &self.details.traits;
        let missing = traits.max_vitals[vital].saturating_sub(traits.vitals[vital]);
        missing.min(amount)
    }

    /// What the spells on the character leave of this much of a vital from food or a potion: see
    /// `Enchantments::healed_by_food`.
    fn healed_by_food(&self, vital: usize, amount: u32) -> u32 {
        match vital {
            HEALTH => self.details.stats.enchantments.healed_by_food(amount),
            _ => amount,
        }
    }
}

impl State {
    /// Give a character this much of a vital back, up to the most that it can have.
    /// Health is 0, stamina 1 and mana 2. Its own client and its fellowship are told if
    /// that's more than nothing. Returns how much it is, or `None` if the character
    /// isn't in the world, or just died.
    pub(super) fn restore(
        &mut self,
        now: f64,
        character: u32,
        vital: usize,
        amount: u32,
    ) -> Option<u32> {
        let session = self.sessions.get(&character)?;
        let amount = match vital {
            HEALTH => session.details.stats.enchantments.healed(amount),
            _ => amount,
        };
        self.fill(now, character, vital, amount)
    }

    /// The same for what isn't healing, which nothing makes weaker.
    pub(super) fn fill(
        &mut self,
        now: f64,
        character: u32,
        vital: usize,
        amount: u32,
    ) -> Option<u32> {
        let session = self.sessions.get_mut(&character);
        let session = session.filter(|it| !it.is_falling())?;
        let gained = session.missing(vital, amount);
        if vital == 0 && gained > 0 {
            session.harm.heal(gained, session.missing(vital, u32::MAX));
        }
        let vitals = &mut session.details.traits.vitals;
        vitals[vital] += gained;
        let vitals = *vitals;
        if gained > 0 {
            // It waits its turn, as a monster can hit the character at the same time.
            session.tell_own(Fight::OwnVital(vital, vitals[vital]));
            let outbox = self.fellowships.set_vitals(now, character, vitals);
            self.deliver(outbox);
        }
        Some(gained)
    }
}

impl Presence {
    /// Get ready to eat. Someone who's ready to fight puts their hands down first,
    /// which everyone near sees, until `end_meal`. Returns whether that's so, or why
    /// they can't eat, or `None` if another connection plays the character now.
    pub(crate) fn start_meal(&self, now: f64) -> Option<Result<bool, WeenieError>> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let body = session.body.state();
        // Both as in ACE (`Food.ActOnUse`)
        if body.hidden || session.leaves_at.is_some() || session.is_falling() {
            return Some(Err(WeenieError::YoureTooBusy));
        }
        if body.jump.is_some() {
            return Some(Err(WeenieError::YouCantDoThatWhileInTheAir));
        }
        let stance = body.motion.stance;
        let fights = stance.fights();
        session.mode_after_meal = Some(stance.mode());
        if fights {
            session.rest();
            state.announce(self.character, now);
        }
        Some(Ok(fights))
    }

    /// Everyone near sees the character eat. Returns how it moves, for its own client.
    pub(crate) fn eat(&self, now: f64) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character);
        let session = session.filter(|it| !it.is_falling())?;
        let body = session.body.pose(Pose::EATING);
        state.announce(self.character, now);
        Some(body)
    }

    /// The vitals that the character would have after `restore`. `None` like there.
    pub(crate) fn vitals_with(&self, vital: usize, amount: u32) -> Option<[u32; VITALS_COUNT]> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character);
        let session = session.filter(|it| !it.is_falling())?;
        let mut vitals = session.details.traits.vitals;
        vitals[vital] += session.missing(vital, session.healed_by_food(vital, amount));
        Some(vitals)
    }

    /// Give the character this much of a vital back, from food or a potion: see `State::fill`.
    pub(crate) fn restore(&self, now: f64, vital: usize, amount: u32) -> Option<u32> {
        let mut state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let amount = session.healed_by_food(vital, amount);
        state.fill(now, self.character, vital, amount)
    }

    /// Let everyone else who's near hear a sound from the character, or near where it was.
    pub(crate) fn sound(&self, sound: Sound, was_at: Option<Position>) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get(&self.character)
        {
            let here = was_at.unwrap_or(*session.body.position());
            let by = self.character;
            state.show_fight(&here, Some(by), &Fight::Sound { by, sound });
        }
    }

    /// The meal is over. Whoever was ready to fight is again, unless the player wants
    /// something else by now. Returns whether they are.
    pub(crate) fn end_meal(&self, now: f64) -> bool {
        let Some(mut state) = self.world() else {
            return false;
        };
        let session = state.sessions.get_mut(&self.character);
        let session = session.filter(|session| session.leaves_at.is_none());
        let fights = session.is_some_and(|session| session.finish_meal(now));
        state.announce(self.character, now);
        fights
    }
}
