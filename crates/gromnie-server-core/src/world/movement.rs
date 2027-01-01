//! What moving does to the world: who sees it, and who's near.

use asheron_rs::types::PackedMotionCommand;

use super::{News, Passage, Presence, Session, State, VANISHING_TIME};
use crate::appearance::body_for;
use crate::emotes::Pose;
use crate::movement::{Correction, Motion, Position, Report, Sequences, Snapshot, Visibility};
use crate::portals::Way;

/// What to tell a client about a character that it sees already.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Changes {
    pub(crate) state: Snapshot,
    /// Whether it's hidden or frozen, if that changed.
    pub(crate) visibility: Option<Visibility>,
    pub(crate) position: bool,
    pub(crate) jump: bool,
    pub(crate) motion: bool,
    /// Those before the jump, and those after it. Without a jump, all of them
    /// are in the second list.
    pub(crate) gestures: [Vec<PackedMotionCommand>; 2],
}

impl Changes {
    /// What's new in `state` for someone who knows about `told` and
    /// `visibility`.
    pub(super) fn since(
        told: &Sequences,
        visibility: Visibility,
        state: &Snapshot,
    ) -> Option<Self> {
        let new = &state.sequences;
        let jump = state.jump.filter(|_| new.vector != told.vector);
        // A jump replaces the motions before it.
        let motion = match jump {
            Some(jump) => state.motion_goes_with(&jump),
            None => new.movement != told.movement,
        };
        // Clients keep a position for when the character is on the ground, so
        // it would go back to the start of the jump after it.
        let is_held_back = jump.is_some_and(|jump| {
            let missed = jump.needs_position.wrapping_sub(told.position);
            !(1..0x8000).contains(&missed)
        });
        let looks_same = state.hidden == visibility.hidden && state.frozen == visibility.frozen;
        let changes = Self {
            state: *state,
            visibility: (!looks_same).then(|| visibility.next(state.hidden, state.frozen)),
            position: new.position != told.position && !is_held_back,
            jump: jump.is_some(),
            motion,
            gestures: state.gestures.since_split_at(
                told.gestures,
                jump.map_or(told.gestures, |jump| jump.gestures),
            ),
        };
        let Self {
            visibility,
            position,
            jump,
            motion,
            ..
        } = changes;
        (visibility.is_some() || position || jump || motion).then_some(changes)
    }

    /// What to tell someone who sees the character for the first time, after
    /// where it is.
    pub(crate) fn on_arrival(state: &Snapshot) -> Self {
        // From anywhere else, the jump would go too far.
        let place = |position: &Position| (position.cell, position.origin);
        let jump = state
            .jump
            .filter(|jump| place(&jump.takeoff) == place(&state.position));
        Self {
            state: *state,
            visibility: None,
            position: false,
            jump: jump.is_some(),
            motion: match jump {
                Some(jump) => state.motion_goes_with(&jump) && !state.motion.is_standing(),
                None => state.motion != Motion::default(),
            },
            gestures: Default::default(),
        }
    }

    /// What someone knows after hearing this. A motion that had to wait for
    /// the jump is still new to them, and so are gestures without a motion.
    pub(super) fn told(&self) -> Sequences {
        let mut told = self.state.sequences;
        if self.motion {
            return told;
        }
        let gestures = self.gestures[1].len() as u16;
        told.gestures = told.gestures.wrapping_sub(gestures);
        let waits = gestures > 0 || !self.state.motion.is_standing();
        if let Some(jump) = self.state.jump.filter(|_| self.jump && waits) {
            told.movement = jump.movement_sequence;
        }
        told
    }
}

/// What came of following what a client says.
#[derive(Debug)]
pub(crate) struct Followed {
    pub(crate) correction: Option<Correction>,
    /// If the character got into a portal: its ID, and what came of it.
    pub(crate) passage: Option<(u32, Passage)>,
    /// Whether the player moves the character now, instead of the server.
    pub(crate) takes_over: bool,
}

impl State {
    /// Tell others about whoever moved too often for it to be told at once.
    /// Also stop hiding those who have been hidden for too long, and remove
    /// those who were teleported away.
    pub(super) fn announce_all(&mut self, now: f64) {
        for session in self.sessions.values_mut() {
            session.body.show_if_overdue(now);
            // It's never further ahead, unless the clock was set back.
            let is_early = |at: f64| at > now && at <= now + VANISHING_TIME;
            let is_due = session.look_again_at.is_some_and(|at| !is_early(at));
            if is_due {
                session.look_again_at = None;
            }
            if is_due || session.body.owes_visibility() {
                session.tell_about_players();
            }
        }
        let characters: Vec<u32> = self.sessions.keys().copied().collect();
        for character in characters {
            self.announce(character, now);
        }
    }

    /// Tell everyone near any of `places` that players came, went or moved,
    /// except for the character `except`.
    pub(super) fn tell_near(&mut self, places: [Position; 2], except: Option<u32>) {
        for (id, session) in &mut self.sessions {
            let here = session.body.position();
            if Some(*id) != except && places.iter().any(|place| here.gets_news_from(place)) {
                session.tell_about_players();
            }
        }
    }

    /// Tell those near a character what's new about it, unless that happens
    /// too often. The character's own player may see others now, too.
    pub(super) fn announce(&mut self, character: u32, now: f64) {
        if let Some(session) = self.sessions.get_mut(&character)
            && session.body.has_news(now)
        {
            let places = [*session.body.announced(), *session.body.position()];
            session.body.announce();
            self.tell_near(places, None);
        }
    }

    /// Move a character, whatever it does. Returns what to tell its client. Someone who
    /// just died only goes to where they come back.
    pub(super) fn teleport(
        &mut self,
        now: f64,
        character: u32,
        to: Position,
    ) -> Option<Correction> {
        let session = self.sessions.get_mut(&character);
        let session = session.filter(|it| !it.is_falling())?;
        let (from, was_hidden) = (*session.body.position(), session.body.state().hidden);
        session.give_up();
        session.give_up_protection();
        // This would take the client back there.
        session.displaced = None;
        let correction = session.body.teleport(now, to);
        let (to, is_hidden) = (*session.body.position(), session.body.state().hidden);
        // The player has to see who's there, even if others are only told
        // later. It's no more than the client asked for.
        session.tell_about_players();
        if is_hidden && !was_hidden {
            for other in self.sessions.values_mut() {
                let here = *other.body.position();
                if here.can_see(&from, true) && !here.can_see(&to, true) {
                    other.left_behind_by.insert(character);
                }
            }
        }
        self.leave_pet_behind(character);
        self.announce(character, now);
        Some(correction)
    }
}

impl Session {
    pub(super) fn is_near(&self, other: &Session) -> bool {
        self.body.position().can_hear(other.body.position())
    }
}

impl Presence {
    /// Do what the client says that its character does, if it's plausible. That can
    /// take it into a portal.
    pub(crate) fn follow(&self, now: f64, report: &Report) -> Option<Followed> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character);
        let session = session.filter(|it| !it.is_falling())?;
        let (from, jump) = (*session.body.position(), session.body.state().jump);
        let setup = session.avatar.appearance.setup;
        let takes_over = session.body.is_taken_over_by(report);
        let correction = session.body.follow(now, report);
        let to = *session.body.position();
        let account = session.account.clone();
        if session.body.owes_visibility() {
            session.tell_about_players();
        }
        state.announce(self.character, now);
        if let Some(order) = self.world.eviction(&state, &account, self.character, &to) {
            state.evict(now, self.character, order);
            return Some(Followed {
                correction: None,
                passage: None,
                takes_over,
            });
        }
        let body = body_for(setup.heritage_group, setup.gender);
        let way = Way {
            body,
            from,
            to,
            jump,
        };
        let portal = self.world.portals.entered_on(&way);
        let passage = portal.and_then(|portal| {
            let passage = state.pass(now, self.character, portal)?;
            Some((portal.id, passage))
        });
        Some(Followed {
            correction,
            passage,
            takes_over,
        })
    }

    /// Clap while crafting. Returns how the character moves, for its own client,
    /// unless another connection plays it now.
    pub(crate) fn clap(&self, now: f64) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let body = session.body.clap(now);
        state.announce(self.character, now);
        Some(body)
    }

    /// Everyone near hears of what the character did. Its own client is told by its connection, in
    /// order with the rest.
    pub(crate) fn tell_near(&self, news: &News) {
        let Some(state) = self.world() else { return };
        let Some(own) = state.sessions.get(&self.character) else {
            return;
        };
        for (id, session) in &state.sessions {
            if *id != self.character && session.is_near(own) {
                session.chat(news.clone());
            }
        }
    }

    /// Start to read a scroll. Someone who's ready to fight stops that first, as in ACE.
    /// Returns how the character moves, for its own client, or `None` if it can't now.
    pub(crate) fn read(&self, now: f64) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        // The client is still loading then.
        if session.body.state().hidden || session.is_falling() {
            return None;
        }
        session.stop_fighting();
        let body = session.body.pose(Pose::READING);
        state.announce(self.character, now);
        Some(body)
    }

    /// Stop eating, reading or casting a spell. Returns how the character moves, for its own client,
    /// unless it does something else already.
    pub(crate) fn end_pose(&self, now: f64) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let body = session.body.end_pose()?;
        state.announce(self.character, now);
        Some(body)
    }

    /// The same for reaching for a hook.
    pub(crate) fn end_reach(&self, now: f64) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let body = session.body.end_reach()?;
        state.announce(self.character, now);
        Some(body)
    }

    /// The client has loaded the place where its character is. Returns what to
    /// tell it, unless that's no news.
    pub(crate) fn finish_loading(&self, now: f64) -> Option<Visibility> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let shown = session.body.finish_loading();
        state.announce(self.character, now);
        shown
    }

    /// Take the character to the town where it started. Returns what to tell the client,
    /// unless another connection plays the character now.
    pub(crate) fn recall(&self, now: f64) -> Option<Correction> {
        let mut state = self.world()?;
        let place = state.sessions.get(&self.character)?.body.town();
        state.teleport(now, self.character, place)
    }
}
