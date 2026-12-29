//! Looking into containers that aren't the player's own, such as corpses. Which there
//! are, and who may open them, is in `world::containers`.
//!
//! In the captures from Solclaim, Verdantine and Morningthaw, players used a container
//! to open it, and used it again to close it. If it wasn't possible, they read why.

use asheron_rs::enums::{GameEvent, Sound, WeenieError, WeenieErrorWithString};
use asheron_rs::gameactions::InventoryNoLongerViewingContents;
use asheron_rs::gameevents::ItemStopViewingObjectContents;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::items::parse;
use crate::items::Move;
use crate::items::moves::Inventory;
use crate::protocol;
use crate::world::containers::{Opening, Reached};
use crate::world::ground::OutOfReach;

impl Connection {
    /// Open a container, or close it. `None` if there's none with this ID.
    pub(super) async fn use_container(&mut self, now: f64, id: u32) -> Option<Vec<Vec<u8>>> {
        let mut outputs = match self.presence.as_mut()?.open(now, id)? {
            Opening::Opened { instead_of } => {
                let mut outputs = Vec::new();
                if let Some(other) = instead_of {
                    outputs.extend(self.build_closed(other));
                }
                match self.load_container(id).await {
                    Some(contents) => outputs.extend(self.build_inside(id, &contents)),
                    None => {
                        if let Some(presence) = &self.presence {
                            presence.give_up_opening(id);
                        }
                        outputs.extend(self.build_use_done(WeenieError::ActionCancelled));
                        return Some(outputs);
                    }
                }
                outputs
            }
            Opening::Closed => {
                let mut outputs = self.build_closed(id);
                // How a chest is now
                outputs.extend(self.drain_mailbox());
                outputs
            }
            Opening::Refused(message) => self.build_status(&message),
            // Others hear it too: see `State::show_locked`.
            Opening::Locked(message) => {
                let mut outputs = self.build_status(&message);
                outputs.extend(self.build_sound_of(id, Sound::OpenFailDueToLock, 1.0));
                outputs
            }
            Opening::Denied(message) => {
                // The only one where the sound came last
                let mut outputs = self.build_status(&message);
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs.extend(self.build_sound_of(id, Sound::OpenFailDueToLock, 1.0));
                return Some(outputs);
            }
            Opening::NotTheirs(Some(name)) => {
                let error = WeenieErrorWithString::ItemUnusableOnHookCannotOpen;
                self.build_error_about(error, &name)
            }
            Opening::NotTheirs(None) => self.build_error(WeenieError::HookItemNotUsableCannotOpen),
            Opening::Hidden(Some(name)) => {
                let error = WeenieErrorWithString::ItemUnusableOnHookCanOpen;
                self.build_error_about(error, &name)
            }
            Opening::Hidden(None) => self.build_error(WeenieError::HookItemNotUsableCanOpen),
            Opening::TooFar => Vec::new(),
        };
        outputs.extend(self.build_use_done(WeenieError::None));
        Some(outputs)
    }

    /// The client closed a container by itself, such as when the player walked away. As in
    /// the captures, it isn't told anything about that.
    pub(super) fn handle_no_longer_viewing(&mut self, action_data: &[u8]) {
        let Some(closed) = parse::<InventoryNoLongerViewingContents>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_NO_LONGER_VIEWING size={}",
                action_data.len()
            ));
            return;
        };
        let now = (self.now_fn)();
        if let Some(presence) = &mut self.presence {
            presence.close(now, closed.object_id.0);
        }
    }

    /// What's in a container, or `None` if the store failed.
    async fn load_container(&self, id: u32) -> Option<Inventory> {
        if let Some(items) = self.world.unstored(id) {
            let result = async {
                // Something can be left of an earlier container with the same ID.
                let before = self.store.list_items(id).await?;
                if before.is_empty() && items.is_empty() {
                    return Ok(true);
                }
                let planned = Move::fill(before, &items);
                let moved = self.store.move_items(id, &planned).await?;
                Ok::<_, crate::store::StoreError>(moved.is_some())
            };
            match result.await {
                Ok(true) => self.world.has_stored(id),
                Ok(false) => {
                    self.log(&format!("OUTDATED_CONTAINER 0x{id:08X}"));
                    return None;
                }
                Err(err) => {
                    self.log(&format!("STORE_ERROR container 0x{id:08X}: {err}"));
                    return None;
                }
            }
        }
        self.load_items(id).await
    }

    /// The container that this is, or that has this item, and everything in it. `None` if
    /// the player doesn't look into that.
    pub(super) async fn reach_into(
        &self,
        target: u32,
    ) -> Result<Option<(Reached, Inventory)>, WeenieError> {
        let presence = self.presence.as_ref();
        let reached = match presence.and_then(|presence| presence.reach_into(target)) {
            None => return Ok(None),
            Some(Ok(reached)) => reached,
            Some(Err(OutOfReach::Unknown)) => {
                return Err(WeenieError::IllegalInventoryTransaction);
            }
            Some(Err(OutOfReach::TooFar)) => return Err(WeenieError::YouHaveMovedTooFar),
        };
        let contents = self.load_items(reached.container).await;
        Ok(Some((
            reached,
            contents.ok_or(WeenieError::ActionCancelled)?,
        )))
    }

    /// The list of what's in it, and in each pack there, and then all of that.
    fn build_inside(&mut self, id: u32, contents: &Inventory) -> Vec<Vec<u8>> {
        let mut items: Vec<_> = contents.contents(0).cloned().collect();
        let mut outputs = self.build_contents(id, &items);
        let packs = items.iter().filter(|it| it.stack.capacity().is_some());
        let packs: Vec<u32> = packs.map(|it| it.id).collect();
        for pack in packs {
            let inside: Vec<_> = contents.contents(pack).cloned().collect();
            outputs.extend(self.build_contents(pack, &inside));
            items.extend(inside);
        }
        if let Some(presence) = &mut self.presence {
            presence.look_into(id, items.clone());
        }
        // A chest opens before the client is told more about that.
        outputs.extend(self.drain_mailbox());
        outputs.extend(self.build_objects(id, contents, &items));
        outputs
    }

    fn build_closed(&mut self, id: u32) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemStopViewingObjectContents {
            object_id: ObjectId(id),
        });
        let event = GameEvent::ItemStopViewingObjectContents as u32;
        self.build_ordered_game_event(character_id, event, &payload)
    }
}
