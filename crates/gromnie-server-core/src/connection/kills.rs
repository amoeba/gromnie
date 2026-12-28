//! Experience from fights: `world::deaths` decides how much, and this stores it and
//! tells the client.

use std::time::Duration;

use asheron_rs::enums::GameEvent;
use asheron_rs::gameevents::MagicPurgeEnchantments;

use super::Connection;
use super::hand_ins::Talk;
use super::waking::time_left;
use crate::experience::CharacterStats;
use crate::world::deaths::Earned;

/// How long to wait after the store failed, in seconds.
pub(super) const RETRY_AFTER: f64 = 5.0;

impl Connection {
    /// How long until there's something to store that happened in fights: experience, or
    /// a death, which ends all spells. That waits until the character is back, as retail
    /// told players then. While `store_log_off` works, it can hold the character's lock, and
    /// doesn't go on while this connection waits for that.
    pub(super) fn earned_in(&self, now: f64) -> Option<Duration> {
        let has_earned = self.presence.as_ref().is_some_and(|it| it.has_earned());
        let is_mine = has_earned && self.can_store_death() && !self.is_falling();
        is_mine.then(|| time_left(self.earning_waits_until, now, RETRY_AFTER))
    }

    /// Store what the character earned, if it's time for that. Returns what the client
    /// is told. If the store fails, that's for later.
    pub(super) async fn collect_experience(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        if self.earned_in(now) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let Some(locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let (id, _) = self.actor_identity();
        let earned = self.world.take_earned(id);
        let change = |stats: &mut CharacterStats| {
            let before = (stats.granted_level(), stats.total_experience);
            let is_purged = earned.apply(stats);
            (before.0, stats.total_experience - before.1, is_purged)
        };
        let Some((stats, (before, gained, is_purged))) = self.update_stats(id, change).await else {
            self.world.return_earned(id, earned);
            self.earning_waits_until = (self.now_fn)() + RETRY_AFTER;
            return Vec::new();
        };
        drop(locks);
        self.pass_up(id, earned.own_experience()).await;
        let mut outputs = self.settle_gain(&stats, before, gained);
        if is_purged {
            let content = MagicPurgeEnchantments {};
            outputs.extend(self.build_event(GameEvent::MagicPurgeEnchantments, &content));
        }
        outputs
    }

    /// A character earned experience, and that's stored. Its patron gets some of that.
    pub(super) async fn pass_up(&self, id: u32, experience: u64) {
        let now = (self.now_fn)();
        let passed = self.world.pass_up(&*self.store, now, id, experience);
        if let Err(err) = passed.await {
            self.log(&format!("STORE_ERROR pass_up({id}): {err}"));
        }
    }

    /// The character just got this much experience, and these stats are stored. `before` was
    /// its `granted_level` until then. Returns what the client is told.
    pub(super) fn settle_gain(
        &mut self,
        stats: &CharacterStats,
        before: u32,
        gained: u64,
    ) -> Vec<Vec<u8>> {
        self.show_stats(stats);
        for talk in &mut self.flow.talks {
            talk.last = stats.clone();
        }
        // What an NPC gave is stored already, but the client may not know about it yet.
        let untold = self.flow.talks.iter().map(Talk::untold).sum();
        // That can have lifted them over a level that they were granted.
        let granted = self.flow.talks.iter().map(|talk| talk.granted);
        let granted = granted.fold(before, u32::max);
        let told = stats.without_experience(untold, granted);
        let old_level = told.without_experience(gained, granted).level;
        self.build_gain(gained, old_level, &told)
    }

    /// Store what the character `id` earned before it left, without telling anyone. If
    /// another connection plays it by now, that's up to that one.
    pub(super) async fn save_earned(&self, id: u32) {
        let _locks = self.world.lock_characters(&[id], &*self.now_fn).await;
        if self.world.is_played(id) {
            return;
        }
        let earned = self.world.take_earned(id);
        if earned == Earned::default() {
            return;
        }
        let stored = self.update_stats(id, |stats| {
            earned.apply(stats);
        });
        if stored.await.is_none() {
            self.world.return_earned(id, earned);
            return;
        }
        self.pass_up(id, earned.own_experience()).await;
    }
}
