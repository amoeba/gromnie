//! Permissions to loot someone else's corpse, for `connection::permits`.
//!
//! Whoever got one has it, until they've opened a corpse with it, an hour is over or they
//! log off. That and how many they can have is what the client's help says. They're only
//! in memory, so a restart ends them too, as it logs everyone off.

use std::collections::BTreeMap;

use super::{News, Presence, Session, State};
use crate::squelch::{self, Person};

/// How long one lasts, in seconds.
const LASTS: f64 = 3600.0;
/// How many someone can have.
const MAX_PERMITS: usize = 20;

struct Permit {
    /// Whose corpse it's for.
    name: String,
    until: f64,
}

/// The permissions that a player has, by the ID of the character who gave them.
#[derive(Default)]
pub(super) struct Permits(BTreeMap<u32, Permit>);

impl Permits {
    fn forget_old(&mut self, now: f64) {
        // If it's further ahead, the clock was set back.
        let is_left = |permit: &Permit| now < permit.until && permit.until <= now + LASTS;
        self.0.retain(|_, permit| is_left(permit));
    }

    fn take(&mut self, now: f64, owner: u32) -> bool {
        self.forget_old(now);
        self.0.remove(&owner).is_some()
    }
}

/// Why a player can't let someone loot their corpse, or stop letting them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoPermit {
    /// It's their own name.
    Own,
    Unavailable,
    /// The other one doesn't accept it. This is their name.
    Refused(String),
    /// The other one hasn't used the last one.
    Unused(String),
    /// The other one doesn't have one from this player.
    Without(String),
}

impl State {
    /// If someone let this character loot a corpse of theirs, and this is one, that's used
    /// up now. Returns whether they may open it.
    pub(super) fn use_permit(&mut self, now: f64, character: u32, corpse: u32) -> bool {
        let Some(owner) = self.corpses.can_be_shared_by(corpse) else {
            return false;
        };
        let session = self.sessions.get_mut(&character);
        let is_let = session.is_some_and(|session| session.permits.take(now, owner));
        if is_let {
            self.corpses.share(corpse, character);
        }
        is_let
    }

    /// Someone else who's in the world.
    fn someone_else(&mut self, character: u32, name: &str) -> Result<&mut Session, NoPermit> {
        let mut sessions = self.sessions.values_mut();
        let found = sessions.find(|it| it.avatar.name.eq_ignore_ascii_case(name.trim()));
        match found {
            Some(session) if session.avatar.id == character => Err(NoPermit::Own),
            Some(session) => Ok(session),
            None => Err(NoPermit::Unavailable),
        }
    }
}

impl Presence {
    /// Let someone loot a corpse of this player, who `reads` about it. Returns their name.
    pub(crate) fn permit(
        &self,
        now: f64,
        name: &str,
        reads: impl FnOnce(&str) -> String,
    ) -> Result<String, NoPermit> {
        let mut state = self.world().ok_or(NoPermit::Unavailable)?;
        let own = state.sessions.get(&self.character);
        let own = own.ok_or(NoPermit::Unavailable)?;
        let (own_name, account) = (own.avatar.name.clone(), own.account.clone());
        let other = state.someone_else(self.character, name)?;
        let name = other.avatar.name.clone();
        let person = Person {
            id: self.character,
            name: &own_name,
            account: &account,
        };
        if !other.accepts_permits || other.blocks(person, squelch::TELL) {
            return Err(NoPermit::Refused(name));
        }
        other.permits.forget_old(now);
        if other.permits.0.contains_key(&self.character) {
            return Err(NoPermit::Unused(name));
        }
        if other.permits.0.len() >= MAX_PERMITS {
            return Err(NoPermit::Refused(name));
        }
        if !other.chat(News::Permit(reads(&own_name))) {
            return Err(NoPermit::Unavailable);
        }
        let permit = Permit {
            name: own_name,
            until: now + LASTS,
        };
        other.permits.0.insert(self.character, permit);
        Ok(name)
    }

    /// Don't let someone loot a corpse of this player anymore. They `read` about it.
    /// Returns their name.
    pub(crate) fn revoke_permit(
        &self,
        now: f64,
        name: &str,
        reads: impl FnOnce(&str) -> String,
    ) -> Result<String, NoPermit> {
        let mut state = self.world().ok_or(NoPermit::Unavailable)?;
        let own = state.sessions.get(&self.character);
        let own_name = own.ok_or(NoPermit::Unavailable)?.avatar.name.clone();
        let other = state.someone_else(self.character, name)?;
        let name = other.avatar.name.clone();
        if !other.permits.take(now, self.character) {
            return Err(NoPermit::Without(name));
        }
        other.chat(News::Permit(reads(&own_name)));
        Ok(name)
    }

    /// Whose corpses this player may loot.
    pub(crate) fn permits(&self, now: f64) -> Vec<String> {
        self.with_permits(now, |permits| {
            permits.0.values().map(|it| it.name.clone()).collect()
        })
    }

    /// Give up all permissions. Returns whether there were any.
    pub(crate) fn clear_permits(&self, now: f64) -> bool {
        self.with_permits(now, |permits| !std::mem::take(&mut permits.0).is_empty())
    }

    /// Give up the permission from the player with this name. Returns how it's spelled.
    pub(crate) fn remove_permit(&self, now: f64, name: &str) -> Result<String, NoPermit> {
        let own = self.world().and_then(|state| {
            let session = state.sessions.get(&self.character)?;
            Some(session.avatar.name.eq_ignore_ascii_case(name))
        });
        if own == Some(true) {
            return Err(NoPermit::Own);
        }
        let removed = self.with_permits(now, |permits| {
            let mut all = permits.0.iter();
            let found = all.find(|(_, permit)| permit.name.eq_ignore_ascii_case(name));
            let owner = found.map(|(owner, _)| *owner)?;
            permits.0.remove(&owner).map(|permit| permit.name)
        });
        removed.ok_or_else(|| NoPermit::Without(name.into()))
    }

    fn with_permits<T: Default>(&self, now: f64, what: impl FnOnce(&mut Permits) -> T) -> T {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        session.map_or_else(T::default, |session| {
            session.permits.forget_old(now);
            what(&mut session.permits)
        })
    }

    /// Set whether others can let the player loot their corpses. Returns whether it was
    /// still theirs to change.
    pub(crate) fn accept_permits(&self, on: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        session
            .map(|session| session.accepts_permits = on)
            .is_some()
    }
}
