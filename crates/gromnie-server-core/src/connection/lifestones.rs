//! Using a lifestone: the character comes back to where it did that last.
//!
//! What clients are told, the order and the time are those of 204 uses in retail captures
//! from January 2017, on nine servers.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, Sound, WeenieError};

use super::Connection;
use super::waking::time_left;
use crate::fixtures::Fixture;
use crate::movement::Position;
use crate::world::Presence;

/// How long it takes, in seconds. In the captures, it was 5.69 (the median of 200).
const ATTUNING_TIME: f64 = 5.7;

/// Someone who uses a lifestone.
#[derive(Debug)]
pub(super) struct Attuning {
    /// Where the lifestone is.
    at: Position,
    ends_at: f64,
}

impl Attuning {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, ATTUNING_TIME)
    }
}

impl Connection {
    /// Take the character to where it used a lifestone last, or to the town where it
    /// started. Returns what the client is told.
    pub(super) async fn handle_lifestone_recall(&mut self, name: &str) -> Vec<Vec<u8>> {
        self.recall_with(name, Presence::recall_to_lifestone).await
    }

    pub(super) fn start_attuning(&mut self, now: f64, lifestone: &Fixture) -> Vec<Vec<u8>> {
        let started = match self.is_busy() {
            true => None,
            false => self
                .presence
                .as_ref()
                .and_then(|it| it.attune(now, lifestone)),
        };
        let Some(state) = started else {
            return self.build_use_done(WeenieError::YoureTooBusy);
        };
        self.attuning = Some(Attuning {
            at: lifestone.position,
            ends_at: now + ATTUNING_TIME,
        });
        // If they were ready to fight, the client is told first that they aren't.
        let mut outputs = self.drain_mailbox();
        outputs.extend(self.build_own_attuning(&state));
        outputs.extend(self.build_sound_of(lifestone.id, Sound::LifestoneOn, 1.0));
        outputs
    }

    /// The time is over. It doesn't work for someone who went away meanwhile.
    pub(super) async fn finish_attuning(&mut self, attuning: &Attuning) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        match presence.and_then(|it| it.finish_attuning(now, &attuning.at)) {
            Some(Ok(())) => {}
            Some(Err(reason)) => {
                let mut outputs = self.build_error(reason);
                outputs.extend(self.build_use_done(WeenieError::None));
                return outputs;
            }
            // Another connection plays the character now.
            None => return Vec::new(),
        }
        let (id, name) = self.actor_identity();
        self.log(&format!("ATTUNED {name} ({id})"));
        // If this fails, it's stored later.
        self.save_played(id, self.take_played()).await;
        let mut outputs = self.drain_mailbox();
        outputs.extend(self.build_use_done(WeenieError::None));
        let text = "You have attuned your spirit to this Lifestone. You will resurrect here after you die.";
        outputs.extend(self.build_typed_textbox_string(text, ChatFragmentType::Magic));
        outputs
    }
}
