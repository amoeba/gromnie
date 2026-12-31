//! Pets that players summon with essences, such as golems.
//!
//! They're only in memory, so there are none after a restart. They look like monsters, but aren't
//! among those: for now, they stand where they came, and nobody can hurt them.
//! TODO: They don't fight yet.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, VANISHING_TIME};
use crate::monsters::Monster;
use crate::movement::Position;

/// The IDs that they can have. No other objects do.
const FIRST_ID: u32 = 0x6300_0000;
const LAST_ID: u32 = 0x63FF_FFFF;
/// How far in front of the owner they come, in meters, at the same height and looking the same way,
/// as in the captures. In ACE, it depends on how wide both are.
const DISTANCE: f64 = 3.0;
/// The shortest and the longest that they stay, in seconds. In the captures, 98% of 5,500 pets of
/// all kinds were there for 40.1 to 46.2 seconds, and each time in between was about as likely.
const LIFETIME: [f64; 2] = [40.0, 46.0];

#[derive(Debug)]
struct Pet {
    looks: Arc<Monster>,
    owner: u32,
    /// When it's gone.
    until: f64,
    /// How far ahead that can be, in seconds. If it's further, the clock was set back.
    lasts: f64,
    /// Whether its owner was teleported away. Only those who still see the effect of that see
    /// the pet too, and it isn't the owner's anymore.
    is_leaving: bool,
}

impl Pet {
    fn is_over(&self, now: f64) -> bool {
        self.until <= now || self.until > now + self.lasts
    }
}

#[derive(Debug, Default)]
pub(super) struct Pets {
    /// What they're like, by class.
    kinds: HashMap<u32, Arc<Monster>>,
    all: BTreeMap<u32, Pet>,
    last_id: Option<u32>,
}

impl Pets {
    pub(super) fn set_kinds(&mut self, kinds: HashMap<u32, Arc<Monster>>) {
        self.kinds = kinds;
    }

    fn next_id(&mut self) -> Option<u32> {
        let next = match self.last_id {
            Some(last) if last < LAST_ID => last + 1,
            _ => FIRST_ID,
        };
        // Only after millions of others, so whatever is there can't be old.
        if self.all.contains_key(&next) {
            return None;
        }
        self.last_id = Some(next);
        self.last_id
    }

    fn of(&self, owner: u32) -> Option<u32> {
        let mut own = self.all.iter().filter(|(_, it)| it.owner == owner);
        own.find(|(_, it)| !it.is_leaving).map(|(id, _)| *id)
    }

    /// What changed in what `viewer` sees, who saw `seen` before. `vanishes` tells whether they
    /// see the effect of someone who was teleported away. Nobody sees that of their own character.
    pub(super) fn look(
        &self,
        viewer: &Viewer,
        seen: &mut BTreeMap<u32, Shown>,
        vanishes: impl Fn(u32) -> bool,
    ) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        seen.retain(|id, _| {
            let pet = self.all.get(id);
            let is_there = pet.is_some_and(|it| !it.is_leaving || vanishes(it.owner));
            if !is_there {
                sightings.push(Sighting::Left(*id));
            }
            is_there
        });
        let present = self.all.iter().filter(|(_, it)| !it.is_leaving);
        sightings.extend(present.filter_map(|(id, pet)| {
            let appeared = || Sighting::PetAppeared(pet.looks.clone(), pet.owner);
            viewer.look_at(*id, &pet.looks.position, seen, appeared)
        }));
        sightings
    }

    /// The pet with this ID, if it's among those `seen` before and someone at `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, Shown>,
        id: u32,
    ) -> Option<&Arc<Monster>> {
        let looks = &self.all.get(&id)?.looks;
        let sees = seen.contains_key(&id) && here.can_see(&looks.position, true);
        sees.then_some(looks)
    }
}

impl State {
    /// Take away the pets that were there for long enough.
    pub(super) fn go_on_with_pets(&mut self, now: f64) {
        self.take_pets(|it| it.is_over(now));
    }

    /// Someone left the world, and their pet does too.
    pub(super) fn lose_pets(&mut self, owner: u32) {
        self.take_pets(|it| it.owner == owner);
    }

    /// Someone was teleported, and their pet doesn't come along. In the captures, others went on
    /// seeing it until the effect was over, and then both of them were gone. Only those whose time
    /// ran out before that went earlier.
    pub(super) fn leave_pet_behind(&mut self, now: f64, owner: u32) {
        let id = self.pets.of(owner);
        let Some(pet) = id.and_then(|id| self.pets.all.get_mut(&id)) else {
            return;
        };
        pet.is_leaving = true;
        // Others may only look a little later.
        pet.until = pet.until.min(now + 2.0 * VANISHING_TIME);
        let place = pet.looks.position;
        self.tell_near([place; 2], None);
    }

    fn take_pets(&mut self, is_gone: impl Fn(&Pet) -> bool) {
        let mut places = Vec::new();
        self.pets.all.retain(|_, it| {
            let is_gone = is_gone(it);
            if is_gone {
                places.push(it.looks.position);
            }
            !is_gone
        });
        for place in places {
            self.tell_near([place; 2], None);
        }
    }
}

impl Presence {
    /// Whether there are pets of this class.
    pub(crate) fn knows_pet(&self, class: u32) -> bool {
        self.world()
            .is_some_and(|it| it.pets.kinds.contains_key(&class))
    }

    /// Whether the character has a pet whose time isn't over.
    pub(crate) fn has_pet(&self, now: f64) -> bool {
        self.world().is_some_and(|it| {
            let pet = it.pets.of(self.character).map(|id| &it.pets.all[&id]);
            pet.is_some_and(|pet| !pet.is_over(now))
        })
    }

    /// Have a pet of this class come in front of the character. `roll` is from 0 to 1, without 1,
    /// and decides how long it stays.
    pub(crate) fn summon_pet(&self, now: f64, class: u32, roll: f64) {
        let Some(mut state) = self.world() else {
            return;
        };
        let state = &mut *state;
        let Some(session) = state.sessions.get(&self.character) else {
            return;
        };
        let Some(kind) = state.pets.kinds.get(&class) else {
            return;
        };
        // Indoors, this keeps the room of the owner, as the server doesn't know where the rooms
        // are. The client looks for the right one itself.
        let position = session.body.ground().ahead(DISTANCE, 0.0);
        let mut looks = Monster::clone(kind);
        looks.name = format!("{}'s {}", session.avatar.name, kind.name);
        looks.position = position;
        let Some(id) = state.pets.next_id() else {
            return;
        };
        looks.id = id;
        // Nobody has two, but others may still see the last one leave.
        state.take_pets(|it| it.owner == self.character && !it.is_leaving);
        let [least, most] = LIFETIME;
        let lasts = least + roll * (most - least);
        let pet = Pet {
            looks: Arc::new(looks),
            owner: self.character,
            until: now + lasts,
            lasts,
            is_leaving: false,
        };
        state.pets.all.insert(id, pet);
        state.tell_near([position; 2], None);
    }

    /// The player sends their pet away.
    pub(crate) fn dismiss_pet(&self) {
        if let Some(mut state) = self.world()
            && let Some(id) = state.pets.of(self.character)
            && let Some(pet) = state.pets.all.remove(&id)
        {
            state.tell_near([pet.looks.position; 2], None);
        }
    }
}
