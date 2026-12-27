//! Becoming a Player Killer Lite with `/pklite`, and telling clients who is one.
//!
//! All of this is what retail servers sent in January 2017.

use std::time::Duration;

use asheron_rs::enums::{CharacterOptions2, PropertyInt, Sound, WeenieError};
use asheron_rs::messages::s2c::QualitiesUpdateInt;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::waking::time_left;
use crate::killers::{KillerStatus, TURNING_TIME};
use crate::movement::Position;
use crate::protocol::{OPCODE_QUALITIES_UPDATE_INT, encode_message};

/// The number of the option to read who defeated which Player Killer, from ACE's
/// CharacterOption (`ListenToPKDeathMessages`). Clients leave out those lines without it.
const READ_DEFEATS: u32 = 0x34;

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
        if self.is_busy() {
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
        outputs.extend(self.build_start(&start));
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

    /// Change the option to read who was defeated, if it's that one. Returns whether it is.
    pub(super) async fn handle_defeat_option(&self, option: u32, on: bool) -> bool {
        if option == READ_DEFEATS {
            self.read_defeats(on).await;
        }
        option == READ_DEFEATS
    }

    pub(super) async fn set_defeat_option(&self, all: CharacterOptions2) {
        self.read_defeats(all.contains(CharacterOptions2::HEAR_PKDEATH))
            .await;
    }

    async fn read_defeats(&self, on: bool) {
        // Only if no other connection plays the character by now.
        if self.presence.as_ref().is_some_and(|it| !it.is_replaced()) {
            self.save(|stats| stats.ignores_defeats = !on).await;
        }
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
