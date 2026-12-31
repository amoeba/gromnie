//! Crafting: using one carried item on another.
//!
//! All of this is what retail servers sent in January 2017, for the 100 crafts in
//! the 14 captures with the most cooking. The character claps, and the rest comes
//! when that's over.
//!
//! Players can choose to see the chance first, if it can fail. That's from all 609
//! such dialogs in the captures.

use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::{CharacterOptions1, ConfirmationType, GameEvent, PropertyInt, WeenieError};
use asheron_rs::gameactions::{CharacterConfirmationResponse, InventoryUseWithTargetEvent};
use asheron_rs::gameevents::{
    CharacterConfirmationDone, CharacterConfirmationRequest, CommunicationWeenieError,
};

use super::Connection;
use super::items::{parse, total_burden};
use super::waking::time_left;
use crate::dyes;
use crate::experience::CharacterStats;
use crate::items::Item;
use crate::items::deals::{Exchange, NoDeal};
use crate::items::definitions::Definition;
use crate::items::moves::Inventory;
use crate::protocol;
use crate::recipes::{Outcome, Recipe, describe};
use crate::skills::SkillInfo;
use crate::tailoring;
use crate::tinkering;
use crate::world::Presence;
use crate::world::examine::roll;

/// The number of the option to see the chance first, from ACE's CharacterOption.
const SHOW_CHANCE: u32 = 0x1A;

/// How long someone claps, in seconds: the animation for `ClapHands` in the motion
/// table of characters (0x09000001 in client_portal.dat) has 30 frames, and shows 30
/// a second. In the captures, the rest came 1.05 seconds after the clap (the median
/// of 277).
///
/// TODO: undecided: whether anything interrupts it. As in ACE, nothing does. Retail
/// answered 10 of 48,739 uses with `CraftAnimationFailed` instead, most of them right
/// after the character arrived from a portal.
const CLAP_TIME: f64 = 1.0;

/// How long someone has to say whether to go on, in seconds. After that, it's a no.
///
/// No capture shows retail's limit: players answered all 609 of these questions, after 7.54
/// seconds at most. This is ACE's (`confirmationTimeout` in `ConfirmationManager.cs`), as the
/// maintainer decided on 2026-12-31. It differs from `QUESTION_SECONDS` on purpose: NPCs of retail
/// only waited for 10 seconds.
const ANSWER_SECONDS: f64 = 30.0;

/// What a player uses on what, until it's done.
#[derive(Debug)]
pub(super) struct Crafting {
    source: u32,
    target: u32,
    waits_for: WaitsFor,
}

#[derive(Debug)]
enum WaitsFor {
    /// The character claps until then.
    Clap(f64),
    /// The answer to the dialog with this number, until then.
    Answer { number: u32, ends_at: f64 },
}

impl Crafting {
    /// How long the clap still takes, or the player still has to answer.
    pub(super) fn time_left(&self, now: f64) -> Duration {
        match self.waits_for {
            WaitsFor::Clap(ends_at) => time_left(ends_at, now, CLAP_TIME),
            WaitsFor::Answer { ends_at, .. } => time_left(ends_at, now, ANSWER_SECONDS),
        }
    }

    /// The number of the dialog, if it waits for an answer.
    fn dialog(&self) -> Option<u32> {
        match self.waits_for {
            WaitsFor::Clap(_) => None,
            WaitsFor::Answer { number, .. } => Some(number),
        }
    }
}

/// The answer to a dialog about crafting. `None` if it's something else.
pub(super) fn parse_answer(opcode: u32, data: &[u8]) -> Option<CharacterConfirmationResponse> {
    if opcode != protocol::GAME_ACTION_CONFIRMATION_RESPONSE {
        return None;
    }
    let answer: CharacterConfirmationResponse = parse(data)?;
    (answer.type_ == ConfirmationType::Craft).then_some(answer)
}

/// The first set of all of a player's options, with only the one about crafting.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(
        CharacterOptions1::USE_CRAFT_SUCCESS_DIALOG,
        stats.shows_chance,
    );
    all
}

/// What a player wants to use on what, with everything else that they have.
pub(super) struct Attempt {
    pub(super) inventory: Inventory,
    pub(super) source: Item,
    pub(super) target: Item,
}

impl Attempt {
    fn has_enough(&self, recipe: &Recipe) -> bool {
        let [source, target] = recipe.needs();
        self.source.stack.amount >= source && self.target.stack.amount >= target
    }
}

/// A skill that someone used with success, and how hard that was.
pub(super) type Practiced = (&'static SkillInfo, u32);

/// Why nothing came of it.
pub(super) enum Failure {
    NoRecipe,
    Untrained,
    TooHeavy,
    /// For the result.
    NoRoom,
    /// Something went wrong, which is in the log if it's the server's fault.
    Failed,
    /// The items or the character aren't good enough, and the player reads why.
    Unfit(&'static str),
    /// The same, but the client only shows its own text for that.
    Unsuited,
    /// Something isn't known now, such as how good the character is.
    Unknown(WeenieError),
}

/// What comes after the clap.
pub(super) enum Decision {
    /// Show the player this chance first.
    Ask(f64),
    /// Whether it works.
    Try(bool),
}

impl Connection {
    /// Whether the character does something that has to be over before anything like it.
    pub(super) fn is_busy(&self) -> bool {
        self.has_task() || self.is_falling() || self.is_dying()
    }

    /// Whether anything is under way that this connection finishes, apart from walking.
    fn has_task(&self) -> bool {
        self.crafting.is_some()
            || self.altering.is_some()
            || self.meal.is_some()
            || self.healing.is_some()
            || self.reaching.is_some()
            || self.has_lasting_task()
    }

    /// Let the world know whether the character is doing something, for others who invite it.
    pub(super) fn tell_of_task(&mut self) {
        let has_task = self.has_task();
        if let Some(presence) = &mut self.presence {
            presence.set_has_task(has_task);
        }
    }

    /// The same as `is_busy`, but not for crafting, eating, healing, hooks and `/die`. This also
    /// keeps the character from recalling and from getting ready to fight, as in ACE.
    pub(super) fn is_occupied(&self) -> bool {
        self.has_lasting_task() || self.is_falling()
    }

    fn has_lasting_task(&self) -> bool {
        self.turning.is_some()
            || self.reading.is_some()
            || self.attuning.is_some()
            || self.praying.is_some()
            || self.recalling.is_some()
            || self.casting.is_some()
    }

    /// End everything that takes the character some time, as it died. Nothing has been used
    /// up yet. Returns what the client is told, which waits for that.
    pub(super) fn end_actions(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = self.forget_errand();
        outputs.extend(self.stop_reaching());
        self.recalling = None;
        self.departing = None;
        self.turning = None;
        let uses = [
            self.crafting.take().is_some(),
            self.altering.take().is_some(),
            self.casting.take().is_some(),
            self.meal.take().is_some(),
            self.healing.take().is_some(),
            self.reading.take().is_some(),
            self.attuning.take().is_some(),
            self.praying.take().is_some(),
        ];
        if uses.contains(&true) {
            outputs.extend(self.build_use_done(WeenieError::ActionCancelled));
        }
        outputs
    }

    /// If the character died and its client doesn't know yet, tell it now. That ends what
    /// the character was doing, so do this before going on with any of that.
    pub(super) fn hear_of_death(&mut self) -> Vec<Vec<u8>> {
        let presence = self.presence.as_ref();
        if presence.is_some_and(Presence::has_news_of_death) {
            self.drain_mailbox()
        } else {
            Vec::new()
        }
    }

    /// Whether the character just died, and can't do anything until it's back.
    pub(super) fn is_falling(&self) -> bool {
        self.presence.as_ref().is_some_and(Presence::is_falling)
    }

    /// Use an item on another. The client waits until it's told that this is done,
    /// so there's always an answer. The maintainer wants no limit on how often,
    /// apart from the clap.
    pub(super) async fn handle_use_on(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let request: Option<InventoryUseWithTargetEvent> = parse(action_data);
        let Some(request) = request else {
            self.log(&format!("UNPARSEABLE_USE_ON size={}", action_data.len()));
            return self.build_use_done(WeenieError::None);
        };
        let (source, target) = (request.object_id.0, request.target_id.0);
        if let Some(outputs) = self.start_healing(source, target).await {
            return outputs;
        }
        if let Some(outputs) = self.start_unlocking(source, target).await {
            return outputs;
        }
        if let Some(outputs) = self.start_picking(source, target).await {
            return outputs;
        }
        if let Some(outputs) = self.use_mana_stone(source, target).await {
            return outputs;
        }
        if let Some(outputs) = self.cast_from_wand(source, target).await {
            return outputs;
        }
        // Clients wait, but in the captures, retail said this to someone who was busy
        // with something else, and forgot about the second item. ACE says it here too.
        if self.is_busy() {
            return self.build_use_done(WeenieError::YoureTooBusy);
        }
        // As in ACE (`UseObjectOnTarget` in `RecipeManager.cs`). Retail had this error
        // for using things too.
        if self.is_ready_to_fight() {
            return self.build_use_done(WeenieError::YouMustBeInPeaceModeToTrade);
        }
        if let Err(reason) = self.attempt(source, target).await {
            return self.build_use_done(reason);
        }
        // The client stops walking for the clap.
        let mut outputs = self.end_errand();
        self.crafting = Some(Crafting {
            source,
            target,
            waits_for: WaitsFor::Clap((self.now_fn)() + CLAP_TIME),
        });
        outputs.extend(self.clap());
        outputs
    }

    /// The time for this is over: go on after the clap, or as after a no if nobody answered.
    pub(super) async fn go_on_crafting(&mut self, crafting: Crafting) -> Vec<Vec<u8>> {
        match crafting.dialog() {
            None => self.finish_craft(crafting, false).await,
            Some(context_id) => self.close_craft_dialog(context_id),
        }
    }

    /// Nobody answered in time. ACE only closes the dialog, and the client says no by itself then.
    /// We don't wait for that, so that the player isn't busy if it never comes.
    fn close_craft_dialog(&mut self, context_id: u32) -> Vec<Vec<u8>> {
        let mut outputs = self.build_textbox_string("You waited too long to answer the question!");
        let done = CharacterConfirmationDone {
            confirmation_type: ConfirmationType::Craft,
            context_id,
        };
        outputs.extend(self.build_event(GameEvent::CharacterConfirmationDone, &done));
        outputs.extend(self.refuse_craft());
        outputs
    }

    /// What the client is told after a no.
    fn refuse_craft(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = self.build_error(WeenieError::YouChickenOut);
        outputs.extend(self.build_use_done(WeenieError::YouChickenOut));
        outputs
    }

    /// The player says whether to go on. This counts once, only for the last dialog, and only until
    /// that closes.
    pub(super) async fn handle_craft_answer(
        &mut self,
        answer: &CharacterConfirmationResponse,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.hear_of_death();
        let is_asked = |it: &mut Crafting| it.dialog() == Some(answer.context);
        let Some(crafting) = self.crafting.take_if(is_asked) else {
            // The client says no by itself when it hears that a dialog closes.
            if answer.accepted {
                self.log(&format!("UNEXPECTED_CRAFT_ANSWER {}", answer.context));
            }
            return outputs;
        };
        // The host may be late.
        if crafting.time_left((self.now_fn)()).is_zero() {
            outputs.extend(self.close_craft_dialog(answer.context));
            return outputs;
        }
        if !answer.accepted {
            outputs.extend(self.refuse_craft());
            return outputs;
        }
        // ACE checks this again too.
        outputs.extend(if self.is_ready_to_fight() {
            self.build_use_done(WeenieError::YouMustBeInPeaceModeToTrade)
        } else {
            self.finish_craft(crafting, true).await
        });
        outputs
    }

    fn is_ready_to_fight(&self) -> bool {
        let presence = self.presence.as_ref();
        presence.is_some_and(|it| it.is_ready_to_fight())
    }

    /// The clap is over, or the player said yes. A lot can have happened to the items in
    /// the meantime.
    pub(super) async fn finish_craft(
        &mut self,
        crafting: Crafting,
        is_confirmed: bool,
    ) -> Vec<Vec<u8>> {
        let attempt = match self.attempt(crafting.source, crafting.target).await {
            Ok(attempt) => attempt,
            Err(reason) => return self.build_use_done(reason),
        };
        let items = [&attempt.source, &attempt.target].map(|item| &item.stack);
        let look = self.world.clothing_look(&items[1].definition);
        let done = if let Some(found) = dyes::find(items[0], items[1], look) {
            self.dye(crafting, &attempt, found, is_confirmed).await
        } else if let Some(found) = tailoring::find(&attempt.source, &attempt.target) {
            self.tailor(&attempt, found).await
        } else if let Some(found) = tinkering::find(items[0], items[1]) {
            self.tinker(crafting, &attempt, found, is_confirmed).await
        } else {
            self.follow_recipe(crafting, &attempt, is_confirmed).await
        };
        done.unwrap_or_else(|failure| self.build_craft_failure(&attempt, failure))
    }

    async fn follow_recipe(
        &mut self,
        crafting: Crafting,
        attempt: &Attempt,
        is_confirmed: bool,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let recipe = self.find_recipe(attempt).await.map_err(Failure::Unknown)?;
        let recipe = recipe.ok_or(Failure::NoRecipe)?;
        if !attempt.has_enough(&recipe) {
            return Err(Failure::Failed);
        }
        let Some(risk) = &recipe.risk else {
            return self.craft(attempt, &recipe.made, None).await;
        };
        let chance = |level| risk.chance(level);
        match self.decide(risk.skill, chance, is_confirmed).await? {
            Decision::Ask(chance) => Ok(self.ask(crafting, chance)),
            Decision::Try(true) => {
                let practiced = Some((risk.skill, risk.difficulty));
                self.craft(attempt, &recipe.made, practiced).await
            }
            Decision::Try(false) => self.craft(attempt, &risk.failed, None).await,
        }
    }

    fn build_craft_failure(&mut self, attempt: &Attempt, failure: Failure) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        let reason = match failure {
            Failure::NoRecipe => {
                let [source, target] = [&attempt.source, &attempt.target].map(name);
                let text = format!("You cannot use {source} on {target}.");
                outputs.extend(self.build_status(&text));
                WeenieError::CraftGeneralErrorNoUiMsg
            }
            Failure::Untrained => WeenieError::YouAreNotTrainedInThatTradeSkill,
            Failure::Unfit(text) => {
                outputs.extend(self.build_textbox_string(text));
                WeenieError::YouDoNotPassCraftingRequirements
            }
            Failure::Unsuited => {
                return self.build_use_done(WeenieError::YouDoNotPassCraftingRequirements);
            }
            Failure::Unknown(reason) => return self.build_use_done(reason),
            Failure::TooHeavy => {
                outputs.extend(self.build_error(WeenieError::YouAreTooEncumbered));
                WeenieError::CraftGeneralErrorUiMsg
            }
            // Retail's answer isn't in the captures. GDLE says this and keeps the items
            // (`CPlayerWeenie::UseEx`), while ACE uses them up for nothing.
            Failure::NoRoom => {
                outputs.extend(self.build_textbox_string("Unable to create result!"));
                outputs.extend(self.build_use_done(WeenieError::None));
                return outputs;
            }
            Failure::Failed => WeenieError::CraftGeneralErrorUiMsg,
        };
        outputs.extend(self.build_error(reason.clone()));
        outputs.extend(self.build_use_done(reason));
        outputs
    }

    /// Look up both items. If the character can't use them on each other, this
    /// returns what the client is told.
    async fn attempt(&self, source: u32, target: u32) -> Result<Attempt, WeenieError> {
        if !self.has_character() {
            return Err(WeenieError::None);
        }
        if [source, target].into_iter().any(|id| self.is_traded(id)) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        // As in ACE. Those to use on what isn't carried are in `healing` and `chests`.
        let carried = |id| inventory.carried(id).cloned();
        let (Ok(source), Ok(target)) = (carried(source), carried(target)) else {
            return Err(WeenieError::None);
        };
        Ok(Attempt {
            inventory,
            source,
            target,
        })
    }

    /// `None` if there's none, or if the store failed.
    pub(super) async fn find_definition(&self, class: u32) -> Option<Arc<Definition>> {
        match self.store.item_definitions(&[class]).await {
            Ok(definitions) => definitions.into_iter().next().map(Arc::new),
            Err(err) => {
                self.log(&format!("STORE_ERROR item_definitions: {err}"));
                None
            }
        }
    }

    async fn find_recipe(&self, attempt: &Attempt) -> Result<Option<Arc<Recipe>>, WeenieError> {
        let Attempt { source, target, .. } = attempt;
        if source.id == target.id {
            return Ok(None);
        }
        let classes = (source.stack.class(), target.stack.class());
        match self.world.recipe(&*self.store, classes).await {
            Ok((recipe, problems)) => {
                problems.iter().for_each(|problem| self.log(problem));
                Ok(recipe)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR recipes: {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }

    /// Whether it works this time.
    pub(super) async fn decide(
        &self,
        skill: &SkillInfo,
        chance: impl Fn(u32) -> f64,
        is_confirmed: bool,
    ) -> Result<Decision, Failure> {
        let (character_id, _) = self.actor_identity();
        let stats = self.load_stats(character_id).await;
        let stats = stats.map_err(Failure::Unknown)?;
        let chance = chance(stats.skill_level(skill).ok_or(Failure::Untrained)?);
        let presence = self.presence.as_ref();
        if !is_confirmed && presence.is_some_and(|it| it.shows_chance()) {
            return Ok(Decision::Ask(chance));
        }
        Ok(Decision::Try(roll() < chance))
    }

    /// Show the chance, and wait for the answer.
    pub(super) fn ask(&mut self, crafting: Crafting, chance: f64) -> Vec<Vec<u8>> {
        self.last_question = self.last_question.wrapping_add(1);
        let context_id = self.last_question;
        self.crafting = Some(Crafting {
            waits_for: WaitsFor::Answer {
                number: context_id,
                ends_at: (self.now_fn)() + ANSWER_SECONDS,
            },
            ..crafting
        });
        let request = CharacterConfirmationRequest {
            confirmation_type: ConfirmationType::Craft,
            context_id,
            text: describe(chance),
        };
        self.build_event(GameEvent::CharacterConfirmationRequest, &request)
    }

    /// Returns what the client is told, in retail's order.
    pub(super) async fn craft(
        &mut self,
        attempt: &Attempt,
        outcome: &Outcome,
        practiced: Option<Practiced>,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let inventory = &attempt.inventory;
        let (character_id, _) = self.actor_identity();
        let crafted = inventory.craft(attempt.source.id, attempt.target.id, outcome);
        let mut exchange = crafted.map_err(|reason| match reason {
            NoDeal::NoRoom => Failure::NoRoom,
            _ => Failure::Failed,
        })?;
        let after = exchange.after(inventory, &vec![0; exchange.given.len()]);
        let burdens = [inventory.items(), &after].map(|items| total_burden(items.iter()));
        if burdens[1] > burdens[0] {
            let max = self.max_burden(character_id).await;
            if burdens[1] > max.map_err(|_| Failure::Failed)? {
                return Err(Failure::TooHeavy);
            }
        }
        let mut outputs = self
            .store_craft("Craft", attempt, &mut exchange, practiced)
            .await?;
        let (gone, left): (Vec<_>, Vec<_>) = exchange
            .taken
            .iter()
            .partition(|item| item.stack.amount == 0);
        for item in left {
            outputs.extend(self.build_stack_size(item));
        }
        outputs.extend(self.build_textbox_string(&outcome.text));
        for item in gone {
            outputs.extend(self.build_item_gone(item.id));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        for item in &exchange.given {
            outputs.extend(self.build_given_item(item));
        }
        Ok(outputs)
    }

    /// Change all of it at once. Returns what the client is told about its burden and coins,
    /// and about the experience if it worked.
    pub(super) async fn store_craft(
        &mut self,
        what: &str,
        attempt: &Attempt,
        exchange: &mut Exchange,
        practiced: Option<Practiced>,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let (character_id, _) = self.actor_identity();
        // Another connection may play the character since the store was busy.
        let _locks = self.lock_items(None).await.ok_or(Failure::Failed)?;
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            Ok(None) => {
                self.log(&format!("OUTDATED_CRAFT of {character_id}"));
                return Err(Failure::Failed);
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR make_deal({character_id}): {err}"));
                return Err(Failure::Failed);
            }
        };
        let (mut outputs, old) =
            self.settle_exchange(what, attempt.target.id, &attempt.inventory, exchange, moved);
        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        if let Some((skill, difficulty)) = practiced {
            outputs.extend(self.practice(skill, difficulty).await);
        }
        Ok(outputs)
    }

    /// Change the option to see the chance first, if it's that one. Returns whether it is.
    pub(super) async fn handle_craft_option(&self, option: u32, on: bool) -> bool {
        if option == SHOW_CHANCE {
            self.show_chance(on).await;
        }
        option == SHOW_CHANCE
    }

    pub(super) async fn set_craft_option(&self, all: CharacterOptions1) {
        self.show_chance(all.contains(CharacterOptions1::USE_CRAFT_SUCCESS_DIALOG))
            .await;
    }

    async fn show_chance(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|it| it.show_chance(on)) {
            self.save(|stats| stats.shows_chance = on).await;
        }
    }

    pub(super) fn build_error(&mut self, type_: WeenieError) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&CommunicationWeenieError { type_ });
        let event = GameEvent::CommunicationWeenieError as u32;
        self.build_ordered_game_event(character_id, event, &payload)
    }
}

/// Retail wrote "Bags of Flour" for more than one, without the amount.
fn name(item: &Item) -> String {
    let definition = &item.stack.definition;
    match item.stack.amount {
        1 => definition.name.clone(),
        _ => definition.plural(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        let digits = hex.as_bytes().chunks(2);
        let digits = digits.map(|two| std::str::from_utf8(two).unwrap());
        digits
            .map(|two| u8::from_str_radix(two, 16).unwrap())
            .collect()
    }

    /// Message 5818326 of pkt_2017-1-29_1485718290_log.pcap.zst (Darktide), without its
    /// headers.
    #[test]
    fn dialogs_are_as_in_retail() {
        let request = CharacterConfirmationRequest {
            confirmation_type: ConfirmationType::Craft,
            context_id: 962,
            text: describe(0.341),
        };
        let expected = bytes(
            "05000000C20300003B00596F752064657465726D696E65207468617420796F75206861766520612033342070657263656E74206368616E636520746F20737563636565642E000000",
        );
        assert_eq!(protocol::encode_message(&request), expected);
    }

    /// Message 143022 of pkt_2017-1-17_1484699075_log.pcap.zst (Frostfell), without its
    /// headers.
    #[test]
    fn answers_are_read_as_retail_clients_sent_them() {
        let opcode = protocol::GAME_ACTION_CONFIRMATION_RESPONSE;
        let answer = parse_answer(opcode, &bytes("050000001A00000000000000")).unwrap();
        assert_eq!((answer.context, answer.accepted), (26, false));
        // About a fellowship
        let other = bytes("040000001A00000000000000");
        assert!(parse_answer(opcode, &other).is_none());
        assert!(parse_answer(opcode, &[]).is_none());
        assert!(parse_answer(opcode + 1, &bytes("050000001A00000000000000")).is_none());
    }
}
