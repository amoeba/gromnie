//! Handing items to NPCs who want them.
//!
//! Retail had two ways to do this. This is the one where the NPC really gets the item,
//! which was half of the 16,080 times that players gave an NPC something in the
//! captures. In the other one, the client first hears that the item stays where it is.
//!
//! What the NPC does then comes with pauses. There's no timer for that: a host looks
//! for what's due whenever it calls `Connection::next_push`, which it has to do
//! often enough while `Connection::is_listening`.

use std::collections::VecDeque;
use std::sync::Arc;

use asheron_rs::enums::{
    ChatFragmentType, PropertyInt, PropertyInt64, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::InventoryGiveObjectRequest;

use super::Connection;
use super::gifts::NoGift;
use super::items::{container_type, reason};
use crate::experience::CharacterStats;
use crate::hand_ins::HandIn;
use crate::items::deals::NoDeal;
use crate::items::{Stack, grouped};
use crate::npc_emotes::{Action, MAX_DURATION, Step, Wanted, experience};
use crate::npcs::Npc;
use crate::skills::{next_credit_level, total_credits};
use crate::world::{Tell, Used};

/// What an NPC still does after it took an item.
pub(crate) struct Talk {
    npc: Arc<Npc>,
    /// Never empty
    steps: VecDeque<Step>,
    next_at: f64,
    /// The player's stats after the last hand-in, to this NPC or another one.
    last: CharacterStats,
    /// The player's `granted_level` before the first hand-in that isn't told in full.
    granted: u32,
}

impl Talk {
    fn new(npc: Arc<Npc>, wanted: &Wanted, now: f64, hand_in: HandIn) -> Option<Self> {
        let next_at = now + wanted.steps.first()?.delay;
        let mut steps: VecDeque<_> = wanted.steps.iter().cloned().collect();
        let mut stats = hand_in.old_stats;
        let granted = stats.granted_level();
        for step in &mut steps {
            if let Action::Experience(amount) = &mut step.action {
                let before = stats.total_experience;
                stats.gain_experience((*amount).into());
                // It's less at the highest level.
                let earned = stats.total_experience - before;
                *amount = u32::try_from(earned).unwrap_or(*amount);
            }
        }
        Some(Self {
            npc,
            steps,
            next_at,
            last: hand_in.stats,
            granted,
        })
    }

    /// The experience that's stored, but that the client doesn't know of yet.
    fn untold(&self) -> u64 {
        experience(&self.steps)
    }

    fn is_due(&self, now: f64) -> bool {
        // If the clock went back a lot, there's no use in waiting for it.
        let left = self.next_at - now;
        !(left > 0.0 && left <= MAX_DURATION)
    }
}

impl Connection {
    /// Whether an NPC still has something to say to the player, so that a host has to
    /// call `next_push` again every `UPKEEP_INTERVAL`.
    pub fn is_listening(&self) -> bool {
        !self.flow.talks.is_empty()
    }

    /// Give an NPC an item that it wants. Returns what the client is told. If the NPC
    /// doesn't take it, nothing changes.
    pub(super) async fn give_to_npc(
        &mut self,
        request: InventoryGiveObjectRequest,
    ) -> Result<Vec<Vec<u8>>, NoGift> {
        let id = request.object_id.0;
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded.into());
        }
        let npc = self.npc_in_reach(request.target_id.0)?;
        let is_busy = || {
            let error = WeenieErrorWithString::AiRefuseItemDuringEmote;
            NoGift::About(error, npc.name.clone())
        };
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.is_talking(now, npc.id)) {
            return Err(is_busy());
        }
        let (character_id, _) = self.actor_identity();
        let failed = WeenieError::ActionCancelled;
        let inventory = self.load_items(character_id).await.ok_or(failed.clone())?;
        // The client names an amount, but an NPC only takes one.
        let (stack, _) = inventory.part(id, request.amount).map_err(reason)?;
        let one = Stack {
            definition: stack.definition.clone(),
            amount: 1,
        };
        let wanted = npc.wants.iter().find(|wanted| wanted.item == one.class());
        let Some(wanted) = wanted else {
            let mut outputs = self.build_item_refusal(id, WeenieError::TradeAiDoesntWant);
            let error = WeenieErrorWithString::DoesntKnowWhatToDoWithThat;
            outputs.extend(self.build_error_about(error, &npc.name));
            return Ok(outputs);
        };
        let mut exchange = match inventory.hand_in(id) {
            Ok(exchange) => exchange,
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
        let mut stats = old_stats.clone();
        stats.gain_experience(wanted.experience());
        let hand_in = HandIn {
            deal: exchange.deal.clone(),
            old_stats,
            stats,
        };
        // A lot can happen while the store is busy, such as another connection
        // that plays the character now.
        self.npc_in_reach(npc.id)?;
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let talking = presence.and_then(|presence| presence.start_talk(now, npc.id));
        let talking = talking.ok_or_else(is_busy)?;
        let handed_in = self.store.hand_in(character_id, &hand_in).await;
        let moved = match handed_in {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR hand_in({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_HAND_IN of {character_id}"),
                });
                return Err(failed.into());
            }
        };
        self.show_stats(&hand_in.stats);
        let settled = self.settle_exchange("Hand-in", npc.id, &inventory, &mut exchange, moved);
        let (mut outputs, old) = settled.await;

        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        for item in &exchange.taken {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_position(item.id, npc.id, 0, container_type(item)),
                _ => self.build_stack_size(item),
            });
        }
        let text = format!("You give {} {}.", npc.name, one.label());
        outputs.extend(self.build_textbox_string(&text));
        for item in exchange.taken.iter().filter(|item| item.stack.amount == 0) {
            outputs.extend(self.build_item_gone(item.id));
        }
        // TODO: In retail, the NPC turned to the player now.
        // The store can have taken longer than the first pause.
        let now = (self.now_fn)();
        talking.until(now + wanted.duration());
        let talk = Talk::new(npc.clone(), wanted, now, hand_in);
        if let Some(mut talk) = talk {
            for other in &mut self.flow.talks {
                other.last = talk.last.clone();
                talk.granted = talk.granted.max(other.granted);
            }
            self.flow.talks.push(talk);
        }
        loop {
            let more = self.go_on_talking().await;
            if more.is_empty() {
                return Ok(outputs);
            }
            outputs.extend(more);
        }
    }

    /// The next thing that an NPC does and that's due now, or nothing.
    ///
    /// It's safe to cancel this.
    pub(super) async fn go_on_talking(&mut self) -> Vec<Vec<u8>> {
        loop {
            if !self.has_character() {
                self.flow.talks.clear();
            }
            let now = (self.now_fn)();
            let due = self.flow.talks.iter().position(|talk| talk.is_due(now));
            let Some(index) = due else {
                return Vec::new();
            };
            let next = self.flow.talks[index].steps.front();
            // The player can have spent some of it since.
            let current = match next.map(|step| &step.action) {
                Some(Action::Experience(_)) => {
                    let (character_id, _) = self.actor_identity();
                    let stats = self.store.get_stats(character_id).await;
                    stats.ok().flatten()
                }
                _ => None,
            };
            // No more awaiting from here on, or cancelling would lose the step.
            let outputs = self.do_step(index, current);
            if !outputs.is_empty() {
                return outputs;
            }
        }
    }

    /// Do the next step of this talk. `current` are the player's stats, if they're
    /// needed and known.
    fn do_step(&mut self, index: usize, current: Option<CharacterStats>) -> Vec<Vec<u8>> {
        let talk = &mut self.flow.talks[index];
        let npc = talk.npc.clone();
        let step = talk.steps.pop_front();
        let current = current.unwrap_or_else(|| talk.last.clone());
        let granted = talk.granted;
        match talk.steps.front() {
            Some(next) => talk.next_at += next.delay,
            None => {
                self.flow.talks.remove(index);
            }
        }
        match step.map(|step| step.action) {
            Some(Action::Tell(text)) => self.build_told(&Tell {
                sender_id: npc.id,
                sender: npc.name.clone(),
                text,
            }),
            Some(Action::Experience(amount)) => {
                // What comes later is stored already, but it's not told yet.
                let untold = self.flow.talks.iter().map(Talk::untold).sum();
                let stats = current.without_experience(untold, granted);
                let old_level = stats.without_experience(amount.into(), granted).level;
                self.build_experience(amount.into(), old_level, &stats)
            }
            None => Vec::new(),
        }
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

    /// Tell the client what the character earned, as retail did for quests. `stats`
    /// are those with it, and `old_level` was the level without it.
    ///
    /// TODO: undecided: what others see when someone reaches a level.
    fn build_experience(
        &mut self,
        earned: u64,
        old_level: u32,
        stats: &CharacterStats,
    ) -> Vec<Vec<u8>> {
        if earned == 0 {
            return Vec::new();
        }
        let mut outputs = self.build_private_update_int64(
            PropertyInt64::TotalExperience,
            stats.total_experience as i64,
        );
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
        if stats.level > old_level {
            let (character_id, _) = self.actor_identity();
            let heritage = self.flow.character_setup.heritage_group;
            let credits = stats.available_skill_credits(heritage);
            self.log(&format!("LEVEL_UP {character_id} level={}", stats.level));
            let level = i32::try_from(stats.level).unwrap_or(i32::MAX);
            outputs.extend(self.build_item_total(PropertyInt::Level, level));
            if total_credits(heritage, stats.level) != total_credits(heritage, old_level) {
                outputs.extend(self.build_private_update_credits(credits));
            }
            outputs.extend(self.build_typed_textbox_string(
                &describe_level(stats, credits),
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
