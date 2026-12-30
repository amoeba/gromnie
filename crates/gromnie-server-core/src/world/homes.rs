//! Who owns which house, as players see it, and when its rent is due.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use asheron_rs::enums::HouseType;

use super::{News, State, World};
use crate::fixtures::Kind;
use crate::movement::{Correction, Position};
use crate::ownership::{Access, OwnedHouse, PERIOD, Rent};
use crate::store::{Store, StoreError};

/// A house that somebody owns, and who may go in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Home {
    pub(crate) house: OwnedHouse,
    /// All characters of the owner's account, without the owner. They can go in, too.
    pub(crate) residents: Vec<u32>,
}

impl Home {
    /// Whether a character of this account can go in. The client decides the same from
    /// `connection::fixtures::restrictions`, and both have to agree: it doesn't show
    /// anything to those who are where they can't be.
    fn admits(&self, account: &str, character: u32) -> bool {
        let access = &self.house.access;
        self.house.account == account || access.is_open || access.guests.contains_key(&character)
    }

    /// Whether they can use the chest, too. As in ACE, an open house doesn't let them.
    pub(super) fn shares_storage(&self, account: &str, character: u32) -> bool {
        self.house.account == account || self.house.access.storage.contains(&character)
    }
}

/// Who owns a house now, or that nobody does.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tenancy {
    pub(crate) home: Option<Arc<Home>>,
    /// How often that changed. Clients only follow what has a higher number than the
    /// last.
    pub(crate) changes: u16,
    /// The same, but only counting other owners.
    pub(crate) owners: u16,
    /// The same, but also counting changes that nobody sees, such as paid rent.
    version: u32,
}

/// What an owner is told once a period is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RentNews {
    /// The rent was paid. The next period started then, in seconds.
    Collected { next: u32 },
    /// It wasn't, and the house is gone. `Store::forget_loss` says so until the owner was
    /// told.
    Lost,
}

/// What the owner of a house changed for someone else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GuestNews {
    Added,
    Removed,
    /// They can use the chest now. `is_new` if they weren't a guest before.
    CanStore {
        is_new: bool,
    },
    CannotStore,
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

    /// Whether nobody sees the empty hooks of this house.
    pub(super) fn hides_hooks(&self, house: u32) -> bool {
        let home = self.known.get(&house).and_then(|it| it.home.as_ref());
        home.is_some_and(|home| home.house.access.hides_hooks)
    }

    fn set(&mut self, house: u32, home: Option<Home>) {
        let tenancy = self.known.entry(house).or_default();
        let owner = |home: Option<&Home>| home.map(|it| (it.house.owner, it.house.bought_at));
        if owner(home.as_ref()) != owner(tenancy.home.as_deref()) {
            tenancy.owners = tenancy.owners.wrapping_add(1);
        }
        tenancy.home = home.map(Arc::new);
        tenancy.changes = tenancy.changes.wrapping_add(1);
        tenancy.version = tenancy.version.wrapping_add(1);
    }

    /// The same owner as before, but something changed that clients near don't see.
    fn set_unseen(&mut self, house: &OwnedHouse) {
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

    /// The same for several, by ID. Returns their names.
    fn evict_all(&mut self, now: f64, mut all: Vec<(u32, String, Eviction)>) -> Vec<String> {
        all.sort_unstable_by_key(|(id, ..)| *id);
        let names = all.into_iter().map(|(id, name, order)| {
            self.evict(now, id, order);
            name
        });
        names.collect()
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

    /// Where the houses of this kind are that nobody owns: the cell of each crystal, but outdoors, in
    /// the order of the houses' numbers. All 20 lists in the captures were like that.
    pub(crate) fn free_houses(&self, kind: &HouseType) -> Vec<u32> {
        let state = self.lock();
        let offers = self.offers().filter(|(offer, _)| {
            offer.kind == *kind && state.homes.get(Some(offer.number)).home.is_none()
        });
        let free: BTreeMap<u32, u32> = offers
            .map(|(offer, position)| (offer.number, position.outdoor_cell()))
            .collect();
        free.into_values().collect()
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
            let order = self.eviction(state, &session.account, *id, session.body.position())?;
            Some((*id, session.avatar.name.clone(), order))
        });
        let intruders = intruders.collect();
        state.evict_all(now, intruders)
    }

    /// The owner of a house lets others in than `before`, or hides its empty hooks. Call this once it's stored.
    /// Everyone who isn't welcome anymore has to leave. Returns their names, or `None` if
    /// the world didn't know it like that. Then nothing changes.
    pub(crate) fn set_access(
        &self,
        now: f64,
        before: &Home,
        access: Access,
    ) -> Option<Vec<String>> {
        let mut state = self.lock();
        let home = state.homes.get(Some(before.house.house)).home?;
        if home.house.owner != before.house.owner || home.house.access != before.house.access {
            return None;
        }
        let mut home = Home::clone(&home);
        let is_same = |old: &Access| old.is_open == access.is_open && old.guests == access.guests;
        let is_quiet = is_same(&home.house.access);
        let turns_hooks = home.house.access.hides_hooks != access.hides_hooks;
        home.house.access = access;
        if is_quiet {
            // Only what they can use changed. Retail didn't tell anyone's client then.
            state.homes.set_unseen(&home.house);
            if turns_hooks {
                state.turn_hooks(home.house.house);
            }
            return Some(Vec::new());
        }
        Some(self.sell(&mut state, now, home))
    }

    /// Have everyone leave a house, or only the one with this name, apart from the
    /// character who says so. Returns their names. They can come back if they're welcome.
    pub(crate) fn boot(
        &self,
        now: f64,
        home: &Arc<Home>,
        by: u32,
        name: Option<&str>,
    ) -> Vec<String> {
        let mut state = self.lock();
        let inside = state.sessions.iter().filter_map(|(id, session)| {
            let grounds = self.grounds_at(session.body.position().cell)?;
            let is_meant = grounds.house == home.house.house
                && *id != by
                && name.is_none_or(|name| session.avatar.name.eq_ignore_ascii_case(name));
            let order = Eviction {
                exit: grounds.exit,
                home: home.clone(),
            };
            is_meant.then(|| (*id, session.avatar.name.clone(), order))
        });
        let inside = inside.collect();
        state.evict_all(now, inside)
    }

    /// Whether a character is in this house or its yard.
    pub(crate) fn is_at_home(&self, home: &Home, character: u32) -> bool {
        let state = self.lock();
        let session = state.sessions.get(&character);
        let grounds = session.and_then(|it| self.grounds_at(it.body.position().cell));
        grounds.is_some_and(|it| it.house == home.house.house)
    }

    /// Tell someone, if they're in the world, what this owner lets them do now.
    pub(crate) fn tell_guest(&self, guest: u32, owner: &str, news: GuestNews) {
        let owner = owner.to_string();
        self.tell_about_home(guest, News::Guest { owner, news });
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
                Some(home)
                    if now_known.is_some_and(|it| {
                        it.owner == home.house.owner && it.access == home.house.access
                    }) =>
                {
                    state.homes.set_unseen(&home.house);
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
            state.homes.set_unseen(&OwnedHouse {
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
                    let taken = store.lose_house(&rent).await;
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
        self.tell_about_home(owner, News::Rent(news));
    }

    fn tell_about_home(&self, character: u32, news: News) {
        if let Some(session) = self.lock().sessions.get_mut(&character)
            && session.mailbox.try_send(news).is_err()
        {
            session.behind = true;
        }
    }

    /// Whether a character of this account can't be at this place, as it belongs to
    /// someone's house. The retail client doesn't let them in either, and doesn't show
    /// them anything if they're there anyway.
    pub(super) fn eviction(
        &self,
        state: &State,
        account: &str,
        character: u32,
        at: &Position,
    ) -> Option<Eviction> {
        let grounds = self.grounds_at(at.cell)?;
        let home = state.homes.get(Some(grounds.house)).home?;
        (!home.admits(account, character)).then_some(Eviction {
            exit: grounds.exit,
            home,
        })
    }

    /// Someone else owns a house now, or nobody does, or others can go in.
    fn change_home(&self, state: &mut State, house: u32, home: Option<Home>) {
        let owners = state.homes.get(Some(house)).owners;
        let hid_hooks = state.homes.hides_hooks(house);
        state.homes.set(house, home);
        if state.homes.hides_hooks(house) != hid_hooks {
            state.turn_hooks(house);
        }
        if state.homes.get(Some(house)).owners != owners {
            state.clear_hooks(house);
        }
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
