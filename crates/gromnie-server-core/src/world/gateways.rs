//! Gateways: portals that players summon with spells, and that are gone after a while.
//!
//! They're only in memory, so there are none after a restart. In the captures, the same player
//! often had several at once, also of the same portal.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State};
use crate::movement::Position;
use crate::portals::Portal;

/// The IDs that they can have. No other objects do.
const FIRST_ID: u32 = 0x6200_0000;
const LAST_ID: u32 = 0x62FF_FFFF;
/// How far in front of the caster they are, in meters, at the same height: 184 of 198 in the
/// captures. ACE has 3.
const DISTANCE: f64 = 5.0;

#[derive(Debug)]
struct Standing {
    portal: Arc<Portal>,
    /// When it's gone.
    until: f64,
    /// How far ahead that can be, in seconds. If it's further, the clock was set back.
    lasts: f64,
}

impl Standing {
    fn is_over(&self, now: f64) -> bool {
        self.until <= now || self.until > now + self.lasts
    }
}

#[derive(Debug, Default)]
pub(super) struct Gateways {
    all: BTreeMap<u32, Standing>,
    last_id: Option<u32>,
}

impl Gateways {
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

    pub(super) fn get(&self, id: u32) -> Option<&Arc<Portal>> {
        self.all.get(&id).map(|it| &it.portal)
    }

    /// What changed in what `viewer` sees, who saw `seen` before.
    pub(super) fn look(&self, viewer: &Viewer, seen: &mut BTreeMap<u32, Shown>) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        seen.retain(|id, _| {
            let is_there = self.all.contains_key(id);
            if !is_there {
                sightings.push(Sighting::Left(*id));
            }
            is_there
        });
        sightings.extend(self.all.iter().filter_map(|(id, Standing { portal, .. })| {
            let appeared = || Sighting::PortalAppeared(portal.clone());
            viewer.look_at(*id, &portal.position, seen, appeared)
        }));
        sightings
    }
}

impl State {
    /// Take away the gateways that were there for long enough.
    pub(super) fn go_on_with_gateways(&mut self, now: f64) {
        let mut places = Vec::new();
        self.gateways.all.retain(|_, it| {
            let is_over = it.is_over(now);
            if is_over {
                places.push(it.portal.position);
            }
            !is_over
        });
        for place in places {
            self.tell_near([place; 2], None);
        }
    }
}

impl Presence {
    /// Open a gateway in front of the character for so many seconds, which leads where
    /// `portal` does. In the captures, someone in the middle of a jump got one in front of where
    /// they had been before it, on the ground.
    pub(crate) fn summon(&self, now: f64, portal: &Portal, lasts: f64) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get(&self.character) else {
            return;
        };
        // Indoors, this keeps the room of the caster, as the server doesn't know where the
        // rooms are. The client looks for the right one itself.
        let place: Position = session.body.ground().ahead(DISTANCE, 0.0);
        let Some(id) = state.gateways.next_id() else {
            return;
        };
        let standing = Standing {
            portal: Arc::new(portal.gateway(id, place)),
            until: now + lasts,
            lasts,
        };
        state.gateways.all.insert(id, standing);
        state.tell_near([place; 2], None);
    }
}
