//! Items that players give each other.
//!
//! The store makes the move. The world only says who can take part, and tells the
//! one who got something.

use super::{News, Presence, squelch};
use crate::items::Item;

/// Someone who's near enough to be given something.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipient {
    pub(crate) id: u32,
    pub(crate) name: String,
    /// Whether they want gifts.
    pub(crate) accepts: bool,
}

/// Why someone can't be given anything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NoRecipient {
    /// The client doesn't see such a player, or they're leaving. This says the
    /// same about those who are too far away to be seen or don't exist.
    Unknown,
    TooFar,
}

/// What someone got.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gift {
    pub(crate) from: String,
    pub(crate) item: Item,
}

/// What a client has to be told about gifts.
#[derive(Debug, Default)]
pub(crate) struct Gifts {
    /// Those that the client still shows on the ground or in someone's hand. They
    /// have to leave that first, or the client would lose them later.
    pub(crate) left_world: Vec<u32>,
    pub(crate) gifts: Vec<Gift>,
}

impl Presence {
    /// The player whom this one could give something now.
    pub(crate) fn recipient(&self, id: u32) -> Result<Recipient, NoRecipient> {
        let state = self.world().ok_or(NoRecipient::Unknown)?;
        let giver = state.sessions.get(&self.character);
        let here = giver.ok_or(NoRecipient::Unknown)?.body.position();
        let known = self.seen.get(&id);
        let session = state.sessions.get(&id).filter(|session| {
            known.is_some_and(|seen| seen.token == session.token && seen.gone_at.is_none())
                && session.leaves_at.is_none()
                && here.can_see(session.body.position(), true)
        });
        let session = session.ok_or(NoRecipient::Unknown)?;
        if !here.can_reach(session.body.position()) {
            return Err(NoRecipient::TooFar);
        }
        Ok(Recipient {
            id,
            name: session.avatar.name.clone(),
            accepts: !session.refuses_gifts,
        })
    }

    /// Tell someone what this player gave them. They may have left since, and see
    /// it when they come back.
    pub(crate) fn hand_over(&self, to: u32, gift: Gift) {
        let mut state = self.world.lock();
        if let Some(session) = state.sessions.get_mut(&to) {
            session.gifts.push(gift);
            session.tell_about_players();
        }
    }

    /// What others gave this player and the client doesn't know yet. `look` also
    /// has those.
    pub(crate) fn take_gifts(&mut self) -> Gifts {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let session = sessions.and_then(|sessions| sessions.get_mut(&self.character));
        let gifts = session
            .map(|session| std::mem::take(&mut session.gifts))
            .unwrap_or_default();
        drop(state);
        let ids = gifts.iter().map(|gift| gift.item.id);
        let mut left_world = Vec::new();
        for id in ids {
            let lay = self.seen_items.remove(&id).is_some();
            // Someone who vanished may still have it for the client, besides who
            // held it after them.
            let mut was_held = false;
            for seen in self.seen.values_mut() {
                was_held |= seen.held.remove(&id).is_some();
            }
            left_world.extend((lay || was_held).then_some(id));
        }
        Gifts { left_world, gifts }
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
