//! Trading with another player. The client's window shows what the server says
//! is in the trade.

use asheron_rs::enums::{CharacterOptions1, EndTradeReason, GameEvent, TradeSide, WeenieError};
use asheron_rs::gameactions::{TradeAcceptTrade, TradeAddToTrade, TradeOpenTradeNegotiations};
use asheron_rs::gameevents;
use asheron_rs::gameevents::{
    CommunicationTransientString, CommunicationWeenieError, TradeClearTradeAcceptance,
    TradeCloseTrade, TradeDeclineTrade, TradeRegisterTrade, TradeResetTrade, TradeTradeFailure,
};
use asheron_rs::types::{ContentProfile, ObjectId, PackableList};
use asheron_rs::writers::ACWritable;

use super::Connection;
use super::errands::Task;
use super::items::{container_id, container_type, parse, total_burden};
use crate::experience::CharacterStats;
use crate::items::moves::{Inventory, Refusal};
use crate::items::{Item, Move};
use crate::protocol;
use crate::world::trades::{Consent, Event, MAX_OFFERS, NoOffer, NoSwap, NoTrade, Swap, Swapped};

/// The number of the option to ignore trade requests, from ACE's CharacterOption.
const IGNORE_TRADES: u32 = 0x03;

/// What retail said if a client was wrong about the trade, or agreed too soon.
const UNCONFIRMED: &str = "Trade confirmation failed...";

/// How often a swap is planned again because something else changed.
const MAX_ATTEMPTS: u32 = 3;

/// The first set of all of a player's options, with only the one about trades.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(
        CharacterOptions1::IGNORE_TRADE_REQUESTS,
        stats.ignores_trades,
    );
    all
}

impl Connection {
    /// Do something about a trade. Returns what the client is told.
    pub(super) async fn handle_trade(&mut self, opcode: u32, action_data: &[u8]) -> Vec<Vec<u8>> {
        if !self.has_character() {
            return Vec::new();
        }
        // The client has to hear of everything in the order of the events' numbers.
        let mut outputs = self.drain_mailbox();
        let now = (self.now_fn)();
        outputs.extend(match opcode {
            protocol::GAME_ACTION_OPEN_TRADE => self.open_trade(action_data).await,
            protocol::GAME_ACTION_ADD_TO_TRADE => self.offer_item(action_data).await,
            protocol::GAME_ACTION_ACCEPT_TRADE => self.accept_trade(action_data).await,
            _ => {
                if let Some(presence) = &self.presence {
                    match opcode {
                        protocol::GAME_ACTION_RESET_TRADE => presence.reset_trade(now),
                        protocol::GAME_ACTION_DECLINE_TRADE => presence.decline_trade(),
                        _ => presence.end_trade(),
                    }
                }
                Vec::new()
            }
        });
        outputs.extend(self.drain_mailbox());
        outputs
    }

    fn log_unparseable_trade(&self, action_data: &[u8]) {
        self.log(&format!("UNPARSEABLE_TRADE size={}", action_data.len()));
    }

    async fn open_trade(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(request) = parse::<TradeOpenTradeNegotiations>(action_data) else {
            self.log_unparseable_trade(action_data);
            return Vec::new();
        };
        let now = (self.now_fn)();
        let allowed = self.presence.as_ref().map(|it| it.allow_trade(now));
        match allowed {
            None => Vec::new(),
            Some(Err(reason)) => self.build_no_trade(reason),
            Some(Ok(())) => self.go_and_do(Task::Trade(request.object_id.0)).await,
        }
    }

    /// The same, once the character is near enough.
    pub(super) fn do_open_trade(&mut self, now: f64, with: u32) -> Vec<Vec<u8>> {
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        let started = presence.start_trade(now, with);
        let (id, name) = self.actor_identity();
        self.log(&format!(
            "Trade of {name} ({id}) with {with:#x}: {started:?}"
        ));
        match started {
            Ok(()) => self.drain_mailbox(),
            Err(reason) => self.build_no_trade(reason),
        }
    }

    fn build_no_trade(&mut self, reason: NoTrade) -> Vec<Vec<u8>> {
        // Apart from the distance, retail said all of these.
        let text = match reason {
            NoTrade::Unknown => return Vec::new(),
            NoTrade::TooOften => "You must wait a while before trading again".into(),
            NoTrade::AlreadyTrading => "You are already trading".into(),
            NoTrade::Busy(name) => format!("{name} is already trading"),
            NoTrade::Ignored(name) => format!("{name} is not accepting trade requests"),
            NoTrade::TooFar(name) => format!("{name} is too far away to trade"),
        };
        self.build_status(&text)
    }

    /// Offer an item to the other player. The client already shows it, so it has to
    /// hear if that's not possible.
    async fn offer_item(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(request) = parse::<TradeAddToTrade>(action_data) else {
            self.log_unparseable_trade(action_data);
            return Vec::new();
        };
        let ObjectId(id) = request.object_id;
        let now = (self.now_fn)();
        let offered = if self.flow.trade_changes.allow(now, "") {
            self.offer(id).await
        } else {
            Err(NoOffer::TooOften)
        };
        let Err(reason) = offered else {
            return Vec::new();
        };
        self.log(&format!("Can't trade {id}: {reason:?}"));
        // The client only shows the text. Retail had both for items that can't be
        // traded.
        let (text, reason) = match reason {
            NoOffer::TooMany => (
                format!("You cannot trade more than {MAX_OFFERS} items at once"),
                WeenieError::None,
            ),
            _ => ("You cannot trade that!".into(), WeenieError::AttunedItem),
        };
        // The other player can have ended the trade in the meantime.
        let mut outputs = self.drain_mailbox();
        outputs.extend(self.build_status(&text));
        let failure = TradeTradeFailure {
            object_id: ObjectId(id),
            reason: reason as u32,
        };
        outputs.extend(self.build_event(GameEvent::TradeTradeFailure, &failure));
        outputs
    }

    async fn offer(&mut self, id: u32) -> Result<(), NoOffer> {
        let (character_id, _) = self.actor_identity();
        // Someone may still be changing it, such as by putting a gift in it.
        let _locks = self.lock_items(None).await.ok_or(NoOffer::NoTrade)?;
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(NoOffer::NotTheirs)?;
        let item = inventory.carried(id).cloned();
        let item = item.map_err(|_| NoOffer::NotTheirs)?;
        inventory.loose(id).map_err(|_| NoOffer::Attuned)?;
        // TODO: undecided: a pack has to be empty, as for gifts.
        inventory.check_empty(id).map_err(|_| NoOffer::NotEmpty)?;
        let presence = self.presence.as_ref().ok_or(NoOffer::NoTrade)?;
        presence.offer((self.now_fn)(), item)
    }

    async fn accept_trade(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(TradeAcceptTrade { contents }) = parse(action_data) else {
            self.log_unparseable_trade(action_data);
            return Vec::new();
        };
        let ids = |items: &PackableList<ContentProfile>| {
            let ids = items.list.iter().map(|item| item.object_id.0);
            ids.collect::<Vec<_>>()
        };
        let [own, others] = [&contents.items, &contents.partner_items].map(ids);
        let now = (self.now_fn)();
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        let consent = if self.flow.trade_changes.allow(now, "") {
            presence.accept_trade(now, contents.stamp, &own, &others)
        } else {
            Consent::Outdated
        };
        let (character_id, name) = self.actor_identity();
        let outcome = match &consent {
            Consent::Complete(_) => "both agree".into(),
            other => format!("{other:?}"),
        };
        self.log(&format!(
            "Trade of {name} ({character_id}), who gives {own:?} for {others:?}: {outcome}"
        ));
        // The client shows that the player agreed until it hears otherwise.
        match consent {
            Consent::Ignored | Consent::Given => Vec::new(),
            Consent::Outdated => {
                let mut outputs = self.build_acceptance(0);
                outputs.extend(self.build_status(UNCONFIRMED));
                outputs
            }
            Consent::TooSoon => {
                let mut outputs = self.build_acceptance(character_id);
                outputs.extend(self.build_withdrawal(character_id));
                outputs.extend(self.build_status(UNCONFIRMED));
                outputs
            }
            Consent::Complete(swap) => {
                // Until both know what came of it
                let locks = self.lock_items(Some(swap.partner)).await;
                let result = match &locks {
                    Some(_) => self.swap(character_id, &swap).await,
                    None => None,
                };
                let outcome = match &result {
                    None => "the trade ended first".into(),
                    Some(Ok(_)) => "done".into(),
                    Some(Err(reason)) => format!("{reason:?}"),
                };
                let partner = swap.partner;
                self.log(&format!(
                    "Swap of {name} ({character_id}) with {partner}: {outcome}"
                ));
                // If the trade ended first, both know that.
                if let (Some(result), Some(presence)) = (result, &self.presence) {
                    presence.finish_swap((self.now_fn)(), &swap, result);
                }
                Vec::new()
            }
        }
    }

    /// Have the store swap the items, all of them or none. Returns what changed for
    /// the player and the other one, or nothing if the trade ended before that.
    async fn swap(
        &self,
        character_id: u32,
        swap: &Swap,
    ) -> Option<Result<[Swapped; 2], NoSwap<u32>>> {
        for _ in 0..MAX_ATTEMPTS {
            let (planned, swapped) = match self.plan_swap(character_id, swap).await {
                Ok(planned) => planned,
                Err(reason) => return Some(Err(reason)),
            };
            // A lot can happen while the store is busy.
            let presence = self.presence.as_ref()?;
            if !presence.can_swap(swap) {
                return None;
            }
            if planned.changed.is_empty() {
                return Some(Ok(swapped));
            }
            match self.store.move_items(character_id, &planned).await {
                Ok(Some(_)) => return Some(Ok(swapped)),
                Ok(None) => self.log(&format!("OUTDATED_SWAP of {character_id}")),
                Err(err) => {
                    self.log(&format!("STORE_ERROR move_items({character_id}): {err}"));
                    // It can still have happened.
                    let is_done = self.is_swapped(character_id, swap).await;
                    return Some(is_done.then_some(swapped).ok_or(NoSwap::Unconfirmed));
                }
            }
        }
        Some(Err(NoSwap::Unconfirmed))
    }

    async fn plan_swap(
        &self,
        character_id: u32,
        swap: &Swap,
    ) -> Result<(Move, [Swapped; 2]), NoSwap<u32>> {
        let partner = swap.partner;
        let own = self.load_items(character_id).await;
        let own = own.ok_or(NoSwap::Unconfirmed)?;
        let theirs = self.load_items(partner).await;
        let theirs = theirs.ok_or(NoSwap::Unconfirmed)?;
        // They're locked, so this can only be if something else went wrong.
        let is_there = |has: &Inventory, offered: &Item| {
            let item = has.carried(offered.id);
            item.is_ok_and(|item| item.stack.is_still(&offered.stack))
        };
        if !swap.gives.iter().all(|item| is_there(&own, item))
            || !swap.gets.iter().all(|item| is_there(&theirs, item))
        {
            return Err(NoSwap::Unconfirmed);
        }
        let ids = |items: &[Item]| items.iter().map(|item| item.id).collect::<Vec<_>>();
        let [gives, gets] = [&swap.gives, &swap.gets].map(|items| ids(items));
        let planned = own.trade(&gives, partner, &theirs, &gets);
        let (planned, [own_after, their_after]) = planned.map_err(|refusal| match refusal {
            Refusal::BadContainer => NoSwap::TooFull(character_id),
            Refusal::TheirsFull => NoSwap::TooFull(partner),
            _ => NoSwap::Unconfirmed,
        })?;
        let sides = [
            (character_id, partner, &own, own_after, &swap.gives, gets),
            (
                partner,
                character_id,
                &theirs,
                their_after,
                &swap.gets,
                gives,
            ),
        ];
        let mut swapped = Vec::new();
        for (id, partner, before, after, gave, got) in sides {
            let burdens = [before, &after].map(|has| total_burden(has.items().iter()));
            if burdens[1] > burdens[0] {
                let max = self.max_burden(id).await;
                if burdens[1] > max.map_err(|_| NoSwap::Unconfirmed)? {
                    return Err(NoSwap::TooHeavy(id));
                }
            }
            let got = got.iter().filter_map(|id| after.carried(*id).ok());
            let mut got: Vec<Item> = got.cloned().collect();
            // One of them can be a pack that another one is in.
            got.sort_by_key(|item| item.container);
            swapped.push(Swapped {
                partner,
                gave: gave.clone(),
                got,
            });
        }
        let swapped = <[Swapped; 2]>::try_from(swapped).map_err(|_| NoSwap::Unconfirmed)?;
        Ok((planned, swapped))
    }

    /// Whether all of the items have their new owners.
    async fn is_swapped(&self, character_id: u32, swap: &Swap) -> bool {
        for (id, items) in [(character_id, &swap.gets), (swap.partner, &swap.gives)] {
            let has = self.load_items(id).await;
            if !has.is_some_and(|has| items.iter().all(|item| has.has(item.id))) {
                return false;
            }
        }
        true
    }

    /// Tell the client what happened in its trade.
    pub(super) fn build_trade_event(&mut self, event: Event) -> Vec<Vec<u8>> {
        match event {
            Event::Started {
                initiator,
                partner,
                stamp,
            } => {
                let started = TradeRegisterTrade {
                    initiator_id: ObjectId(initiator),
                    partner_id: ObjectId(partner),
                    stamp,
                };
                self.build_event(GameEvent::TradeRegisterTrade, &started)
            }
            Event::Offered(item) => self.build_offer(item.id, TradeSide::Self_),
            Event::Shown(owner, item) => {
                let mut outputs = self.build_new_item(&item, owner);
                outputs.extend(self.build_offer(item.id, TradeSide::Partner));
                outputs
            }
            // The client can tell that from the item.
            Event::Changed(by) => self.build_status(&match by.name {
                None => "You have changed the offer".into(),
                Some(name) => format!("{name} has changed the offer"),
            }),
            Event::Accepted(by) => {
                let mut outputs = self.build_acceptance(by.id);
                outputs.extend(self.build_status(&match by.name {
                    None => "You have accepted the offer".into(),
                    Some(name) => format!("{name} has accepted the offer"),
                }));
                outputs
            }
            Event::Withdrawn(by) => {
                let mut outputs = self.build_withdrawal(by.id);
                outputs.extend(self.build_status(&match by.name {
                    None => "You have withdrawn your acceptance of the offer".into(),
                    Some(name) => format!("{name} has withdrawn acceptance of the offer"),
                }));
                outputs
            }
            Event::Reset(by) => {
                let object_id = ObjectId(by);
                self.build_event(GameEvent::TradeResetTrade, &TradeResetTrade { object_id })
            }
            Event::Swapped(swapped) => self.build_swap(*swapped),
            Event::NotSwapped(reason) => {
                let mut outputs = self.build_status(&match reason {
                    NoSwap::Unconfirmed => UNCONFIRMED.into(),
                    NoSwap::TooHeavy(who) => match who.name {
                        None => "You are too encumbered to complete the trade!".into(),
                        Some(name) => format!("{name} is too encumbered to complete the trade!"),
                    },
                    // The end is from ACE. No capture has these.
                    NoSwap::TooFull(who) => match who.name {
                        None => "You do not have enough free slots to complete the trade!".into(),
                        Some(name) => {
                            format!("{name} does not have enough free slots to complete the trade!")
                        }
                    },
                });
                let event = GameEvent::TradeClearTradeAcceptance;
                outputs.extend(self.build_event(event, &TradeClearTradeAcceptance {}));
                outputs
            }
            // Retail had another reason for some, but the client ignores it.
            Event::Ended => {
                let reason = EndTradeReason::TradeClosed;
                self.build_event(GameEvent::TradeCloseTrade, &TradeCloseTrade { reason })
            }
        }
    }

    fn build_offer(&mut self, item: u32, side: TradeSide) -> Vec<Vec<u8>> {
        let added = gameevents::TradeAddToTrade {
            object_id: ObjectId(item),
            side,
            // Always that in retail
            slot: 0,
        };
        self.build_event(GameEvent::TradeAddToTrade, &added)
    }

    /// If `by` is 0, the client was wrong about what's offered.
    fn build_acceptance(&mut self, by: u32) -> Vec<Vec<u8>> {
        let object_id = ObjectId(by);
        let accepted = gameevents::TradeAcceptTrade { object_id };
        self.build_event(GameEvent::TradeAcceptTrade, &accepted)
    }

    fn build_withdrawal(&mut self, by: u32) -> Vec<Vec<u8>> {
        let object_id = ObjectId(by);
        self.build_event(
            GameEvent::TradeDeclineTrade,
            &TradeDeclineTrade { object_id },
        )
    }

    /// The same messages as in retail, and in the same order. What's in a new pack
    /// comes on top, as for gifts: the captures from retail have 282 swaps, but no
    /// player in them gave a pack away.
    fn build_swap(&mut self, swapped: Swapped) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let mut outputs = self.build_status("The items are being traded...");
        outputs.extend(self.build_new_totals(&swapped.gave, &swapped.got));
        for item in swapped.gave {
            if let Some(slots) = item.worn_in() {
                outputs.extend(self.build_taken_off(item.id, slots));
                self.shed(&item);
            }
            let kind = container_type(&item);
            outputs.extend(self.build_item_position(item.id, swapped.partner, 0, kind));
        }
        for item in swapped.got {
            let container = container_id(item.container, character_id);
            outputs.extend(self.build_item_container(item.id, container));
            if item.stack.capacity().is_some() {
                // Only empty ones can be traded.
                outputs.extend(self.build_contents(item.id, &[]));
            }
        }
        let done = CommunicationWeenieError {
            type_: WeenieError::TradeComplete,
        };
        outputs.extend(self.build_event(GameEvent::CommunicationWeenieError, &done));
        outputs
    }

    pub(super) fn build_event(
        &mut self,
        event: GameEvent,
        content: &impl ACWritable,
    ) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(content);
        self.build_ordered_game_event(character_id, event as u32, &payload)
    }

    /// Show the client some red text over the world, as retail did for trades.
    pub(super) fn build_status(&mut self, text: &str) -> Vec<Vec<u8>> {
        let message = text.into();
        self.build_event(
            GameEvent::CommunicationTransientString,
            &CommunicationTransientString { message },
        )
    }

    /// Change the option to ignore trade requests, if it's that one. Returns
    /// whether it is.
    pub(super) async fn handle_trade_option(&self, option: u32, on: bool) -> bool {
        if option == IGNORE_TRADES {
            self.ignore_trades(on).await;
        }
        option == IGNORE_TRADES
    }

    pub(super) async fn set_trade_option(&self, all: CharacterOptions1) {
        self.ignore_trades(all.contains(CharacterOptions1::IGNORE_TRADE_REQUESTS))
            .await;
    }

    async fn ignore_trades(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.ignore_trades(on)) {
            self.save(|stats| stats.ignores_trades = on).await;
        }
    }
}
