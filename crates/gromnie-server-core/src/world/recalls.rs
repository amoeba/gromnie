//! Going to one's lifestone or house: who sees it, what it costs, and where it leads.

use asheron_rs::enums::WeenieError;

use super::healing::STAMINA;
use super::{News, Presence, State};
use crate::emotes::Deed;
use crate::movement::{Correction, Position, Snapshot};

/// The place of mana among a character's vitals.
const MANA: usize = STAMINA + 1;

/// Someone who starts something that takes a while, and for which they have to stay
/// where they are.
#[derive(Debug)]
pub(crate) struct Start {
    /// What to tell their own client about the motion.
    pub(crate) state: Snapshot,
    pub(crate) deed: Deed,
    /// They have to be near here at the end.
    pub(crate) from: Position,
    /// What they and everyone in earshot read about it.
    pub(crate) text: String,
}

/// Someone who starts to recall, and where that leads.
#[derive(Debug)]
pub(crate) struct Recall {
    pub(crate) start: Start,
    pub(crate) to: Position,
}

impl State {
    /// Have a character start something like that, unless it's still loading or just died.
    /// Everyone near sees it, and those in earshot read about it. Someone who's ready to
    /// fight stops that first. Returns why not if that's impossible, or `None` if the
    /// character isn't in the world.
    pub(super) fn start(
        &mut self,
        now: f64,
        character: u32,
        deed: Deed,
    ) -> Option<Result<Start, WeenieError>> {
        let session = self.sessions.get_mut(&character)?;
        // As in ACE. The client is still loading then.
        if session.body.state().hidden || session.is_falling() {
            return Some(Err(WeenieError::YoureTooBusy));
        }
        session.stop_fighting();
        let start = Start {
            state: session.body.gesture_by_server(now, |it| it.start(deed)),
            deed,
            from: *session.body.position(),
            text: format!("{} {}", session.avatar.name, deed.does),
        };
        self.announce(character, now);
        if let Some(own) = self.sessions.get(&character) {
            for (id, session) in &self.sessions {
                if *id != character && session.is_near(own) {
                    session.chat(News::Starts(start.text.clone()));
                }
            }
        }
        Some(Ok(start))
    }
}

impl Presence {
    /// Start to recall to the last lifestone that the character used, or to the town
    /// where it started. As in retail, that takes half of its mana right away, and what's
    /// left is rounded down. Returns the same as `State::start`.
    pub(crate) fn recall_to_lifestone(&self, now: f64) -> Option<Result<Recall, WeenieError>> {
        let mut state = self.world()?;
        let deed = Deed::RECALL_TO_LIFESTONE;
        let start = match state.start(now, self.character, deed)? {
            Ok(start) => start,
            Err(reason) => return Some(Err(reason)),
        };
        let session = state.sessions.get(&self.character)?;
        let to = session.body.comes_back_to();
        let mana = session.details.traits.vitals[MANA];
        state.spend(now, self.character, MANA, mana.div_ceil(2));
        Some(Ok(Recall { start, to }))
    }

    /// Start to recall to the crystal of this house. That costs nothing. Returns the
    /// same, or `None` if there's no such crystal.
    pub(crate) fn recall_to_house(
        &self,
        now: f64,
        house: u32,
    ) -> Option<Result<Recall, WeenieError>> {
        let to = self.world.crystal_of(house)?.position;
        let mut state = self.world()?;
        let deed = Deed::RECALL_TO_HOUSE;
        let started = state.start(now, self.character, deed)?;
        Some(started.map(|start| Recall { start, to }))
    }

    /// Whether the character is near enough to where it started something that it's done
    /// with now. `None` if another connection plays it.
    pub(crate) fn is_still_at(&self, from: &Position) -> Option<bool> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        Some(session.body.position().is_still_at(from))
    }

    /// Take the character there. Returns what to tell the client.
    pub(crate) fn go_to(&self, now: f64, to: Position) -> Option<Correction> {
        self.world()?.teleport(now, self.character, to)
    }
}
