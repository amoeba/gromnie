//! What the client is told about contracts, using items that give one, and abandoning
//! them.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use asheron_rs::enums::{GameEvent, PropertyInt, WeenieError};
use asheron_rs::gameevents::{
    SocialSendClientContractTracker, SocialSendClientContractTrackerTable,
};
use asheron_rs::types::{ContractTracker, ContractTrackerTable, PackableHashTable};

use super::Connection;
use super::gems::start_cooldown;
use crate::contracts::{Contract, MAX_CONTRACTS, Tracked, Tracker};
use crate::enchantments::Enchantments;
use crate::experience::CharacterStats;
use crate::hand_ins::HandIn;
use crate::items::moves::Inventory;
use crate::items::{Item, is_item_id};
use crate::protocol;
use crate::stamps::Stamp;
use crate::store::StoreError;
use crate::world::character_locks::CharacterLocks;

/// How many buckets the client's table has, as in all 2,164 that retail sent in the
/// captures.
const BUCKETS: u16 = 32;

/// As retail sent it for contracts that nobody can repeat.
fn describe(contract: &Contract, stage: u32) -> ContractTracker {
    ContractTracker {
        version: 0,
        contract_id: contract.id.clone(),
        contract_stage: stage,
        time_when_done: 0.0,
        time_when_repeats: 0.0,
    }
}

/// An item that was used up.
pub(super) struct UsedUp {
    /// What the client is told first: what others gave the player in the meantime.
    pub(super) outputs: Vec<Vec<u8>>,
    /// The new burden, for `build_new_burden`. `None` if it's the same as before.
    burden: Option<i32>,
    /// What's left of it, for `build_used_up`.
    pub(super) items: Vec<Item>,
}

impl Connection {
    /// Load a character's contracts, and their stamps by quest. `None` if that failed.
    pub(super) async fn load_tracker(&self, id: u32) -> Option<(Tracker, BTreeMap<String, Stamp>)> {
        let loaded = async {
            let (all, problems) = self.world.contracts(&*self.store).await?;
            problems.iter().for_each(|problem| self.log(problem));
            let tracked = self.store.tracked(id).await?;
            let tracker = Tracker::new(&tracked, all);
            Ok::<_, StoreError>((tracker, tracked.quests.into_iter().collect()))
        };
        let loaded = loaded.await;
        loaded
            .map_err(|err| self.log(&format!("STORE_ERROR tracked({id}): {err}")))
            .ok()
    }

    /// All contracts, for a character that enters the world. Retail sent nothing if
    /// there were none: no table in the captures was empty.
    pub(super) fn build_contracts(&mut self) -> Vec<Vec<u8>> {
        let contracts = self.flow.tracker.contracts();
        let contracts = contracts.map(|(it, stage)| (it.number(), describe(it, stage)));
        let table: HashMap<_, _> = contracts.collect();
        let Some(count) = u16::try_from(table.len()).ok().filter(|count| *count > 0) else {
            return Vec::new();
        };
        let table = SocialSendClientContractTrackerTable {
            contract_tracker: ContractTrackerTable {
                contact_trackers: PackableHashTable {
                    count,
                    max_size: BUCKETS,
                    table,
                },
            },
        };
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::SocialSendClientContractTrackerTable as u32;
        self.build_ordered_game_event(character_id, event, &protocol::encode_message(&table))
    }

    /// `changes` is whether the client starts or stops to show it. It does the other of
    /// both: this adds a contract that it doesn't have, and removes one that it has.
    fn build_contract(
        &mut self,
        contract: &Contract,
        stage: u32,
        changes: bool,
        is_first: bool,
    ) -> Vec<Vec<u8>> {
        let update = SocialSendClientContractTracker {
            contract_tracker: describe(contract, stage),
            delete_contract: changes,
            set_as_display_contract: is_first,
        };
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::SocialSendClientContractTracker as u32;
        self.build_ordered_game_event(character_id, event, &protocol::encode_message(&update))
    }

    /// Tell the client that the character got this contract, which is stored already.
    pub(super) fn build_new_contract(&mut self, contract: Arc<Contract>) -> Vec<Vec<u8>> {
        match self.flow.tracker.add(contract.clone()) {
            Some(stage) => self.build_contract(&contract, stage, true, true),
            None => Vec::new(),
        }
    }

    /// Tell the client how far its contracts are after this stamp, which is stored
    /// already. The character did the quest this often now.
    pub(super) fn build_stamped(&mut self, quest: String, times: u32) -> Vec<Vec<u8>> {
        let changed = self.flow.tracker.stamp(quest, times);
        self.build_stages(changed)
    }

    /// The same if it was erased.
    pub(super) fn build_erased(&mut self, quest: &str) -> Vec<Vec<u8>> {
        let changed = self.flow.tracker.erase(quest);
        self.build_stages(changed)
    }

    fn build_stages(&mut self, changed: Vec<(Arc<Contract>, u32)>) -> Vec<Vec<u8>> {
        let changed = changed.into_iter();
        let outputs = changed.flat_map(|(it, stage)| self.build_contract(&it, stage, false, false));
        outputs.collect()
    }

    /// Whether the character can get this contract, or has it already. `None` if the store
    /// fails. That's only right as long as the character is locked.
    pub(super) async fn has_room_for(&self, contract: u32) -> Option<bool> {
        let (character_id, _) = self.actor_identity();
        match self.store.tracked(character_id).await {
            Ok(Tracked { contracts, .. }) => {
                Some(contracts.len() < MAX_CONTRACTS || contracts.contains(&contract))
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR tracked({character_id}): {err}"));
                None
            }
        }
    }

    /// Use an item that gives a contract. Returns `None` if it isn't one that the
    /// character has. As in retail, that uses the item up, also if they have its contract
    /// already, and then they're only told about the cooldown that these items share. In the
    /// captures, that came first in 108 of 108 uses.
    pub(super) async fn use_contract_item(
        &mut self,
        id: u32,
    ) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return Ok(None);
        }
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        let Ok(item) = inventory.carried(id) else {
            return Ok(None);
        };
        let definition = &item.stack.definition;
        let Some(number) = definition.contract else {
            return Ok(None);
        };
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        if let Some(outputs) = self.build_wait(definition) {
            return Ok(Some(outputs));
        }
        let contract = match self.world.contracts(&*self.store).await {
            Ok((all, _)) => all.get(&number).cloned(),
            Err(err) => {
                self.log(&format!("STORE_ERROR contracts: {err}"));
                return Err(failed);
            }
        };
        let Some(contract) = contract else {
            let class = item.stack.class();
            self.log(&format!("UNKNOWN_CONTRACT {number} of item {class}"));
            return Err(failed);
        };

        let locks = self.lock_items(None).await.ok_or(failed.clone())?;
        match self.has_room_for(number).await {
            Some(true) => {}
            // It isn't known what retail did: the captures don't show it.
            Some(false) => return Err(WeenieError::None),
            None => return Err(failed),
        }
        let begin = |enchantments: &mut Enchantments, age| {
            start_cooldown(definition, character_id, enchantments, age)
        };
        let used = self.use_up_and_change(&locks, id, &inventory, Some(number), begin);
        let (used, cooldown) = used.await.ok_or(failed)?;
        let burden = self.build_new_burden(&used);
        let UsedUp {
            mut outputs, items, ..
        } = used;
        outputs.extend(burden);
        if let Some(cooldown) = cooldown {
            outputs.extend(self.build_enchantment(&cooldown));
        }
        outputs.extend(self.build_new_contract(contract));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs.extend(self.build_used_up(&items));
        Ok(Some(outputs))
    }

    /// The character's stats. `None` if the store fails: everyone in the world has some.
    pub(super) async fn stored_stats(&self) -> Option<CharacterStats> {
        let (character_id, _) = self.actor_identity();
        let stats = self.store.get_stats(character_id).await;
        let stats =
            stats.map_err(|err| self.log(&format!("STORE_ERROR get_stats({character_id}): {err}")));
        stats.ok().flatten()
    }

    /// Use up one of an item for what it gives: other stats, or a contract. All of that is
    /// stored at once, and only if the items and the stats, old and new, didn't change
    /// meanwhile. `None` if it wasn't.
    pub(super) async fn use_up(
        &mut self,
        _: &CharacterLocks,
        id: u32,
        inventory: &Inventory,
        [old_stats, stats]: [&CharacterStats; 2],
        contract: Option<u32>,
    ) -> Option<UsedUp> {
        let mut exchange = inventory.hand_in(Some(id), &[]).ok()?;
        let hand_in = HandIn {
            deal: exchange.deal.clone(),
            old_stats: old_stats.clone(),
            stats: stats.clone(),
            contract,
            second_stamp: None,
        };
        let (character_id, _) = self.actor_identity();
        let moved = match self.store.hand_in(character_id, &hand_in).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR hand_in({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_USE of {id} by {character_id}"),
                });
                return None;
            }
        };
        let (outputs, old) = self.settle_exchange("Use", id, inventory, &mut exchange, moved);
        let burden = self.flow.load.burden();
        Some(UsedUp {
            outputs,
            burden: Some(burden).filter(|it| *it != old.burden()),
            items: exchange.taken,
        })
    }

    /// Tell the client how much the character carries after that.
    pub(super) fn build_new_burden(&mut self, used: &UsedUp) -> Vec<Vec<u8>> {
        match used.burden {
            Some(burden) => self.build_item_total(PropertyInt::EncumbranceVal, burden),
            None => Vec::new(),
        }
    }

    /// Tell the client that these are gone, or how many are left.
    pub(super) fn build_used_up(&mut self, items: &[Item]) -> Vec<Vec<u8>> {
        let outputs = items.iter().flat_map(|item| match item.stack.amount {
            0 => self.build_item_gone(item.id),
            _ => self.build_stack_size(item),
        });
        outputs.collect()
    }

    /// The player doesn't want a contract anymore. Returns what the client is told, which
    /// is nothing if it doesn't show that one: it would after this.
    pub(super) async fn handle_abandon_contract(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(contract) = protocol::parse_abandon_contract(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_ABANDON_CONTRACT size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if !self.flow.tracker.has(contract) {
            return Vec::new();
        }
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let (character_id, _) = self.actor_identity();
        if let Err(err) = self.store.abandon_contract(character_id, contract).await {
            self.log(&format!(
                "STORE_ERROR abandon_contract({character_id}): {err}"
            ));
            return Vec::new();
        }
        self.log(&format!("ABANDONED_CONTRACT {contract} by {character_id}"));
        for talk in &mut self.flow.talks {
            talk.forget_contract(contract);
        }
        match self.flow.tracker.remove(contract) {
            Some((contract, stage)) => self.build_contract(&contract, stage, true, false),
            None => Vec::new(),
        }
    }
}
