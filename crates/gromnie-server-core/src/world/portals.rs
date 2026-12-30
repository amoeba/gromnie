//! What portals are to players: which ones they see, and going through them.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use asheron_rs::enums::WeenieError;
use tokio::sync::OnceCell;

use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::movement::{Correction, Position};
use crate::portals::{Portal, Way};
use crate::store::{Store, StoreError};
use crate::ties::Ties;

/// How long portals refuse someone who went through one, in seconds. In the
/// retail captures, they did for up to 9.76 seconds, and the next time that it
/// worked was after 10.17 or more. ACE has 3.5 (`Portal.cs`).
const WAIT: f64 = 10.0;

/// All portals. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Portals(AssertUnwindSafe<OnceCell<Known>>);

#[derive(Default)]
struct Known {
    /// Those that players can see, by ID.
    placed: BTreeMap<u32, Arc<Portal>>,
    /// Those that stand nowhere. Gems open ways to them, to which players can be tied.
    unplaced: Vec<Arc<Portal>>,
}

/// What came of going into a portal: where the client's character is now, or why
/// it isn't somewhere else.
pub(crate) type Passage = Result<Correction, WeenieError>;

impl Portals {
    pub(super) fn are_loaded(&self) -> bool {
        self.0.initialized()
    }

    pub(super) fn has(&self, id: u32) -> bool {
        self.0.get().is_some_and(|all| all.placed.contains_key(&id))
    }

    fn all(&self) -> impl Iterator<Item = &Arc<Portal>> {
        self.0.get().into_iter().flat_map(|all| all.placed.values())
    }

    /// One of this class, which can also be one that stands nowhere. All of them lead to the same
    /// place.
    pub(super) fn of_class(&self, class: u32) -> Option<&Arc<Portal>> {
        let unplaced = self.0.get().into_iter().flat_map(|all| &all.unplaced);
        let mut all = self.all().chain(unplaced);
        all.find(|portal| portal.class == class)
    }

    /// What changed in what `viewer` sees, who saw `seen` before.
    pub(super) fn look(&self, viewer: &Viewer, seen: &mut BTreeMap<u32, Shown>) -> Vec<Sighting> {
        let look = |portal: &Arc<Portal>| {
            let appeared = || Sighting::PortalAppeared(portal.clone());
            viewer.look_at(portal.id, &portal.position, seen, appeared)
        };
        self.all().filter_map(look).collect()
    }

    /// The first one that someone who went this way got into.
    pub(super) fn entered_on(&self, way: &Way) -> Option<&Arc<Portal>> {
        self.all().find(|portal| portal.is_entered_on(way))
    }
}

impl World {
    /// The portal that a gem opens a way to. `None` if it isn't known.
    pub(crate) fn portal_for_gem(&self, class: u32) -> Option<Arc<Portal>> {
        self.portals.of_class(class).cloned()
    }

    /// Load the portals unless the world has them already. Without the NPCs and
    /// monsters, this does nothing, as it isn't clear which IDs are free then.
    /// Returns what's wrong with those that are left out, as lines for the log.
    pub(crate) async fn load_portals(&self, store: &dyn Store) -> Result<Vec<String>, StoreError> {
        let mut problems = Vec::new();
        if !*self.monsters_known.lock().await {
            return Ok(problems);
        }
        let mut is_new = false;
        let load = async {
            let mut portals = Known::default();
            for record in store.portals().await? {
                let (id, class) = (record.id, record.class);
                let is_free = self.npcs.get(id).is_none() && !self.lock().monsters.has(id);
                match record.portal().filter(|_| is_free) {
                    Some(portal) if id == 0 => portals.unplaced.push(Arc::new(portal)),
                    Some(portal) => {
                        portals.placed.insert(id, Arc::new(portal));
                    }
                    None if id == 0 => problems.push(format!("UNUSABLE_PORTAL of class {class}")),
                    None => problems.push(format!("UNUSABLE_PORTAL 0x{id:08X}")),
                }
            }
            is_new = true;
            Ok(portals)
        };
        self.portals.0.get_or_try_init(|| load).await?;
        if is_new {
            // If this failed before, there can be players already.
            for session in self.lock().sessions.values_mut() {
                session.tell_about_players();
            }
        }
        Ok(problems)
    }
}

impl State {
    /// Take a character through a portal, unless it's not for them. `None` if
    /// they aren't here.
    pub(super) fn pass(&mut self, now: f64, character: u32, portal: &Portal) -> Option<Passage> {
        let session = self.sessions.get_mut(&character)?;
        let waits = |at: f64| (0.0..WAIT).contains(&(now - at));
        if session.passed_portal_at.is_some_and(waits) {
            return Some(Err(WeenieError::YouHaveBeenTeleportedTooRecently));
        }
        if session.cannot_escape(now) {
            return Some(Err(WeenieError::YouHaveBeenInPKBattleTooRecently));
        }
        if let Some(reason) = portal.refuses(session.member.level) {
            return Some(Err(reason));
        }
        let quest = portal.quest.as_ref();
        let stamp = quest.and_then(|quest| session.quests.get(&quest.name).copied());
        if !portal.is_open_to(stamp, now) {
            return Some(Err(WeenieError::YouMustCompleteQuestToUsePortal));
        }
        session.passed_portal_at = Some(now);
        // As in ACE, Portal Recall leads through the last one that it can lead through.
        if portal.can_be_recalled() {
            let ties = Ties {
                last_portal: Some(portal.lasting_class()),
                ..session.body.ties()
            };
            session.body.set_ties(ties);
        }
        self.teleport(now, character, portal.destination).map(Ok)
    }
}

impl Presence {
    /// Take the player through a portal, unless it's not for them. Returns `None`
    /// if another connection plays the character now.
    pub(crate) fn pass(&self, now: f64, portal: &Portal) -> Option<Passage> {
        self.world()?.pass(now, self.character, portal)
    }

    /// The portal or gateway with this ID, if the client was told about it and it's in sight
    /// of someone at `here`.
    pub(super) fn portal_in_sight(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<Arc<Portal>> {
        let (portal, seen) = match state.gateways.get(id) {
            Some(gateway) => (gateway, &self.seen_gateways),
            None => (
                self.world.portals.0.get()?.placed.get(&id)?,
                &self.seen_portals,
            ),
        };
        let sees = seen.contains_key(&id) && here.can_see(&portal.position, true);
        sees.then(|| portal.clone())
    }
}
