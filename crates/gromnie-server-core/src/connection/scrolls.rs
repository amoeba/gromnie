//! Learning spells from scrolls. The character reads the scroll, and the rest comes when
//! that's over.
//!
//! What clients are told, and the order, are what retail servers sent in January 2017.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, GameEvent, WeenieError};
use asheron_rs::gameevents::MagicUpdateSpell;

use super::Connection;
use super::contracts::UsedUp;
use super::spells::layered;
use super::waking::time_left;
use crate::items::is_item_id;
use crate::items::moves::Inventory;
use crate::protocol::encode_message;

/// How long someone reads, in seconds. In the captures, the rest came 1.79 seconds after
/// they began (the median of 1,489).
const READING_TIME: f64 = 1.8;

/// The effect on someone who learns a spell. asheron-rs has no name for it: it's
/// `SkillUpPurple` in ACE's `PlayScript`.
const LEARNED: i32 = 0x1C;

/// The scroll that a character reads.
#[derive(Debug)]
pub(super) struct Reading {
    scroll: u32,
    ends_at: f64,
}

impl Reading {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, READING_TIME)
    }
}

impl Connection {
    /// Start to read a scroll. Returns `None` if it isn't one that the character has.
    pub(super) async fn use_scroll(
        &mut self,
        id: u32,
    ) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) || self.find_scroll(id).await?.is_none() {
            return Ok(None);
        }
        if self.is_busy() {
            return Err(WeenieError::YoureTooBusy);
        }
        // The client stops walking to read.
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        let Some(state) = self.presence.as_ref().and_then(|it| it.read(now)) else {
            outputs.extend(self.build_use_done(WeenieError::YoureTooBusy));
            return Ok(Some(outputs));
        };
        self.reading = Some(Reading {
            scroll: id,
            ends_at: now + READING_TIME,
        });
        // If they were ready to fight, the client is told first that they aren't.
        outputs.extend(self.drain_mailbox());
        outputs.extend(self.build_own_motion(&state, &state.motion));
        Ok(Some(outputs))
    }

    /// What the character has, and the number of the spell on this scroll. `None` if they
    /// don't have it, or it's something else.
    async fn find_scroll(&self, id: u32) -> Result<Option<(Inventory, u16)>, WeenieError> {
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        let item = inventory.carried(id).ok();
        let Some(spell) = item.and_then(|item| item.stack.definition.teaches()) else {
            return Ok(None);
        };
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        Ok(Some((inventory, spell)))
    }

    /// The character has read the scroll. A lot can have happened to it in the meantime.
    pub(super) async fn finish_reading(&mut self, reading: &Reading) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let stands = self.presence.as_ref().and_then(|it| it.end_pose(now));
        let mut outputs = match stands {
            Some(state) => self.build_own_motion(&state, &state.motion),
            None => Vec::new(),
        };
        outputs.extend(match self.learn(reading.scroll).await {
            Ok(outputs) => outputs,
            Err(reason) => self.build_use_done(reason),
        });
        outputs
    }

    /// Learn the spell on this scroll, which is used up.
    ///
    /// Someone who isn't good enough reads that instead, and keeps it. In the captures, that text
    /// had the type for magic, while ACE has another.
    async fn learn(&mut self, scroll: u32) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let found = self.find_scroll(scroll).await?;
        let (inventory, number) = found.ok_or(WeenieError::None)?;
        let spells = self.store.spells().await.map_err(|err| {
            self.log(&format!("STORE_ERROR spells: {err}"));
            failed.clone()
        })?;
        let Some(spell) = spells.into_iter().find(|it| it.id == number) else {
            self.log(&format!("UNKNOWN_SPELL {number} of scroll {scroll}"));
            return Err(failed);
        };
        let locks = self.lock_items(None).await.ok_or(failed.clone())?;
        let old = self.stored_stats().await.ok_or(failed.clone())?;
        let mut stats = old.clone();
        if !stats.spells.learn(spell.id) {
            let mut outputs = self.build_textbox_string("You already know that spell!");
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(outputs);
        }
        if let Some(text) = spell.why_not_learn(&old) {
            let mut outputs = self.build_typed_textbox_string(&text, ChatFragmentType::Magic);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(outputs);
        }
        let used = self.use_up(&locks, scroll, &inventory, [&old, &stats], None);
        let used = used.await.ok_or(failed)?;
        let burden = self.build_new_burden(&used);
        let UsedUp {
            mut outputs, items, ..
        } = used;
        outputs.extend(burden);
        let (id, name) = self.actor_identity();
        self.log(&format!("LEARNED {} by {name} ({id})", spell.name));
        let update = encode_message(&MagicUpdateSpell {
            spell_id: layered(spell.id),
        });
        let event = GameEvent::MagicUpdateSpell as u32;
        outputs.extend(self.build_ordered_game_event(id, event, &update));
        outputs.extend(self.build_textbox_string(&format!("You learn the {} spell.", spell.name)));
        outputs.extend(self.build_script(id, LEARNED, 1.0));
        if let Some(presence) = &self.presence {
            presence.show_effect(LEARNED, 1.0);
        }
        outputs.extend(self.build_used_up(&items));
        let text = "The scroll is destroyed.";
        outputs.extend(self.build_typed_textbox_string(text, ChatFragmentType::Magic));
        outputs.extend(self.build_use_done(WeenieError::None));
        Ok(outputs)
    }
}
