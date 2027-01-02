//! What players lose when they die, and the corpse with that. `items::losses` decides
//! what it is.
//!
//! The corpse is stored before the items go there. So if the store fails in between, it
//! has nothing in it, but nothing is lost or doubled.

use super::World;
use super::examine::roll;
use super::player_deaths::Death;
use crate::corpses::CorpseRecord;
use crate::items::definitions::by_class;
use crate::items::losses::losses;
use crate::items::moves::{Inventory, Lost};
use crate::items::own::Own;
use crate::store::{Store, StoreError};

/// How long a corpse lasts at least, in seconds, and how long for each level, as in ACE
/// (`Corpse.cs`).
const LASTS: f64 = 3600.0;
const LASTS_PER_LEVEL: f64 = 300.0;

/// Someone's corpse, which is stored, before their items are in it.
pub(crate) struct Prepared {
    pub(crate) death: Death,
    pub(crate) record: CorpseRecord,
    pub(crate) inventory: Inventory,
    pub(crate) lost: Lost,
    /// How much all of that weighs.
    pub(crate) contents: u32,
}

impl World {
    /// If this character just died, decide what it loses, and store the corpse for that.
    /// `None` if there's none. If the store fails, they're lucky and keep everything.
    ///
    /// Hold the character's lock until the items are in it, and call `lay_out` then, even
    /// if that failed.
    pub(crate) async fn prepare_corpse(
        &self,
        store: &dyn Store,
        id: u32,
        now: f64,
    ) -> Result<Option<Prepared>, StoreError> {
        let Some(death) = self.take_death(id) else {
            return Ok(None);
        };
        let stats = store.get_stats(id).await?;
        let level = stats.as_ref().map_or(1, |stats| stats.level);
        let records = store.list_items(id).await?;
        let mut classes: Vec<u32> = records.iter().map(|record| record.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = by_class(store.item_definitions(&classes).await?);
        let (mut inventory, _) = Inventory::new(records, &definitions);
        // They can have left the world since.
        if let Some(age) = death.age {
            inventory.count_down(age, now);
        }
        let earned = stats.map_or(0, |stats| stats.item_experience);
        if let Some(earned) = self.earned_by(id, Some(earned)) {
            inventory.grow_cloak(earned);
        }
        let losses = losses(level, death.looter.is_some(), inventory.items(), roll);
        if losses.is_empty() {
            return Ok(None);
        }
        let Some(corpse) = self.next_player_corpse(store).await? else {
            return Ok(None);
        };
        let setup = death.appearance.setup;
        let record = CorpseRecord {
            id: corpse,
            character_id: id,
            name: death.name.clone(),
            heritage_group: setup.heritage_group,
            gender: setup.gender,
            killer: death.killer.clone(),
            looter: death.looter,
            place: death.position.to_text(),
            since: now,
            until: now + LASTS.max(f64::from(level) * LASTS_PER_LEVEL),
        };
        store.add_corpse(&record).await?;
        let lost = inventory.lose(&losses, corpse);
        let theirs = lost.planned.changed.iter().filter(|it| it.theirs);
        let burdens = theirs.filter_map(|it| {
            let definition = definitions.get(&it.class)?;
            let own = it.own.as_ref().and_then(Own::parse);
            Some(Own::burden_of(own.as_ref(), definition).saturating_mul(it.amount))
        });
        Ok(Some(Prepared {
            death,
            record,
            contents: burdens.fold(0, u32::saturating_add),
            lost,
            inventory,
        }))
    }

    /// Leave the corpse of a character that left the world before that, without telling
    /// anyone. If it's played again by now, that's up to whoever does. Hold its lock.
    pub(crate) async fn leave_corpse_behind(
        &self,
        store: &dyn Store,
        id: u32,
        now: f64,
    ) -> Result<(), StoreError> {
        if self.is_played(id) {
            return Ok(());
        }
        let Some(corpse) = self.prepare_corpse(store, id, now).await? else {
            return Ok(());
        };
        let moved = store.move_items(id, &corpse.lost.planned).await;
        // Nothing is in it if the character has something else by now.
        let contents = match &moved {
            Ok(Some(_)) => corpse.contents,
            _ => 0,
        };
        self.lay_out(&corpse.record, &corpse.death, contents);
        moved.map(drop)
    }

    /// The same for all who were killed while they logged off, when their connection had
    /// stored everything already.
    pub(super) async fn leave_late_corpses(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        let dead = self.lock().dead_who_left();
        for id in dead {
            // Whoever has the lock can wait for this very task, but this comes again soon.
            if let Some(_lock) = self.try_lock_character(id, now) {
                self.leave_corpse_behind(store, id, now).await?;
            }
        }
        Ok(())
    }
}
