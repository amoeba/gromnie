//! Friends lists: who's on them, and who gets to know that someone came or
//! went.
//!
//! The store has the lists. The world only keeps those of the players who are
//! here, so that it can tell them about their friends. What it tells is
//! whether a friend *shows* as online: someone who chose to appear offline
//! looks the same as someone who isn't here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use tokio::sync::OwnedMutexGuard;

use super::{News, Presence, Session, State, World};
use crate::store::FriendRecord;

/// How often at most a character's friends are told about them, in seconds. If
/// they come and go more often, only what's true at the end counts.
const NOTICE_INTERVAL: f64 = 10.0;

/// How often an account can use its friends lists: this many times at once,
/// and then once in so many seconds. It limits guessing names, and writing to
/// the store.
const BURST: f64 = 20.0;
const SECONDS_PER_USE: f64 = 2.0;

/// How often to check whose friends should be told, in seconds, unless someone
/// comes or goes. Hosts can call `World::expire` for every packet.
const CHECK_INTERVAL: f64 = 1.0;

/// A friend, as the client is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Friend {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) online: bool,
}

/// A friend of someone who's here.
pub(super) struct Entry {
    name: String,
    /// What the client was last told.
    online: bool,
    /// Whether that may have changed.
    changed: bool,
}

pub(super) type Friends = BTreeMap<u32, Entry>;

/// For each character whose friends are being loaded or changed, a lock that's
/// held for as long as that takes.
#[derive(Default)]
pub(super) struct Locks(Mutex<HashMap<u32, Weak<tokio::sync::Mutex<()>>>>);

impl World {
    /// Wait until nobody else loads or changes the friends of `character`. A
    /// session has to hold on to this while it changes them in the store and
    /// then here, and also from when it loads them until it's in the world.
    /// Otherwise, it could miss what the session that it replaces did last.
    pub(crate) async fn lock_friends(&self, character: u32) -> OwnedMutexGuard<()> {
        let lock = {
            let locks = self.locks.0.lock();
            let mut locks = locks.unwrap_or_else(PoisonError::into_inner);
            locks.retain(|_, lock| lock.strong_count() > 0);
            let existing = locks.get(&character).and_then(Weak::upgrade);
            existing.unwrap_or_else(|| {
                let lock = Arc::default();
                locks.insert(character, Arc::downgrade(&lock));
                lock
            })
        };
        lock.lock_owned().await
    }
}

/// What the world needs to tell players about their friends, without asking
/// everyone about everyone.
#[derive(Default)]
pub(super) struct Watch {
    /// The players here who have a character as a friend, by its ID.
    watchers: HashMap<u32, BTreeSet<u32>>,
    /// Characters who may have come or gone since their friends were told.
    changed: BTreeSet<u32>,
    /// Whether there are new ones among those.
    has_news: bool,
    /// When it was last checked who should be told, if ever.
    checked: Option<f64>,
    /// When a character's friends were last told, if it's not long ago.
    told: HashMap<u32, f64>,
    /// How many times accounts could still use their lists, and when that was.
    /// Those that are missing haven't used them for a while.
    allowances: HashMap<String, (f64, f64)>,
}

impl Watch {
    fn add(&mut self, watcher: u32, friend: u32) {
        self.watchers.entry(friend).or_default().insert(watcher);
    }

    fn remove(&mut self, watcher: u32, friend: u32) {
        if let Some(watchers) = self.watchers.get_mut(&friend) {
            watchers.remove(&watcher);
            if watchers.is_empty() {
                self.watchers.remove(&friend);
            }
        }
    }

    /// Someone came, went, or changed whether they appear offline.
    pub(super) fn note(&mut self, character: u32) {
        if self.watchers.contains_key(&character) {
            self.changed.insert(character);
            self.has_news = true;
        }
    }

    /// The session of `character`, with these friends, ended.
    pub(super) fn leave(&mut self, character: u32, friends: &Friends) {
        for friend in friends.keys() {
            self.remove(character, *friend);
        }
        self.note(character);
    }

    /// Count a use of the account's lists. Returns whether it's allowed.
    fn spend(&mut self, account: &str, now: f64) -> bool {
        let (left, since) = self
            .allowances
            .entry(account.to_string())
            .or_insert((BURST, now));
        *left = allowance(*left, *since, now);
        *since = now;
        if *left < 1.0 {
            return false;
        }
        *left -= 1.0;
        true
    }
}

/// How many times a list can be used now, if it was `left` times at `since`. The
/// clock can go backwards, which mustn't lock anyone out.
fn allowance(left: f64, since: f64, now: f64) -> f64 {
    (left + (now - since).max(0.0) / SECONDS_PER_USE).min(BURST)
}

impl Session {
    pub(super) fn tell_about_friends(&mut self) {
        if !self.has_friends_news {
            self.has_friends_news = self.mailbox.try_send(News::Friends).is_ok();
            self.behind |= !self.has_friends_news;
        }
    }

    /// Whether the player should still be told about friends.
    pub(super) fn misses_friends_news(&self) -> bool {
        self.friends.values().any(|friend| friend.changed)
    }
}

impl State {
    /// Whether a friend with this ID and name shows as online. If they don't
    /// exist anymore, the ID can belong to someone else.
    fn shows(&self, id: u32, name: &str) -> bool {
        let session = self.sessions.get(&id);
        session.is_some_and(|session| !session.appears_offline && session.avatar.name == name)
    }

    /// Tell players which of their friends came or went, except about those
    /// where they were told a moment ago. That has to wait for another call.
    pub(super) fn tell_friends(&mut self, now: f64) {
        let watch = &mut self.watch;
        let has_news = std::mem::take(&mut watch.has_news);
        let just_checked = |checked: f64| (now - checked).abs() < CHECK_INTERVAL;
        if !has_news && watch.checked.is_some_and(just_checked) {
            return;
        }
        watch.checked = Some(now);
        let recent = |told: f64| (now - told).abs() < NOTICE_INTERVAL;
        watch.told.retain(|_, told| recent(*told));
        watch
            .allowances
            .retain(|_, (left, since)| allowance(*left, *since, now) < BURST);
        let told = &mut watch.told;
        let watchers = &watch.watchers;
        let sessions = &mut self.sessions;
        watch.changed.retain(|character| {
            if told.contains_key(character) {
                return true;
            }
            for watcher in watchers.get(character).into_iter().flatten() {
                if let Some(session) = sessions.get_mut(watcher)
                    && let Some(friend) = session.friends.get_mut(character)
                {
                    friend.changed = true;
                    session.tell_about_friends();
                }
            }
            told.insert(*character, now);
            false
        });
    }
}

impl Presence {
    /// Give this character its friends, when it has just entered the world.
    /// Returns what to tell the client.
    pub(crate) fn meet_friends(&self, now: f64, friends: Vec<FriendRecord>) -> Vec<Friend> {
        for friend in friends {
            self.add_friend(friend);
        }
        // Those who have this character as a friend can know now.
        if let Some(mut state) = self.world() {
            state.tell_friends(now);
        }
        self.friends()
    }

    /// Count a use of the friends list. Returns whether it's allowed, or
    /// `None` if another connection plays this character now.
    pub(crate) fn may_use_friends(&self, now: f64) -> Option<bool> {
        let mut state = self.world()?;
        let state = &mut *state;
        let session = state.sessions.get(&self.character)?;
        Some(state.watch.spend(&session.account, now))
    }

    /// All friends, as they show now.
    pub(crate) fn friends(&self) -> Vec<Friend> {
        self.look_at_friends(false).unwrap_or_default()
    }

    /// The friends who came or went since the client was last told.
    pub(crate) fn changed_friends(&self) -> Vec<Friend> {
        self.look_at_friends(true).unwrap_or_default()
    }

    /// See how friends show now, and remember it as what the client was told.
    fn look_at_friends(&self, only_changed: bool) -> Option<Vec<Friend>> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        session.has_friends_news &= !only_changed;
        let mut friends = std::mem::take(&mut session.friends);
        let mut seen = Vec::new();
        for (id, friend) in &mut friends {
            if only_changed && !friend.changed {
                continue;
            }
            friend.changed = false;
            let online = state.shows(*id, &friend.name);
            let before = std::mem::replace(&mut friend.online, online);
            if !only_changed || online != before {
                seen.push(Friend {
                    id: *id,
                    name: friend.name.clone(),
                    online,
                });
            }
        }
        state.sessions.get_mut(&self.character)?.friends = friends;
        Some(seen)
    }

    /// The name of the friend with this ID.
    pub(crate) fn friend_name(&self, id: u32) -> Option<String> {
        let state = self.world()?;
        let friends = &state.sessions.get(&self.character)?.friends;
        friends.get(&id).map(|friend| friend.name.clone())
    }

    /// Add a friend who's in the store, and return them.
    pub(crate) fn add_friend(&self, friend: FriendRecord) -> Option<Friend> {
        let FriendRecord { id, name } = friend;
        let mut state = self.world()?;
        let online = state.shows(id, &name);
        let friends = &mut state.sessions.get_mut(&self.character)?.friends;
        let entry = Entry {
            name: name.clone(),
            online,
            changed: false,
        };
        friends.insert(id, entry);
        state.watch.add(self.character, id);
        Some(Friend { id, name, online })
    }

    /// Remove a friend who isn't in the store anymore, and return them.
    pub(crate) fn remove_friend(&self, id: u32) -> Option<Friend> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let Entry { name, online, .. } = session.friends.remove(&id)?;
        state.watch.remove(self.character, id);
        Some(Friend { id, name, online })
    }

    pub(crate) fn clear_friends(&self) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            for id in std::mem::take(&mut session.friends).keys() {
                state.watch.remove(self.character, *id);
            }
        }
    }

    /// Set whether the player appears offline to friends. Returns whether that
    /// changed something.
    pub(crate) fn appear_offline(&self, now: f64, on: bool) -> bool {
        let Some(mut state) = self.world() else {
            return false;
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return false;
        };
        if std::mem::replace(&mut session.appears_offline, on) == on {
            return false;
        }
        state.watch.note(self.character);
        state.tell_friends(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::{Action, Fellow};
    use crate::world::World;

    fn enter(world: &Arc<World>, id: u32, friends: &[u32]) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let presence = world.enter(
            0.0,
            fellow,
            CharacterSetup::default(),
            String::new(),
            stats,
            None,
        );
        let friends = friends.iter().map(|id| FriendRecord {
            id: *id,
            name: format!("Player {id}"),
        });
        presence.meet_friends(0.0, friends.collect());
        presence
    }

    #[test]
    fn a_full_mailbox_does_not_hide_friends() {
        let world = Arc::new(World::new());
        let mut player = enter(&world, 1, &[2]);
        for _ in 0..super::super::MAILBOX_SIZE {
            player.act(0.0, Action::SetOpen(true)); // An error, without a fellowship
        }
        let _friend = enter(&world, 2, &[]);
        let news: Vec<News> = std::iter::from_fn(|| player.try_next()).collect();
        assert!(news.contains(&News::Friends), "{news:?}");
        let friends = player.changed_friends();
        assert!(matches!(&friends[..], [friend] if friend.id == 2 && friend.online));
        assert_eq!(player.changed_friends(), []);
    }

    #[test]
    fn only_those_with_a_friend_here_are_remembered() {
        let world = Arc::new(World::new());
        let first = enter(&world, 1, &[2, 3]);
        let second = enter(&world, 2, &[1, 1, 3]);
        let _stranger = enter(&world, 4, &[]);
        assert_eq!(world.lock().watch.watchers[&3], BTreeSet::from([1, 2]));
        first.remove_friend(3);
        assert_eq!(world.lock().watch.watchers[&3], BTreeSet::from([2]));
        second.clear_friends();
        assert_eq!(world.lock().watch.watchers.len(), 1);
        drop(second);
        drop(first);
        world.expire(100.0);
        world.expire(200.0);
        let state = world.lock();
        assert!(state.watch.watchers.is_empty());
        assert!(state.watch.changed.is_empty() && state.watch.told.is_empty());
    }

    #[test]
    fn a_clock_that_goes_backwards_does_not_lock_anyone_out() {
        let mut watch = Watch::default();
        while watch.spend("account", 1000.0) {}
        assert!(!watch.spend("account", 0.0));
        assert!(watch.spend("account", SECONDS_PER_USE));
        assert!(!watch.spend("account", f64::NAN));
        assert!(!watch.spend("account", 0.0));
        assert!(watch.spend("account", SECONDS_PER_USE));
    }

    #[test]
    fn locks_are_forgotten() {
        let world = World::new();
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.build().unwrap();
        for id in 0..100 {
            runtime.block_on(world.lock_friends(id));
        }
        let held = runtime.block_on(world.lock_friends(100));
        assert_eq!(world.locks.0.lock().unwrap().len(), 1);
        drop(held);
    }

    #[test]
    fn unused_allowances_are_forgotten() {
        let world = World::new();
        for account in 0..100 {
            world.lock().watch.spend(&account.to_string(), 0.0);
        }
        world.expire(1.0);
        assert_eq!(world.lock().watch.allowances.len(), 100);
        world.expire(SECONDS_PER_USE);
        assert!(world.lock().watch.allowances.is_empty());
    }
}
