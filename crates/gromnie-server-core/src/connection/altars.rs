//! Using the altars that make players Player Killers, or bring them back under Asheron's
//! protection.
//!
//! What clients are told, the order and the time are those of six uses in retail captures
//! from January 2017. The client asks the player itself whether they're sure.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, Sound, WeenieError, WeenieErrorWithString};

use super::Connection;
use super::waking::time_left;
use crate::experience::CharacterStats;
use crate::fixtures::Fixture;
use crate::killers::{ALTAR_REFUSES, Altar, KillerStatus};
use crate::world::altars::{Answer, Silence};

/// What the player's character sounds like once an altar is done with it.
pub(super) const ANSWER: Sound = Sound::Open;

/// Someone who uses an altar. They can walk away meanwhile, as in the captures.
#[derive(Debug)]
pub(super) struct Praying {
    altar: Altar,
    answer: Answer,
    ends_at: f64,
}

impl Praying {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, self.answer.time(self.altar))
    }
}

impl Connection {
    pub(super) fn start_praying(
        &mut self,
        now: f64,
        fixture: &Fixture,
        altar: Altar,
    ) -> Vec<Vec<u8>> {
        let Some(presence) = self.presence.as_ref().filter(|_| !self.is_busy()) else {
            return self.build_use_done(WeenieError::YoureTooBusy);
        };
        let mut outputs = match presence.use_altar(now, fixture) {
            Ok(answer) => {
                // As in ACE, where being busy ends an attack, but not the stance.
                presence.stop_attacking();
                self.praying = Some(Praying {
                    altar,
                    answer,
                    ends_at: now + answer.time(altar),
                });
                return self.drain_mailbox();
            }
            Err(Silence::Because(reason)) => return self.build_use_done(reason),
            Err(Silence::InUse) => {
                let error = WeenieErrorWithString::TheIsCurrentlyInUse;
                self.build_error_about(error, &fixture.name)
            }
            Err(Silence::IsRecovering) => {
                self.build_error(WeenieError::CannotChangePKStatusWhileRecovering)
            }
            Err(Silence::Refuses) => {
                self.build_typed_textbox_string(ALTAR_REFUSES, ChatFragmentType::Default)
            }
        };
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    /// The time is over.
    pub(super) async fn finish_praying(&mut self, praying: &Praying) -> Vec<Vec<u8>> {
        if praying.answer == Answer::Abhors {
            let mut outputs = self.build_error(WeenieError::YouFeelAHarshDissonance);
            outputs.extend(self.build_use_done(WeenieError::None));
            return outputs;
        }
        let altar = praying.altar;
        // Nobody can become a Player Killer Lite meanwhile.
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let (id, name) = self.actor_identity();
        let status = altar.makes();
        let is_killer = status == KillerStatus::Killer;
        let change = |stats: &mut CharacterStats| {
            if stats.is_player_killer != is_killer {
                // An old one, or that of someone who isn't a Player Killer anymore.
                stats.respite_until = None;
            }
            std::mem::replace(&mut stats.is_player_killer, is_killer) != is_killer
        };
        let Some((stats, is_change)) = self.update_stats(id, change).await else {
            return self.build_use_done(WeenieError::ActionCancelled);
        };
        let text = altar.text(is_change);
        let mut outputs = self.build_typed_textbox_string(text, ChatFragmentType::Default);
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs.extend(self.build_sound_of(id, ANSWER, 1.0));
        self.show_stats(&stats);
        let presence = self.presence.as_ref();
        if let Some(number) = presence.and_then(|it| it.finish_altar((self.now_fn)(), status)) {
            self.log(&format!("KILLER_STATUS {name} ({id}) {status:?}"));
            outputs.extend(self.build_killer_status(id, status, number));
        }
        outputs
    }
}
