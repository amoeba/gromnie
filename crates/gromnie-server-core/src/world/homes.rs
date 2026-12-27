//! Who owns which house, as players see it.

use std::collections::HashMap;
use std::sync::Arc;

use super::{Presence, State, World};
use crate::movement::{Correction, Position};
use crate::ownership::OwnedHouse;
use crate::store::{Store, StoreError};

/// A house that somebody owns, and who may go in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Home {
    pub(crate) house: OwnedHouse,
    /// All characters of the owner's account, without the owner. They can go in, too.
    pub(crate) residents: Vec<u32>,
}

/// Who owns a house now, or that nobody does.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tenancy {
    pub(crate) home: Option<Arc<Home>>,
    /// How often that changed. Clients only follow what has a higher number than the
    /// last.
    pub(crate) changes: u16,
}

/// The houses that somebody owns, or did since the world started, by number.
#[derive(Default)]
pub(super) struct Homes(HashMap<u32, Tenancy>);

impl Homes {
    pub(super) fn get(&self, house: Option<u32>) -> Tenancy {
        let known = house.and_then(|house| self.0.get(&house));
        known.cloned().unwrap_or_default()
    }

    fn set(&mut self, house: u32, home: Option<Home>) {
        let tenancy = self.0.entry(house).or_default();
        tenancy.home = home.map(Arc::new);
        tenancy.changes = tenancy.changes.wrapping_add(1);
    }

    fn all(&self) -> impl Iterator<Item = &Arc<Home>> {
        self.0.values().filter_map(|it| it.home.as_ref())
    }
}

/// All houses that somebody owns, from the store.
pub(super) async fn load(store: &dyn Store) -> Result<Homes, StoreError> {
    let mut homes = Homes::default();
    for house in store.owned_houses().await? {
        let characters = store.list_characters(&house.account).await?;
        let others = characters.iter().map(|it| it.id);
        let residents = others.filter(|id| *id != house.owner).collect();
        let home = Arc::new(Home { house, residents });
        let changes = 0;
        let number = home.house.house;
        let home = Some(home);
        homes.0.insert(number, Tenancy { home, changes });
    }
    Ok(homes)
}

/// Someone has to leave a house.
pub(super) struct Eviction {
    /// Where they go.
    pub(super) exit: Position,
    home: Arc<Home>,
}

/// What the client of someone is told who had to leave a house.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Evicted {
    pub(crate) owner: String,
    pub(crate) correction: Correction,
}

impl State {
    /// Have someone leave a house.
    pub(super) fn evict(&mut self, now: f64, character: u32, order: Eviction) {
        let Some(correction) = self.teleport(now, character, order.exit) else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&character) {
            session.evicted = Some(Evicted {
                owner: order.home.house.owner_name.clone(),
                correction,
            });
        }
    }

    pub(super) fn set_homes(&mut self, homes: Homes) {
        self.homes = homes;
    }
}

impl World {
    /// The house of an account, if any of its characters owns one.
    pub(crate) fn home_of(&self, account: &str) -> Option<Arc<Home>> {
        let state = self.lock();
        let mut homes = state.homes.all();
        homes.find(|it| it.house.account == account).cloned()
    }

    /// Who owns this house.
    pub(crate) fn tenancy(&self, house: u32) -> Tenancy {
        self.lock().homes.get(Some(house))
    }

    /// Someone bought this house. Call this once it's stored. Everyone who isn't
    /// welcome anymore has to leave. Returns their names.
    pub(crate) fn sell_home(&self, now: f64, home: Home) -> Vec<String> {
        let mut state = self.lock();
        self.change_home(&mut state, home.house.house, Some(home));
        let intruders = state.sessions.iter().filter_map(|(id, session)| {
            let order = self.eviction(&state, &session.account, session.body.position())?;
            Some((*id, session.avatar.name.clone(), order))
        });
        let mut intruders: Vec<_> = intruders.collect();
        intruders.sort_unstable_by_key(|(id, ..)| *id);
        let names = intruders.into_iter().map(|(id, name, order)| {
            state.evict(now, id, order);
            name
        });
        names.collect()
    }

    /// Have the world know what the store says about who owns this house.
    pub(crate) async fn refresh_home(
        &self,
        store: &dyn Store,
        now: f64,
        house: u32,
    ) -> Result<(), StoreError> {
        let stored = load(store).await?.get(Some(house)).home;
        let known = self.tenancy(house).home;
        let owner = |home: &Option<Arc<Home>>| home.as_ref().map(|it| it.house.owner);
        if owner(&stored) != owner(&known) {
            match stored {
                Some(home) => drop(self.sell_home(now, Home::clone(&home))),
                None => self.set_home(house, None),
            }
        }
        Ok(())
    }

    /// Whether players of this account can't be at this place, as it belongs to
    /// someone's house. The retail client doesn't let them in either, and doesn't show
    /// them anything if they're there anyway.
    pub(super) fn eviction(&self, state: &State, account: &str, at: &Position) -> Option<Eviction> {
        let grounds = self.grounds_at(at.cell)?;
        let home = state.homes.get(Some(grounds.house)).home?;
        (home.house.account != account).then_some(Eviction {
            exit: grounds.exit,
            home,
        })
    }

    /// Someone else owns a house now, or nobody does, or others can go in. Call this
    /// once it's stored.
    pub(crate) fn set_home(&self, house: u32, home: Option<Home>) {
        self.change_home(&mut self.lock(), house, home);
    }

    fn change_home(&self, state: &mut State, house: u32, home: Option<Home>) {
        state.homes.set(house, home);
        for place in self.places_of(house) {
            state.tell_near([place; 2], None);
        }
    }

    /// The account of a house's owner has a character that it didn't have when the
    /// house was bought or loaded.
    pub(crate) fn add_resident(&self, account: &str, character: u32) {
        let mut state = self.lock();
        let is_new = |home: &Home| {
            home.house.account == account
                && home.house.owner != character
                && !home.residents.contains(&character)
        };
        let home = state.homes.all().find(|home| is_new(home));
        if let Some(mut home) = home.map(|home| Home::clone(home)) {
            home.residents.push(character);
            self.change_home(&mut state, home.house.house, Some(home));
        }
    }

    /// Characters were removed for good. Their houses are free again.
    pub(crate) fn forget_owners(&self, removed: &[u32]) {
        let mut state = self.lock();
        let homes = state.homes.all().map(|home| &home.house);
        let free = homes.filter(|house| removed.contains(&house.owner));
        let free: Vec<u32> = free.map(|house| house.house).collect();
        for house in free {
            self.change_home(&mut state, house, None);
        }
    }
}

impl Presence {
    /// Take the character to the crystal of this house. Returns what to tell the
    /// client, or nothing if there's no such crystal.
    pub(crate) fn recall_to_house(&self, now: f64, house: u32) -> Option<Correction> {
        let crystal = self.world.crystal_of(house)?;
        self.world()?
            .teleport(now, self.character, crystal.position)
    }
}
