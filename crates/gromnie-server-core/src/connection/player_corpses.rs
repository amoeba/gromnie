//! Telling a player who died what they lost, and where their corpse is. The rest is in
//! `world::player_corpses`.

use asheron_rs::enums::ContainerProperties;

use super::Connection;
use crate::world::player_corpses::Prepared;

impl Connection {
    /// Whether the character died, and its corpse isn't there yet.
    pub(super) fn has_to_leave_corpse(&self) -> bool {
        let has_died = self.presence.as_ref().is_some_and(|it| it.has_died());
        has_died && self.can_store_death()
    }

    /// Whether this connection stores what a death does. While the character logs off,
    /// that's up to `store_log_off`, or to `World::leave_late_corpses` if it doesn't come
    /// back before that.
    pub(super) fn can_store_death(&self) -> bool {
        let Some(logging_off) = &self.logging_off else {
            return true;
        };
        logging_off.is_stored() && !self.is_falling()
    }

    /// Leave a corpse with what the character loses, if it just died. Returns what the
    /// client is told, which is what retail servers sent.
    pub(super) async fn leave_corpse(&mut self) -> Vec<Vec<u8>> {
        if !self.has_to_leave_corpse() {
            return Vec::new();
        }
        let Some(locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let (id, _) = self.actor_identity();
        let now = (self.now_fn)();
        let Prepared {
            death,
            record,
            inventory,
            lost,
            contents,
        } = match self.world.prepare_corpse(&*self.store, id, now).await {
            Ok(Some(corpse)) => corpse,
            Ok(None) => return Vec::new(),
            Err(err) => {
                self.log(&format!("STORE_ERROR corpse of {id}: {err}"));
                return Vec::new();
            }
        };
        let planned = &lost.planned;
        self.flow.died_at = Some(death.position);
        let changed = self.change_items(&locks, None, None, &inventory, planned);
        let changed = changed.await;
        self.flow.died_at = None;
        let contents = changed.as_ref().map_or(0, |_| contents);
        let mut outputs = Vec::new();
        if let Ok((totals, _)) = changed {
            outputs.extend(totals);
            for item in &lost.whole {
                let kind = ContainerProperties::None;
                outputs.extend(self.build_item_position(*item, record.id, 0, kind));
            }
            for item in &lost.spent {
                outputs.extend(self.build_item_gone(*item));
            }
            for item in &lost.left {
                outputs.extend(self.build_stack_size(item));
            }
            outputs.extend(self.build_textbox_string(&lost.message));
        }
        if let Some(place) = death.position.coordinates() {
            let text = format!("Your corpse is located at ({place}).");
            outputs.extend(self.build_textbox_string(&text));
        }
        self.world.lay_out(&record, &death, contents);
        outputs
    }

    /// The same for the character `id` that left while it fell, without telling anyone.
    pub(super) async fn leave_corpse_behind(&self, id: u32) {
        let _locks = self.world.lock_characters(&[id], &*self.now_fn).await;
        let now = (self.now_fn)();
        let left = self.world.leave_corpse_behind(&*self.store, id, now);
        if let Err(err) = left.await {
            self.log(&format!("STORE_ERROR corpse of {id}: {err}"));
        }
    }
}
