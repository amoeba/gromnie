//! `/die`: someone says a few last words, and then dies.
//!
//! The lines and the time between them are from the retail captures of January 2017, and
//! ACE has the same (`HandleSuicide` in `Player_Death.cs`). As in ACE, logging off doesn't
//! stop it: the character lives only if it's gone before the end.

use asheron_rs::enums::{DamageType, WeenieError};

use super::player_deaths::Blow;
use super::{Presence, SpeechKind, State};

const LAST_WORDS: [&str; 5] = [
    "I feel faint...",
    "My sight is growing dim...",
    "My life is flashing before my eyes...",
    "I see a light...",
    "Oh cruel, cruel world!",
];

/// How long after each line the next one comes, and death after the last, in seconds.
const PAUSE: f64 = 3.0;

/// How far someone is with it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Dying {
    /// How many lines they've said.
    said: usize,
    next_at: f64,
}

impl Dying {
    fn is_due(&self, now: f64) -> bool {
        // It's never further ahead, unless the clock was set back.
        self.next_at <= now || self.next_at > now + PAUSE
    }
}

impl State {
    /// Go on with everyone who uses `/die`.
    pub(super) fn go_on_with_suicides(&mut self, now: f64) {
        let all = self.sessions.iter();
        let due = all.filter(|(_, session)| session.dying.is_some_and(|it| it.is_due(now)));
        let mut due: Vec<u32> = due.map(|(id, _)| *id).collect();
        due.sort_unstable();
        for id in due {
            self.go_on_dying(now, id);
        }
    }

    fn go_on_dying(&mut self, now: f64, id: u32) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        let Some(dying) = &mut session.dying else {
            return;
        };
        if let Some(line) = LAST_WORDS.get(dying.said) {
            *dying = Dying {
                said: dying.said + 1,
                next_at: now + PAUSE,
            };
            self.speak(id, SpeechKind::Talk, (*line).into());
            return;
        }
        let name = session.avatar.name.clone();
        let blow = Blow {
            by: id,
            name: &name,
            kind: DamageType::empty(),
            is_critical: false,
        };
        self.hurt_player(now, id, u32::MAX, &blow);
    }
}

impl Presence {
    /// Start to die, unless the player does already. Returns why not if that's impossible.
    pub(crate) fn start_dying(&self, now: f64) -> Result<(), WeenieError> {
        let Some(mut state) = self.world() else {
            return Ok(());
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return Ok(());
        };
        // The client is still loading if it's hidden.
        if session.is_falling() || session.body.state().hidden {
            return Err(WeenieError::YoureTooBusy);
        }
        if session.dying.is_none() {
            session.stop_attacking();
            session.dying = Some(Dying {
                said: 0,
                next_at: now,
            });
            state.go_on_dying(now, self.character);
        }
        Ok(())
    }

    /// Whether the player used `/die`, and that isn't over.
    pub(crate) fn is_dying(&self) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        session.is_some_and(|session| session.dying.is_some())
    }
}
