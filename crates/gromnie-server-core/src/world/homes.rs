//! Who owns which house, as players see it.

use std::collections::{BTreeSet, HashMap};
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
pub(super) struct Homes {
    known: HashMap<u32, Tenancy>,
    /// Whether the store may know other owners, as its answer to a change was lost.
    doubted: bool,
}

impl Homes {
    pub(super) fn get(&self, house: Option<u32>) -> Tenancy {
        let known = house.and_then(|house| self.known.get(&house));
        known.cloned().unwrap_or_default()
    }

    fn set(&mut self, house: u32, home: Option<Home>) {
        let tenancy = self.known.entry(house).or_default();
        tenancy.home = home.map(Arc::new);
        tenancy.changes = tenancy.changes.wrapping_add(1);
    }

    fn all(&self) -> impl Iterator<Item = &Arc<Home>> {
        self.known.values().filter_map(|it| it.home.as_ref())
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
        homes.known.insert(number, Tenancy { home, changes });
    }
    Ok(homes)
}

/// Someone has to leave a house.
pub(super) struct Eviction {
    /// Where they go.
    pub(super) exit: Position,
    home: Arc<Home>,
}

/// What the client of someone is told whom the server took somewhere else.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Displaced {
    /// The owner of the house that they had to leave, unless they died.
    pub(crate) evicted_by: Option<String>,
    pub(crate) correction: Correction,
}

impl State {
    /// Have someone leave a house.
    pub(super) fn evict(&mut self, now: f64, character: u32, order: Eviction) {
        let Some(correction) = self.teleport(now, character, order.exit) else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&character) {
            session.displaced = Some(Displaced {
                evicted_by: Some(order.home.house.owner_name.clone()),
                correction,
            });
        }
    }

    /// Start with these. Since they were read, an owner may have been removed, so they're
    /// compared with the store again when the next account logs in.
    pub(super) fn set_homes(&mut self, homes: Homes) {
        self.homes = homes;
        self.homes.doubted = true;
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
        self.sell(&mut self.lock(), now, home)
    }

    fn sell(&self, state: &mut State, now: f64, home: Home) -> Vec<String> {
        self.change_home(state, home.house.house, Some(home));
        let intruders = state.sessions.iter().filter_map(|(id, session)| {
            let order = self.eviction(state, &session.account, session.body.position())?;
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

    /// The store may know other owners than the world does: its answer to a change was
    /// lost. `refresh_homes` finds out.
    pub(crate) fn doubt_homes(&self) {
        self.lock().homes.doubted = true;
    }

    /// If there are doubts about who owns which house, have the world know what the
    /// store says.
    pub(crate) async fn refresh_homes(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        let before = {
            let homes = &mut self.lock().homes;
            if !std::mem::take(&mut homes.doubted) {
                return Ok(());
            }
            homes.known.clone()
        };
        let stored = load(store).await.inspect_err(|_| self.doubt_homes())?;
        let mut state = self.lock();
        let houses: BTreeSet<u32> = stored.known.keys().chain(before.keys()).copied().collect();
        for house in houses {
            let home = stored.get(Some(house)).home;
            let known = state.homes.get(Some(house));
            let owner = |home: &Option<Arc<Home>>| home.as_ref().map(|it| it.house.owner);
            if owner(&home) == owner(&known.home) {
                continue;
            }
            // What was read is older than a change since then.
            if before.get(&house).map_or(0, |it| it.changes) != known.changes {
                state.homes.doubted = true;
                continue;
            }
            match home {
                Some(home) => drop(self.sell(&mut state, now, Home::clone(&home))),
                None => self.change_home(&mut state, house, None),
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

    /// Someone else owns a house now, or nobody does, or others can go in.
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

    /// Characters were removed for good, or gave up their houses. Those are free again.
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
