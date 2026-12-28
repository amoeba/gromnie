//! Trades between two players.
//!
//! A player has one trade at most. Both hear about everything that happens in
//! it, in the same order, as `Event`s.
//!
//! When both agree, the connection of the one who did so last has the store swap
//! the items. The trade can still end until that starts, but not change.

use super::gifts::NoRecipient;
use super::{Delivery, Presence, State, World, squelch};
use crate::items::{Item, Stack};

/// How far apart the stamps of two trades are at least, in seconds.
const STAMP_STEP: f64 = 0.001;

/// How many items each can offer. It isn't confirmed that retail had this limit.
/// It's from a check in GDLE that's commented out (`TradeManager.cpp:79` at
/// 353cbab5). In the captures, nobody agreed to a trade with more.
pub(crate) const MAX_OFFERS: usize = 50;

/// How long nobody can agree after a change, in seconds, so that they see it
/// first. Retail refused it up to 1.03 seconds after one.
const SETTLING: f64 = 1.0;

/// Someone who did something in a trade.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Trader {
    pub(crate) id: u32,
    /// Only if it's the other one.
    pub(crate) name: Option<String>,
}

/// Why both agreed and nothing was swapped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoSwap<Who> {
    /// Not everything is as it was offered, or the store failed.
    Unconfirmed,
    TooHeavy(Who),
    TooFull(Who),
}

/// What a swap changed for one of the two.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Swapped {
    pub(crate) partner: u32,
    pub(crate) gave: Vec<Item>,
    /// As they are now.
    pub(crate) got: Vec<Item>,
}

/// Something that happened in a trade, for one of the two.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    Started {
        initiator: u32,
        /// The one that the player trades with.
        partner: u32,
        stamp: f64,
    },
    /// The player offers this.
    Offered(Item),
    /// The other one does, whose ID this is.
    Shown(u32, Item),
    /// Someone had agreed, but not to this.
    Changed(Trader),
    Accepted(Trader),
    Withdrawn(Trader),
    /// Someone took back what both offered.
    Reset(u32),
    Swapped(Box<Swapped>),
    /// They have to start again.
    NotSwapped(NoSwap<Trader>),
    Ended,
}

/// Why an item can't be offered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NoOffer {
    /// There's no trade, or it can't change now.
    NoTrade,
    TooMany,
    TooOften,
    /// The player doesn't have it.
    NotTheirs,
    /// There's something in that pack.
    NotEmpty,
    /// It has to stay with the player.
    Attuned,
}

/// What comes of agreeing to a trade.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Consent {
    /// There's no trade that could change now, or the player agreed before.
    Ignored,
    /// They agreed to something else.
    Outdated,
    TooSoon,
    /// The other one hasn't agreed yet.
    Given,
    /// Both did, so this connection has to make this swap, and then call
    /// `finish_swap`.
    Complete(Swap),
}

/// What both agreed to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Swap {
    stamp: f64,
    pub(crate) partner: u32,
    pub(crate) gives: Vec<Item>,
    pub(crate) gets: Vec<Item>,
}

/// Why a player can't trade with someone. Those with a name are about that
/// someone.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoTrade {
    /// The client doesn't see such a player, or they're leaving.
    Unknown,
    TooOften,
    AlreadyTrading,
    TooFar(String),
    /// They ignore trade requests, or squelched the player.
    Ignored(String),
    Busy(String),
}

#[derive(Default)]
pub(super) struct Trades {
    open: Vec<Trade>,
    last_stamp: f64,
}

struct Trade {
    /// Which trade it is, for the client: when it started, in seconds.
    stamp: f64,
    /// The one who asked is the first.
    sides: [Side; 2],
    changed_at: f64,
    /// Whether the items are being swapped. Until then, nothing in it changes.
    swapping: bool,
}

struct Side {
    player: u32,
    items: Vec<Item>,
    accepted: bool,
}

impl Trade {
    fn players(&self) -> [u32; 2] {
        [self.sides[0].player, self.sides[1].player]
    }

    fn has(&self, player: u32) -> bool {
        self.players().contains(&player)
    }

    /// Which side the player is on, and the other one.
    fn sides_of(&mut self, player: u32) -> (&mut Side, &mut Side) {
        let [first, second] = &mut self.sides;
        if first.player == player {
            (first, second)
        } else {
            (second, first)
        }
    }

    /// Nobody agrees to this anymore. Returns whether someone did.
    fn change(&mut self, now: f64) -> bool {
        self.changed_at = now;
        let was_accepted = self.sides.iter().any(|side| side.accepted);
        for side in &mut self.sides {
            side.accepted = false;
        }
        was_accepted
    }

    fn clear(&mut self, now: f64) {
        self.change(now);
        for side in &mut self.sides {
            side.items.clear();
        }
    }
}

impl Side {
    /// Whether these are the IDs of what it offers, in any order.
    fn has_exactly(&self, ids: &[u32]) -> bool {
        self.items.len() == ids.len() && self.items.iter().all(|item| ids.contains(&item.id))
    }
}

impl Trades {
    fn has(&self, player: u32) -> bool {
        self.open.iter().any(|trade| trade.has(player))
    }

    /// The IDs of what a player offers.
    pub(super) fn offers_of(&self, player: u32) -> Vec<u32> {
        let sides = self.open.iter().flat_map(|trade| &trade.sides);
        let own = sides.filter(|side| side.player == player);
        let items = own.flat_map(|side| &side.items);
        items.map(|item| item.id).collect()
    }

    fn is_offered(&self, player: u32, item: u32) -> bool {
        // Nobody can do something with what they're about to get, or they'd hear
        // of that first.
        let mut swaps = self.open.iter().filter(|trade| trade.swapping);
        let swap = swaps.find(|trade| trade.has(player));
        let mut swapped = swap.into_iter().flat_map(|trade| &trade.sides);
        swapped.any(|side| side.items.iter().any(|offered| offered.id == item))
            || self.offers_of(player).contains(&item)
    }

    #[cfg(test)]
    pub(super) fn stamp_of(&self, player: u32) -> f64 {
        let mut open = self.open.iter();
        open.find(|trade| trade.has(player)).unwrap().stamp
    }

    /// What someone offers this player, and who does.
    fn offered_to(&self, player: u32) -> impl Iterator<Item = (u32, &Item)> {
        let trades = self.open.iter().filter(move |trade| trade.has(player));
        let sides = trades.flat_map(|trade| &trade.sides);
        let others = sides.filter(move |side| side.player != player);
        others.flat_map(|side| side.items.iter().map(|item| (side.player, item)))
    }

    /// The trade of a player, if it can change now.
    fn get(&mut self, player: u32) -> Option<&mut Trade> {
        let mut open = self.open.iter_mut();
        open.find(|trade| trade.has(player) && !trade.swapping)
    }
}

impl World {
    /// Whether a character offers this item in a trade, whoever plays it.
    pub(crate) fn is_offered(&self, character: u32, item: u32) -> bool {
        self.lock().trades.is_offered(character, item)
    }
}

impl State {
    /// An item that someone offers this player, if their client was told. If its owner still
    /// wears it, its spells can have used mana since.
    pub(super) fn shown_item(&self, player: u32, id: u32, now: f64) -> Option<Stack> {
        let mut waiting = self.sessions.get(&player)?.deliveries.iter();
        if waiting.any(|news| news.new_item() == Some(id)) {
            return None;
        }
        let mut offered = self.trades.offered_to(player);
        let (owner, item) = offered.find(|(_, item)| item.id == id)?;
        let age = self.sessions.get(&owner).and_then(|it| it.details.age(now));
        let counted = age.and_then(|age| item.stack.counted(age));
        Some(counted.unwrap_or_else(|| item.stack.clone()))
    }

    fn tell_trader(&mut self, player: u32, event: Event) {
        if let Some(session) = self.sessions.get_mut(&player) {
            session.deliver(Delivery::Trade(event));
        }
    }

    /// Tell both players about something that one of them did.
    fn tell_both(&mut self, by: u32, other: u32, event: impl Fn(Trader) -> Event) {
        let name = self.sessions.get(&by);
        let name = name.map(|session| session.avatar.name.clone());
        for (player, name) in [(by, None), (other, name)] {
            self.tell_trader(player, event(Trader { id: by, name }));
        }
    }

    /// Take back what both offer, as something that the player offers has changed.
    /// A swap finds that out by itself.
    pub(super) fn spoil_trade(&mut self, now: f64, player: u32) {
        if let Some(trade) = self.trades.get(player) {
            trade.clear(now);
            for player in trade.players() {
                self.tell_trader(player, Event::Reset(0));
            }
        }
    }

    /// End the trade that a player has, if there is one.
    pub(super) fn end_trade(&mut self, player: u32) {
        self.end_trades(|_, trade| trade.has(player));
    }

    /// End those whose players aren't near each other anymore. The retail client
    /// also does that by itself, beyond 5 m.
    pub(super) fn end_distant_trades(&mut self) {
        self.end_trades(|state, trade| !state.can_trade(trade));
    }

    /// Whether both players are still here and near each other.
    fn can_trade(&self, trade: &Trade) -> bool {
        let [a, b] = trade.players().map(|player| {
            let session = self.sessions.get(&player);
            session.filter(|session| session.leaves_at.is_none())
        });
        a.zip(b)
            .is_some_and(|(a, b)| a.body.position().can_reach(b.body.position()))
    }

    fn end_trades(&mut self, ends: impl Fn(&Self, &Trade) -> bool) {
        let open = std::mem::take(&mut self.trades.open);
        let (ended, open) = open.into_iter().partition(|trade| ends(self, trade));
        self.trades.open = open;
        let ended: Vec<Trade> = ended;
        for player in ended.iter().flat_map(Trade::players) {
            self.tell_trader(player, Event::Ended);
        }
    }
}

impl Presence {
    /// Whether the player may ask someone to trade now. If so, that counts as one
    /// request, whatever comes of it.
    pub(crate) fn allow_trade(&self, now: f64) -> Result<(), NoTrade> {
        let mut state = self.world().ok_or(NoTrade::Unknown)?;
        let state = &mut *state;
        let session = state.sessions.get(&self.character);
        let session = session.ok_or(NoTrade::Unknown)?;
        if !state.trade_requests.allow(now, &session.account) {
            return Err(NoTrade::TooOften);
        }
        match state.trades.has(self.character) {
            true => Err(NoTrade::AlreadyTrading),
            false => Ok(()),
        }
    }

    /// Start to trade with another player, once [`allow_trade`](Self::allow_trade) said
    /// that the player may ask. Both are told.
    pub(crate) fn start_trade(&self, now: f64, with: u32) -> Result<(), NoTrade> {
        let mut state = self.world().ok_or(NoTrade::Unknown)?;
        let state = &mut *state;
        let session = state.sessions.get(&self.character);
        let session = session.ok_or(NoTrade::Unknown)?;
        // It can have started on the way.
        if state.trades.has(self.character) {
            return Err(NoTrade::AlreadyTrading);
        }
        let partner = self.neighbor(state, with).map_err(|reason| match reason {
            NoRecipient::Unknown => NoTrade::Unknown,
            NoRecipient::TooFar(name) => NoTrade::TooFar(name),
        })?;
        let name = || partner.avatar.name.clone();
        if partner.ignores_trades || partner.blocks(session.person(), squelch::TELL) {
            return Err(NoTrade::Ignored(name()));
        }
        if state.trades.has(with) {
            return Err(NoTrade::Busy(name()));
        }
        let stamp = now.max(state.trades.last_stamp + STAMP_STEP);
        state.trades.last_stamp = stamp;
        let initiator = self.character;
        state.trades.open.push(Trade {
            stamp,
            sides: [initiator, with].map(|player| Side {
                player,
                items: Vec::new(),
                accepted: false,
            }),
            changed_at: now,
            swapping: false,
        });
        for (player, partner) in [(initiator, with), (with, initiator)] {
            let started = Event::Started {
                initiator,
                partner,
                stamp,
            };
            state.tell_trader(player, started);
        }
        Ok(())
    }

    /// Whether the player offers this item in a trade, so that nothing else can
    /// happen to it.
    pub(crate) fn offers(&self, item: u32) -> bool {
        let state = self.world();
        state.is_some_and(|state| state.trades.is_offered(self.character, item))
    }

    /// Offer an item of the player to the other one. Both are told, unless it's
    /// already part of the trade.
    pub(crate) fn offer(&self, now: f64, item: Item) -> Result<(), NoOffer> {
        let mut state = self.world().ok_or(NoOffer::NoTrade)?;
        let trade = state.trades.get(self.character);
        let trade = trade.ok_or(NoOffer::NoTrade)?;
        let (own, other) = trade.sides_of(self.character);
        if own.items.iter().any(|offered| offered.id == item.id) {
            return Ok(());
        }
        if own.items.len() >= MAX_OFFERS {
            return Err(NoOffer::TooMany);
        }
        own.items.push(item.clone());
        let partner = other.player;
        let was_accepted = trade.change(now);
        state.tell_trader(self.character, Event::Offered(item.clone()));
        state.tell_trader(partner, Event::Shown(self.character, item));
        if was_accepted {
            state.tell_both(self.character, partner, Event::Changed);
        }
        Ok(())
    }

    /// Take back everything that both offer.
    pub(crate) fn reset_trade(&self, now: f64) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(trade) = state.trades.get(self.character) else {
            return;
        };
        // Otherwise, only the one who asked needs an answer.
        let mut sides = trade.sides.iter();
        let changes = sides.any(|side| side.accepted || !side.items.is_empty());
        let players = trade.players();
        if changes {
            trade.clear(now);
        }
        for player in players {
            if changes || player == self.character {
                state.tell_trader(player, Event::Reset(self.character));
            }
        }
    }

    /// Agree to a trade of these items, by their IDs. Both are told if that's what
    /// it is.
    pub(crate) fn accept_trade(
        &self,
        now: f64,
        stamp: f64,
        own: &[u32],
        others: &[u32],
    ) -> Consent {
        let Some(mut state) = self.world() else {
            return Consent::Ignored;
        };
        let Some(trade) = state.trades.get(self.character) else {
            return Consent::Ignored;
        };
        // Also after the clock was set back
        let settled = !(0.0..SETTLING).contains(&(now - trade.changed_at));
        let is_same = trade.stamp == stamp;
        let (side, other) = trade.sides_of(self.character);
        if !is_same || !side.has_exactly(own) || !other.has_exactly(others) {
            return Consent::Outdated;
        }
        if side.accepted {
            return Consent::Ignored;
        }
        if !settled {
            return Consent::TooSoon;
        }
        side.accepted = true;
        let partner = other.player;
        let consent = if other.accepted {
            let swap = Swap {
                stamp,
                partner,
                gives: side.items.clone(),
                gets: other.items.clone(),
            };
            trade.swapping = true;
            Consent::Complete(swap)
        } else {
            Consent::Given
        };
        state.tell_both(self.character, partner, Event::Accepted);
        consent
    }

    /// Don't agree anymore. Both are told if the player did.
    pub(crate) fn decline_trade(&self) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(trade) = state.trades.get(self.character) else {
            return;
        };
        let (own, other) = trade.sides_of(self.character);
        let partner = other.player;
        if std::mem::take(&mut own.accepted) {
            state.tell_both(self.character, partner, Event::Withdrawn);
        }
    }

    /// Whether the store can make this swap now. If they aren't near each other
    /// anymore, that ends the trade.
    pub(crate) fn can_swap(&self, swap: &Swap) -> bool {
        let Some(mut state) = self.world() else {
            return false;
        };
        state.end_distant_trades();
        let mut open = state.trades.open.iter();
        open.any(|trade| trade.has(self.character) && trade.stamp == swap.stamp)
    }

    /// Tell both what came of a swap: what changed for the player and for the other
    /// one, or why nothing did. That counts even if someone ended the trade or
    /// left in the meantime.
    pub(crate) fn finish_swap(
        &self,
        now: f64,
        swap: &Swap,
        result: Result<[Swapped; 2], NoSwap<u32>>,
    ) {
        let mut state = self.world.lock();
        let mut open = state.trades.open.iter_mut();
        let trade = open.find(|trade| trade.stamp == swap.stamp);
        let is_open = trade.is_some();
        if let Some(trade) = trade {
            trade.swapping = false;
            trade.clear(now);
        }
        let players = [self.character, swap.partner];
        match result {
            Ok(swapped) => {
                for (player, swapped) in players.into_iter().zip(swapped) {
                    state.take_off(player, &swapped.gave);
                    state.tell_trader(player, Event::Swapped(Box::new(swapped)));
                }
            }
            // They know that it ended.
            Err(_) if !is_open => return,
            Err(reason) => {
                let names = players.map(|player| {
                    let session = state.sessions.get(&player);
                    session.map(|session| session.avatar.name.clone())
                });
                for player in players {
                    let who = |id| Trader {
                        id,
                        name: names[usize::from(id != self.character)]
                            .clone()
                            .filter(|_| id != player),
                    };
                    let reason = match reason {
                        NoSwap::Unconfirmed => NoSwap::Unconfirmed,
                        NoSwap::TooHeavy(id) => NoSwap::TooHeavy(who(id)),
                        NoSwap::TooFull(id) => NoSwap::TooFull(who(id)),
                    };
                    state.tell_trader(player, Event::NotSwapped(reason));
                }
            }
        }
        if is_open {
            for player in players {
                state.tell_trader(player, Event::Reset(0));
            }
        }
    }

    /// End the player's trade, if there is one.
    pub(crate) fn end_trade(&self) {
        if let Some(mut state) = self.world() {
            state.end_trade(self.character);
        }
    }

    /// Set whether nobody can ask the player to trade. Returns whether it was
    /// still theirs to change.
    pub(crate) fn ignore_trades(&self, on: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        session.map(|session| session.ignores_trades = on).is_some()
    }
}
