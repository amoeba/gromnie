//! Becoming a Player Killer Lite with `/pklite`, and telling clients who is one.
//!
//! All of this is what retail servers sent in January 2017.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, PropertyInt, Sound, WeenieError};
use asheron_rs::messages::s2c::QualitiesUpdateInt;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::waking::time_left;
use crate::killers::{KillerStatus, TURNING_TIME};
use crate::movement::Position;
use crate::protocol::{OPCODE_QUALITIES_UPDATE_INT, encode_message};

/// Someone who becomes a Player Killer Lite in a moment.
#[derive(Debug)]
pub(super) struct Turning {
    from: Position,
    ends_at: f64,
}

impl Turning {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, TURNING_TIME)
    }
}

impl Connection {
    /// Start to become a Player Killer Lite. Returns what the client is told.
    pub(super) fn handle_pk_lite(&mut self) -> Vec<Vec<u8>> {
        if self.turning.is_some() || self.crafting.is_some() {
            return self.build_error(WeenieError::YoureTooBusy);
        }
        // The client stops walking for the motion.
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        let started = self.presence.as_ref().and_then(|it| it.start_pk_lite(now));
        let start = match started {
            Some(Ok(start)) => start,
            Some(Err(reason)) => {
                outputs.extend(self.build_error(reason));
                return outputs;
            }
            None => {
                outputs.extend(self.drain_mailbox());
                return outputs;
            }
        };
        self.turning = Some(Turning {
            from: start.from,
            ends_at: now + TURNING_TIME,
        });
        // If they were ready to fight, the client is told first that they aren't.
        outputs.extend(self.drain_mailbox());
        outputs.extend(self.build_own_turning(&start.state));
        let (_, name) = self.actor_identity();
        outputs.extend(self.build_looks_for_fight(&name));
        outputs
    }

    /// The time is over. It doesn't work for someone who went away meanwhile.
    pub(super) fn finish_turning(&mut self, turning: &Turning) -> Vec<Vec<u8>> {
        let presence = self.presence.as_ref();
        let (id, name) = self.actor_identity();
        match presence.and_then(|it| it.finish_pk_lite(&turning.from)) {
            Some(Ok((status, number))) => {
                self.log(&format!("PK_LITE {name} ({id})"));
                let mut outputs = self.build_error(WeenieError::YouAreNowPKLite);
                outputs.extend(self.build_killer_status(id, status, number));
                outputs
            }
            Some(Err(reason)) => self.build_error(reason),
            None => Vec::new(),
        }
    }

    pub(super) fn build_looks_for_fight(&mut self, name: &str) -> Vec<Vec<u8>> {
        let text = format!("{name} is looking for a fight!");
        self.build_typed_textbox_string(&text, ChatFragmentType::Recall)
    }

    /// Tell the client that someone's status changed. `number` is that of the change.
    pub(super) fn build_killer_status(
        &mut self,
        id: u32,
        status: KillerStatus,
        number: u8,
    ) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        if status == KillerStatus::Lite {
            outputs.extend(self.build_sound_of(id, Sound::Open, 1.0));
        }
        let payload = encode_message(&QualitiesUpdateInt {
            sequence: number,
            object_id: ObjectId(id),
            key: PropertyInt::PlayerKillerStatus,
            value: status.number(),
        });
        outputs.extend(self.build_ui_message(OPCODE_QUALITIES_UPDATE_INT, &payload));
        outputs
    }
}
