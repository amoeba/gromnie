//! Items that players give each other.
//!
//! The store makes the move. The world only says who can take part, and tells the
//! one who got something.

use super::{Delivery, News, Presence, Session, State, squelch};
use crate::items::Item;
use crate::movement::Position;

/// Someone who's near enough to be given something.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipient {
    pub(crate) id: u32,
    pub(crate) name: String,
    /// Whether they want gifts.
    pub(crate) accepts: bool,
    /// The items that they offer in a trade, by their IDs. Nothing can go into
    /// those.
    pub(crate) offers: Vec<u32>,
}

/// Why someone can't be given anything.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoRecipient {
    /// The client doesn't see such a player, or they're leaving. This says the
    /// same about those who are too far away to be seen or don't exist.
    Unknown,
    /// With their name.
    TooFar(String),
}

/// What someone got.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gift {
    pub(crate) from: String,
    pub(crate) item: Item,
}

/// What a client has to be told about what others did.
#[derive(Debug, Default)]
pub(crate) struct Deliveries {
    /// Those that the client still shows on the ground, or in someone's hand. They
    /// have to leave that first, or the client would lose them later.
    pub(crate) left_ground: Vec<u32>,
    pub(crate) put_away: Vec<u32>,
    pub(crate) deliveries: Vec<Delivery>,
}

impl Presence {
    /// The player whom this one could give something now.
    pub(crate) fn recipient(&self, id: u32) -> Result<Recipient, NoRecipient> {
        let state = self.world().ok_or(NoRecipient::Unknown)?;
        let session = self.neighbor(&state, id)?;
        Ok(Recipient {
            id,
            name: session.avatar.name.clone(),
            accepts: !session.refuses_gifts,
            offers: state.trades.offers_of(id),
        })
    }

    /// Another player whom someone at `here` sees, and who isn't leaving or falling dead.
    pub(super) fn partner_in_sight<'a>(
        &self,
        state: &'a State,
        here: &Position,
        id: u32,
    ) -> Option<&'a Session> {
        let session = self.player_in_sight(state, here, id)?;
        let is_here = session.leaves_at.is_none() && !session.is_falling();
        is_here.then_some(session)
    }

    /// Another player who's near enough to deal with.
    pub(super) fn neighbor<'a>(
        &self,
        state: &'a State,
        id: u32,
    ) -> Result<&'a Session, NoRecipient> {
        let giver = state.sessions.get(&self.character);
        let here = giver.ok_or(NoRecipient::Unknown)?.body.position();
        let session = self.partner_in_sight(state, here, id);
        let session = session.ok_or(NoRecipient::Unknown)?;
        if !here.can_reach(session.body.position()) {
            return Err(NoRecipient::TooFar(session.avatar.name.clone()));
        }
        Ok(session)
    }

    /// Tell someone what this player gave them. They may have left since, and see
    /// it when they come back.
    ///
    /// If they offered the pack that it went into while it was being stored, they
    /// can't trade that anymore.
    pub(crate) fn hand_over(&self, now: f64, to: u32, gift: Gift) {
        let mut state = self.world.lock();
        let pack = gift.item.container;
        if let Some(session) = state.sessions.get_mut(&to) {
            session.deliver(Delivery::Gift(gift));
        }
        if state.trades.offers_of(to).contains(&pack) {
            state.spoil_trade(now, to);
        }
    }

    /// What others did for this player and the client doesn't know yet. `look`
    /// also has that.
    pub(crate) fn take_deliveries(&mut self) -> Deliveries {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let session = sessions.and_then(|sessions| sessions.get_mut(&self.character));
        let deliveries = session
            .map(|session| std::mem::take(&mut session.deliveries))
            .unwrap_or_default();
        drop(state);
        let new = deliveries.iter().filter_map(Delivery::new_item);
        let left_ground = new
            .clone()
            .filter(|id| self.seen_items.remove(id).is_some());
        let left_ground = left_ground.collect();
        let came = deliveries.iter().flat_map(|delivery| delivery.changes().1);
        let mut put_away = Vec::new();
        for id in new.chain(came.map(|item| item.id)) {
            let mut others = self.seen.values_mut();
            if others.any(|seen| seen.held.remove(&id).is_some()) {
                put_away.push(id);
            }
        }
        Deliveries {
            left_ground,
            put_away,
            deliveries,
        }
    }

    /// Tell someone who doesn't want gifts that this player had one, unless they
    /// don't want to hear from them.
    pub(crate) fn offer_in_vain(&self, to: u32, gift: String) {
        let Some(state) = self.world() else {
            return;
        };
        let sessions = &state.sessions;
        if let (Some(giver), Some(session)) = (sessions.get(&self.character), sessions.get(&to))
            && !session.blocks(giver.person(), squelch::TELL)
        {
            session.chat(News::Offered {
                from: giver.avatar.name.clone(),
                gift,
            });
        }
    }

    /// Set whether the player doesn't want gifts. Returns whether it was still
    /// theirs to change.
    pub(crate) fn refuse_gifts(&self, on: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        session.map(|session| session.refuses_gifts = on).is_some()
    }
}
