//! What monsters are to players: which ones they see, and how healthy those are.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::fights::Watched;
use super::foes::Stage;
use super::{Presence, Sighting, World};
use crate::monsters::Monster;
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// A monster in the world, and what happened to it.
pub(super) struct Living {
    pub(super) monster: Arc<Monster>,
    pub(super) health: u32,
    /// What it does, if it's in a fight.
    pub(super) stage: Option<Stage>,
    /// Whether it's in the stance for fighting.
    pub(super) is_roused: bool,
    /// The number of its latest motion.
    pub(super) motions: u16,
}

/// All monsters, by ID.
#[derive(Default)]
pub(super) struct Monsters(BTreeMap<u32, Living>);

impl Monsters {
    pub(super) fn has(&self, id: u32) -> bool {
        self.0.contains_key(&id)
    }

    pub(super) fn get_mut(&mut self, id: u32) -> Option<&mut Living> {
        self.0.get_mut(&id)
    }

    pub(super) fn place(&self, id: u32) -> Option<Position> {
        Some(self.0.get(&id)?.monster.position)
    }

    /// How healthy a monster is, and the most that it can be.
    pub(super) fn health(&self, id: u32) -> Option<(u32, u32)> {
        let living = self.0.get(&id)?;
        Some((living.health, living.monster.max_health))
    }

    /// The monsters that fight, and those that could, as someone at one of `places`
    /// is close enough.
    pub(super) fn in_a_fight_or_near(&self, places: &[Position]) -> Vec<u32> {
        let is_busy = |living: &Living| {
            let here = &living.monster.position;
            let attacks = !living.monster.attacks.is_empty();
            living.stage.is_some() || attacks && places.iter().any(|it| here.can_strike(it))
        };
        let busy = self.0.iter().filter(|(_, living)| is_busy(living));
        busy.map(|(id, _)| *id).collect()
    }

    #[cfg(test)]
    pub(super) fn remove(&mut self, id: u32) {
        self.0.remove(&id);
    }

    /// What changed in what someone at `here` sees, who saw `seen` before.
    pub(super) fn look(&self, here: &Position, seen: &mut BTreeSet<u32>) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        for (id, living) in &self.0 {
            let already = seen.contains(id);
            match (already, here.can_see(&living.monster.position, already)) {
                (true, false) => {
                    seen.remove(id);
                    sightings.push(Sighting::Left(*id));
                }
                (false, true) => {
                    seen.insert(*id);
                    sightings.push(Sighting::MonsterAppeared(
                        living.monster.clone(),
                        living.motions,
                    ));
                }
                _ => {}
            }
        }
        sightings
    }

    /// The monster with this ID and its health, if it's among those `seen` before
    /// and someone at `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeSet<u32>,
        id: u32,
    ) -> Option<(Arc<Monster>, u32)> {
        let living = self.0.get(&id)?;
        let sees = seen.contains(&id) && here.can_see(&living.monster.position, true);
        sees.then(|| (living.monster.clone(), living.health))
    }
}

impl World {
    /// Load the monsters unless the world has them already. Without the NPCs, this
    /// does nothing, as it isn't clear which IDs are free then. Returns what's
    /// wrong with those that are left out, as lines for the log.
    pub(crate) async fn load_monsters(&self, store: &dyn Store) -> Result<Vec<String>, StoreError> {
        let mut known = self.monsters_known.lock().await;
        if *known || !self.npcs.are_loaded() {
            return Ok(Vec::new());
        }
        let mut problems = Vec::new();
        let mut monsters = BTreeMap::new();
        for record in store.monsters().await? {
            let id = record.id;
            let monster = record.monster().filter(|_| self.npcs.get(id).is_none());
            let Some(monster) = monster else {
                problems.push(format!("UNUSABLE_MONSTER 0x{id:08X}"));
                continue;
            };
            let living = Living {
                health: monster.max_health,
                stage: None,
                is_roused: false,
                motions: 0,
                monster: Arc::new(monster),
            };
            monsters.insert(id, living);
        }
        let mut state = self.lock();
        state.monsters = Monsters(monsters);
        // If this failed before, there can be players already.
        for session in state.sessions.values_mut() {
            session.tell_about_players();
        }
        *known = true;
        Ok(problems)
    }
}

/// How much of its health something has, from 0 to 1.
pub(super) fn share(health: u32, max: u32) -> f32 {
    (f64::from(health) / f64::from(max.max(1))).clamp(0.0, 1.0) as f32
}

impl Presence {
    /// The player selected something, or nothing with 0. Returns the health of a
    /// player, an NPC or a monster that's in sight, from 0 to 1, or `None` if
    /// there's nothing to tell. If it's a player or a monster, the player hears about it
    /// from now on.
    pub(crate) fn select(&self, now: f64, target: u32) -> Option<f32> {
        let mut state = self.world()?;
        let state = &mut *state;
        let session = state.sessions.get_mut(&self.character)?;
        session.watched = None;
        let here = *session.body.position();
        if self.npc_in_sight(&here, target).is_some() {
            return Some(1.0);
        }
        let monster = state.monsters.in_sight(&here, &self.seen_monsters, target);
        let (health, max) = match monster {
            Some((monster, health)) => (health, monster.max_health),
            None if target == self.character => session.health(),
            None => self.player_in_sight(state, &here, target)?.health(),
        };
        if let Some(session) = state.sessions.get_mut(&self.character) {
            session.watched = Some(Watched::new(now, target, health));
        }
        Some(share(health, max))
    }
}
