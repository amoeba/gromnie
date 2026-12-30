//! Using NPCs who have more to say than one line, and handing items to NPCs who want
//! them.
//!
//! Retail had two ways to hand something in. This is the one where the NPC really gets
//! the item, which was half of the 16,080 times that players gave an NPC something in
//! the captures. In the other one, the client first hears that the item stays where it
//! is.
//!
//! What the NPC does then comes with pauses: see `Connection::wakes_in`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::{
    ChatFragmentType, Command, GameEvent, PropertyInt, PropertyInt64, Sound, WeenieError,
    WeenieErrorWithString,
};
use asheron_rs::gameactions::InventoryGiveObjectRequest;
use asheron_rs::gameevents::CommunicationPopUpString;

use super::Connection;
use super::gifts::NoGift;
use super::items::{burden_limit, container_type, reason, total_burden, total_coins};
use super::waking::time_left;
use crate::contracts::Contract;
use crate::experience::CharacterStats;
use crate::hand_ins::HandIn;
use crate::items::deals::{Exchange, NoDeal};
use crate::items::moves::Inventory;
use crate::items::{Item, Stack, grouped};
use crate::npc_emotes::{Action, Reaction, Step, duration, experience};
use crate::npcs::Npc;
use crate::protocol;
use crate::skills::{next_credit_level, total_credits};
use crate::stamps::{Stamp, StampChange};
use crate::world::examine::roll;
use crate::world::{LONGEST_TALK, Tell, Used};

/// What an NPC still does. What the player gets is stored already.
pub(crate) struct Talk {
    npc: Arc<Npc>,
    /// Never empty
    lines: VecDeque<Line>,
    next_at: f64,
    /// The player's stats after the last reward, from this NPC or another one. Without
    /// a reward, nobody needs them.
    pub(super) last: CharacterStats,
    /// The player's `granted_level` before the first reward that isn't told in full.
    pub(super) granted: u32,
}

/// Something that the client is told.
struct Line {
    /// In seconds, after the one before.
    delay: f64,
    news: News,
}

#[derive(Clone)]
enum News {
    /// The NPC turns to the player. Everything after that waits until it looks there.
    Turn,
    Gesture(Command),
    Tell(String),
    Text(String),
    PopUp(String),
    /// What the player really got. It's less at the highest level.
    Experience(u32),
    /// What the NPC gave, as in "500 Pyreals", and where that is, if the player still
    /// has it.
    Gift(String, Option<Box<Item>>),
    Contract(Arc<Contract>),
    /// The number of a title that the player didn't have.
    Title(u32),
    /// The player did this quest this many times now, which their contracts can be about.
    Stamp(String, u32),
    /// The same, but they lost the stamp for it.
    Erased(String),
    /// Only its pause is left.
    Nothing,
}

/// What an NPC gives, in the order of its steps.
struct Gifts {
    /// What fits, without the IDs.
    exchange: Exchange,
    /// Which of the gifts those are.
    fit: Vec<bool>,
}

/// An item that a player hands to an NPC.
struct Offer {
    inventory: Inventory,
    id: u32,
    /// What the player is told that they gave.
    label: String,
}

impl Talk {
    pub(super) fn untold(&self) -> u64 {
        let news = self.lines.iter().map(|line| &line.news);
        let experience = news.map(|news| match news {
            News::Experience(amount) => u64::from(*amount),
            _ => 0,
        });
        experience.sum()
    }

    /// The IDs of what the NPC gives later, which the player got already, but can have lost
    /// since.
    pub(super) fn untold_gifts(&self) -> impl Iterator<Item = u32> {
        self.lines.iter().filter_map(|line| match &line.news {
            News::Gift(_, item) => item.as_ref().map(|item| item.id),
            _ => None,
        })
    }

    /// The player abandoned this contract, so it isn't theirs anymore when the NPC gets
    /// to it.
    pub(super) fn forget_contract(&mut self, number: u32) {
        forget_contract(&mut self.lines, number);
    }

    /// The player's stamp for this quest changed since.
    pub(super) fn forget_quest(&mut self, quest: &str) {
        for line in &mut self.lines {
            if matches!(&line.news, News::Stamp(name, _) | News::Erased(name) if name == quest) {
                line.news = News::Nothing;
            }
        }
    }

    /// How long until the next line.
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.next_at, now, LONGEST_TALK)
    }
}

fn forget_contract(lines: &mut VecDeque<Line>, number: u32) {
    for line in lines {
        if matches!(&line.news, News::Contract(contract) if contract.number() == number) {
            line.news = News::Nothing;
        }
    }
}

/// What the client is told about these steps. `gifts` are the items that the NPC gives,
/// in order, or `None` for those that don't fit, and `stamps` are the new ones.
fn lines(
    npc: &Npc,
    steps: Vec<Step>,
    mut stats: CharacterStats,
    gifts: Vec<Option<Item>>,
    stamps: &[Option<(&str, Stamp)>],
) -> VecDeque<Line> {
    let times = |quest: &str| {
        let stamp = stamps.iter().flatten().find(|(name, _)| *name == quest);
        stamp.map_or(0, |(_, stamp)| stamp.times)
    };
    let mut gifts = gifts.into_iter();
    let mut lines = VecDeque::new();
    let mut delay = 0.0;
    for step in steps {
        delay += step.delay;
        let news = match step.action {
            Action::Turn => News::Turn,
            Action::Gesture(command) => News::Gesture(command),
            Action::Tell(text) => News::Tell(text),
            Action::Text(text) => News::Text(text),
            Action::PopUp(text) => News::PopUp(text),
            Action::Experience(amount) => {
                let before = stats.total_experience;
                stats.gain_experience(amount.into());
                let earned = stats.total_experience - before;
                News::Experience(u32::try_from(earned).unwrap_or(amount))
            }
            Action::Give(stack) => match gifts.next().flatten() {
                Some(item) => News::Gift(stack.label(), Some(item.into())),
                None => News::Text(format!("{} tries to give you {}.", npc.name, stack.label())),
            },
            Action::Contract(contract) => News::Contract(contract),
            Action::Title(title) if stats.titles.earn(title) => News::Title(title),
            Action::Stamp(quest) | Action::SetTimes(quest, _) => {
                let times = times(&quest.name);
                News::Stamp(quest.name, times)
            }
            Action::Erase(quest) => News::Erased(quest.name),
            // They have that title, or `react` made this `Experience` already.
            Action::Title(_) | Action::LevelExperience { .. } => News::Nothing,
        };
        lines.push_back(Line { delay, news });
        delay = 0.0;
    }
    lines
}

/// Find out what fits. This is the one place that decides what happens to the rest:
/// it's lost, and the player still gets everything else.
///
/// That's what retail most likely did. In 101 captures, players read "X tries to give
/// you Y" instead of getting it. Their experience and the hand-in still counted, and in
/// 139 of those that were checked, the item appeared on the ground at most once. ACE
/// doesn't create it either (`Player.GiveFromEmote`).
fn what_fits(
    inventory: &Inventory,
    taken: Option<u32>,
    gifts: &[&Stack],
    max_burden: i32,
) -> Result<Gifts, NoDeal> {
    let mut exchange = inventory.hand_in(taken, &[])?;
    let (mut given, mut fit) = (Vec::new(), Vec::new());
    for &gift in gifts {
        given.push(gift.clone());
        let more = inventory.hand_in(taken, &given).ok().filter(|more| {
            let after = more.after(inventory, &vec![0; given.len()]);
            gift.burden() == 0 || total_burden(after.iter()) <= max_burden
        });
        fit.push(more.is_some());
        match more {
            Some(more) => exchange = more,
            None => {
                given.pop();
            }
        }
    }
    Ok(Gifts { exchange, fit })
}

impl Connection {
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
        self.check_talk(&npc)?;
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        // The client names an amount, but an NPC only takes one.
        let (stack, _) = inventory.part(id, request.amount).map_err(reason)?;
        let wanted = npc.wants.iter().find(|wanted| wanted.item == stack.class());
        let Some(wanted) = wanted else {
            let mut outputs = self.build_item_refusal(id, WeenieError::TradeAiDoesntWant);
            let error = WeenieErrorWithString::DoesntKnowWhatToDoWithThat;
            outputs.extend(self.build_error_about(error, &npc.name));
            return Ok(outputs);
        };
        let one = Stack {
            amount: 1,
            ..stack.clone()
        };
        let offer = Offer {
            inventory,
            id,
            label: one.label(),
        };
        self.react(&npc, &wanted.reaction, Some(offer)).await
    }

    /// Use an NPC that has more to say than one line. Returns what the client is told,
    /// or why nothing happens.
    pub(super) async fn talk_to(
        &mut self,
        npc: &Arc<Npc>,
        reaction: &Reaction,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let result = match self.check_talk(npc) {
            Ok(()) => self.react(npc, reaction, None).await,
            Err(busy) => Err(busy),
        };
        result.map_err(|refusal| match refusal {
            NoGift::Reason(reason) => reason,
            // Retail said nothing else to a player who used an NPC that still talked to
            // them, in the one capture that has that.
            NoGift::About(..) => WeenieError::None,
        })
    }

    /// A player uses a vendor: most of the time, it turns to them and speaks, and it may make a
    /// gesture, also without that. Returns `outputs` and what the client is told right away. That
    /// doesn't keep it from doing the same for others.
    ///
    /// TODO: They also had several greetings.
    pub(super) async fn greet(&mut self, npc: &Arc<Npc>, outputs: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        let now = |news| Line { delay: 0.0, news };
        let speaks = !npc.greeting.trim().is_empty() && npc.welcome.greets(roll());
        let mut lines = VecDeque::new();
        if speaks {
            lines.push_back(now(News::Turn));
        }
        lines.extend(npc.welcome.gesture(roll()).map(News::Gesture).map(now));
        if speaks {
            lines.push_back(now(News::Tell(npc.greeting.clone())));
        }
        self.start_talking(npc, lines, None, outputs).await
    }

    /// An NPC does one thing at a time.
    fn check_talk(&self, npc: &Npc) -> Result<(), NoGift> {
        let (now, presence) = ((self.now_fn)(), self.presence.as_ref());
        match presence.is_some_and(|presence| presence.is_talking(now, npc.id)) {
            true => Err(busy(npc)),
            false => Ok(()),
        }
    }

    /// The stamp that this character has for a quest.
    async fn stamp(&self, character_id: u32, quest: &str) -> Result<Option<Stamp>, NoGift> {
        let stamp = self.store.stamp(character_id, quest).await;
        stamp.map_err(|err| {
            self.log(&format!("STORE_ERROR stamp({character_id}): {err}"));
            WeenieError::ActionCancelled.into()
        })
    }

    /// Answer all that the NPC asks about quests. Returns everything that it does then,
    /// and the stamps that it gives. Those are only right as long as the answers are.
    async fn follow(
        &self,
        character_id: u32,
        mut reaction: &Reaction,
    ) -> Result<(Vec<Step>, Vec<StampChange>), NoGift> {
        let now = (self.now_fn)();
        let mut stamps: HashMap<&str, Option<Stamp>> = HashMap::new();
        let mut steps = reaction.steps.clone();
        while let Some(test) = &reaction.test {
            let stamp = self.stamp(character_id, &test.quest.name).await?;
            stamps.insert(&test.quest.name, stamp);
            steps.extend(test.steps(stamp, now));
            reaction = test.answer(stamp, now);
        }
        let mut changes = Vec::new();
        for step in &steps {
            let Some(quest) = step.action.stamps() else {
                continue;
            };
            let name = quest.name.as_str();
            let before = match stamps.get(name) {
                Some(stamp) => *stamp,
                None => self.stamp(character_id, name).await?,
            };
            changes.push(match step.action {
                Action::SetTimes(_, times) => StampChange::set(name, before, times, now),
                Action::Erase(_) => StampChange::erase(name, before),
                _ => StampChange::new(name, before, now),
            });
        }
        Ok((steps, changes))
    }

    /// Have an NPC do all of this, after it took an item if there's an offer. What the
    /// player gets is stored first. Returns what the client is told now.
    async fn react(
        &mut self,
        npc: &Arc<Npc>,
        reaction: &Reaction,
        offer: Option<Offer>,
    ) -> Result<Vec<Vec<u8>>, NoGift> {
        let (character_id, _) = self.actor_identity();
        let failed = || NoGift::from(WeenieError::ActionCancelled);
        let (steps, stamps) = self.follow(character_id, reaction).await?;
        let mut stamps = stamps.into_iter();
        // NPCs with more than two aren't loaded: see `npc_emotes`.
        let (stamp, second_stamp) = (stamps.next(), stamps.next());
        let is_reward = |step: &Step| {
            use Action::*;
            matches!(
                step.action,
                Experience(_) | LevelExperience { .. } | Title(_) | Give(_) | Contract(_)
            )
        };
        if offer.is_none() && stamp.is_none() && !steps.iter().any(is_reward) {
            self.npc_in_reach(npc.id)?;
            let now = (self.now_fn)();
            let presence = self.presence.as_ref();
            let talking = presence.and_then(|presence| presence.start_talk(now, npc.id));
            talking
                .ok_or_else(|| busy(npc))?
                .until(now + duration(&steps));
            let outputs = self.build_use_done(WeenieError::None);
            let lines = lines(npc, steps, CharacterStats::default(), Vec::new(), &[]);
            return Ok(self.start_talking(npc, lines, None, outputs).await);
        }

        let (inventory, taken) = match offer {
            Some(offer) => (Some(offer.inventory), Some((offer.id, offer.label))),
            None => (self.load_items(character_id).await, None),
        };
        let mut inventory = inventory.ok_or_else(failed)?;
        if let Some(stamp) = stamp {
            inventory.stamp_with(stamp);
        }
        // Others can put spells on the character, which changes its stats.
        let locks = self.lock_items(None).await.ok_or_else(failed)?;
        let old_stats = match self.store.get_stats(character_id).await {
            // Everyone in the world has some.
            Ok(stats) => stats.ok_or_else(failed)?,
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({character_id}): {err}"));
                return Err(failed());
            }
        };
        // The store compares the old stats with its own.
        let mut current = old_stats.clone();
        self.add_worn_spells(character_id, &mut current);
        let for_player = |step: Step| Step {
            action: match step.action.for_level(current.level) {
                Action::Experience(amount) => {
                    let amount = current.enchantments.experience(amount.into());
                    Action::Experience(u32::try_from(amount).unwrap_or(u32::MAX))
                }
                action => action,
            },
            ..step
        };
        let steps: Vec<Step> = steps.into_iter().map(for_player).collect();
        let gifts = steps.iter().filter_map(|step| match &step.action {
            Action::Give(stack) => Some(stack),
            _ => None,
        });
        let gifts = gifts.collect::<Vec<_>>();
        let id = taken.as_ref().map(|(id, _)| *id);
        let max_burden = burden_limit(&current);
        let Gifts { mut exchange, fit } = match what_fits(&inventory, id, &gifts, max_burden) {
            Ok(gifts) => gifts,
            Err(NoDeal::NotEmpty) => return Err(WeenieError::TradeNonEmptyContainer.into()),
            Err(_) => return Err(failed()),
        };
        let mut stats = old_stats.clone();
        stats.gain_experience(experience(&steps));
        for step in &steps {
            if let Action::Title(title) = step.action {
                stats.titles.earn(title);
            }
        }
        let mut hand_in = HandIn {
            deal: exchange.deal.clone(),
            old_stats,
            stats,
            contract: steps.iter().find_map(|step| match &step.action {
                Action::Contract(contract) => Some(contract.number()),
                _ => None,
            }),
            second_stamp,
        };
        // Like an item that doesn't fit, a contract is lost.
        let mut lost_contract = None;
        if let Some(contract) = hand_in.contract
            && !self.has_room_for(contract).await.ok_or_else(failed)?
        {
            lost_contract = hand_in.contract.take();
        }
        // A lot can happen while the store is busy.
        self.npc_in_reach(npc.id)?;
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let talking = presence.and_then(|presence| presence.start_talk(now, npc.id));
        let talking = talking.ok_or_else(|| busy(npc))?;
        let handed_in = self.store.hand_in(character_id, &hand_in).await;
        let moved = match handed_in {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR hand_in({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_HAND_IN of {character_id}"),
                });
                return Err(failed());
            }
        };
        self.show_stats(&hand_in.stats);
        if let Some(presence) = &self.presence {
            let (new, erased) = (hand_in.new_stamps(), hand_in.erased());
            presence.change_quests(new.into_iter().flatten(), erased.into_iter().flatten());
        }
        let (mut outputs, old) =
            self.settle_exchange("Hand-in", npc.id, &inventory, &mut exchange, moved);
        drop(locks); // What the NPC says takes time.
        self.pass_up(character_id, experience(&steps)).await;

        // The client hears about the gifts when the NPC gives them.
        let given = &exchange.given;
        let burden = self.flow.load.burden() - total_burden(given.iter());
        let coins = self.flow.load.coins() - total_coins(given);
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
        match taken {
            Some((_, label)) => {
                let text = format!("You give {} {label}.", npc.name);
                outputs.extend(self.build_textbox_string(&text));
            }
            None => outputs.extend(self.build_use_done(WeenieError::None)),
        }
        for item in exchange.taken.iter().filter(|item| item.stack.amount == 0) {
            outputs.extend(self.build_item_gone(item.id));
        }
        // The store can have taken longer than the first pause.
        talking.until((self.now_fn)() + duration(&steps));
        let mut given = exchange.given.into_iter();
        let gifts = fit
            .into_iter()
            .map(|fits| if fits { given.next() } else { None });
        let old_stats = hand_in.old_stats.clone();
        let stamps = hand_in.new_stamps();
        let mut lines = lines(npc, steps, old_stats, gifts.collect(), &stamps);
        if let Some(contract) = lost_contract {
            forget_contract(&mut lines, contract);
        }
        let talk = self.start_talking(npc, lines, Some(hand_in), outputs);
        Ok(talk.await)
    }

    /// Returns `outputs`, and everything that the NPC says right away. If there's a
    /// reward, it's stored.
    async fn start_talking(
        &mut self,
        npc: &Arc<Npc>,
        lines: VecDeque<Line>,
        reward: Option<HandIn>,
        mut outputs: Vec<Vec<u8>>,
    ) -> Vec<Vec<u8>> {
        let (mut last, mut granted) = Default::default();
        if let Some(reward) = reward {
            granted = reward.old_stats.granted_level();
            last = reward.stats;
            for other in &mut self.flow.talks {
                other.last = last.clone();
                granted = granted.max(other.granted);
            }
        }
        if let Some(first) = lines.front() {
            self.flow.talks.push(Talk {
                npc: npc.clone(),
                next_at: (self.now_fn)() + first.delay,
                lines,
                last,
                granted,
            });
        }
        loop {
            let more = self.go_on_talking().await;
            if more.is_empty() {
                return outputs;
            }
            outputs.extend(more);
        }
    }

    /// The next thing that an NPC does and that's due now, or nothing.
    pub(super) async fn go_on_talking(&mut self) -> Vec<Vec<u8>> {
        loop {
            if !self.has_character() {
                self.flow.talks.clear();
            }
            let now = (self.now_fn)();
            let mut talks = self.flow.talks.iter();
            let due = talks.position(|talk| talk.time_left(now).is_zero());
            let Some(index) = due else {
                return Vec::new();
            };
            // The player can have spent or used up some of it since.
            let (character_id, _) = self.actor_identity();
            let mut current = None;
            let next = self.flow.talks[index].lines.front();
            match next.map(|line| line.news.clone()) {
                Some(News::Experience(_)) => {
                    let stats = self.store.get_stats(character_id).await;
                    current = stats.ok().flatten();
                }
                Some(News::Gift(label, Some(item))) => {
                    let inventory = self.load_items(character_id).await;
                    let now = inventory.map(|has| has.carried(item.id).ok().cloned().map(Box::new));
                    let news = News::Gift(label, now.unwrap_or(Some(item)));
                    if let Some(line) = self.flow.talks[index].lines.front_mut() {
                        line.news = news;
                    }
                }
                _ => {}
            }
            let outputs = self.say_next(index, current);
            if !outputs.is_empty() {
                return outputs;
            }
        }
    }

    /// Tell the client the next line of this talk. `current` are the player's stats, if
    /// they're needed and known.
    fn say_next(&mut self, index: usize, current: Option<CharacterStats>) -> Vec<Vec<u8>> {
        let talk = &mut self.flow.talks[index];
        let npc = talk.npc.clone();
        let line = talk.lines.pop_front();
        let current = current.unwrap_or_else(|| talk.last.clone());
        let (granted, at) = (talk.granted, talk.next_at);
        let is_turn = matches!(&line, Some(line) if matches!(line.news, News::Turn));
        let turn = self.presence.as_ref().filter(|_| is_turn);
        let turning_time = turn.map_or(0.0, |presence| presence.turn_npc(at, &npc));
        match talk.lines.front() {
            Some(next) => talk.next_at += turning_time + next.delay,
            None => {
                self.flow.talks.remove(index);
            }
        }
        match line.map(|line| line.news) {
            Some(News::Gesture(command)) => {
                if let Some(presence) = &self.presence {
                    presence.show_npc_gesture((self.now_fn)(), &npc, command);
                }
                Vec::new()
            }
            Some(News::Tell(text)) => {
                if let Some(presence) = self.presence.as_ref().filter(|_| npc.shop.is_some()) {
                    presence.vendor_speaks((self.now_fn)(), npc.id);
                }
                self.build_told(&Tell {
                    sender_id: npc.id,
                    sender: npc.name.clone(),
                    text,
                })
            }
            Some(News::Text(text)) => self.build_textbox_string(&text),
            Some(News::PopUp(message)) => {
                let (character_id, _) = self.actor_identity();
                let payload = protocol::encode_message(&CommunicationPopUpString { message });
                let event = GameEvent::CommunicationPopUpString as u32;
                self.build_ordered_game_event(character_id, event, &payload)
            }
            Some(News::Experience(amount)) => {
                // What comes later is stored already, but it's not told yet.
                let untold = self.flow.talks.iter().map(Talk::untold).sum();
                let stats = current.without_experience(untold, granted);
                let old_level = stats.without_experience(amount.into(), granted).level;
                self.build_experience(amount.into(), old_level, &stats)
            }
            Some(News::Gift(label, item)) => {
                self.build_npc_gift(&npc, &label, item.map(|item| *item))
            }
            Some(News::Contract(contract)) => self.build_new_contract(contract),
            Some(News::Title(title)) => self.build_new_title(title),
            Some(News::Stamp(quest, times)) => self.build_stamped(quest, times),
            Some(News::Erased(quest)) => self.build_erased(&quest),
            // Everyone near is told about a turn.
            Some(News::Turn | News::Nothing) | None => Vec::new(),
        }
    }

    /// As retail did.
    fn build_npc_gift(&mut self, npc: &Npc, label: &str, item: Option<Item>) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if item.as_ref().is_some_and(|item| item.stack.burden() > 0) {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if total_coins(item.as_slice()) > 0 {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        let text = format!("{} gives you {label}.", npc.name);
        outputs.extend(self.build_textbox_string(&text));
        outputs.extend(self.sound(Sound::ReceiveItem));
        if let Some(item) = item {
            outputs.extend(self.build_given_item(&item));
        }
        outputs
    }

    /// The NPC with this ID, if the player is close enough.
    fn npc_in_reach(&self, id: u32) -> Result<Arc<Npc>, NoGift> {
        let presence = self.presence.as_ref();
        match presence.and_then(|presence| presence.use_object(id)) {
            Some(Used::Npc(npc)) => Ok(npc),
            Some(Used::TooFar) => Err(WeenieError::YouHaveMovedTooFar.into()),
            _ => Err(WeenieError::NoObject.into()),
        }
    }

    /// Tell the client what the character earned, as retail did for quests. `stats`
    /// are those with it, and `old_level` was the level without it.
    fn build_experience(
        &mut self,
        earned: u64,
        old_level: u32,
        stats: &CharacterStats,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.build_gain(earned, old_level, stats);
        if earned == 0 {
            return outputs;
        }
        let text = format!("You've earned {} experience.", grouped(earned));
        outputs.extend(self.build_textbox_string(&text));
        outputs
    }

    /// The same without the text about it, as for kills. The vitae comes first, which
    /// even experience beyond the highest level reduces.
    ///
    /// TODO: undecided: what others see when someone reaches a level.
    pub(super) fn build_gain(
        &mut self,
        earned: u64,
        old_level: u32,
        stats: &CharacterStats,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.build_recovery(stats);
        if earned == 0 {
            return outputs;
        }
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::TotalExperience,
            stats.total_experience as i64,
        ));
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
        if stats.level > old_level {
            if let Some(presence) = &self.presence {
                presence.tell_level(stats.level);
            }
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
        outputs
    }
}

fn busy(npc: &Npc) -> NoGift {
    let error = WeenieErrorWithString::AiRefuseItemDuringEmote;
    NoGift::About(error, npc.name.clone())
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
