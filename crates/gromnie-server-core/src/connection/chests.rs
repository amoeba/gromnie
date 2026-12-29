//! Unlocking chests with a key: see `locks` for lockpicks. What comes after that is in `containers`.
//!
//! The messages and their order are what retail servers sent in January 2017, when 23
//! players used their key on the chest in Holtburg.
//!
//! TODO: Doors can have keys too.

use asheron_rs::enums::{PropertyBool, PropertyInt, S2CMessage, Sound, WeenieError};
use asheron_rs::messages::s2c::QualitiesUpdateBool;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::errands::Task;
use super::healing::count;
use crate::items::is_item_id;
use crate::items::moves::Inventory;
use crate::protocol;
use crate::world::Door;
use crate::world::errands::Goal;

impl Connection {
    /// Use a key on something, once the character has walked there. Returns `None` if it
    /// isn't a key that the character has.
    pub(super) async fn start_unlocking(&mut self, key: u32, on: u32) -> Option<Vec<Vec<u8>>> {
        // Nobody walks there for nothing.
        if let Err(reason) = self.key_for(key, on).await? {
            return Some(self.build_use_done(reason));
        }
        Some(self.go_and_do(Task::Unlock { key, on }).await)
    }

    /// Everything that the player has, or why they can't use this key on that. `None` if
    /// it isn't a key that they have.
    async fn key_for(&self, key: u32, on: u32) -> Option<Result<Inventory, WeenieError>> {
        if !self.has_character() || !is_item_id(key) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        // Whoever uses something else finds out about a failure there.
        let inventory = self.load_items(character_id).await?;
        let definition = &inventory.carried(key).ok()?.stack.definition;
        let unlocks = definition.unlocks.clone()?;
        if self.is_busy() {
            return Some(Err(WeenieError::YoureTooBusy));
        }
        if self.is_traded(key) {
            return Some(Err(WeenieError::TradeItemBeingTraded));
        }
        let refused = self.presence.as_ref()?.refuses_key(on, &unlocks);
        Some(refused.map_or(Ok(inventory), Err))
    }

    /// The character is near enough. This checks everything again.
    pub(super) async fn do_unlock(&mut self, key: u32, on: u32) -> Vec<Vec<u8>> {
        match self.unlock(key, on).await {
            Ok(outputs) => outputs,
            Err(reason) => self.build_use_done(reason),
        }
    }

    async fn unlock(&mut self, key: u32, on: u32) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        // Nobody else can use up a key for the same chest in the meantime.
        let _locks = self.lock_items(Some(on)).await.ok_or(failed.clone())?;
        let inventory = self.key_for(key, on).await;
        let inventory = inventory.ok_or(WeenieError::None)??;
        let presence = self.presence.as_ref();
        let progress = presence.and_then(|it| it.progress_to(Goal::Use(on)));
        if !progress.is_some_and(|it| it.is_enough) {
            return Err(WeenieError::YouHaveMovedTooFar);
        }
        let exchange = inventory.use_once(key);
        let mut exchange = exchange.map_err(|_| WeenieError::YouCannotUseThatItem)?;
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_KEY of {character_id}"),
                });
                return Err(failed);
            }
        };
        let now = (self.now_fn)();
        let mut name = String::new();
        if let Some(presence) = &self.presence {
            presence.unlock(now, on);
            name = presence.name_of_container(on).unwrap_or_default();
        }
        let (mut outputs, old) =
            self.settle_exchange("Unlocking", on, &inventory, &mut exchange, moved);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        for key in &exchange.taken {
            let is_gone = key.stack.amount == 0;
            let rest = match key.stack.uses() {
                Some((left, _)) if !is_gone => format!("has {} left", count(left.into(), "use")),
                _ => "is used up".into(),
            };
            let text = format!("The {name} has been unlocked.\nYour key {rest}.");
            outputs.extend(self.build_textbox_string(&text));
            outputs.extend(self.build_use_done(WeenieError::None));
            outputs.extend(if is_gone {
                self.build_item_gone(key.id)
            } else {
                self.build_uses(key)
            });
        }
        // How the chest is now
        outputs.extend(self.drain_mailbox());
        Ok(outputs)
    }

    /// Show the client that a chest or a door is locked now, or isn't anymore.
    pub(super) fn build_lock_turned(&mut self, id: u32, lock: Door) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&QualitiesUpdateBool {
            // Retail's first one was 0.
            sequence: lock.turns.wrapping_sub(1) as u8,
            object_id: ObjectId(id),
            key: PropertyBool::Locked,
            value: lock.is_locked,
        });
        let mut outputs = self.build_ui_message(S2CMessage::QualitiesUpdateBool as u32, &payload);
        // Picking a lock sounds different.
        if !lock.is_locked && lock.has_key {
            outputs.extend(self.build_sound_of(id, Sound::LockSuccess, 1.0));
        }
        outputs
    }
}
