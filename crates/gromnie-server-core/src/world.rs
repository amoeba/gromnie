//! The world that connections share: who is in it, and their fellowships.
//!
//! Everything is behind one mutex, so an operation that involves several
//! players happens completely or not at all. It's never held across an await.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc;

use crate::fellowship::{Action, Event, Fellow, Fellowships, Outbox};

/// How many events can wait for a client.
const MAILBOX_SIZE: usize = 64;

pub struct World {
    state: Mutex<State>,
}

struct State {
    sessions: HashMap<u32, Session>,
    last_token: u64,
    fellowships: Fellowships,
}

/// A character that's in the world, and the connection that plays it.
struct Session {
    token: u64,
    mailbox: mpsc::Sender<Event>,
    /// Whether the client missed an event because its mailbox was full. If
    /// so, it gets the current state once it has caught up.
    behind: bool,
}

impl Default for World {
    fn default() -> Self {
        // This is the standard library's only source of randomness.
        let context = RandomState::new().hash_one(0) as u32;
        Self {
            state: Mutex::new(State {
                sessions: HashMap::new(),
                last_token: 0,
                fellowships: Fellowships::with_first_context(context),
            }),
        }
    }
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop invitations that nobody answered in time, and tell the players.
    /// This also happens on every fellowship action, so a host only has to
    /// call it now and then.
    pub fn expire(&self, now: f64) {
        let mut state = self.lock();
        let outbox = state.fellowships.expire(now);
        state.deliver(outbox);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is only at risk if there's a bug. Don't let that stop
        // every other player.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Bring a character into the world, until the returned guard is dropped.
    /// If it already is in the world, that session ends.
    pub(crate) fn enter(self: &Arc<Self>, fellow: Fellow) -> Presence {
        let (sender, mailbox) = mpsc::channel(MAILBOX_SIZE);
        let character = fellow.id;
        let mut state = self.lock();
        state.leave(character);
        state.last_token += 1;
        let token = state.last_token;
        state.sessions.insert(
            character,
            Session {
                token,
                mailbox: sender,
                behind: false,
            },
        );
        state.fellowships.enter(fellow);
        drop(state);
        Presence {
            world: self.clone(),
            character,
            token,
            mailbox,
        }
    }
}

impl State {
    fn deliver(&mut self, outbox: Outbox) {
        for (character, event) in outbox {
            if let Some(session) = self.sessions.get_mut(&character)
                && session.mailbox.try_send(event).is_err()
            {
                session.behind = true;
            }
        }
    }

    fn leave(&mut self, character: u32) {
        if self.sessions.remove(&character).is_some() {
            let outbox = self.fellowships.leave(character);
            self.deliver(outbox);
        }
    }
}

/// A connection's place in the world.
pub(crate) struct Presence {
    world: Arc<World>,
    character: u32,
    /// Proves that this is still the connection that plays the character.
    token: u64,
    mailbox: mpsc::Receiver<Event>,
}

impl Presence {
    /// The world, unless another connection plays this character now.
    fn world(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.world.lock();
        let session = state.sessions.get(&self.character);
        let current = session.is_some_and(|session| session.token == self.token);
        current.then_some(state)
    }

    /// Do something as this character.
    pub(crate) fn act(&self, now: f64, action: Action) {
        if let Some(mut state) = self.world() {
            let outbox = state.fellowships.act(now, self.character, action);
            state.deliver(outbox);
        }
    }

    /// Change what others see of this character.
    pub(crate) fn update(&self, fellow: Fellow) {
        if let Some(mut state) = self.world() {
            state.fellowships.enter(fellow);
        }
    }

    /// Wait for the next event. It's safe to cancel this. Returns `None` if
    /// another connection plays this character now.
    pub(crate) async fn next(&mut self) -> Option<Event> {
        self.mailbox.recv().await
    }

    /// The next event, if there already is one.
    pub(crate) fn try_next(&mut self) -> Option<Event> {
        if let Ok(event) = self.mailbox.try_recv() {
            return Some(event);
        }
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
            && std::mem::take(&mut session.behind)
        {
            let outbox = state.fellowships.resend(self.character);
            state.deliver(outbox);
        }
        self.mailbox.try_recv().ok()
    }

    /// Whether another connection plays this character now, and there are no
    /// more events for this one.
    pub(crate) fn is_replaced(&self) -> bool {
        self.mailbox.is_closed() && self.mailbox.is_empty()
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(mut state) = self.world() {
            state.leave(self.character);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experience::CharacterStats;

    fn fellow(id: u32) -> Fellow {
        Fellow::new(id, &format!("Player {id}"), &CharacterStats::new())
    }

    fn online(world: &World) -> usize {
        world.lock().sessions.len()
    }

    #[test]
    fn dropping_a_replaced_presence_changes_nothing() {
        let world = Arc::new(World::new());
        let old = world.enter(fellow(1));
        let new = world.enter(fellow(1));
        drop(old);
        assert_eq!(online(&world), 1);
        drop(new);
        assert_eq!(online(&world), 0);
    }

    #[test]
    fn a_panic_does_not_stop_the_world() {
        let world = Arc::new(World::new());
        let result = std::thread::scope(|scope| {
            let panicking = || {
                let _state = world.lock();
                panic!("on purpose");
            };
            scope.spawn(panicking).join()
        });
        assert!(result.is_err());
        let _presence = world.enter(fellow(1));
        assert_eq!(online(&world), 1);
    }

    /// Everyone does everything at once, while logging in and out.
    #[test]
    fn concurrent_players_cannot_break_the_rules() {
        const PLAYERS: u32 = 24;
        let world = Arc::new(World::new());
        let play = |id: u32| {
            let mut random = u64::from(id);
            let mut roll = |sides: u32| {
                random = random
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695);
                ((random >> 33) % u64::from(sides)) as u32
            };
            let mut presence = world.enter(fellow(id));
            let mut joined = 0;
            for step in 0..3000 {
                let now = f64::from(step);
                while let Some(event) = presence.try_next() {
                    if let Event::Invite { context, .. } = event {
                        let accept = roll(8) > 0;
                        presence.act(now, Action::Answer { context, accept });
                        joined += u32::from(accept);
                    }
                }
                let target = 1 + roll(PLAYERS);
                let action = match roll(100) {
                    0..20 => Action::Create {
                        name: "Everyone".into(),
                        share_xp: true,
                    },
                    20..85 => Action::Recruit { target },
                    85..90 => Action::SetOpen(target.is_multiple_of(2)),
                    90..92 => Action::SetLeader { target },
                    92..94 => Action::Dismiss { target },
                    94..96 => Action::Quit { disband: false },
                    96 => Action::Quit { disband: true },
                    97 => {
                        // Replaces the old presence before that's dropped.
                        presence = world.enter(fellow(id));
                        continue;
                    }
                    _ => {
                        world.lock().fellowships.assert_consistent();
                        continue;
                    }
                };
                presence.act(now, action);
            }
            joined
        };
        let joined: u32 = std::thread::scope(|scope| {
            let players: Vec<_> = (1..=PLAYERS)
                .map(|id| scope.spawn(move || play(id)))
                .collect();
            players.into_iter().map(|p| p.join().unwrap()).sum()
        });
        assert!(joined > 100, "only {joined} invitations were accepted");
        let state = world.lock();
        state.fellowships.assert_consistent();
        assert!(state.sessions.is_empty());
        assert!(state.fellowships.is_empty());
    }
}
