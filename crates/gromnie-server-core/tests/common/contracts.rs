//! Contracts: which there are, and what players hear about them.

use asheron_rs::enums::{ContractId, ContractStage, GameAction, GameEvent};
use asheron_rs::gameevents::SocialSendClientContractTrackerTable;
use gromnie_server_core::hand_ins::HandIn;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::store::Store;

use super::items::*;
use super::*;

pub const BARKEEPER: u32 = ContractId::Contract185FindTheBarkeeper as u32;
pub const PATHWARDEN: u32 = ContractId::Contract189FindThePathwarden as u32;

pub const NEW: u32 = ContractStage::New as u32;
pub const IN_PROGRESS: u32 = ContractStage::InProgress as u32;
pub const FINISHED: u32 = ContractStage::DoneOrPendingRepeat as u32;

/// The player gets a contract.
pub fn starts(contract: u32) -> Told {
    Told::ContractChanges(contract, NEW, true)
}

/// They don't have it anymore. It was at this stage.
pub fn ends(contract: u32, stage: u32) -> Told {
    Told::ContractChanges(contract, stage, false)
}

pub fn abandon(contract: u32) -> Vec<u8> {
    action(GameAction::SocialAbandonContract, &[contract])
}

/// The contracts that the client gets when a character enters the world, with their
/// stages. `None` if it isn't told about any.
pub fn contracts(received: &[Received]) -> Option<Vec<(u32, u32)>> {
    let kind = (GameEvent::SocialSendClientContractTrackerTable as u32).to_le_bytes();
    let mut events = received.iter();
    let (_, payload) = events
        .find(|(opcode, payload)| *opcode == GAME_EVENT && payload.get(8..12) == Some(&kind))?;
    let event: SocialSendClientContractTrackerTable = read(&payload[12..]);
    let table = event.contract_tracker.contact_trackers;
    assert_eq!(table.max_size, 32); // As in all retail captures
    let mut contracts: Vec<_> = table
        .table
        .iter()
        .map(|(id, contract)| {
            assert_eq!(*id, contract.contract_id.clone() as u32);
            (*id, contract.contract_stage)
        })
        .collect();
    contracts.sort();
    Some(contracts)
}

/// The item for `HIDEOUT`.
pub const HIDEOUT_ITEM: u32 = 44900;
pub const HIDEOUT: u32 = ContractId::Contract191DrudgeHideout as u32;
/// The item for `REDOUBT`.
pub const REDOUBT_ITEM: u32 = 44902;
pub const REDOUBT: u32 = ContractId::Contract192HoltburgRedoubt as u32;

/// Store contracts for Ari until there are this many, with numbers that no client knows.
/// Characters have stats, which this needs, once they entered the world.
pub async fn fill(test: &Test, count: usize) {
    let (store, ari) = (&test.store.inner, test.ari);
    let has = store.tracked(ari).await.unwrap().contracts.len();
    let stats = store.get_stats(ari).await.unwrap().unwrap();
    let items = store.list_items(ari).await.unwrap();
    let classes: Vec<_> = items.iter().map(|item| item.class).collect();
    let definitions = by_class(store.item_definitions(&classes).await.unwrap());
    let (inventory, _) = Inventory::new(items, &definitions);
    for number in has..count {
        let hand_in = HandIn {
            deal: inventory.hand_in(None, &[]).unwrap().deal,
            old_stats: stats.clone(),
            stats: stats.clone(),
            contract: Some(10_000 + number as u32),
            second_stamp: None,
        };
        assert!(store.hand_in(ari, &hand_in).await.unwrap().is_some());
    }
    assert_eq!(store.tracked(ari).await.unwrap().contracts.len(), count);
}
