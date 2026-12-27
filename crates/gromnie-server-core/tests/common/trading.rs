//! What clients send to trade.

use std::io::Cursor;

use asheron_rs::enums::{ContainerProperties, GameAction};
use asheron_rs::types::{ContentProfile, ObjectId, PackableList, Trade};
use asheron_rs::writers::ACWritable;

use super::game_action;
use super::items::action;

pub fn open(partner: u32) -> Vec<u8> {
    action(GameAction::TradeOpenTradeNegotiations, &[partner])
}

pub fn close() -> Vec<u8> {
    action(GameAction::TradeCloseTradeNegotiations, &[])
}

pub fn offer(item: u32) -> Vec<u8> {
    action(GameAction::TradeAddToTrade, &[item, 0])
}

pub fn reset() -> Vec<u8> {
    action(GameAction::TradeResetTrade, &[])
}

pub fn decline() -> Vec<u8> {
    action(GameAction::TradeDeclineTrade, &[])
}

/// Agree to a trade of these items, as the client shows them.
pub fn accept(stamp: f64, own: &[u32], partners: &[u32]) -> Vec<u8> {
    let list = |ids: &[u32]| PackableList {
        count: ids.len() as u32,
        list: ids
            .iter()
            .map(|id| ContentProfile {
                object_id: ObjectId(*id),
                container_type: ContainerProperties::None,
            })
            .collect(),
    };
    let contents = Trade {
        partner_id: ObjectId(0),
        stamp,
        status: 0,
        initiator_id: ObjectId(0),
        accepted: false,
        partner_accepted: false,
        items: list(own),
        partner_items: list(partners),
    };
    let mut data = Cursor::new(Vec::new());
    contents.write(&mut data).unwrap();
    game_action(GameAction::TradeAcceptTrade as u32, data.get_ref())
}
