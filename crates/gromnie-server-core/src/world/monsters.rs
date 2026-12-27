//! What monsters are to players: which ones they see, and how healthy those are.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::view::{Shown, Viewer};
use super::{Presence, Sighting, World};
use crate::monsters::Monster;
use crate::movement::Position;
use crate::store::{Store, StoreError};

/// A monster in the world, and what happened to it.
struct Living {
    monster: Arc<Monster>,
    health: u32,
}

/// All monsters, by ID.
#[derive(Default)]
pub(super) struct Monsters(BTreeMap<u32, Living>);

impl Monsters {
    pub(super) fn has(&self, id: u32) -> bool {
        self.0.contains_key(&id)
    }

    /// What changed in what `viewer` sees, who saw `seen` before.
    pub(super) fn look(&self, viewer: &Viewer, seen: &mut BTreeMap<u32, Shown>) -> Vec<Sighting> {
        let look = |(id, living): (&u32, &Living)| {
            let appeared = || Sighting::MonsterAppeared(living.monster.clone());
            viewer.look_at(*id, &living.monster.position, seen, appeared)
        };
        self.0.iter().filter_map(look).collect()
    }

    /// The monster with this ID and its health, if it's among those `seen` before
    /// and someone at `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, Shown>,
        id: u32,
    ) -> Option<(Arc<Monster>, u32)> {
        let living = self.0.get(&id)?;
        let sees = seen.contains_key(&id) && here.can_see(&living.monster.position, true);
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

impl Presence {
    /// The health of a player, an NPC or a monster that's in sight, from 0 to 1.
    /// `None` if there's nothing to tell.
    pub(crate) fn health_of(&self, target: u32) -> Option<f32> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let here = session.body.position();
        if self.npc_in_sight(here, target).is_some() {
            return Some(1.0);
        }
        let monster = state.monsters.in_sight(here, &self.seen_monsters, target);
        let (health, max) = match monster {
            Some((monster, health)) => (health, monster.max_health),
            None if target == self.character => session.health(),
            None => self.player_in_sight(&state, here, target)?.health(),
        };
        Some((f64::from(health) / f64::from(max.max(1))).clamp(0.0, 1.0) as f32)
    }
}
