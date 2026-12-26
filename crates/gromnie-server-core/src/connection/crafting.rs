//! Crafting: using one carried item on another.
//!
//! All of this is what retail servers sent in January 2017, for the 100 crafts in
//! the 14 captures with the most cooking. There, the rest came 1.1 seconds after the
//! clap, when that was over.
//!
//! TODO: undecided: whether to wait for that too. Then nobody could craft more than
//! once a second or so.

use std::sync::Arc;

use asheron_rs::enums::{GameEvent, PropertyInt, WeenieError};
use asheron_rs::gameactions::InventoryUseWithTargetEvent;
use asheron_rs::gameevents::CommunicationWeenieError;

use super::Connection;
use super::items::{parse, total_burden};
use crate::items::Item;
use crate::items::moves::Inventory;
use crate::protocol;
use crate::recipes::Recipe;

/// What a player wants to use on what, and what that makes.
struct Attempt {
    inventory: Inventory,
    source: Item,
    target: Item,
    recipe: Option<Arc<Recipe>>,
}

/// Why nothing came of it.
enum Failure {
    NoRecipe,
    TooHeavy,
    /// There's no room for the result, or something went wrong that's in the log.
    ///
    /// TODO: undecided: what retail said without room. It isn't in the captures.
    Failed,
}

impl Connection {
    /// Use an item on another. The client waits until it's told that this is done,
    /// so there's always an answer. The maintainer wants no limit on how often.
    pub(super) async fn handle_use_on(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let request: Option<InventoryUseWithTargetEvent> = parse(action_data);
        let Some(request) = request else {
            self.log(&format!("UNPARSEABLE_USE_ON size={}", action_data.len()));
            return self.build_use_done(WeenieError::None);
        };
        let (source, target) = (request.object_id.0, request.target_id.0);
        let attempt = match self.attempt(source, target).await {
            Ok(attempt) => attempt,
            Err(reason) => return self.build_use_done(reason),
        };
        // Retail characters also clapped if nothing came of it.
        let mut outputs = self.clap();
        let crafted = self.craft(&attempt).await;
        outputs.extend(crafted.unwrap_or_else(|failure| {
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
                Failure::Failed => WeenieError::CraftGeneralErrorUiMsg,
            };
            outputs.extend(self.build_error(reason.clone()));
            outputs.extend(self.build_use_done(reason));
            outputs
        }));
        outputs
    }

    /// Look up both items and the recipe. If the character can't even try, this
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
        let recipe = if source.id == target.id {
            None
        } else {
            let classes = (source.stack.class(), target.stack.class());
            match self.world.recipe(&*self.store, classes).await {
                Ok((recipe, problems)) => {
                    problems.iter().for_each(|problem| self.log(problem));
                    recipe
                }
                Err(err) => {
                    self.log(&format!("STORE_ERROR recipes: {err}"));
                    return Err(WeenieError::ActionCancelled);
                }
            }
        };
        Ok(Attempt {
            inventory,
            source,
            target,
            recipe,
        })
    }

    /// Returns what the client is told, in retail's order.
    async fn craft(&mut self, attempt: &Attempt) -> Result<Vec<Vec<u8>>, Failure> {
        let recipe = attempt.recipe.as_ref().ok_or(Failure::NoRecipe)?;
        let inventory = &attempt.inventory;
        let (character_id, _) = self.actor_identity();
        let crafted = inventory.craft(attempt.source.id, attempt.target.id, recipe);
        let mut exchange = crafted.map_err(|_| Failure::Failed)?;
        let after = exchange.after(inventory, &vec![0; exchange.given.len()]);
        let burdens = [inventory.items(), &after].map(|items| total_burden(items.iter()));
        if burdens[1] > burdens[0] {
            let max = self.max_burden(character_id).await;
            if burdens[1] > max.map_err(|_| Failure::Failed)? {
                return Err(Failure::TooHeavy);
            }
        }
        // A lot can happen while the store is busy, such as another connection that
        // plays the character now.
        let presence = self.presence.as_ref();
        if !presence.is_some_and(|presence| presence.is_current()) {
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
