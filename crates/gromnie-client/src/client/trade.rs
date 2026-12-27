//! The trade that a player is in.

use asheron_rs::enums::{ContainerProperties, TradeSide};
use asheron_rs::gameactions::TradeAcceptTrade;
use asheron_rs::types::{ContentProfile, ObjectId, PackableList, Trade};
use gromnie_events::{ClientEvent, ClientSystemEvent, GameEventMsg, ProtocolEvent, S2CEvent};

/// The status of a trade that has started, from the retail client's
/// `Trade::Register`. All accepts in retail captures have it, except for those
/// without a trade.
const OPEN_TRADE: u32 = 2;

/// An open trade, from the server's TradeRegisterTrade on
#[derive(Debug, Clone, PartialEq)]
pub struct PendingTradeState {
    pub initiator_id: u32,
    pub partner_id: u32,
    /// When it started, in seconds on the server's clock
    pub stamp: f64,
    /// The items that the player offers
    pub items: Vec<u32>,
    /// The items that the partner offers
    pub partner_items: Vec<u32>,
    /// Whether the partner has accepted. As in the retail client, offering something
    /// else doesn't change this.
    pub partner_accepted: bool,
}

impl PendingTradeState {
    /// Bring a trade up to date with an event from the client. What only hears of events
    /// can tell this way which trade they've described so far, while the client may
    /// already know of a later change.
    pub fn follow(trade: &mut Option<Self>, event: &ClientEvent) {
        match event {
            ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) => {
                Self::follow_game_event(trade, &event.event);
            }
            ClientEvent::Protocol(ProtocolEvent::Parsed(parsed))
                if parsed.message_type == "TradeClearTradeAcceptance" =>
            {
                if let Some(trade) = trade {
                    trade.clear();
                }
            }
            ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::CharacterLogOff))
            // A new session starts with this one.
            | ClientEvent::System(
                ClientSystemEvent::Disconnected { .. } | ClientSystemEvent::AuthenticationSucceeded,
            ) => *trade = None,
            _ => {}
        }
    }

    pub(super) fn follow_game_event(trade: &mut Option<Self>, event: &GameEventMsg) {
        if let GameEventMsg::TradeRegistered {
            initiator_id,
            partner_id,
            stamp,
        } = event
        {
            *trade = Some(Self {
                initiator_id: *initiator_id,
                partner_id: *partner_id,
                stamp: *stamp,
                items: Vec::new(),
                partner_items: Vec::new(),
                partner_accepted: false,
            });
        }
        let Some(open) = trade else {
            return;
        };
        match event {
            GameEventMsg::TradeClosed => *trade = None,
            GameEventMsg::TradeItemAdded { item_id, side } => {
                let items = if *side == TradeSide::Self_ as u32 {
                    &mut open.items
                } else {
                    &mut open.partner_items
                };
                if !items.contains(item_id) {
                    items.push(*item_id);
                }
            }
            // Only one of the two can offer an item.
            GameEventMsg::TradeItemRemoved { item_id } => {
                open.items.retain(|id| id != item_id);
                open.partner_items.retain(|id| id != item_id);
            }
            GameEventMsg::TradeFailure { item_id, .. } => open.items.retain(|id| id != item_id),
            GameEventMsg::TradeAccepted { object_id } if *object_id == open.partner_id => {
                open.partner_accepted = true;
            }
            GameEventMsg::TradeDeclined { object_id } if *object_id == open.partner_id => {
                open.partner_accepted = false;
            }
            GameEventMsg::TradeReset => open.clear(),
            _ => {}
        }
    }

    /// Nobody offers anything anymore, but the trade stays open.
    pub(super) fn clear(&mut self) {
        self.items.clear();
        self.partner_items.clear();
        self.partner_accepted = false;
    }

    /// What the retail client sends to accept the trade as it is now
    pub fn accept(&self) -> TradeAcceptTrade {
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
        // The partner gets the initiator's ID twice. The retail client sends whether
        // the player is the initiator, not an ID.
        let is_initiator = self.initiator_id != self.partner_id;
        TradeAcceptTrade {
            contents: Trade {
                partner_id: ObjectId(self.partner_id),
                stamp: self.stamp,
                status: OPEN_TRADE,
                initiator_id: ObjectId(is_initiator.into()),
                accepted: true,
                partner_accepted: self.partner_accepted,
                items: list(&self.items),
                partner_items: list(&self.partner_items),
            },
        }
    }

    /// Whether this is what an accept agrees to, in any order
    fn is_accepted_by(&self, accept: &Trade) -> bool {
        let same = |ids: &[u32], accepted: &PackableList<ContentProfile>| {
            let mut ids = ids.to_vec();
            let mut accepted: Vec<_> = accepted.list.iter().map(|item| item.object_id.0).collect();
            ids.sort_unstable();
            accepted.sort_unstable();
            ids == accepted
        };
        accept.partner_id.0 == self.partner_id
            && accept.stamp == self.stamp
            && same(&self.items, &accept.items)
            && same(&self.partner_items, &accept.partner_items)
    }
}

/// Whether an accept agrees to something else than the trade that's open now. Servers
/// may not notice: ACE ignores what it lists, and agrees to whatever is offered by then.
///
/// An accept that names no partner doesn't say what it's for, so it's never outdated.
pub(super) fn is_outdated(accept: &TradeAcceptTrade, trade: Option<&PendingTradeState>) -> bool {
    let accept = &accept.contents;
    accept.partner_id.0 != 0 && !trade.is_some_and(|trade| trade.is_accepted_by(accept))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server tells the partner the initiator's ID twice.
    #[test]
    fn the_partner_of_a_trade_says_that_they_did_not_start_it() {
        let (own, partner) = (0x5000_0001, 0x5000_0002);
        for (initiator_id, is_initiator) in [(partner, 0), (own, 1)] {
            let trade = PendingTradeState {
                initiator_id,
                partner_id: partner,
                stamp: 42.5,
                items: vec![0x8000_0001],
                partner_items: vec![0x8000_0002, 0x8000_0003],
                partner_accepted: false,
            };
            let accepted = trade.accept().contents;
            assert_eq!(accepted.initiator_id, ObjectId(is_initiator));
            assert_eq!(accepted.partner_id, ObjectId(partner));
            assert_eq!(accepted.stamp, 42.5);
            let ids = |items: PackableList<ContentProfile>| {
                assert_eq!(items.count as usize, items.list.len());
                let ids = items.list.iter().map(|item| item.object_id.0);
                ids.collect::<Vec<_>>()
            };
            assert_eq!(ids(accepted.items), trade.items);
            assert_eq!(ids(accepted.partner_items), trade.partner_items);
        }
    }
}
