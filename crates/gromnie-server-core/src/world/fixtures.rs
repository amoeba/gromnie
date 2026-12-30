//! What fixtures are to players: which ones they see, and the doors that they
//! open and close. See `chests` for those, and `locks` for picking the locks of both.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use tokio::sync::OnceCell;

use super::chests::Chests;
use super::homes;
use super::hooks::Hooks;
use super::view::{Outlook, Pace, Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::chests::{Chest, RefillRecord};
use crate::fixtures::{Fixture, Kind};
use crate::houses::{Grounds, Offer};
use crate::items::definitions::by_class;
use crate::movement::Position;
use crate::store::{Store, StoreError};
use crate::treasure::AllDetails;

/// How long doors stay open, in seconds. In the retail captures from Thistledown,
/// 212 of 226 doors that closed did so after that long. Most of the others were
/// closed by somebody. ACE has 30.
const OPEN_TIME: f64 = 300.0;

/// All fixtures, by ID. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Fixtures(AssertUnwindSafe<OnceCell<BTreeMap<u32, Arc<Fixture>>>>);

/// How a door or a chest is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Door {
    pub(crate) is_open: bool,
    /// How often it was opened or closed, or how often an altar was used. Clients only
    /// follow motions with a higher number than the last.
    pub(crate) moves: u16,
    pub(crate) is_locked: bool,
    /// How often it was locked or unlocked.
    pub(crate) turns: u16,
    /// Whether somebody unlocked it with a key.
    pub(crate) has_key: bool,
}

/// A door that somebody used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Swinging {
    is_open: bool,
    /// When it closes and locks by itself. In the captures, that's how long after its last use
    /// 69 of 72 doors did both.
    resets_at: Option<f64>,
    /// `Door::moves`
    moves: u16,
    /// Whether someone picked its lock. Only if it has one.
    is_unlocked: bool,
    /// `Door::turns`
    turns: u16,
}

impl Swinging {
    /// Somebody opened or closed it.
    fn used(self, now: f64) -> Self {
        Self {
            is_open: !self.is_open,
            resets_at: Some(now + OPEN_TIME),
            moves: self.moves.wrapping_add(1),
            ..self
        }
    }

    /// Somebody picked its lock, and it's locked now, or not. It may have been like that
    /// already, if it reset in the meantime.
    /// As in ACE, that doesn't change when it resets: the captures don't show whether it did.
    fn picked(self, is_locked: bool) -> Self {
        if self.is_unlocked != is_locked {
            return self;
        }
        Self {
            is_unlocked: !is_locked,
            turns: self.turns.wrapping_add(1),
            ..self
        }
    }

    /// It's closed, and locked if it has a lock.
    fn reset(self) -> Self {
        let turns = u16::from(self.is_unlocked);
        Self {
            is_open: false,
            resets_at: None,
            moves: self.moves.wrapping_add(self.is_open.into()),
            is_unlocked: false,
            turns: self.turns.wrapping_add(turns),
        }
    }
}

/// What came of using a door.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DoorUse {
    Moved,
    /// It's locked for those who stand in front of it.
    Locked,
}

/// The doors that somebody used, by ID. All others are closed, and locked if they have a lock.
#[derive(Default)]
pub(super) struct Doors(BTreeMap<u32, Swinging>);

impl Doors {
    fn get(&self, id: u32) -> Swinging {
        self.0.get(&id).copied().unwrap_or_default()
    }

    /// How a fixture is, whether it's a door or a chest. It doesn't matter for others.
    pub(super) fn of(&self, fixture: &Fixture, chests: &Chests) -> Door {
        chests.get(fixture.id).unwrap_or_else(|| {
            let door = self.get(fixture.id);
            Door {
                is_open: door.is_open,
                moves: door.moves,
                is_locked: fixture.lock().is_some() && !door.is_unlocked,
                turns: door.turns,
                has_key: false,
            }
        })
    }

    /// Lock or unlock a door. It stays like that until it resets, which it only does after
    /// someone used it.
    pub(super) fn set_lock(&mut self, id: u32, is_locked: bool) {
        self.0.insert(id, self.get(id).picked(is_locked));
    }

    fn close_due(&mut self, now: f64) -> Vec<u32> {
        // If the clock was set back, it can be further ahead than possible.
        let stays = |at: f64| at > now && at <= now + OPEN_TIME;
        let used = self.0.iter_mut();
        let due = used.filter(|(_, door)| door.resets_at.is_some_and(|at| !stays(at)));
        due.map(|(id, door)| {
            *door = door.reset();
            *id
        })
        .collect()
    }
}

/// What a client was told about a fixture last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Told {
    /// `Door::moves`
    moves: u16,
    /// `Door::turns`
    turns: u16,
    /// `Tenancy::changes`
    tenancies: u16,
    /// `Tenancy::owners`
    owners: u16,
    /// `Hung::changes`
    hung: u16,
    /// `Hung::turns`
    hook_turns: u16,
}

impl Fixtures {
    fn all(&self) -> impl Iterator<Item = &Arc<Fixture>> {
        self.0.get().into_iter().flat_map(BTreeMap::values)
    }

    fn get(&self, id: u32) -> Option<&Arc<Fixture>> {
        self.0.get()?.get(&id)
    }

    /// What changed in what `viewer` sees, who saw `seen` before. If much is new, some of
    /// it waits until later, and isn't in `seen` yet.
    pub(super) fn look(
        &self,
        viewer: &Viewer,
        state: &State,
        seen: &mut BTreeMap<u32, Seen>,
        pace: &mut Pace,
    ) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        let mut new = Vec::new();
        for fixture in self.all() {
            let id = fixture.id;
            let mut door = state.doors.of(fixture, &state.chests);
            let is_altar = matches!(fixture.kind, Kind::Altar(_));
            if is_altar {
                door.moves = state.altars.moves(id);
            }
            let tenancy = state.homes.get(fixture.house());
            let hung = state.hung(id);
            let before = seen.remove(&id);
            let mut shown = before.map(|before| before.shown);
            let outlook = viewer.look(&fixture.position, &mut shown);
            let news = match (outlook, before) {
                (Outlook::Forgotten, Some(before)) => before.told,
                _ => Told {
                    moves: door.moves,
                    turns: door.turns,
                    tenancies: tenancy.changes,
                    owners: tenancy.owners,
                    hung: hung.changes,
                    hook_turns: hung.turns,
                },
            };
            let now = shown.map(|shown| (id, Seen { shown, told: news }));
            if let Outlook::New | Outlook::Again = outlook {
                // As if nobody had looked at it, unless its turn comes.
                seen.extend(before.map(|before| (id, before)));
                let sighting = Sighting::FixtureAppeared(fixture.clone(), door, tenancy, hung);
                let distance = viewer.here.distance(&fixture.position);
                new.push((distance, (now, sighting)));
                continue;
            }
            seen.extend(now);
            match (outlook, before) {
                (Outlook::Gone, _) => sightings.push(Sighting::Left(id)),
                (Outlook::Known, Some(Seen { told, .. })) => {
                    // As in the captures: chests lock before they close, and doors after that.
                    let is_door = fixture.kind == Kind::Door;
                    let has_turned = told.turns != news.turns;
                    if has_turned && !is_door {
                        sightings.push(Sighting::LockTurned(id, door));
                    }
                    if told.moves != news.moves {
                        sightings.push(match is_altar {
                            true => Sighting::AltarUsed(id, door.moves, state.altars.answer(id)),
                            false => Sighting::DoorMoved(id, door),
                        });
                    }
                    if has_turned && is_door {
                        sightings.push(Sighting::LockTurned(id, door));
                    }
                    if told.hung != news.hung {
                        let tenancy = tenancy.clone();
                        sightings.push(Sighting::HookChanged(fixture.clone(), tenancy, hung));
                    } else if told.hook_turns != news.hook_turns {
                        sightings.push(Sighting::HookTurned(id, hung));
                    }
                    if told.owners != news.owners {
                        sightings.push(Sighting::TenancyChanged(fixture.clone(), tenancy));
                    } else if told.tenancies != news.tenancies {
                        sightings.push(Sighting::AccessChanged(fixture.clone(), tenancy));
                    }
                }
                _ => {}
            }
        }
        for (now, sighting) in pace.admit(viewer.now, new) {
            seen.extend(now);
            sightings.push(sighting);
        }
        sightings
    }
}

/// What a client knows about a fixture.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    shown: Shown,
    told: Told,
}

impl Seen {
    pub(super) fn shown(&self) -> &Shown {
        &self.shown
    }
}

impl World {
    /// Load the fixtures unless the world has them already. Without the NPCs,
    /// monsters and portals, this does nothing, as it isn't clear which IDs are free
    /// then. Returns what's wrong with those that are left out, as lines for the
    /// log.
    pub(crate) async fn load_fixtures(&self, store: &dyn Store) -> Result<Vec<String>, StoreError> {
        let mut problems = Vec::new();
        if !(*self.monsters_known.lock().await && self.portals.are_loaded()) {
            return Ok(problems);
        }
        let mut is_new = false;
        let load = async {
            let records = store.fixtures().await?;
            let costs = records.iter().filter_map(|it| it.house.as_ref());
            let costs = costs.flat_map(|house| &house.costs);
            let chests = records.iter().filter_map(|it| it.chest.as_ref());
            let contents = chests.flat_map(|chest| &chest.contents);
            let items = costs.map(|cost| cost.item);
            let items = items.chain(contents.map(|it| it.item));
            let refills = records.iter().filter_map(|it| it.refill.as_ref());
            let has_refills = refills.clone().next().is_some();
            let mut classes: Vec<u32> = items.collect();
            classes.extend(refills.flat_map(RefillRecord::items));
            classes.sort_unstable();
            classes.dedup();
            let definitions = match classes.is_empty() {
                true => Vec::new(),
                false => store.item_definitions(&classes).await?,
            };
            let definitions = by_class(definitions);
            let details = match has_refills {
                true => self.treasure_details(store, &definitions).await?,
                false => AllDetails::new(),
            };
            let mut fixtures = BTreeMap::new();
            for record in records {
                let id = record.id;
                let is_free = self.npcs.get(id).is_none()
                    && !self.portals.has(id)
                    && !self.lock().monsters.has(id);
                match record.fixture(&definitions, &details).filter(|_| is_free) {
                    Some(fixture) => {
                        fixtures.insert(id, fixture);
                    }
                    None => problems.push(format!("UNUSABLE_FIXTURE 0x{id:08X}")),
                }
            }
            let grounds = fixtures.values().filter_map(|it| match &it.kind {
                Kind::House(grounds) => grounds.clone(),
                _ => None,
            });
            let grounds: Vec<Grounds> = grounds.collect();
            for fixture in fixtures.values_mut() {
                let cell = fixture.position.cell;
                let house = match &mut fixture.kind {
                    Kind::Chest(Chest::Storage { house }) => house,
                    Kind::Hook(hook) => &mut hook.house,
                    _ => continue,
                };
                let around = grounds.iter().find(|it| it.cells.contains(&cell));
                *house = around.map(|it| it.house);
            }
            let fixtures = fixtures.into_iter().map(|(id, it)| (id, Arc::new(it)));
            let fixtures: BTreeMap<u32, Arc<Fixture>> = fixtures.collect();
            let homes = homes::load(store).await?;
            let chests = Chests::new(fixtures.values());
            let hooks = Hooks::load(store, &fixtures, &homes).await?;
            let mut state = self.lock();
            state.set_homes(homes);
            state.set_chests(chests);
            state.set_hooks(hooks);
            drop(state);
            is_new = true;
            Ok(fixtures)
        };
        self.fixtures.0.get_or_try_init(|| load).await?;
        if is_new {
            // If this failed before, there can be players already.
            for session in self.lock().sessions.values_mut() {
                session.tell_about_players();
            }
        }
        Ok(problems)
    }

    /// Where the objects of this house are that show who owns it.
    pub(super) fn places_of(&self, house: u32) -> Vec<Position> {
        let parts = self.fixtures.all().filter(|it| it.house() == Some(house));
        parts.map(|it| it.position).collect()
    }

    pub(super) fn fixture(&self, id: u32) -> Option<&Arc<Fixture>> {
        self.fixtures.get(id)
    }

    pub(crate) fn is_crystal(&self, id: u32) -> bool {
        let fixture = self.fixtures.get(id);
        fixture.is_some_and(|it| matches!(it.kind, Kind::Crystal(_)))
    }

    /// The lifestone with this ID.
    pub(super) fn lifestone(&self, id: u32) -> Option<&Arc<Fixture>> {
        let fixture = self.fixtures.get(id);
        fixture.filter(|it| it.kind == Kind::Lifestone)
    }

    pub(crate) fn crystal_of(&self, house: u32) -> Option<Arc<Fixture>> {
        let mut parts = self.fixtures.all();
        let crystal =
            parts.find(|it| matches!(&it.kind, Kind::Crystal(offer) if offer.number == house));
        crystal.cloned()
    }

    /// What each crystal sells, and where it is.
    pub(super) fn offers(&self) -> impl Iterator<Item = (&Offer, &Position)> {
        self.fixtures.all().filter_map(|it| match &it.kind {
            Kind::Crystal(offer) => Some((offer, &it.position)),
            _ => None,
        })
    }

    /// Whatever has items of players in it at a house: its chest and its hooks.
    pub(crate) fn storage_of(&self, house: u32) -> Vec<u32> {
        let parts = self.fixtures.all().filter(|it| it.house() == Some(house));
        let storage = parts.filter(|it| matches!(it.kind, Kind::Chest(_) | Kind::Hook(_)));
        storage.map(|it| it.id).collect()
    }

    /// The house that this cell belongs to.
    pub(super) fn grounds_at(&self, cell: u32) -> Option<&Grounds> {
        let mut grounds = self.fixtures.all().filter_map(|it| match &it.kind {
            Kind::House(grounds) => grounds.as_ref(),
            _ => None,
        });
        grounds.find(|it| it.cells.contains(&cell))
    }

    /// Close the doors that were open for long enough.
    pub(super) fn close_doors(&self, state: &mut State, now: f64) {
        for id in state.doors.close_due(now) {
            if let Some(fixture) = self.fixtures.get(id) {
                state.tell_near([fixture.position; 2], None);
            }
        }
    }
}

impl Presence {
    /// Open a door, or close it if it's open. `None` if it isn't one.
    ///
    /// Locks only work from the front, where its Y axis points to. In the captures, all 456 whom
    /// a locked door refused stood there, and all 52 who opened one were behind it. ACE has the
    /// same, and also refuses those in front while it's open.
    pub(crate) fn use_door(&self, now: f64, fixture: &Fixture) -> Option<DoorUse> {
        if fixture.kind != Kind::Door {
            return None;
        }
        let mut state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        let [_, is_in_front] = fixture.position.side_of(&here);
        let door = state.doors.of(fixture, &state.chests);
        if door.is_locked && is_in_front {
            state.show_locked(self.character, fixture);
            return Some(DoorUse::Locked);
        }
        let used = state.doors.get(fixture.id).used(now);
        state.doors.0.insert(fixture.id, used);
        state.tell_near([fixture.position; 2], None);
        Some(DoorUse::Moved)
    }

    /// The fixture with this ID, if the client was told about it and it's in sight
    /// of someone at `here`.
    pub(super) fn fixture_in_sight(&self, here: &Position, id: u32) -> Option<Arc<Fixture>> {
        let fixture = self.world.fixtures.get(id)?;
        let sees = self.seen_fixtures.contains_key(&id) && here.can_see(&fixture.position, true);
        sees.then(|| fixture.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doors_close_when_their_time_is_over_or_the_clock_was_set_back() {
        let mut doors = Doors::default();
        doors.0.insert(1, Swinging::default().used(100.0));
        assert!(doors.close_due(399.0).is_empty());
        assert!(doors.get(1).is_open);
        assert_eq!(doors.close_due(400.0), [1]);
        assert_eq!((doors.get(1).is_open, doors.get(1).moves), (false, 2));
        assert!(doors.close_due(500.0).is_empty());
        doors.0.insert(1, doors.get(1).used(100.0));
        assert_eq!(doors.close_due(50.0), [1]);
        assert!(!doors.get(2).is_open, "nobody used it");
    }

    #[test]
    fn a_door_that_reset_while_someone_locked_it_stays_locked() {
        let mut doors = Doors::default();
        doors.set_lock(1, false);
        doors.0.insert(1, doors.get(1).used(100.0));
        assert_eq!(doors.close_due(400.0), [1]);
        let reset = doors.get(1);
        assert_eq!((reset.is_unlocked, reset.turns), (false, 2));
        doors.set_lock(1, true);
        assert_eq!(doors.get(1), reset);
    }

    #[test]
    fn only_what_changes_is_counted_when_a_door_resets() {
        let open = Swinging::default().used(0.0);
        let counts = |door: Swinging| (door.moves, door.turns);
        assert_eq!(counts(open.reset()), (2, 0));
        assert_eq!(counts(open.used(1.0).reset()), (2, 0));
        assert_eq!(counts(open.picked(false).reset()), (2, 2));
        assert_eq!(counts(open.used(1.0).picked(false).reset()), (2, 2));
    }
}
