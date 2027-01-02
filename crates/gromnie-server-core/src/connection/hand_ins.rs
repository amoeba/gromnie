//! Using NPCs who have more to say than one line, and handing items to NPCs who want
//! them.
//!
//! Retail had two ways to hand something in, each in about half of the 16,080 times that players
//! gave an NPC something in the captures. In one, the NPC really gets the item. In the
//! other one, it only looks at it, and the client hears that the item stays where it is. Then
//! the NPC can count what the player has, ask them, and take several at once.
//!
//! What the NPC does then comes with pauses: see `Connection::wakes_in`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::{
    ChatFragmentType, Command, ConfirmationType, GameEvent, PropertyInt, PropertyInt64, Sound,
    SummoningMastery, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::{CharacterConfirmationResponse, InventoryGiveObjectRequest};
use asheron_rs::gameevents::{
    CharacterConfirmationDone, CharacterConfirmationRequest, CommunicationPopUpString,
};

use super::Connection;
use super::gifts::NoGift;
use super::items::{burden_limit, container_type, parse, reason, total_burden, total_coins};
use super::waking::time_left;
use crate::contracts::Contract;
use crate::experience::CharacterStats;
use crate::hand_ins::HandIn;
use crate::items::deals::{Exchange, NoDeal};
use crate::items::moves::Inventory;
use crate::items::{Item, Stack, grouped};
use crate::npc_emotes::{
    Action, QUESTION_SECONDS, Question, Reaction, Step, Test, duration, experience,
};
use crate::npcs::Npc;
use crate::protocol;
use crate::skills::{next_credit_level, total_credits};
use crate::stamps::{Stamp, StampChange};
use crate::world::examine::roll;
use crate::world::{LONGEST_TALK, Talking, Tell, Used};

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
    /// What the player really got, which is less at the highest level, and what their cloak gained.
    Experience(u32, u32),
    /// What the NPC gave, as in "500 Pyreals", and where that is, if the player still
    /// has it.
    Gift(String, Option<Box<Item>>),
    Contract(Arc<Contract>),
    /// The number of a title that the player didn't have.
    Title(u32),
    Mastery(SummoningMastery),
    /// The player did this quest this many times now, which their contracts can be about.
    Stamp(String, u32),
    /// The same, but they lost the stamp for it.
    Erased(String),
    /// The player has to answer this.
    Question(Arc<Test>),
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

/// What makes an NPC do something.
enum Cause {
    Used,
    /// It gets this.
    Given(Box<Offer>),
    /// It looks at the item with this ID and label, which the player keeps.
    Shown(u32, String),
    /// The player answered its question, or didn't in time. The NPC still waits for them.
    Answered(Option<Talking>),
}

/// What an NPC wants to know from a player, who only has to say yes or no.
pub(crate) struct Dialog {
    /// What the client calls it, or `None` if it isn't asked, because of another one.
    number: Option<u32>,
    /// The NPC
    npc: u32,
    test: Arc<Test>,
    /// From then on, it counts as answered with no.
    ends_at: f64,
}

impl Dialog {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, QUESTION_SECONDS)
    }
}

/// The answer to one of these. `None` if it's something else.
pub(super) fn parse_answer(opcode: u32, data: &[u8]) -> Option<CharacterConfirmationResponse> {
    if opcode != protocol::GAME_ACTION_CONFIRMATION_RESPONSE {
        return None;
    }
    let answer: CharacterConfirmationResponse = parse(data)?;
    (answer.type_ == ConfirmationType::YesNo).then_some(answer)
}

/// Everything that an NPC does until it's done, or until the player has to answer.
struct Plan {
    steps: Vec<Step>,
    /// Those that the player gets or loses. They're only right as long as the answers are.
    stamps: Vec<StampChange>,
    question: Option<Arc<Test>>,
}

/// How long the NPC is busy with these steps, and then with the question, if there's one.
fn busy_for(steps: &[Step], question: Option<&Arc<Test>>) -> f64 {
    duration(steps) + question.map_or(0.0, |_| QUESTION_SECONDS)
}

/// An item that a player hands to an NPC.
struct Offer {
    inventory: Inventory,
    id: u32,
    /// What the player is told that they gave.
    label: String,
}

impl Line {
    fn question(test: Arc<Test>) -> Self {
        Self {
            delay: 0.0,
            news: News::Question(test),
        }
    }
}

impl Talk {
    pub(super) fn untold(&self) -> u64 {
        let news = self.lines.iter().map(|line| &line.news);
        let experience = news.map(|news| match news {
            News::Experience(amount, _) => u64::from(*amount),
            _ => 0,
        });
        experience.sum()
    }

    /// The same for what a cloak gains.
    pub(super) fn untold_for_cloak(&self) -> u64 {
        let news = self.lines.iter().map(|line| &line.news);
        let experience = news.map(|news| match news {
            News::Experience(_, earned) => u64::from(*earned),
            _ => 0,
        });
        experience.sum()
    }

    /// The player puts a cloak on, which gains nothing for what the NPC gave before.
    pub(super) fn forget_cloak(&mut self) {
        for line in &mut self.lines {
            if let News::Experience(_, earned) = &mut line.news {
                *earned = 0;
            }
        }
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
                News::Experience(u32::try_from(earned).unwrap_or(amount), amount)
            }
            Action::Give(stack) => match gifts.next().flatten() {
                Some(item) => News::Gift(stack.label(), Some(item.into())),
                None => News::Text(format!("{} tries to give you {}.", npc.name, stack.label())),
            },
            Action::Contract(contract) => News::Contract(contract),
            Action::Title(title) if stats.titles.earn(title) => News::Title(title),
            Action::Mastery(mastery) => News::Mastery(mastery),
            Action::Stamp(quest) | Action::SetTimes(quest, _) => {
                let times = times(&quest.name);
                News::Stamp(quest.name, times)
            }
            Action::Erase(quest) => News::Erased(quest.name),
            // They have that title, `react` made this `Experience` already, or the client
            // has heard of it.
            Action::Title(_) | Action::LevelExperience { .. } | Action::Take(..) => News::Nothing,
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
    costs: &[(u32, u32)],
    gifts: &[&Stack],
    max_burden: i32,
) -> Result<Gifts, NoDeal> {
    let mut exchange = inventory.hand_over(taken, costs, &[])?;
    let (mut given, mut fit) = (Vec::new(), Vec::new());
    for &gift in gifts {
        given.push(gift.clone());
        let more = inventory.hand_over(taken, costs, &given);
        let more = more.ok().filter(|more| {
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
        let inventory = self.load_payment(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        // The client names an amount, but an NPC only takes one.
        let (stack, _) = inventory.part(id, request.amount).map_err(reason)?;
        let wanted = npc.wants.iter().find(|wanted| wanted.item == stack.class());
        let examined = npc.examines.iter().find(|it| it.item == stack.class());
        // If it has emotes for both, looking comes before taking, and the player keeps the item. As in
        // ACE: `HasGiveOrRefuseEmoteForItem` in `WorldObjects/WorldObject.cs`.
        if let Some(examined) = examined {
            let one = Stack {
                amount: 1,
                ..stack.clone()
            };
            let cause = Cause::Shown(id, one.label());
            return self.react(&npc, &examined.reaction, cause).await;
        }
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
        self.react(&npc, &wanted.reaction, Cause::Given(offer.into()))
            .await
    }

    /// Use an NPC that has more to say than one line. Returns what the client is told,
    /// or why nothing happens.
    pub(super) async fn talk_to(
        &mut self,
        npc: &Arc<Npc>,
        reaction: &Reaction,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let result = match self.check_talk(npc) {
            Ok(()) => self.react(npc, reaction, Cause::Used).await,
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

    /// The player says yes or no to an NPC. This counts once, and only until the question ends.
    pub(super) async fn handle_npc_answer(
        &mut self,
        answer: &CharacterConfirmationResponse,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.hear_of_death();
        outputs.extend(self.end_late_questions().await);
        let mut dialogs = self.flow.dialogs.iter();
        let asked = dialogs.position(|it| it.number == Some(answer.context));
        if let Some(index) = asked {
            let dialog = self.flow.dialogs.remove(index);
            outputs.extend(self.go_on_after(dialog, answer.accepted).await);
        } else if answer.accepted {
            // The client says no by itself when it hears that a question ended.
            self.log(&format!("UNEXPECTED_NPC_ANSWER {}", answer.context));
        }
        outputs
    }

    /// Go on as after a no with what the player didn't answer in time, and with what couldn't be
    /// asked. Returns what the client is told.
    pub(super) async fn end_late_questions(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        loop {
            if !self.has_character() {
                self.flow.dialogs.clear();
            }
            let now = (self.now_fn)();
            let mut dialogs = self.flow.dialogs.iter();
            let Some(index) = dialogs.position(|it| it.time_left(now).is_zero()) else {
                return outputs;
            };
            let dialog = self.flow.dialogs.remove(index);
            if let Some(context_id) = dialog.number {
                let text = "You waited too long to answer the question!";
                outputs.extend(self.build_textbox_string(text));
                let done = CharacterConfirmationDone {
                    confirmation_type: ConfirmationType::YesNo,
                    context_id,
                };
                outputs.extend(self.build_event(GameEvent::CharacterConfirmationDone, &done));
            }
            outputs.extend(self.go_on_after(dialog, false).await);
        }
    }

    /// Have an NPC do what comes after its question. As in ACE (`Confirmation_YesNo` in
    /// `Entity/Confirmation.cs`), the player only has to be near enough to see it. If they aren't,
    /// or are dead, nothing happens, and the NPC is free.
    async fn go_on_after(&mut self, dialog: Dialog, is_yes: bool) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let talking = presence.and_then(|presence| presence.go_on_with(now, dialog.npc));
        let npc = presence.and_then(|presence| presence.sees_npc(dialog.npc));
        let reaction = dialog.test.after(is_yes);
        let is_dead = self.is_falling() || self.is_dying();
        let npc = npc.filter(|_| !is_dead && *reaction != Reaction::default());
        let Some(npc) = npc else {
            return Vec::new();
        };
        let done = match talking {
            Some(talking) => {
                let cause = Cause::Answered(Some(talking));
                self.react(&npc, reaction, cause).await
            }
            // The server was late, and it talks to someone else.
            None => Err(busy(&npc)),
        };
        match done {
            Ok(told) => told,
            Err(NoGift::Reason(reason)) => self.build_error(reason),
            Err(NoGift::About(error, name)) => self.build_error_about(error, &name),
        }
    }

    /// Ask the player. As in ACE (`InqYesNo` in `WorldObjects/Managers/EmoteManager.cs`), there's
    /// only one such question at a time, and an NPC that can't ask because of another one goes on
    /// as after a no. That never happened in the captures.
    ///
    /// The NPC waits for the answer, and does nothing else until then. The captures only show
    /// that for the player that it asked, 344 times.
    fn ask_for_npc(&mut self, npc: u32, test: Arc<Test>) -> Vec<Vec<u8>> {
        let Question::Wants(text) = &test.question else {
            return Vec::new();
        };
        let now = (self.now_fn)();
        let text = text.clone();
        let is_asked = self.flow.dialogs.iter().any(|it| it.number.is_some());
        let number = (!is_asked).then(|| self.last_question.wrapping_add(1));
        let ends_at = number.map_or(now, |_| now + QUESTION_SECONDS);
        self.flow.dialogs.push(Dialog {
            number,
            npc,
            test,
            ends_at,
        });
        let Some(context_id) = number else {
            return Vec::new();
        };
        self.last_question = context_id;
        if let Some(presence) = &self.presence {
            presence.wait_for_answer(npc, ends_at);
        }
        let request = CharacterConfirmationRequest {
            confirmation_type: ConfirmationType::YesNo,
            context_id,
            text,
        };
        self.build_event(GameEvent::CharacterConfirmationRequest, &request)
    }

    /// An NPC does one thing at a time.
    fn check_talk(&self, npc: &Npc) -> Result<(), NoGift> {
        let (now, presence) = ((self.now_fn)(), self.presence.as_ref());
        // One that just ended counts too, as what comes after it isn't done yet.
        let asks = self.flow.dialogs.iter().any(|it| it.npc == npc.id);
        match asks || presence.is_some_and(|presence| presence.is_talking(now, npc.id)) {
            true => Err(busy(npc)),
            false => Ok(()),
        }
    }

    /// Keep the NPC from doing anything else until this is done.
    fn hold(&self, npc: &Npc, cause: &mut Cause) -> Result<Talking, NoGift> {
        let talking = match cause {
            Cause::Answered(_) if !self.has_character() => return Err(WeenieError::NoObject.into()),
            Cause::Answered(talking) => talking.take(),
            _ => {
                self.npc_in_reach(npc.id)?;
                let now = (self.now_fn)();
                let presence = self.presence.as_ref();
                presence.and_then(|presence| presence.start_talk(now, npc.id))
            }
        };
        talking.ok_or_else(|| busy(npc))
    }

    /// The stamp that this character has for a quest.
    async fn stamp(&self, character_id: u32, quest: &str) -> Result<Option<Stamp>, NoGift> {
        let stamp = self.store.stamp(character_id, quest).await;
        stamp.map_err(|err| {
            self.log(&format!("STORE_ERROR stamp({character_id}): {err}"));
            WeenieError::ActionCancelled.into()
        })
    }

    /// How many of this class the character has, without what it's about to trade away and
    /// the one that it hands over now.
    async fn count(&mut self, character_id: u32, class: u32, cause: &Cause) -> Result<u32, NoGift> {
        if let Cause::Given(offer) = cause {
            let Offer { inventory, id, .. } = offer.as_ref();
            let given = inventory.carried(*id).map(|item| item.stack.class());
            return Ok(inventory.usable_amount(class) - u32::from(given == Ok(class)));
        }
        let inventory = self.load_payment(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        Ok(inventory.usable_amount(class))
    }

    /// Answer all that the NPC asks, up to the first question that only the player can answer.
    async fn follow(
        &mut self,
        character_id: u32,
        mut reaction: &Reaction,
        cause: &Cause,
    ) -> Result<Plan, NoGift> {
        let now = (self.now_fn)();
        let mut stamps: HashMap<&str, Option<Stamp>> = HashMap::new();
        let mut steps = reaction.steps.clone();
        let mut question = None;
        while let Some(test) = &reaction.test {
            let mut stamp = None;
            if let Some(quest) = test.question.quest() {
                stamp = self.stamp(character_id, &quest.name).await?;
                stamps.insert(&quest.name, stamp);
            }
            let has = match test.question {
                Question::Owns(class, _) => self.count(character_id, class, cause).await?,
                Question::Is(stat, ..) => stat.of(&self.load_stats(character_id).await?),
                _ => 0,
            };
            let Some(answer) = test.answer(stamp, has, now) else {
                question = Some(test.clone());
                break;
            };
            steps.extend(test.steps(answer, stamp, now));
            reaction = answer;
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
        Ok(Plan {
            steps,
            stamps: changes,
            question,
        })
    }

    /// As in retail, the client first hears that the player still has it.
    fn build_shown(&mut self, npc: &Npc, id: u32, label: &str) -> Vec<Vec<u8>> {
        let text = format!("You allow {} to examine your {label}.", npc.name);
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.build_item_refusal(id, WeenieError::TradeAiRefuseEmote));
        outputs
    }

    /// Have an NPC do all of this. What the player gets and loses is stored first. Returns
    /// what the client is told now.
    async fn react(
        &mut self,
        npc: &Arc<Npc>,
        reaction: &Reaction,
        mut cause: Cause,
    ) -> Result<Vec<Vec<u8>>, NoGift> {
        let (character_id, _) = self.actor_identity();
        let failed = || NoGift::from(WeenieError::ActionCancelled);
        let plan = self.follow(character_id, reaction, &cause).await?;
        let Plan {
            steps, question, ..
        } = plan;
        let mut stamps = plan.stamps.into_iter();
        // NPCs with more than two aren't loaded: see `npc_emotes`.
        let (stamp, second_stamp) = (stamps.next(), stamps.next());
        let is_stored = |step: &Step| {
            use Action::*;
            matches!(
                step.action,
                Experience(_)
                    | LevelExperience { .. }
                    | Title(_)
                    | Mastery(_)
                    | Give(_)
                    | Take(..)
                    | Contract(_)
            )
        };
        let is_given = matches!(cause, Cause::Given(_));
        if !is_given && stamp.is_none() && !steps.iter().any(is_stored) {
            let talking = self.hold(npc, &mut cause)?;
            talking.until((self.now_fn)() + busy_for(&steps, question.as_ref()));
            let outputs = match cause {
                Cause::Used => self.build_use_done(WeenieError::None),
                Cause::Shown(id, label) => self.build_shown(npc, id, &label),
                Cause::Given(_) | Cause::Answered(_) => Vec::new(),
            };
            let mut lines = lines(npc, steps, CharacterStats::default(), Vec::new(), &[]);
            lines.extend(question.map(Line::question));
            return Ok(self.start_talking(npc, lines, None, outputs).await);
        }

        let (inventory, id) = match &cause {
            Cause::Given(offer) => (Some(offer.inventory.clone()), Some(offer.id)),
            _ => (self.load_payment(character_id).await, None),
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
        let takes = steps.iter().filter_map(|step| match &step.action {
            Action::Take(definition, amount) => Some((definition.clone(), *amount)),
            _ => None,
        });
        let takes = takes.collect::<Vec<_>>();
        let costs = takes.iter().map(|(it, amount)| (it.class, *amount));
        let costs = costs.collect::<Vec<_>>();
        let max_burden = burden_limit(&current);
        let fitting = what_fits(&inventory, id, &costs, &gifts, max_burden);
        let Gifts { mut exchange, fit } = match fitting {
            Ok(gifts) => gifts,
            Err(NoDeal::NotEmpty) => return Err(WeenieError::TradeNonEmptyContainer.into()),
            Err(_) => return Err(failed()),
        };
        let mut stats = old_stats.clone();
        stats.earn_experience(experience(&steps));
        for step in &steps {
            match &step.action {
                Action::Title(title) => _ = stats.titles.earn(*title),
                Action::Mastery(mastery) => stats.summoning_mastery = mastery.clone() as u32,
                _ => {}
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
        let talking = self.hold(npc, &mut cause)?;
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
        let mut outputs = match &cause {
            Cause::Shown(id, label) => self.build_shown(npc, *id, label),
            _ => Vec::new(),
        };
        let (received, old) =
            self.settle_exchange("Hand-in", npc.id, &inventory, &mut exchange, moved);
        outputs.extend(received);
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
        let (offered, others): (Vec<&Item>, Vec<&Item>) =
            exchange.taken.iter().partition(|item| Some(item.id) == id);
        for item in &offered {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_position(item.id, npc.id, 0, container_type(item)),
                _ => self.build_stack_size(item),
            });
        }
        match cause {
            Cause::Given(offer) => {
                let text = format!("You give {} {}.", npc.name, offer.label);
                outputs.extend(self.build_textbox_string(&text));
            }
            Cause::Used => outputs.extend(self.build_use_done(WeenieError::None)),
            Cause::Shown(..) | Cause::Answered(_) => {}
        }
        for item in offered.iter().filter(|item| item.stack.amount == 0) {
            outputs.extend(self.build_item_gone(item.id));
        }
        for item in others {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_gone(item.id),
                _ => self.build_stack_size(item),
            });
        }
        for (definition, amount) in takes {
            let text = format!("You hand over {amount} of your {}.", definition.plural());
            outputs.extend(self.build_textbox_string(&text));
        }
        // The store can have taken longer than the first pause.
        talking.until((self.now_fn)() + busy_for(&steps, question.as_ref()));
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
        lines.extend(question.map(Line::question));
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
            let (mut outputs, mut spells) = (Vec::new(), None);
            let next = self.flow.talks[index].lines.front();
            match next.map(|line| line.news.clone()) {
                Some(News::Experience(_, earned)) => {
                    let stats = self.store.get_stats(character_id).await;
                    current = stats.ok().flatten();
                    (outputs, spells) = self.raise_cloak(earned.into()).await;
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
            outputs.extend(self.say_next(index, current));
            outputs.extend(self.begin_risen(spells).await);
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
        // If the clock was set back, that can be long after now, and the turn would seem to be over.
        let (granted, at) = (talk.granted, talk.next_at.min((self.now_fn)()));
        let is_turn = matches!(&line, Some(line) if matches!(line.news, News::Turn));
        let turn = self.presence.as_ref().filter(|_| is_turn);
        let turning_time = turn.map_or(0.0, |presence| presence.turn_npc(at, &npc));
        match talk.lines.front() {
            Some(next) => talk.next_at = at + turning_time + next.delay,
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
            Some(News::Experience(amount, _)) => {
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
            Some(News::Mastery(mastery)) => {
                self.build_item_total(PropertyInt::SummoningMastery, mastery as i32)
            }
            Some(News::Stamp(quest, times)) => self.build_stamped(quest, times),
            Some(News::Erased(quest)) => self.build_erased(&quest),
            // Everyone near is told about a turn.
            Some(News::Turn | News::Nothing) | None => Vec::new(),
            Some(News::Question(test)) => self.ask_for_npc(npc.id, test),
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
