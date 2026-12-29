//! Recalling: going to the last lifestone, the own house or the starting town.
//!
//! What clients are told about the first two, the order and the time are those of 319
//! recalls to lifestones and 139 to houses in retail captures from January 2017.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, WeenieError};

use super::Connection;
use super::waking::time_left;
use crate::movement::{Correction, Position};
use crate::world::Presence;
use crate::world::recalls::{Recall, Start};

/// How long recalls to lifestones and houses take, in seconds. It's the median of the
/// captures for both.
const RECALL_TIME: f64 = 15.0;

/// Someone who's on their way in a moment.
#[derive(Debug)]
pub(super) struct Recalling {
    /// What the client asked for, for the log.
    name: String,
    from: Position,
    to: Position,
    ends_at: f64,
}

impl Recalling {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, RECALL_TIME)
    }
}

impl Connection {
    /// Take the character to the town where it started, instead of a place that isn't in
    /// the world. Returns what the client is told.
    pub(super) async fn handle_recall(&mut self, name: &str) -> Vec<Vec<u8>> {
        if self.fought_lately() {
            return self.build_error(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        // As in ACE
        if self.is_occupied() || self.is_dying() {
            return self.build_error(WeenieError::YoureTooBusy);
        }
        self.teleport_with(name, Presence::recall).await
    }

    /// Start to go to where the character used a lifestone last, or to the town where it
    /// started. Returns what the client is told.
    pub(super) fn handle_lifestone_recall(&mut self, name: &str) -> Vec<Vec<u8>> {
        self.start_recall(name, Presence::recall_to_lifestone)
    }

    /// Start to go to the crystal of the account's house. As in retail, that's refused
    /// without one.
    pub(super) async fn handle_house_recall(&mut self, name: &str) -> Vec<Vec<u8>> {
        let account = self.flow.account.clone().unwrap_or_default();
        self.settle_rents().await;
        let house = self.world.home_of(&account).map(|home| home.house.house);
        self.start_recall(name, |presence, now| match house {
            Some(house) => presence.recall_to_house(now, house),
            None => Some(Err(WeenieError::YouMustOwnHouseToUseCommand)),
        })
    }

    /// Whether another player hit this one a moment ago, or the other way around. As in
    /// ACE, that's asked before anything else, and only when a recall starts.
    fn fought_lately(&self) -> bool {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        presence.is_some_and(|it| it.cannot_escape(now))
    }

    fn start_recall(
        &mut self,
        name: &str,
        start: impl FnOnce(&Presence, f64) -> Option<Result<Recall, WeenieError>>,
    ) -> Vec<Vec<u8>> {
        if self.fought_lately() {
            return self.build_error(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        if self.is_busy() {
            return self.build_error(WeenieError::YoureTooBusy);
        }
        // The client stops walking for the motion.
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        let started = self.presence.as_ref().and_then(|it| start(it, now));
        // Before the mailbox is read, as news of their death in it ends the recall.
        if let Some(Ok(recall)) = &started {
            self.recalling = Some(Recalling {
                name: name.into(),
                from: recall.start.from,
                to: recall.to,
                ends_at: now + RECALL_TIME,
            });
        }
        // If they were ready to fight, the client is told first that they aren't.
        outputs.extend(self.drain_mailbox());
        match started {
            Some(Ok(recall)) => outputs.extend(self.build_start(&recall.start)),
            Some(Err(reason)) => outputs.extend(self.build_error(reason)),
            None => {}
        }
        outputs
    }

    /// Show the client that its own character starts something that takes a while.
    pub(super) fn build_start(&mut self, start: &Start) -> Vec<Vec<u8>> {
        let mut outputs = self.build_own_gesture(&start.state, |number| start.deed.command(number));
        outputs.extend(self.build_starts(&start.text));
        outputs
    }

    /// Tell the client that someone near starts something like that.
    pub(super) fn build_starts(&mut self, text: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(text, ChatFragmentType::Recall)
    }

    /// The time is over. It doesn't work for someone who went away meanwhile.
    pub(super) async fn finish_recall(&mut self, recalling: Recalling) -> Vec<Vec<u8>> {
        let presence = self.presence.as_ref();
        match presence.and_then(|it| it.is_still_at(&recalling.from)) {
            Some(true) => {
                let go = |it: &Presence, now| it.go_to(now, recalling.to);
                self.teleport_with(&recalling.name, go).await
            }
            Some(false) => self.build_error(WeenieError::YouHaveMovedTooFar),
            // Another connection plays the character now.
            None => Vec::new(),
        }
    }

    /// Have `go` take the character away. Returns what the client is told.
    pub(super) async fn teleport_with(
        &mut self,
        name: &str,
        go: impl FnOnce(&Presence, f64) -> Option<Correction>,
    ) -> Vec<Vec<u8>> {
        let (id, actor_name) = self.actor_identity();
        self.log(&format!("Teleporting {actor_name} ({id}) via {name}"));
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        let correction = self.presence.as_ref().and_then(|it| go(it, now));
        if let Some(correction) = correction {
            outputs.extend(self.build_correction(correction));
        }
        self.load_rooms().await;
        outputs.extend(self.drain_mailbox());
        outputs
    }
}
