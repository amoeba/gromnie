//! Who owns which house, as players see it.

use std::collections::HashMap;
use std::sync::Arc;

use super::{Presence, State, World};
use crate::movement::Correction;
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

impl State {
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

    /// Someone bought or abandoned a house. Call this once it's stored.
    pub(crate) fn set_home(&self, house: u32, home: Option<Home>) {
        let mut state = self.lock();
        state.homes.set(house, home);
        for place in self.places_of(house) {
            state.tell_near([place; 2], None);
        }
    }

    /// The account of a house's owner has a character that it didn't have when the
    /// house was bought or loaded.
    pub(crate) fn add_resident(&self, account: &str, character: u32) {
        let home = self
            .home_of(account)
            .filter(|home| home.house.owner != character && !home.residents.contains(&character));
        if let Some(home) = home {
            let mut home = Home::clone(&home);
            home.residents.push(character);
            self.set_home(home.house.house, Some(home));
        }
    }

    /// Characters were removed for good. Their houses are free again.
    pub(crate) fn forget_owners(&self, removed: &[u32]) {
        let homes: Vec<_> = self.lock().homes.all().cloned().collect();
        for home in homes {
            if removed.contains(&home.house.owner) {
                self.set_home(home.house.house, None);
            }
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
