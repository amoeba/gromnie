//! Altars that change what a player is: who can use them, and who sees it.

use std::collections::BTreeMap;

use asheron_rs::enums::WeenieError;

use super::{News, Presence, State};
use crate::fixtures::{Fixture, Kind};
use crate::killers::{Altar, KillerStatus, REFUSING_TIME};

/// An altar that somebody used.
#[derive(Clone, Copy)]
struct Used {
    /// Nobody else can use it before.
    until: f64,
    /// How often it moved. Clients only follow motions with a higher number than the last.
    moves: u16,
    /// What it did last.
    answer: Answer,
}

/// What an altar does when someone uses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Answer {
    #[default]
    Helps,
    /// It's Asheron's, and they killed someone a short time ago.
    Abhors,
}

/// The altars that somebody used, by ID.
#[derive(Default)]
pub(super) struct Altars(BTreeMap<u32, Used>);

impl Altars {
    /// How often it moved.
    pub(super) fn moves(&self, id: u32) -> u16 {
        self.0.get(&id).map_or(0, |used| used.moves)
    }

    pub(super) fn answer(&self, id: u32) -> Answer {
        self.0.get(&id).map(|used| used.answer).unwrap_or_default()
    }
}

/// Why an altar does nothing for a player. All of it is ACE's (`PKModifier.cs`).
#[derive(Debug)]
pub(crate) enum Silence {
    /// Someone else uses it.
    InUse,
    /// It doesn't answer a Player Killer Lite.
    Refuses,
    /// The player died a short time ago.
    IsRecovering,
    Because(WeenieError),
}

impl Answer {
    /// How long that takes, in seconds.
    pub(crate) fn time(self, altar: Altar) -> f64 {
        match self {
            Self::Helps => altar.time(),
            Self::Abhors => REFUSING_TIME,
        }
    }
}

impl State {
    fn use_altar(&mut self, now: f64, by: u32, fixture: &Fixture) -> Result<Answer, Silence> {
        let Kind::Altar(altar) = &fixture.kind else {
            return Err(Silence::Because(WeenieError::ActionCancelled));
        };
        let session = self.sessions.get(&by);
        // The client is still loading then.
        let session = session.filter(|it| !it.body.state().hidden && !it.is_falling());
        let session = session.ok_or(Silence::Because(WeenieError::YoureTooBusy))?;
        if session.avatar.killer_status == KillerStatus::Lite {
            return Err(Silence::Refuses);
        }
        if session.is_recovering(now) {
            return Err(Silence::IsRecovering);
        }
        let is_killer = session.avatar.killer_status == KillerStatus::Killer;
        let answer = if is_killer && altar.abhors(session.details.stats.killed_at, now) {
            Answer::Abhors
        } else {
            Answer::Helps
        };
        let time = altar.time();
        // It's never further ahead, unless the clock was set back.
        let is_busy = |used: &Used| used.until > now && used.until <= now + time;
        if self.altars.0.get(&fixture.id).is_some_and(is_busy) {
            return Err(Silence::InUse);
        }
        let used = Used {
            until: now + answer.time(*altar),
            moves: self.altars.moves(fixture.id).wrapping_add(1),
            answer,
        };
        self.altars.0.insert(fixture.id, used);
        self.tell_near([fixture.position; 2], None);
        Ok(answer)
    }
}

impl Presence {
    /// Start to use an altar. Everyone near sees it move.
    pub(crate) fn use_altar(&self, now: f64, altar: &Fixture) -> Result<Answer, Silence> {
        let gone = Silence::Because(WeenieError::ActionCancelled);
        let mut state = self.world().ok_or(gone)?;
        state.use_altar(now, self.character, altar)
    }

    /// The altar is done with the player, which everyone near hears. If they became
    /// something else, returns the number of the change. This is for a player who is no
    /// Player Killer Lite.
    pub(crate) fn finish_altar(&self, now: f64, status: KillerStatus) -> Option<u8> {
        let mut state = self.world()?;
        let own = state.sessions.get(&self.character)?;
        for (id, session) in &state.sessions {
            if *id != self.character && session.is_near(own) {
                session.chat(News::Answered(self.character));
            }
        }
        let session = state.sessions.get_mut(&self.character)?;
        // Someone can have killed them in the meantime.
        if session.avatar.killer_status == status || session.is_recovering(now) {
            return None;
        }
        let number = session.set_killer_status(status);
        let places = [*session.body.announced(), *session.body.position()];
        state.tell_near(places, Some(self.character));
        Some(number)
    }
}
