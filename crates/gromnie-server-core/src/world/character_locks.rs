//! Locks that keep what characters have the same while a session stores a change to
//! it, or while another one loads it and takes over.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::OwnedMutexGuard;

use super::World;

/// How long a lock counts, in seconds. Whoever holds it longer waits for a store that
/// doesn't answer: D1 gives up on a query after 30 seconds.
const LONGEST: f64 = 60.0;

/// Whether a lock since then still counts. The clock can go backwards.
pub(super) fn counts(since: f64, now: f64) -> bool {
    (now - since).abs() < LONGEST
}

struct Lock {
    lock: Weak<tokio::sync::Mutex<()>>,
    /// Since when someone has it.
    since: f64,
}

/// The locks that someone holds or waits for, by character.
#[derive(Default)]
pub(super) struct Locks(Mutex<HashMap<u32, Lock>>);

impl Locks {
    fn all(&self) -> MutexGuard<'_, HashMap<u32, Lock>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn lock(&self, character: u32, clock: &(dyn Fn() -> f64 + Sync)) -> OwnedMutexGuard<()> {
        loop {
            let lock = {
                let mut locks = self.all();
                locks.retain(|_, lock| lock.lock.strong_count() > 0);
                let now = clock();
                let existing = locks.get(&character);
                existing
                    .filter(|lock| counts(lock.since, now))
                    .and_then(|lock| lock.lock.upgrade())
                    .unwrap_or_else(|| {
                        let new = Arc::default();
                        let lock = Arc::downgrade(&new);
                        locks.insert(character, Lock { lock, since: now });
                        new
                    })
            };
            let guard = lock.clone().lock_owned().await;
            // If it took too long, others may use a new one.
            if let Some(current) = self.all().get_mut(&character)
                && current.lock.as_ptr() == Arc::as_ptr(&lock)
            {
                current.since = clock();
                return guard;
            }
        }
    }
}

impl Locks {
    fn try_lock(&self, character: u32, now: f64) -> Option<OwnedMutexGuard<()>> {
        let mut locks = self.all();
        locks.retain(|_, lock| lock.lock.strong_count() > 0);
        if locks.contains_key(&character) {
            return None;
        }
        let new: Arc<tokio::sync::Mutex<()>> = Arc::default();
        let lock = Arc::downgrade(&new);
        locks.insert(character, Lock { lock, since: now });
        new.try_lock_owned().ok()
    }
}

/// The locks of one or more characters, until this is dropped. So they're also free
/// after an error, or if whatever holds them is cancelled.
#[must_use]
pub(crate) struct CharacterLocks {
    _guards: Vec<OwnedMutexGuard<()>>,
}

impl World {
    /// Wait until no other session changes or loads what these characters have, or
    /// their friends. A session has to hold on to this
    ///
    /// - from when it checks that it still plays the character, while it stores the
    ///   change, and until the world has it too. If the change is also about someone
    ///   else, such as a gift, it needs both locks.
    /// - from when it loads the character until it's in the world. Otherwise, it could
    ///   miss what the session that it replaces did last.
    ///
    /// Don't hold it while waiting for a client, or for time to pass. If a connection
    /// takes it for work that goes on in the background, it has to finish that before
    /// it does anything else, as `Connection::finish_started_page` does.
    ///
    /// The order of all locks, to keep sessions from waiting for each other:
    ///
    /// 1. These, all at once. This takes the lowest ID first.
    /// 2. `oaths_known`, `ground_known`, `corpses_known` or `monsters_known`, one at a time.
    /// 3. `state`, which nobody holds while awaiting anything.
    ///
    /// If the store doesn't answer, whoever waits already keeps waiting. But after
    /// `LONGEST`, the next one to ask gets a new lock, so a player who logs in again
    /// can play. If the old change is stored after all, the new client doesn't know. It
    /// can't lose or duplicate anything, as the store refuses changes to items that
    /// aren't as they were.
    ///
    /// The locks of the second kind have no such limit. While the store doesn't answer to
    /// someone who drops something, nobody else can drop or pick up anything, and the same
    /// goes for oaths. Players can still enter the world, unless what they need was never
    /// loaded or has to be loaded again after a failure.
    pub(crate) async fn lock_characters(
        &self,
        characters: &[u32],
        clock: &(dyn Fn() -> f64 + Sync),
    ) -> CharacterLocks {
        let mut characters = characters.to_vec();
        characters.sort_unstable();
        characters.dedup();
        let mut guards = Vec::new();
        for character in characters {
            guards.push(self.locks.lock(character, clock).await);
        }
        CharacterLocks { _guards: guards }
    }

    /// The same for one character, but `None` if someone has it or waits for it.
    pub(super) fn try_lock_character(&self, character: u32, now: f64) -> Option<CharacterLocks> {
        let guard = self.locks.try_lock(character, now)?;
        Some(CharacterLocks {
            _guards: vec![guard],
        })
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::task::{Context, Waker};

    use super::*;

    fn run<T>(future: impl Future<Output = T>) -> T {
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.build().unwrap();
        runtime.block_on(future)
    }

    #[test]
    fn locks_are_forgotten() {
        let world = World::new();
        for id in 0..100 {
            drop(run(world.lock_characters(&[id, id + 1], &|| 0.0)));
        }
        let held = run(world.lock_characters(&[100], &|| 0.0));
        assert_eq!(world.locks.all().len(), 1);
        drop(held);
    }

    #[test]
    fn trying_does_not_wait() {
        let world = World::new();
        let held = run(world.lock_characters(&[1], &|| 0.0));
        assert!(world.try_lock_character(1, 0.0).is_none());
        drop(held);
        let held = world.try_lock_character(1, 0.0).unwrap();
        assert!(world.try_lock_character(1, 0.0).is_none());
        let clock = || 0.0;
        let mut waits = pin!(world.lock_characters(&[1], &clock));
        let mut context = Context::from_waker(Waker::noop());
        assert!(waits.as_mut().poll(&mut context).is_pending());
        drop(held);
        assert!(waits.as_mut().poll(&mut context).is_ready());
    }

    #[test]
    fn nobody_waits_for_themselves() {
        let world = World::new();
        drop(run(world.lock_characters(&[1, 1], &|| 0.0)));
    }

    /// Otherwise, two gifts that cross could wait for each other.
    #[test]
    fn the_lowest_id_comes_first() {
        let world = World::new();
        let clock = || 0.0;
        let first = run(world.lock_characters(&[1], &clock));
        let mut both = pin!(world.lock_characters(&[2, 1], &clock));
        let mut context = Context::from_waker(Waker::noop());
        assert!(both.as_mut().poll(&mut context).is_pending());
        drop(run(world.lock_characters(&[2], &clock)));
        drop(first);
        assert!(both.as_mut().poll(&mut context).is_ready());
    }

    /// Whoever waited for a lock that took too long needs the new one then.
    #[test]
    fn only_one_has_the_lock_after_the_store_answers() {
        let world = World::new();
        let mut context = Context::from_waker(Waker::noop());
        let time = AtomicU32::new(0);
        let clock = || time.load(Ordering::Relaxed).into();
        let slow = run(world.lock_characters(&[1], &clock));
        let mut waits = pin!(world.lock_characters(&[1], &clock));
        assert!(waits.as_mut().poll(&mut context).is_pending());
        time.store(LONGEST as u32, Ordering::Relaxed);
        let new = run(world.lock_characters(&[1], &clock));
        drop(slow);
        assert!(waits.as_mut().poll(&mut context).is_pending());
        drop(new);
        assert!(waits.as_mut().poll(&mut context).is_ready());
    }
}
