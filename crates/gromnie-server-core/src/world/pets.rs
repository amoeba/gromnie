//! Pets that players summon with essences, such as golems.
//!
//! They're only in memory, so there are none after a restart. Each is a `Living` among the monsters,
//! with a bond to its owner. How they fight is in `pet_fights`.

use std::collections::HashMap;
use std::sync::Arc;

use super::deaths::PetOf;
use super::monsters::{Living, Monsters};
use super::pet_fights::Trail;
use super::{Presence, State};
use crate::monsters::{Monster, pet_name};

/// The IDs that they can have. No other objects do.
const FIRST_ID: u32 = 0x6300_0000;
const LAST_ID: u32 = 0x63FF_FFFF;

/// Whether this can only be the ID of a pet, even if it's gone.
pub(super) fn is_pet_id(id: u32) -> bool {
    (FIRST_ID..=LAST_ID).contains(&id)
}

/// How far in front of the owner they come, in meters, at the same height and looking the same way,
/// as in the captures. In ACE, it depends on how wide both are.
const DISTANCE: f64 = 3.0;
/// The shortest and the longest that they stay, in seconds. In the captures, 98% of 5,500 pets of
/// all kinds were there for 40.1 to 46.2 seconds, and each time in between was about as likely.
const LIFETIME: [f64; 2] = [40.0, 46.0];

/// What makes a creature a pet.
#[derive(Clone, Debug)]
pub(super) struct Bond {
    pub(super) owner: u32,
    /// When it's gone.
    until: f64,
    /// How far ahead that can be, in seconds. If it's further, the clock was set back.
    lasts: f64,
    /// Whether its owner was teleported away. Only those who still see the effect of that see
    /// the pet too, and it isn't the owner's anymore.
    pub(super) is_leaving: bool,
    /// How it got to where it is.
    pub(super) trail: Trail,
}

impl Bond {
    fn is_over(&self, now: f64) -> bool {
        self.until <= now || self.until > now + self.lasts
    }
}

/// What pets are like, and which ID the next one gets. Those that are there are among the monsters.
#[derive(Debug, Default)]
pub(super) struct Pets {
    /// By class
    kinds: HashMap<u32, Arc<Monster>>,
    last_id: Option<u32>,
}

impl Pets {
    pub(super) fn set_kinds(&mut self, kinds: HashMap<u32, Arc<Monster>>) {
        self.kinds = kinds;
    }

    fn next_id(&mut self, monsters: &Monsters) -> Option<u32> {
        let next = match self.last_id {
            Some(last) if last < LAST_ID => last + 1,
            _ => FIRST_ID,
        };
        // Only after millions of others, so whatever is there can't be old.
        if monsters.has(next) {
            return None;
        }
        self.last_id = Some(next);
        self.last_id
    }
}

impl Monsters {
    /// All pets, by ID. The other monsters have other IDs, so this doesn't look at those.
    pub(super) fn pets(&self) -> impl Iterator<Item = (u32, &Living, &Bond)> {
        let pets = self.0.range(FIRST_ID..=LAST_ID);
        pets.filter_map(|(id, living)| Some((*id, living, living.bond.as_ref()?)))
    }

    /// The living pet that this player has now.
    fn pet_of(&self, owner: u32) -> Option<(u32, &Bond)> {
        let mut own = self.pets().filter(|(_, _, bond)| bond.owner == owner);
        let own = own.find(|(_, living, bond)| living.is_alive() && !bond.is_leaving);
        own.map(|(id, _, bond)| (id, bond))
    }

    pub(super) fn is_pet(&self, id: u32) -> bool {
        self.owner_of(id).is_some()
    }

    /// Whose pet this is.
    pub(super) fn owner_of(&self, id: u32) -> Option<u32> {
        Some(self.get(id)?.bond.as_ref()?.owner)
    }

    /// The same, and what this pet is called.
    pub(super) fn pet_named(&self, id: u32) -> Option<PetOf> {
        let owner = self.owner_of(id)?;
        let name = self.get(id)?.monster.name.clone();
        Some(PetOf { owner, name })
    }

    /// Whether nothing about a bond keeps it from fighting. A pet whose owner was teleported away
    /// goes home, and nobody fights it anymore.
    pub(super) fn is_free(&self, id: u32) -> bool {
        let bond = self.get(id).and_then(|it| it.bond.as_ref());
        bond.is_none_or(|it| !it.is_leaving)
    }
}

impl State {
    /// Take away the pets that were there for long enough. Those that were killed fall first.
    pub(super) fn go_on_with_pets(&mut self, now: f64) {
        self.take_pets(|living, bond| living.is_alive() && bond.is_over(now));
    }

    /// Someone left the world, and their pet does too.
    pub(super) fn lose_pets(&mut self, owner: u32) {
        self.take_pets(|_, bond| bond.owner == owner);
    }

    /// Someone was teleported, and their pet doesn't come along. In the captures, others went on
    /// seeing it until the effect was over, and then both of them were gone. Only those whose time
    /// ran out before that went earlier.
    pub(super) fn leave_pet_behind(&mut self, owner: u32) {
        // Also one that was killed and is still falling.
        let own = self.monsters.pets().filter(|it| it.2.owner == owner);
        let own: Vec<u32> = own.map(|(id, ..)| id).collect();
        for id in own {
            let Some(living) = self.monsters.get_mut(id) else {
                continue;
            };
            if let Some(bond) = &mut living.bond {
                bond.is_leaving = true;
            }
            let place = living.monster.position;
            self.tell_near([place; 2], None);
        }
    }

    fn take_pets(&mut self, is_gone: impl Fn(&Living, &Bond) -> bool) {
        let pets = self
            .monsters
            .pets()
            .filter(|(_, it, bond)| is_gone(it, bond));
        let gone: Vec<u32> = pets.map(|(id, ..)| id).collect();
        for id in gone {
            self.take_pet(id);
        }
    }

    pub(super) fn take_pet(&mut self, id: u32) {
        if let Some(pet) = self.monsters.remove(id) {
            self.tell_near([pet.monster.position; 2], None);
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
            let pet = it.monsters.pet_of(self.character);
            pet.is_some_and(|(_, bond)| !bond.is_over(now))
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
        looks.name = pet_name(&session.avatar.name, &kind.name);
        looks.position = position;
        let Some(id) = state.pets.next_id(&state.monsters) else {
            return;
        };
        looks.id = id;
        // Nobody has two, but others may still see the last one leave, or fall.
        if let Some((id, _)) = state.monsters.pet_of(self.character) {
            state.take_pet(id);
        }
        let [least, most] = LIFETIME;
        let lasts = least + roll * (most - least);
        let bond = Bond {
            owner: self.character,
            until: now + lasts,
            lasts,
            is_leaving: false,
            trail: Trail::default(),
        };
        let pet = Living {
            bond: Some(bond),
            ..Living::new(looks)
        };
        state.monsters.insert(pet);
        state.tell_near([position; 2], None);
    }

    /// The player sends their pet away.
    pub(crate) fn dismiss_pet(&self) {
        if let Some(mut state) = self.world()
            && let Some((id, _)) = state.monsters.pet_of(self.character)
        {
            state.take_pet(id);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::MUD_GOLEM_PET;
    use crate::monsters::{MonsterRecord, pets, temporary};
    use crate::movement::Position;
    use crate::store::{MemoryStore, Played};
    use crate::world::World;
    use crate::world::fights::Refusal;

    /// This monster, this far north of where players enter. It has nothing to do.
    pub(in crate::world) fn placed(monster: MonsterRecord, north: f32) -> MonsterRecord {
        let [x, y, z] = Position::HOLTBURG.origin;
        MonsterRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y: y + north,
            z,
            idles: Vec::new(),
            ..monster
        }
    }

    pub(in crate::world) async fn world(monsters: Vec<MonsterRecord>) -> Arc<World> {
        let records = monsters.into_iter().chain(pets()).collect();
        let store = MemoryStore::new().with_monsters(records);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        assert!(world.load_monsters(&store).await.unwrap().is_empty());
        world
    }

    pub(in crate::world) fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(0.0);
        player
    }

    /// The player's new pet, which stays as long as any can.
    pub(in crate::world) fn summon(world: &World, player: &Presence) -> u32 {
        player.summon_pet(0.0, MUD_GOLEM_PET, 0.99);
        world.lock().monsters.pet_of(player.character).unwrap().0
    }

    #[tokio::test]
    async fn pets_and_players_never_hurt_each_other() {
        let world = world(Vec::new()).await;
        let players = [1, 2].map(|id| enter(&world, id));
        let pets = players.each_ref().map(|it| summon(&world, it));
        let state = world.lock();
        for (one, other) in [(1, pets[0]), (2, pets[0]), (pets[0], pets[1])] {
            for (by, target) in [(one, other), (other, one)] {
                let refused = state.may_attack(by, target);
                assert_eq!(refused, Err(Refusal::Impossible), "{by:X} {target:X}");
            }
        }
    }

    /// They're golems both.
    #[tokio::test]
    async fn monsters_call_no_pets_and_pets_call_no_monsters() {
        let [_, _, golem, ..] = temporary();
        let golem = placed(golem, 6.0);
        let id = golem.id;
        let world = world(vec![golem]).await;
        let player = enter(&world, 1);
        let pet = summon(&world, &player);
        let mut state = world.lock();
        // Else neither could go after the player.
        assert!(state.chased(id, 1).is_some());
        state.call_others(id, 1, 0.0);
        assert!(!state.monsters.get(pet).unwrap().is_roused);
        state.call_others(pet, 1, 0.0);
        assert!(!state.monsters.get(id).unwrap().is_roused);
    }

    /// Also one that was killed just before, and is still falling.
    #[tokio::test]
    async fn a_pet_leaves_with_an_owner_who_is_teleported() {
        for is_killed in [false, true] {
            let drudge = placed(temporary()[0].clone(), 40.0);
            let by = drudge.id;
            let world = world(vec![drudge]).await;
            let mut players = [1, 2].map(|id| enter(&world, id));
            let pet = summon(&world, &players[0]);
            players.iter_mut().for_each(|it| drop(it.look(0.0)));
            let mut state = world.lock();
            if is_killed {
                state.hurt_monster(0.0, by, pet, u32::MAX);
            }
            state.leave_pet_behind(1);
            assert!(state.monsters.has(pet));
            drop(state);
            players[1].look(0.1);
            assert!(!players[1].seen_monsters.contains_key(&pet), "{is_killed}");
            world.expire(47.0);
            assert!(!world.lock().monsters.has(pet));
        }
    }

    /// Whoever saw it is told once, and nothing about it stays.
    #[tokio::test]
    async fn nothing_is_left_of_a_pet_that_is_gone() {
        let world = world(Vec::new()).await;
        let mut players = [1, 2].map(|id| enter(&world, id));
        let pet = summon(&world, &players[0]);
        players.iter_mut().for_each(|it| drop(it.look(0.0)));
        assert!(players.iter().all(|it| it.seen_monsters.contains_key(&pet)));
        world.expire(47.0);
        assert!(!world.lock().monsters.has(pet));
        players.iter_mut().for_each(|it| drop(it.look(47.0)));
        assert!(players.iter().all(|it| it.seen_monsters.is_empty()));
    }
}
