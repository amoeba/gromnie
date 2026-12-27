//! What players lose when they die, and the corpse with that. `items::losses` decides
//! what it is.
//!
//! The corpse is stored before the items go there. So if the store fails in between, it
//! has nothing in it, but nothing is lost or doubled.

use asheron_rs::enums::ContainerProperties;

use super::Connection;
use crate::corpses::CorpseRecord;
use crate::items::losses::losses;
use crate::items::moves::{Inventory, Lost};
use crate::world::examine::roll;
use crate::world::player_deaths::Death;

/// How long a corpse lasts at least, in seconds, and how long for each level, as in ACE
/// (`Corpse.cs`).
const LASTS: f64 = 3600.0;
const LASTS_PER_LEVEL: f64 = 300.0;

/// Someone's corpse, before their items are in it.
struct Prepared {
    death: Death,
    record: CorpseRecord,
    inventory: Inventory,
    lost: Lost,
}

impl Connection {
    /// Whether the character died, and its corpse isn't there yet. While the character
    /// logs off, that's up to `store_log_off`.
    pub(super) fn has_to_leave_corpse(&self) -> bool {
        let has_died = self.presence.as_ref().is_some_and(|it| it.has_died());
        has_died && self.logging_off.is_none()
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
        let Some(corpse) = self.prepare_corpse(id).await else {
            return Vec::new();
        };
        let Prepared {
            death,
            record,
            inventory,
            lost,
        } = corpse;
        let planned = &lost.planned;
        let changed = self.change_items(&locks, None, None, &inventory, planned);
        let mut outputs = Vec::new();
        if let Ok((totals, _)) = changed.await {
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
        self.world.lay_out(&record, &death);
        outputs
    }

    /// The same for the character `id` that left before that, without telling anyone. If
    /// another connection plays it by now, that's up to that one.
    pub(super) async fn leave_corpse_behind(&self, id: u32) {
        let _locks = self.world.lock_characters(&[id], &*self.now_fn).await;
        if self.world.is_played(id) {
            return;
        }
        if let Some(corpse) = self.prepare_corpse(id).await {
            // It's logged if that fails.
            let _ = self.store_move(id, &corpse.lost.planned).await;
            self.world.lay_out(&corpse.record, &corpse.death);
        }
    }

    /// Decide what the character loses, and store the corpse for that. `None` if there's
    /// none. If the store fails, they're lucky and keep everything.
    async fn prepare_corpse(&self, id: u32) -> Option<Prepared> {
        let death = self.world.take_death(id)?;
        let level = self.load_stats(id).await.ok()?.level;
        let inventory = self.load_items(id).await?;
        let losses = losses(level, inventory.items(), roll);
        if losses.is_empty() {
            return None;
        }
        let corpse = match self.world.next_player_corpse(&*self.store).await {
            Ok(corpse) => corpse?,
            Err(err) => {
                self.log(&format!("STORE_ERROR corpses: {err}"));
                return None;
            }
        };
        let since = (self.now_fn)();
        let setup = death.appearance.setup;
        let record = CorpseRecord {
            id: corpse,
            character_id: id,
            name: death.name.clone(),
            heritage_group: setup.heritage_group,
            gender: setup.gender,
            killer: death.killer.clone(),
            place: death.position.to_text(),
            since,
            until: since + LASTS.max(f64::from(level) * LASTS_PER_LEVEL),
        };
        if let Err(err) = self.store.add_corpse(&record).await {
            self.log(&format!("STORE_ERROR add_corpse({id}): {err}"));
            return None;
        }
        Some(Prepared {
            death,
            record,
            lost: inventory.lose(&losses, corpse),
            inventory,
        })
    }
}
