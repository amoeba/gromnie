//! Experience from fights, and kills that quests count: `world::deaths` decides who gets
//! what, and this stores it and tells the client.

use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::GameEvent;
use asheron_rs::gameevents::{MagicPurgeBadEnchantments, MagicPurgeEnchantments};

use super::Connection;
use super::hand_ins::Talk;
use super::waking::time_left;
use crate::experience::CharacterStats;
use crate::monsters::KillQuest;
use crate::stamps::Stamp;
use crate::world::deaths::{Earned, Purge};

/// How long to wait after the store failed, in seconds.
pub(super) const RETRY_AFTER: f64 = 5.0;

/// What someone with Enduring Enchantment reads when they died.
const SPELLS_STAY: &str =
    "Your augmentation prevents the tides of death from ripping away your current enchantments!";

impl Connection {
    /// How long until there's something to store that happened in fights: experience, a kill
    /// that counts for a quest, or a death, which ends all spells. That waits until the
    /// character is back, as retail told players then. While `store_log_off` works, it can
    /// hold the character's lock, and doesn't go on while this connection waits for that.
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
        let mut earned = self.world.take_earned(id);
        let change = |stats: &mut CharacterStats| {
            let before = (stats.granted_level(), stats.total_experience);
            let purge = earned.apply(stats);
            (before.0, stats.total_experience - before.1, purge)
        };
        let Some((stats, (before, gained, purge))) = self.update_stats(id, change).await else {
            self.world.return_earned(id, earned);
            self.earning_waits_until = (self.now_fn)() + RETRY_AFTER;
            return Vec::new();
        };
        // From then on, someone else can put a spell on the character.
        self.show_stats(&stats);
        drop(locks);
        self.pass_up(id, earned.own_experience()).await;
        let (mut outputs, spells) = self.raise_cloak(0).await;
        outputs.extend(self.settle_gain(&stats, before, gained));
        outputs.extend(self.begin_risen(spells).await);
        if let Some(purge) = purge {
            outputs.extend(self.build_purge(purge));
        }
        // Retail told players about these after the experience, too.
        let slain = earned.take_slain();
        if !slain.is_empty() {
            let (counts, is_done) = self.count_kills(id, slain).await;
            if !is_done {
                self.earning_waits_until = (self.now_fn)() + RETRY_AFTER;
            }
            for (quest, kills) in counts {
                // What an NPC still has to say about it is older.
                for talk in &mut self.flow.talks {
                    talk.forget_quest(&quest.name);
                }
                if let Some(presence) = &self.presence {
                    let stamp = Stamp {
                        times: kills,
                        stamped_at: (self.now_fn)(),
                    };
                    presence.change_quests([(&*quest.name, stamp)], []);
                }
                outputs.extend(self.build_stamped(quest.name.clone(), kills));
                if let Some(text) = quest.describe(kills) {
                    outputs.extend(self.build_textbox_string(&text));
                }
            }
        }
        outputs
    }

    /// The client ends the spells by itself then. In the captures, it wasn't told if there was nothing
    /// to end, but always read that the good ones stay. That's from 162 deaths of characters with
    /// Enduring Enchantment: 129 had spells to end and were told, and 32 had none and weren't. One was
    /// told although we found none.
    fn build_purge(&mut self, purge: Purge) -> Vec<Vec<u8>> {
        let mut outputs = match (purge.has_ended, purge.keeps_good) {
            (true, true) => {
                let content = MagicPurgeBadEnchantments {};
                self.build_event(GameEvent::MagicPurgeBadEnchantments, &content)
            }
            (true, false) => {
                let content = MagicPurgeEnchantments {};
                self.build_event(GameEvent::MagicPurgeEnchantments, &content)
            }
            (false, _) => Vec::new(),
        };
        if purge.keeps_good {
            outputs.extend(self.build_textbox_string(SPELLS_STAY));
        }
        outputs
    }

    /// Store that the character `id` killed monsters for these quests. Returns how many it
    /// killed so far for each, and whether that's all: if the store fails, the rest is for
    /// later.
    async fn count_kills(
        &self,
        id: u32,
        slain: Vec<Arc<KillQuest>>,
    ) -> (Vec<(Arc<KillQuest>, u32)>, bool) {
        let mut counts = Vec::new();
        for (index, quest) in slain.iter().enumerate() {
            let now = (self.now_fn)();
            let counted = self
                .store
                .count_kill(id, &quest.name, quest.goal, quest.is_silent, now);
            match counted.await {
                Ok(Some(kills)) => counts.push((quest.clone(), kills)),
                // They handed the quest in meanwhile.
                Ok(None) => {}
                Err(err) => {
                    self.log(&format!("STORE_ERROR count_kill({id}): {err}"));
                    let rest = Earned::uncounted(slain[index..].iter().cloned());
                    self.world.return_earned(id, rest);
                    return (counts, false);
                }
            }
        }
        (counts, true)
    }

    /// A character earned experience, and that's stored. Its patron gets some of that.
    pub(super) async fn pass_up(&self, id: u32, experience: u64) {
        let now = (self.now_fn)();
        let passed = self.world.pass_up(&*self.store, now, id, experience);
        if let Err(err) = passed.await {
            self.log(&format!("STORE_ERROR pass_up({id}): {err}"));
        }
    }

    /// The character just got this much experience, and these stats are stored and shown.
    /// `before` was its `granted_level` until then. Returns what the client is told.
    pub(super) fn settle_gain(
        &mut self,
        stats: &CharacterStats,
        before: u32,
        gained: u64,
    ) -> Vec<Vec<u8>> {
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

    /// Store what the character `id` earned and killed before it left, without telling anyone. If
    /// another connection plays it by now, that's up to that one.
    pub(super) async fn save_earned(&self, id: u32) {
        let _locks = self.world.lock_characters(&[id], &*self.now_fn).await;
        if self.world.is_played(id) {
            return;
        }
        let mut earned = self.world.take_earned(id);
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
        self.count_kills(id, earned.take_slain()).await;
    }
}
