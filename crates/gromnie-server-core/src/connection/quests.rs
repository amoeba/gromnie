//! Handing items to NPCs for quests.
//!
//! Retail had two ways to do this. This is the one for quest items, which was half
//! of the 16,080 times that players gave an NPC something in the captures. The
//! client first hears that the item stays where it is, and then what the NPC does
//! with it.

use std::sync::Arc;

use asheron_rs::enums::{
    ChatFragmentType, PropertyInt, PropertyInt64, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::InventoryGiveObjectRequest;

use super::Connection;
use super::gifts::NoGift;
use super::items::{burden_limit, reason, total_burden};
use crate::experience::CharacterStats;
use crate::items::deals::NoDeal;
use crate::items::{Stack, grouped};
use crate::npcs::Npc;
use crate::quests::{Availability, Completion, Progress, Quest, duration};
use crate::skills::{next_credit_level, total_credits};
use crate::world::{Tell, Used};

impl Connection {
    /// Give an NPC an item, for the quest that wants it. Returns what the client is
    /// told. If the NPC doesn't take it, nothing changes.
    pub(super) async fn give_to_npc(
        &mut self,
        request: InventoryGiveObjectRequest,
    ) -> Result<Vec<Vec<u8>>, NoGift> {
        let id = request.object_id.0;
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded.into());
        }
        let npc = self.npc_in_reach(request.target_id.0)?;
        let (character_id, _) = self.actor_identity();
        let failed = WeenieError::ActionCancelled;
        let inventory = self.load_items(character_id).await.ok_or(failed.clone())?;
        // The client names an amount, but an NPC only takes one.
        let (stack, _) = inventory.part(id, request.amount).map_err(reason)?;
        let item = &stack.definition;
        let wanted = npc.quests.iter().find(|quest| quest.wants == item.class);
        let Some(quest) = wanted else {
            let mut outputs = self.build_item_refusal(id, WeenieError::TradeAiDoesntWant);
            let error = WeenieErrorWithString::DoesntKnowWhatToDoWithThat;
            outputs.extend(self.build_error_about(error, &npc.name));
            return Ok(outputs);
        };

        let progress = match self.store.quest_progress(character_id, quest.id).await {
            Ok(progress) => progress,
            Err(err) => {
                self.log(&format!(
                    "STORE_ERROR quest_progress({character_id}): {err}"
                ));
                return Err(failed.into());
            }
        };
        let now = (self.now_fn)();
        let availability = quest.availability(progress, now);
        if availability != Availability::Now {
            let mut outputs = self.build_shown(&npc, &item.name, id);
            outputs.extend(self.build_line(&npc, &quest.again));
            if let Availability::Later(seconds) = availability {
                let wait = duration(seconds);
                let text = format!("You must wait {wait} to complete this quest again.");
                outputs.extend(self.build_textbox_string(&text));
            }
            return Ok(outputs);
        }

        let mut exchange = match inventory.hand_in(id, quest.reward.as_ref()) {
            Ok(exchange) => exchange,
            Err(NoDeal::NoRoom) => {
                let why = "you don't have enough room in your main pack";
                return Ok(self.build_no_reward(&npc, &item.name, id, quest, why));
            }
            Err(NoDeal::NotEmpty) => return Err(WeenieError::TradeNonEmptyContainer.into()),
            Err(_) => return Err(failed.into()),
        };
        let old_stats = match self.store.get_stats(character_id).await {
            // Everyone in the world has some.
            Ok(stats) => stats.ok_or(failed.clone())?,
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({character_id}): {err}"));
                return Err(failed.into());
            }
        };
        let after = exchange.after(&inventory, &vec![0; exchange.given.len()]);
        let burdens = [inventory.items(), &after].map(|items| total_burden(items.iter()));
        if burdens[1] > burdens[0] && burdens[1] > burden_limit(&old_stats) {
            let why = "you can't carry that much";
            return Ok(self.build_no_reward(&npc, &item.name, id, quest, why));
        }
        let mut stats = old_stats.clone();
        stats.gain_experience(quest.experience.into());
        let completion = Completion {
            quest: quest.id,
            before: progress,
            after: Progress {
                times: progress.map_or(1, |progress| progress.times.saturating_add(1)),
                completed_at: now,
            },
            deal: exchange.deal.clone(),
            old_stats,
            stats,
        };
        // A lot can happen while the store is busy, such as another connection
        // that plays the character now.
        self.npc_in_reach(npc.id)?;
        let completed = self.store.complete_quest(character_id, &completion).await;
        let moved = match completed {
            Ok(Some(moved)) => moved,
            Ok(None) => {
                self.log(&format!("OUTDATED_QUEST {} of {character_id}", quest.id));
                return Err(failed.into());
            }
            Err(err) => {
                self.log(&format!(
                    "STORE_ERROR complete_quest({character_id}): {err}"
                ));
                return Err(failed.into());
            }
        };
        self.show_stats(&completion.stats);
        let what = format!("Quest {}", quest.id);
        let settled = self.settle_exchange(&what, npc.id, &inventory, &mut exchange, moved);
        let (mut outputs, old) = settled.await;

        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        outputs.extend(self.build_shown(&npc, &item.name, id));
        if burden != old.burden() {
            // Retail sent this twice, also before the reward.
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        let text = format!("You hand over 1 of your {}.", item.plural());
        outputs.extend(self.build_textbox_string(&text));
        outputs.extend(self.build_line(&npc, &quest.thanks));
        outputs.extend(self.build_experience(&completion.old_stats, &completion.stats));
        if coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        if let Some(reward) = &quest.reward {
            let text = format!("{} gives you {}.", npc.name, reward.label());
            outputs.extend(self.build_textbox_string(&text));
        }
        for item in &exchange.given {
            outputs.extend(self.build_given_item(item));
        }
        for item in &exchange.taken {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_gone(item.id),
                _ => self.build_stack_size(item),
            });
        }
        Ok(outputs)
    }

    /// The NPC with this ID, if the player is close enough.
    fn npc_in_reach(&self, id: u32) -> Result<Arc<Npc>, NoGift> {
        let presence = self.presence.as_ref();
        match presence.and_then(|presence| presence.use_object(id)) {
            Some(Used::Npc(npc)) => Ok(npc),
            // TODO: In retail, the character went there first.
            Some(Used::TooFar) => Err(WeenieError::YouHaveMovedTooFar.into()),
            _ => Err(WeenieError::NoObject.into()),
        }
    }

    /// The NPC looks at an item, and the player still has it.
    fn build_shown(&mut self, npc: &Npc, item: &str, id: u32) -> Vec<Vec<u8>> {
        let text = format!("You allow {} to examine your {item}.", npc.name);
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.build_item_refusal(id, WeenieError::TradeAiRefuseEmote));
        outputs
    }

    fn build_line(&mut self, npc: &Npc, text: &str) -> Vec<Vec<u8>> {
        self.build_told(&Tell {
            sender_id: npc.id,
            sender: npc.name.clone(),
            text: text.into(),
        })
    }

    /// The player couldn't have the reward, so they keep the item. Retail only
    /// said "tries to give you", and not why.
    fn build_no_reward(
        &mut self,
        npc: &Npc,
        item: &str,
        id: u32,
        quest: &Quest,
        why: &str,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.build_shown(npc, item, id);
        let reward = quest.reward.as_ref().map(Stack::label);
        let reward = reward.unwrap_or_else(|| "something".into());
        let text = format!("{} tries to give you {reward}, but {why}.", npc.name);
        outputs.extend(self.build_textbox_string(&text));
        outputs
    }

    /// Tell the client what the character earned, as retail did for quests.
    ///
    /// TODO: undecided: what others see when someone reaches a level.
    fn build_experience(&mut self, old: &CharacterStats, new: &CharacterStats) -> Vec<Vec<u8>> {
        let earned = new.total_experience.saturating_sub(old.total_experience);
        if earned == 0 {
            return Vec::new();
        }
        let mut outputs = self.build_private_update_int64(
            PropertyInt64::TotalExperience,
            new.total_experience as i64,
        );
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            new.available_experience as i64,
        ));
        if new.level > old.level {
            let (character_id, _) = self.actor_identity();
            let heritage = self.flow.character_setup.heritage_group;
            let credits = new.available_skill_credits(heritage);
            self.log(&format!("LEVEL_UP {character_id} level={}", new.level));
            let level = i32::try_from(new.level).unwrap_or(i32::MAX);
            outputs.extend(self.build_item_total(PropertyInt::Level, level));
            if total_credits(heritage, new.level) != total_credits(heritage, old.level) {
                outputs.extend(self.build_private_update_credits(credits));
            }
            outputs.extend(self.build_typed_textbox_string(
                &describe_level(new, credits),
                ChatFragmentType::Advancement,
            ));
        }
        let text = format!("You've earned {} experience.", grouped(earned));
        outputs.extend(self.build_textbox_string(&text));
        outputs
    }
}

/// What retail said to someone who reached a level.
fn describe_level(stats: &CharacterStats, credits: u32) -> String {
    let plural = if credits == 1 { "" } else { "s" };
    let mut text = format!(
        "You are now level {}!\nYou have {} experience points and {credits} skill credit{plural} available to raise skills and attributes.",
        stats.level,
        grouped(stats.available_experience),
    );
    if let Some(level) = next_credit_level(stats.level) {
        text += &format!("\nYou will earn another skill credit at level {level}.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The second line is from retail, with one credit.
    #[test]
    fn a_new_level_is_described_as_retail_did() {
        let stats = CharacterStats {
            level: 274,
            available_experience: 87_181_054_809,
            ..Default::default()
        };
        assert_eq!(
            describe_level(&stats, 1),
            "You are now level 274!\nYou have 87,181,054,809 experience points and 1 skill credit available to raise skills and attributes.\nYou will earn another skill credit at level 275."
        );
        let highest = CharacterStats {
            level: 275,
            ..stats
        };
        assert!(
            describe_level(&highest, 0)
                .ends_with(" 0 skill credits available to raise skills and attributes.")
        );
    }
}
