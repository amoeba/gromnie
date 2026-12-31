//! Salvaging items with an Ust, and combining bags of salvage.
//!
//! The client has a window for this, which only sends the items when the player is done.
//! The answers are as in 139 combinations and 86 single items in captures from January
//! 2017.

use std::collections::HashSet;
use std::sync::Arc;

use asheron_rs::enums::{GameEvent, ItemType, PropertyInt, SkillId, WeenieError};
use asheron_rs::gameactions::InventoryCreateTinkeringTool;
use asheron_rs::gameevents::InventorySalvageOperationsResultData;
use asheron_rs::types::{ObjectId, PackableList, SalvageOperationsResultData, SalvageResult};

use super::Connection;
use super::items::parse;
use crate::items::deals::Exchange;
use crate::items::moves::Inventory;
use crate::items::{Item, Own, Stack};
use crate::protocol;
use crate::salvage::{Part, Salvage, Skills, salvage};

/// What a player gets for these items, which are all in their packs.
struct Plan {
    exchange: Exchange,
    salvage: Salvage,
    result: SalvageResult,
}

impl Connection {
    /// Salvage these items, and combine the bags among them, into one bag. Whatever can't
    /// be salvaged stays, and the client is told which that is.
    pub(super) async fn handle_salvage(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let request: Option<InventoryCreateTinkeringTool> = parse(action_data);
        let Some(request) = request else {
            self.log(&format!("UNPARSEABLE_SALVAGE size={}", action_data.len()));
            return Vec::new();
        };
        if !self.has_character() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let ids = request.items.list.iter().map(|id| id.0);
        let ids: Vec<u32> = ids.filter(|id| seen.insert(*id)).collect();
        let (character_id, _) = self.actor_identity();
        let inventory = match self.is_falling() {
            true => None,
            false => self.load_items(character_id).await,
        };
        let Some(inventory) = inventory else {
            return self.build_salvaged(SkillId::Salvaging, ids, None);
        };
        // The errors are ACE's.
        let tool = inventory.carried(request.tool_id.0);
        let is_tool =
            tool.map(|it| it.stack.definition.kind & ItemType::TINKERING_TOOL.bits() != 0);
        match is_tool {
            Ok(true) => {}
            Ok(false) => return self.build_error(WeenieError::NotASalvageTool),
            Err(_) => return self.build_error(WeenieError::YouDoNotOwnThatSalvageTool),
        }

        let mut outputs = Vec::new();
        let is_mine = |id: &u32| inventory.carried(*id).is_ok();
        if ids.iter().any(|id| is_mine(id) && self.is_traded(*id)) {
            outputs.extend(self.build_error(WeenieError::YouCannotSalvageItemsInTrading));
        }
        let mut parts: Vec<(u32, Part)> = Vec::new();
        for &id in &ids {
            if let Some(part) = self.find_part(&inventory, id)
                // The client's window only takes one material at a time.
                && parts.first().is_none_or(|(_, first)| first.material == part.material)
            {
                parts.push((id, part));
            }
        }
        let salvaged = self.salvage(request.tool_id.0, &inventory, &parts).await;
        let Some((plan, told)) = salvaged else {
            outputs.extend(self.build_salvaged(SkillId::Salvaging, ids, None));
            return outputs;
        };
        outputs.extend(told);
        let is_left = |id: &u32| parts.iter().all(|(other, _)| other != id);
        let refused = ids.into_iter().filter(is_left).collect();
        outputs.extend(self.build_salvaged(plan.salvage.skill, refused, Some(plan.result)));
        for item in &plan.exchange.given {
            outputs.extend(self.build_given_item(item));
        }
        outputs
    }

    /// `None` if the character can't salvage it.
    fn find_part(&self, inventory: &Inventory, id: u32) -> Option<Part> {
        let is_free = |item: &&Item| {
            let is_worn = item.worn_in().is_some();
            // Only an operator can make several of one. They'd count as one, and all be gone.
            let is_single = item.stack.amount == 1;
            // No pack is made of anything, but a wrong one could be in the store.
            !is_worn && is_single && item.stack.capacity().is_none() && !self.is_traded(id)
        };
        let item = inventory.carried(id).ok().filter(is_free)?;
        Part::of(&item.stack)
    }

    /// What it would be, for `salvage`. `None` if it isn't possible.
    async fn plan_salvage(&self, inventory: &Inventory, parts: &[(u32, Part)]) -> Option<Plan> {
        let (_, first) = parts.first()?;
        let (character_id, _) = self.actor_identity();
        let skills = Skills::of(&self.load_stats(character_id).await.ok()?);
        let definitions = match self.store.item_definitions(&[first.bag]).await {
            Ok(definitions) => definitions,
            Err(err) => {
                self.log(&format!("STORE_ERROR item_definitions: {err}"));
                return None;
            }
        };
        let definition = Arc::new(definitions.into_iter().next()?);
        let (ids, parts): (Vec<u32>, Vec<Part>) = parts.iter().cloned().unzip();
        let salvage = salvage(&parts, &skills, definition.max_uses?);
        let own = Own::new(salvage.values.clone())?;
        let bag = Stack::with_own(&definition, 1, Some(salvage.units), Some(own))?;
        Some(Plan {
            exchange: inventory.salvage(&ids, bag).ok()?,
            result: SalvageResult {
                material: first.material.clone(),
                workmanship: salvage.workmanship(),
                units: salvage.units.into(),
            },
            salvage,
        })
    }

    /// Change all of it at once. Returns what the client is told about what's gone, or `None`
    /// if everything is as before.
    async fn salvage(
        &mut self,
        tool: u32,
        inventory: &Inventory,
        parts: &[(u32, Part)],
    ) -> Option<(Plan, Vec<Vec<u8>>)> {
        let mut plan = self.plan_salvage(inventory, parts).await?;
        let (character_id, _) = self.actor_identity();
        // Another connection may play the character since the store was busy.
        let _locks = self.lock_items(None).await?;
        let moved = match self
            .store
            .make_deal(character_id, &plan.exchange.deal)
            .await
        {
            Ok(Some(moved)) => moved,
            Ok(None) => {
                self.log(&format!("OUTDATED_SALVAGE of {character_id}"));
                return None;
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR make_deal({character_id}): {err}"));
                return None;
            }
        };
        let (mut outputs, old) =
            self.settle_exchange("Salvage", tool, inventory, &mut plan.exchange, moved);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        // Retail always started with the last one.
        for item in plan.exchange.taken.iter().rev() {
            outputs.extend(self.build_item_gone(item.id));
        }
        Some((plan, outputs))
    }

    fn build_salvaged(
        &mut self,
        skill_used: SkillId,
        refused: Vec<u32>,
        result: Option<SalvageResult>,
    ) -> Vec<Vec<u8>> {
        let result = SalvageOperationsResultData {
            skill_used,
            not_salvagable: list(refused.into_iter().map(ObjectId)),
            salvage_results: list(result),
            aug_bonus: 0,
        };
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&InventorySalvageOperationsResultData { result });
        let event = GameEvent::InventorySalvageOperationsResultData as u32;
        self.build_ordered_game_event(character_id, event, &payload)
    }
}

fn list<T>(items: impl IntoIterator<Item = T>) -> PackableList<T> {
    let list: Vec<T> = items.into_iter().collect();
    PackableList {
        count: list.len() as u32,
        list,
    }
}
