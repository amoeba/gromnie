//! Who owns which house, as players see it, and when its rent is due.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use super::{News, Presence, State, World};
use crate::fixtures::Kind;
use crate::movement::{Correction, Position};
use crate::ownership::{OwnedHouse, PERIOD, Rent};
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
    /// The same, but also counting changes that nobody sees, such as paid rent.
    version: u32,
}

/// What an owner is told once a period is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RentNews {
    /// The rent was paid. The next period started then, in seconds.
    Collected { next: u32 },
    /// It wasn't, and the house is gone.
    Lost,
}

/// The houses that somebody owns, or did since the world started, by number.
#[derive(Default)]
pub(super) struct Homes {
    known: HashMap<u32, Tenancy>,
    /// Whether the store may know other owners or payments, as its answer to a change was lost.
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
        tenancy.version = tenancy.version.wrapping_add(1);
    }

    /// The same owner as before, but something about the rent changed.
    fn set_rent(&mut self, house: &OwnedHouse) {
        if let Some(tenancy) = self.known.get_mut(&house.house)
            && let Some(home) = &mut tenancy.home
        {
            Arc::make_mut(home).house = house.clone();
            tenancy.version = tenancy.version.wrapping_add(1);
        }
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
        let tenancy = Tenancy {
            home: Some(home.clone()),
            ..Tenancy::default()
        };
        homes.known.insert(home.house.house, tenancy);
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
            let house_of = |home: &Option<Arc<Home>>| home.as_ref().map(|it| it.house.clone());
            let (stored, now_known) = (house_of(&home), house_of(&known.home));
            if stored == now_known {
                continue;
            }
            // What was read is older than a change since then.
            if before.get(&house).map_or(0, |it| it.version) != known.version {
                state.homes.doubted = true;
                continue;
            }
            match home {
                Some(home) if now_known.is_some_and(|it| it.owner == home.house.owner) => {
                    state.homes.set_rent(&home.house);
                }
                Some(home) => drop(self.sell(&mut state, now, Home::clone(&home))),
                None => self.change_home(&mut state, house, None),
            }
        }
        Ok(())
    }

    /// Some of this rent was paid, or the next period started. Call this once it's stored.
    /// If the world knows something newer already, this does nothing.
    pub(crate) fn set_rent(&self, before: &Rent, since: u32, paid: u32) {
        let mut state = self.lock();
        let home = state.homes.get(Some(before.house)).home;
        if let Some(home) = home.filter(|home| home.house.rent() == *before) {
            state.homes.set_rent(&OwnedHouse {
                rent_since: since,
                rent_paid: paid,
                ..home.house.clone()
            });
        }
    }

    /// The rent of all houses whose period is over, and whether it's paid.
    fn due_rents(&self, now: u32) -> Vec<(Rent, bool)> {
        let homes: Vec<Rent> = self.lock().homes.all().map(|it| it.house.rent()).collect();
        let due = homes.into_iter();
        let due = due.filter(|rent| rent.since.saturating_add(PERIOD) <= now);
        let due = due.filter_map(|rent| match &self.crystal_of(rent.house)?.kind {
            Kind::Crystal(offer) => Some((rent, rent.paid >= offer.rent.amount)),
            _ => None,
        });
        due.collect()
    }

    /// Collect the rent of the houses whose period is over, or take them away if it isn't
    /// paid. That also counts for the time when no server was running: a house can be
    /// gone although the period before the last was paid. Returns the rent of those that
    /// are gone.
    pub(crate) async fn settle_rents(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<Vec<Rent>, StoreError> {
        self.refresh_homes(store, now).await?;
        let mut lost = Vec::new();
        // The first time collects, the second time takes the same house away. Whatever
        // someone else changed meanwhile waits for the next time.
        for _ in 0..2 {
            for (rent, is_paid) in self.due_rents(now as u32) {
                if is_paid {
                    let next = rent.since.saturating_add(PERIOD);
                    let collected = store.collect_rent(&rent, next).await;
                    if collected.inspect_err(|_| self.doubt_homes())? {
                        self.set_rent(&rent, next, 0);
                        self.tell_owner(rent.owner, RentNews::Collected { next });
                        continue;
                    }
                } else {
                    let is_here = self.lock().sessions.contains_key(&rent.owner);
                    let taken = store.lose_house(&rent, !is_here).await;
                    if taken.inspect_err(|_| self.doubt_homes())? {
                        self.forget_owners(&[rent.owner]);
                        self.tell_owner(rent.owner, RentNews::Lost);
                        lost.push(rent);
                        continue;
                    }
                }
                self.doubt_homes();
            }
            self.refresh_homes(store, now).await?;
        }
        Ok(lost)
    }

    fn tell_owner(&self, owner: u32, news: RentNews) {
        if let Some(session) = self.lock().sessions.get_mut(&owner)
            && session.mailbox.try_send(News::Rent(news)).is_err()
        {
            session.behind = true;
        }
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
