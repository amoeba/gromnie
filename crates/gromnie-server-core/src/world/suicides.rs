//! `/die`: someone says a few last words, and then dies.
//!
//! The lines and the time between them are from the retail captures of January 2017, and
//! ACE has the same (`HandleSuicide` in `Player_Death.cs`). As in ACE, logging off doesn't
//! stop it: the character lives only if it's gone before the end.

use asheron_rs::enums::{DamageType, WeenieError};

use super::player_deaths::Blow;
use super::{Presence, Session, SpeechKind, State};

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

impl Session {
    /// Whether it does something that keeps others from inviting it to a fellowship. It's
    /// what makes a player busy in ACE, where logging off does too.
    pub(super) fn is_busy(&self) -> bool {
        self.has_task || self.dying.is_some() || self.is_falling() || self.leaves_at.is_some()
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::store::Played;
    use crate::world::World;

    /// Three Player Killers. The second and then the third hurt the first this much, and
    /// leave. Returns who may loot the first after `/die`, and who killed them.
    fn looter_after(damages: [u32; 2]) -> (Option<u32>, String) {
        let world = Arc::new(World::new());
        let [ari, bo, cy] = [1, 2, 3].map(|id| {
            let stats = CharacterStats {
                is_player_killer: true,
                ..CharacterStats::new()
            };
            let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
            let setup = CharacterSetup::default();
            let stored = Played::default();
            let player = world.enter(0.0, fellow, setup, format!("{id}"), stats, stored);
            player.finish_loading(0.0);
            player
        });
        for (by, damage) in [2, 3].into_iter().zip(damages) {
            let blow = Blow {
                by,
                name: &format!("Player {by}"),
                kind: DamageType::SLASHING,
                is_critical: false,
            };
            world.lock().hurt_player(0.0, 1, damage, &blow);
        }
        bo.leave(0.0);
        cy.leave(0.0);
        ari.start_dying(0.0).unwrap();
        for second in 1..=17 {
            world.expire(f64::from(second));
        }
        let death = world.take_death(1).unwrap();
        (death.looter, death.killer)
    }

    #[test]
    fn whoever_hurt_a_player_killer_most_is_the_killer_even_if_they_left() {
        assert_eq!(looter_after([1, 2]), (Some(3), "Player 3".into()));
        assert_eq!(looter_after([2, 1]), (Some(2), "Player 2".into()));
    }

    /// Such as with a spell that drains health when the caster misses none
    #[test]
    fn a_hit_that_took_nothing_does_not_count() {
        assert_eq!(looter_after([0, 0]), (None, "Player 1".into()));
    }
}
