//! What NPCs are to players: whom they see, and whom they can use.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use tokio::sync::OnceCell;

use super::{Presence, Sighting, World};
use crate::movement::Position;
use crate::npcs::Npc;
use crate::store::{Store, StoreError};

/// How often an account can use something: this many times at once, and then
/// once per interval, in seconds.
pub(super) const USES: (u32, f64) = (5, 1.0);

/// All NPCs, by ID. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Npcs(AssertUnwindSafe<OnceCell<BTreeMap<u32, Arc<Npc>>>>);

impl Npcs {
    fn all(&self) -> impl Iterator<Item = &Arc<Npc>> {
        self.0.get().into_iter().flat_map(BTreeMap::values)
    }

    fn get(&self, id: u32) -> Option<&Arc<Npc>> {
        self.0.get()?.get(&id)
    }

    /// What changed in what someone at `here` sees, who saw `seen` before.
    pub(super) fn look(&self, here: &Position, seen: &mut BTreeSet<u32>) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        for npc in self.all() {
            let already = seen.contains(&npc.id);
            match (already, here.can_see(&npc.position, already)) {
                (true, false) => {
                    seen.remove(&npc.id);
                    sightings.push(Sighting::Left(npc.id));
                }
                (false, true) => {
                    seen.insert(npc.id);
                    sightings.push(Sighting::NpcAppeared(npc.clone()));
                }
                _ => {}
            }
        }
        sightings
    }
}

impl World {
    /// Load the NPCs unless the world has them already. Returns the IDs of those
    /// that clients can't be told about, which are left out.
    ///
    /// If this failed before, there can be players already. They're told, wherever
    /// they are.
    pub(crate) async fn load_npcs(&self, store: &dyn Store) -> Result<Vec<u32>, StoreError> {
        let mut unusable = Vec::new();
        let load = async {
            let mut npcs = BTreeMap::new();
            for record in store.npcs().await? {
                let id = record.id;
                match record.npc() {
                    Some(npc) => {
                        npcs.insert(id, Arc::new(npc));
                    }
                    None => unusable.push(id),
                }
            }
            Ok(npcs)
        };
        let mut is_new = false;
        let load = async {
            let npcs = load.await?;
            is_new = true;
            Ok(npcs)
        };
        self.npcs.0.get_or_try_init(|| load).await?;
        if is_new {
            let mut state = self.lock();
            for session in state.sessions.values_mut() {
                session.tell_about_players();
            }
        }
        Ok(unusable)
    }
}

/// What came of using something.
#[derive(Debug, PartialEq)]
pub(crate) enum Used {
    /// The player did this too often.
    TooOften,
    /// The player sees nothing with that ID that can be used. This says the same
    /// about what's out of sight, or doesn't exist.
    Nothing,
    TooFar,
    Npc(Arc<Npc>),
}

impl Presence {
    /// The NPC with this ID, if the client was told about it and it's in sight
    /// of someone at `here`.
    pub(super) fn npc_in_sight(&self, here: &Position, id: u32) -> Option<Arc<Npc>> {
        let npc = self.world.npcs.get(id)?;
        let sees = self.seen_npcs.contains(&id) && here.can_see(&npc.position, true);
        sees.then(|| npc.clone())
    }

    /// Use something that the client named. Returns `None` if another connection
    /// plays the character now.
    pub(crate) fn use_object(&self, now: f64, target: u32) -> Option<Used> {
        let mut state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let here = *session.body.position();
        let account = session.account.clone();
        if !state.uses.allow(now, &account) {
            return Some(Used::TooOften);
        }
        Some(match self.npc_in_sight(&here, target) {
            None => Used::Nothing,
            Some(npc) if !here.can_reach(&npc.position) => Used::TooFar,
            Some(npc) => Used::Npc(npc),
        })
    }
}
