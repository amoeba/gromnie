//! Crafting: using one carried item on another.
//!
//! All of this is what retail servers sent in January 2017, for the 100 crafts in
//! the 14 captures with the most cooking. The character claps, and the rest comes
//! when that's over.

use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::{GameEvent, PropertyInt, WeenieError};
use asheron_rs::gameactions::InventoryUseWithTargetEvent;
use asheron_rs::gameevents::CommunicationWeenieError;

use super::Connection;
use super::items::{parse, total_burden};
use crate::items::Item;
use crate::items::deals::NoDeal;
use crate::items::moves::Inventory;
use crate::protocol;
use crate::recipes::Recipe;

/// How long someone claps, in seconds: the animation for `ClapHands` in the motion
/// table of characters (0x09000001 in client_portal.dat) has 30 frames, and shows 30
/// a second. In the captures, the rest came 1.05 seconds after the clap (the median
/// of 277).
///
/// TODO: undecided: whether anything interrupts it. As in ACE, nothing does. Retail
/// answered 10 of 48,739 uses with `CraftAnimationFailed` instead, most of them right
/// after the character arrived from a portal.
const CLAP_TIME: f64 = 1.0;

/// What a player uses on what, while their character claps.
#[derive(Debug)]
pub(super) struct Crafting {
    source: u32,
    target: u32,
    ends_at: f64,
}

/// What a player wants to use on what, with everything else that they have.
struct Attempt {
    inventory: Inventory,
    source: Item,
    target: Item,
}

/// Why nothing came of it.
enum Failure {
    NoRecipe,
    TooHeavy,
    /// For the result.
    NoRoom,
    /// Something went wrong, which is in the log if it's the server's fault.
    Failed,
}

impl Connection {
    /// Use an item on another. The client waits until it's told that this is done,
    /// so there's always an answer. The maintainer wants no limit on how often,
    /// apart from the clap.
    pub(super) async fn handle_use_on(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let request: Option<InventoryUseWithTargetEvent> = parse(action_data);
        let Some(request) = request else {
            self.log(&format!("UNPARSEABLE_USE_ON size={}", action_data.len()));
            return self.build_use_done(WeenieError::None);
        };
        // Clients wait, but in the captures, retail said this to someone who was busy
        // with something else, and forgot about the second item. ACE says it here too.
        if self.crafting.is_some() {
            return self.build_use_done(WeenieError::YoureTooBusy);
        }
        let (source, target) = (request.object_id.0, request.target_id.0);
        if let Err(reason) = self.attempt(source, target).await {
            return self.build_use_done(reason);
        }
        self.crafting = Some(Crafting {
            source,
            target,
            ends_at: (self.now_fn)() + CLAP_TIME,
        });
        self.clap()
    }

    /// How long until the character is done with what it's doing. A host should call
    /// `wake` then. This changes with every datagram.
    pub fn wakes_in(&self) -> Option<Duration> {
        let left = self.crafting.as_ref()?.ends_at - (self.now_fn)();
        // If it's more, someone set the clock back.
        let left = Some(left).filter(|left| (0.0..=CLAP_TIME).contains(left));
        Some(Duration::from_secs_f64(left.unwrap_or(0.0)))
    }

    /// Finish what the character was doing, if it's time for that. Returns the
    /// datagrams to send to the client. Unlike `next_push`, this must not be
    /// cancelled, or the client doesn't find out what happened.
    pub async fn wake(&mut self) -> Vec<Vec<u8>> {
        if self.wakes_in() != Some(Duration::ZERO) {
            return Vec::new();
        }
        match self.crafting.take() {
            // Another connection may play the character now.
            Some(crafting) if self.is_in_world() => self.finish_craft(&crafting).await,
            _ => Vec::new(),
        }
    }

    /// The clap is over. A lot can have happened to the items in the meantime.
    async fn finish_craft(&mut self, crafting: &Crafting) -> Vec<Vec<u8>> {
        let attempt = self.attempt(crafting.source, crafting.target).await;
        let found = match attempt {
            Ok(attempt) => self.find_recipe(&attempt).await.map(|it| (attempt, it)),
            Err(reason) => Err(reason),
        };
        let (attempt, recipe) = match found {
            Ok(found) => found,
            Err(reason) => return self.build_use_done(reason),
        };
        let failure = match self.craft(&attempt, recipe).await {
            Ok(outputs) => return outputs,
            Err(failure) => failure,
        };
        let mut outputs = Vec::new();
        let reason = match failure {
            Failure::NoRecipe => {
                let [source, target] = [&attempt.source, &attempt.target].map(name);
                let text = format!("You cannot use {source} on {target}.");
                outputs.extend(self.build_status(&text));
                WeenieError::CraftGeneralErrorNoUiMsg
            }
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
        // As in ACE. Retail also had items to use on what isn't carried, such as
        // healing kits and keys.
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

    /// Returns what the client is told, in retail's order.
    async fn craft(
        &mut self,
        attempt: &Attempt,
        recipe: Option<Arc<Recipe>>,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let recipe = recipe.ok_or(Failure::NoRecipe)?;
        let inventory = &attempt.inventory;
        let (character_id, _) = self.actor_identity();
        let crafted = inventory.craft(attempt.source.id, attempt.target.id, &recipe);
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
        // Another connection may play the character since the store was busy.
        if !self.is_in_world() {
            return Err(Failure::Failed);
        }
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
            self.settle_exchange("Craft", attempt.target.id, inventory, &mut exchange, moved);
        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        let (gone, left): (Vec<_>, Vec<_>) = exchange
            .taken
            .iter()
            .partition(|item| item.stack.amount == 0);
        for item in left {
            outputs.extend(self.build_stack_size(item));
        }
        outputs.extend(self.build_textbox_string(&recipe.text));
        for item in gone {
            outputs.extend(self.build_item_gone(item.id));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        for item in &exchange.given {
            outputs.extend(self.build_given_item(item));
        }
        Ok(outputs)
    }

    fn build_error(&mut self, type_: WeenieError) -> Vec<Vec<u8>> {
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
