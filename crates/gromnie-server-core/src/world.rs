//! The world that connections share: who is in it, and their fellowships.
//! Everyone in it is in the same place, so they all see each other.
//!
//! Everything is behind one mutex, so an operation that involves several
//! players happens completely or not at all. It's never held across an await.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc;

use crate::experience::CharacterStats;
use crate::fellowship::{Action, Event, Fellow, Fellowships, MAX_MESSAGE_LENGTH, Outbox};
use crate::squelch::{self, Change, Kinds, Person, Squelches};
use crate::time_played::Clock;

/// How many events can wait for a client.
const MAILBOX_SIZE: usize = 64;
/// What others are told about a player who's away and didn't choose a message.
/// It's the retail client's default.
const DEFAULT_AFK_MESSAGE: &str = "I am currently away from the keyboard.";
/// How much of a mailbox is only for other events than chat, so that
/// strangers who flood it can't keep those out.
const RESERVED: usize = MAILBOX_SIZE / 2;

pub struct World {
    state: Mutex<State>,
}

/// What others see of a character.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Avatar {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) setup_id: u32,
}

/// Something that happened to a player.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum News {
    Fellowship(Event),
    /// Someone here spoke. It may have been this player.
    Heard(Arc<Speech>),
    /// Someone sent this player a tell. It may have been this player.
    Told(Tell),
    /// Players came or went. Use `Presence::look` to find out who.
    Players,
}

/// Chat that everyone here gets.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Speech {
    pub(crate) kind: SpeechKind,
    pub(crate) speaker_id: u32,
    pub(crate) speaker: String,
    pub(crate) text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpeechKind {
    Talk,
    Emote,
    SoulEmote,
    /// In a chat channel, by number.
    Channel(u32),
}

impl SpeechKind {
    /// What someone has to squelch in order not to hear it.
    fn squelched_as(self) -> Kinds {
        match self {
            Self::Talk => squelch::SPEECH,
            Self::Emote | Self::SoulEmote => squelch::EMOTE,
            Self::Channel(_) => squelch::EVERYTHING,
        }
    }
}

/// A private message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tell {
    pub(crate) sender_id: u32,
    pub(crate) sender: String,
    pub(crate) text: String,
}

/// What became of a tell.
#[derive(Debug, PartialEq)]
pub(crate) struct Sent {
    /// The name of who got it.
    pub(crate) recipient: String,
    /// Their message, if they're away.
    pub(crate) afk_message: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct MessageTooLong;

#[derive(Debug, PartialEq)]
pub(crate) enum TellError {
    TooLong,
    /// There's nobody here by that name, or they have too much waiting.
    Unavailable,
    /// The character with this name squelched the sender.
    Blocked(String),
}

/// A change in whom a player sees.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sighting {
    Appeared(Avatar),
    Left(u32),
}

struct State {
    sessions: HashMap<u32, Session>,
    last_token: u64,
    fellowships: Fellowships,
    /// The seconds that characters who left were played and that aren't stored,
    /// by character. They count when the character comes back.
    unsaved_time: HashMap<u32, u32>,
}

/// A character that's in the world, and the connection that plays it.
struct Session {
    token: u64,
    avatar: Avatar,
    account: String,
    squelches: Squelches,
    /// What the player doesn't want to hear from anyone.
    filter: Kinds,
    /// Whether the player is away from the keyboard.
    afk: bool,
    afk_message: Option<String>,
    muted_channels: BTreeSet<u32>,
    clock: Clock,
    mailbox: mpsc::Sender<News>,
    /// Whether `News::Players` already waits in the mailbox. One is enough,
    /// however many players come and go.
    has_players_news: bool,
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
                unsaved_time: HashMap::new(),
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

    /// Take the seconds that a character was played until `now`, by anyone, and
    /// that haven't been stored.
    pub(crate) fn take_time_played(&self, character: u32, now: f64) -> u32 {
        let mut state = self.lock();
        let kept = state.unsaved_time.remove(&character).unwrap_or_default();
        let session = state.sessions.get_mut(&character);
        kept.saturating_add(session.map_or(0, |session| {
            session.clock.advance(now);
            session.clock.take()
        }))
    }

    /// Give back time that `take_time_played` returned and that
    /// couldn't be stored, to whoever plays the character now or next.
    pub(crate) fn return_time_played(&self, character: u32, seconds: u32) {
        let mut state = self.lock();
        match state.sessions.get_mut(&character) {
            Some(session) => session.clock.put_back(seconds),
            None => state.keep_time(character, seconds),
        }
    }

    /// Bring a character into the world, until the returned guard is dropped.
    /// If it already is in the world, that session ends.
    pub(crate) fn enter(
        self: &Arc<Self>,
        fellow: Fellow,
        setup_id: u32,
        account: String,
        stats: CharacterStats,
    ) -> Presence {
        let (sender, mailbox) = mpsc::channel(MAILBOX_SIZE);
        let character = fellow.id;
        let mut state = self.lock();
        // Go on where the session before it stopped, so that every second
        // counts once.
        let replaced = state.sessions.get_mut(&character);
        let mut clock = replaced
            .map(|session| std::mem::take(&mut session.clock))
            .unwrap_or_default();
        state.leave(character);
        clock.put_back(state.unsaved_time.remove(&character).unwrap_or_default());
        state.last_token += 1;
        let token = state.last_token;
        state.sessions.insert(
            character,
            Session {
                token,
                avatar: Avatar {
                    id: character,
                    name: fellow.name.clone(),
                    setup_id,
                },
                account,
                squelches: stats.squelches,
                filter: stats.filter,
                afk: false,
                afk_message: stats.afk_message,
                muted_channels: stats.muted_channels,
                clock,
                mailbox: sender,
                has_players_news: false,
                behind: false,
            },
        );
        state.fellowships.enter(fellow);
        state.tell_others(character);
        drop(state);
        Presence {
            world: self.clone(),
            character,
            token,
            mailbox,
            seen: BTreeMap::new(),
        }
    }
}

impl Session {
    fn person(&self) -> Person<'_> {
        Person {
            id: self.avatar.id,
            name: &self.avatar.name,
            account: &self.account,
        }
    }

    /// Whether the player wants to hear this from `speaker`.
    fn listens(&self, speaker: Person, kind: SpeechKind) -> bool {
        let muted = match kind {
            SpeechKind::Channel(channel) => self.muted_channels.contains(&channel),
            _ => false,
        };
        !muted && !self.blocks(speaker, kind.squelched_as())
    }

    /// Whether the player squelched such messages from `speaker`. Nobody
    /// misses what they say themselves.
    fn blocks(&self, speaker: Person, kinds: Kinds) -> bool {
        speaker.id != self.avatar.id
            && (self.filter.contains(kinds) || self.squelches.block(speaker, kinds))
    }

    /// Pass chat on, unless a lot of events are waiting already. Returns
    /// whether it did.
    fn chat(&self, news: News) -> bool {
        self.mailbox.capacity() > RESERVED && self.mailbox.try_send(news).is_ok()
    }

    fn tell_about_players(&mut self) {
        if !self.has_players_news {
            self.has_players_news = self.mailbox.try_send(News::Players).is_ok();
            self.behind |= !self.has_players_news;
        }
    }
}

impl State {
    fn deliver(&mut self, outbox: Outbox) {
        for (character, event) in outbox {
            if let Some(session) = self.sessions.get_mut(&character)
                && session.mailbox.try_send(News::Fellowship(event)).is_err()
            {
                session.behind = true;
            }
        }
    }

    /// Tell everyone but `character` that players came or went.
    fn tell_others(&mut self, character: u32) {
        for (id, session) in &mut self.sessions {
            if *id != character {
                session.tell_about_players();
            }
        }
    }

    /// Remember time that isn't stored, for when the character comes back.
    fn keep_time(&mut self, character: u32, seconds: u32) {
        if seconds > 0 {
            let time = self.unsaved_time.entry(character).or_default();
            *time = time.saturating_add(seconds);
        }
    }

    fn leave(&mut self, character: u32) {
        if let Some(mut session) = self.sessions.remove(&character) {
            self.keep_time(character, session.clock.take());
            let outbox = self.fellowships.leave(character);
            self.deliver(outbox);
            self.tell_others(character);
        }
    }
}

/// A connection's place in the world.
pub(crate) struct Presence {
    world: Arc<World>,
    character: u32,
    /// Proves that this is still the connection that plays the character.
    token: u64,
    mailbox: mpsc::Receiver<News>,
    /// The tokens of the characters that the client was told about.
    seen: BTreeMap<u32, u64>,
}

impl Presence {
    /// The world, unless another connection plays this character now.
    fn world(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.world.lock();
        let session = state.sessions.get(&self.character);
        let current = session.is_some_and(|session| session.token == self.token);
        current.then_some(state)
    }

    /// Whether this is still the connection that plays the character.
    pub(crate) fn is_current(&self) -> bool {
        self.world().is_some()
    }

    /// Count the time until `now` as played. Returns whether it's time to store
    /// it.
    pub(crate) fn count_time(&self, now: f64) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session.is_some_and(|session| session.clock.advance(now))
    }

    /// Take the seconds that were played and haven't been stored. Returns
    /// `None` if another connection plays this character now.
    pub(crate) fn take_time_played(&self) -> Option<u32> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        Some(session.clock.take())
    }

    /// Do something as this character.
    pub(crate) fn act(&self, now: f64, action: Action) {
        if let Some(mut state) = self.world() {
            let mut outbox = state.fellowships.act(now, self.character, action);
            // Any chat in there is from this character.
            if let Some(speaker) = state.sessions.get(&self.character) {
                let blocks = |id: &u32| {
                    let session = state.sessions.get(id);
                    session.is_some_and(|session| {
                        session.blocks(speaker.person(), squelch::FELLOWSHIP)
                    })
                };
                outbox.retain(|(id, event)| !matches!(event, Event::Chat { .. }) || !blocks(id));
            }
            state.deliver(outbox);
        }
    }

    /// Whether the character that `change` is about is in the world.
    pub(crate) fn meets(&self, change: &Change) -> bool {
        let state = self.world.lock();
        let mut avatars = state.sessions.values().map(|session| &session.avatar);
        avatars.any(|avatar| change.is_about(avatar.id, &avatar.name))
    }

    /// Change whom this character squelches. `away` is who it's about if
    /// they aren't in the world. Returns what to tell the player, and what
    /// they squelch if that changed.
    pub(crate) fn squelch(
        &self,
        change: &Change,
        away: Option<Person>,
    ) -> Option<(String, Option<(Squelches, Kinds)>)> {
        let mut state = self.world()?;
        let mut squelches = state.sessions.get(&self.character)?.squelches.clone();
        let target = state
            .sessions
            .values()
            .map(Session::person)
            .find(|person| change.is_about(person.id, person.name))
            .or(away);
        let owner = state.sessions.get(&self.character)?.person();
        match squelches.change(change, owner, target) {
            Ok(text) => {
                let session = state.sessions.get_mut(&self.character)?;
                session.squelches = squelches.clone();
                Some((text, Some((squelches, session.filter))))
            }
            Err(text) => Some((text, None)),
        }
    }

    /// Squelch a kind of message from everyone, or stop doing so. Returns the
    /// same as `squelch`.
    pub(crate) fn filter(
        &self,
        add: bool,
        kind: u32,
    ) -> Option<(String, Option<(Squelches, Kinds)>)> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        Some(match session.filter.change(add, kind) {
            Ok(text) => (text, Some((session.squelches.clone(), session.filter))),
            Err(text) => (text, None),
        })
    }

    /// Set whether the player is away. Returns whether it's still theirs to
    /// set.
    pub(crate) fn set_afk(&self, afk: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session.map(|session| session.afk = afk).is_some()
    }

    /// Set what others are told while the player is away, or `None` for
    /// the default. Returns whether it's still theirs to set.
    pub(crate) fn set_afk_message(&self, message: Option<String>) -> Result<bool, MessageTooLong> {
        let length = message
            .as_ref()
            .map_or(0, |message| message.chars().count());
        if length > MAX_MESSAGE_LENGTH {
            return Err(MessageTooLong);
        }
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        Ok(session
            .map(|session| session.afk_message = message)
            .is_some())
    }

    /// Change which chat channels the player doesn't listen to. Returns the
    /// new set, if it's still theirs to change.
    pub(crate) fn mute_channels(
        &self,
        change: impl FnOnce(&mut BTreeSet<u32>),
    ) -> Option<BTreeSet<u32>> {
        let mut state = self.world()?;
        let channels = &mut state.sessions.get_mut(&self.character)?.muted_channels;
        change(channels);
        Some(channels.clone())
    }

    /// Say something to everyone here, this character included. Someone with a
    /// lot of events waiting misses it, and so does anyone who squelched this
    /// character or doesn't listen to the channel.
    pub(crate) fn speak(&self, kind: SpeechKind, text: String) -> Result<(), MessageTooLong> {
        if text.chars().count() > MAX_MESSAGE_LENGTH {
            return Err(MessageTooLong);
        }
        if text.trim().is_empty() {
            return Ok(());
        }
        if let Some(state) = self.world()
            && let Some(speaker) = state.sessions.get(&self.character)
        {
            let speech = Arc::new(Speech {
                kind,
                speaker_id: self.character,
                speaker: speaker.avatar.name.clone(),
                text,
            });
            for session in state.sessions.values() {
                if session.listens(speaker.person(), kind) {
                    session.chat(News::Heard(speech.clone()));
                }
            }
        }
        Ok(())
    }

    /// Send a private message to the character called `target`, in any case.
    /// Returns who got it, or `None` if there was nothing to send.
    pub(crate) fn tell(&self, target: &str, text: String) -> Result<Option<Sent>, TellError> {
        if text.chars().count() > MAX_MESSAGE_LENGTH {
            return Err(TellError::TooLong);
        }
        if text.trim().is_empty() {
            return Ok(None);
        }
        let Some(state) = self.world() else {
            return Ok(None);
        };
        let Some(sender) = state.sessions.get(&self.character) else {
            return Ok(None);
        };
        let target = target.trim();
        let recipient = state
            .sessions
            .values()
            .find(|session| session.avatar.name.eq_ignore_ascii_case(target))
            .ok_or(TellError::Unavailable)?;
        if recipient.blocks(sender.person(), squelch::TELL) {
            return Err(TellError::Blocked(recipient.avatar.name.clone()));
        }
        let tell = News::Told(Tell {
            sender_id: self.character,
            sender: sender.avatar.name.clone(),
            text,
        });
        if !recipient.chat(tell) {
            return Err(TellError::Unavailable);
        }
        let message = recipient.afk_message.as_deref();
        Ok(Some(Sent {
            recipient: recipient.avatar.name.clone(),
            afk_message: recipient
                .afk
                .then(|| message.unwrap_or(DEFAULT_AFK_MESSAGE).to_string()),
        }))
    }

    /// Change what others see of this character.
    pub(crate) fn update(&self, fellow: Fellow) {
        if let Some(mut state) = self.world() {
            state.fellowships.enter(fellow);
        }
    }

    /// What changed since the last time in whom this character sees.
    pub(crate) fn look(&mut self) -> Vec<Sighting> {
        let mut state = self.world.lock();
        let Some(session) = state
            .sessions
            .get_mut(&self.character)
            .filter(|session| session.token == self.token)
        else {
            return Vec::new();
        };
        session.has_players_news = false;
        let mut sightings = Vec::new();
        // Someone who came back has another token, and is a new object.
        self.seen.retain(|id, token| {
            let stayed = state.sessions.get(id).is_some_and(|s| s.token == *token);
            if !stayed {
                sightings.push(Sighting::Left(*id));
            }
            stayed
        });
        let mut arrivals: Vec<&Session> = state
            .sessions
            .iter()
            .filter(|(id, _)| **id != self.character && !self.seen.contains_key(id))
            .map(|(_, session)| session)
            .collect();
        arrivals.sort_by_key(|session| session.token);
        for session in arrivals {
            self.seen.insert(session.avatar.id, session.token);
            sightings.push(Sighting::Appeared(session.avatar.clone()));
        }
        sightings
    }

    /// Wait for the next event. It's safe to cancel this. Returns `None` if
    /// another connection plays this character now.
    pub(crate) async fn next(&mut self) -> Option<News> {
        self.mailbox.recv().await
    }

    /// The next event, if there already is one.
    pub(crate) fn try_next(&mut self) -> Option<News> {
        if let Ok(event) = self.mailbox.try_recv() {
            return Some(event);
        }
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
            && std::mem::take(&mut session.behind)
        {
            session.tell_about_players();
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

    fn fellow(id: u32) -> Fellow {
        Fellow::new(id, &format!("Player {id}"), &CharacterStats::new())
    }

    fn enter(world: &Arc<World>, fellow: Fellow, setup_id: u32) -> Presence {
        world.enter(fellow, setup_id, String::new(), CharacterStats::new())
    }

    fn online(world: &World) -> usize {
        world.lock().sessions.len()
    }

    #[test]
    fn dropping_a_replaced_presence_changes_nothing() {
        let world = Arc::new(World::new());
        let old = enter(&world, fellow(1), 0);
        let new = enter(&world, fellow(1), 0);
        drop(old);
        assert_eq!(online(&world), 1);
        drop(new);
        assert_eq!(online(&world), 0);
    }

    fn names(sightings: &[Sighting]) -> Vec<String> {
        let name = |sighting: &Sighting| match sighting {
            Sighting::Appeared(avatar) => format!("+{}", avatar.id),
            Sighting::Left(id) => format!("-{id}"),
        };
        sightings.iter().map(name).collect()
    }

    #[test]
    fn a_crowd_takes_one_event_and_nobody_is_missed() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        assert_eq!(watcher.try_next(), None);
        let crowd = MAILBOX_SIZE as u32 * 2;
        let mut others: Vec<Presence> = (2..2 + crowd)
            .map(|id| enter(&world, fellow(id), 0))
            .collect();
        others.truncate(3); // The others leave before anyone looks
        assert_eq!(watcher.try_next(), Some(News::Players));
        assert_eq!(names(&watcher.look()), ["+2", "+3", "+4"]);
        assert_eq!(watcher.try_next(), None);

        others.remove(1);
        assert_eq!(watcher.try_next(), Some(News::Players));
        assert_eq!(names(&watcher.look()), ["-3"]);
    }

    #[test]
    fn a_full_mailbox_does_not_hide_players() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        for _ in 0..MAILBOX_SIZE {
            watcher.act(0.0, Action::SetOpen(true)); // An error, without a fellowship
        }
        let _other = enter(&world, fellow(2), 0);
        let mut news = Vec::new();
        while let Some(event) = watcher.try_next() {
            news.push(event);
        }
        assert!(news.contains(&News::Players), "{news:?}");
        assert_eq!(names(&watcher.look()), ["+2"]);
    }

    #[test]
    fn a_tell_that_does_not_arrive_is_reported() {
        let world = Arc::new(World::new());
        let mut listener = enter(&world, fellow(1), 0);
        let sender = enter(&world, fellow(2), 0);
        let tell = || sender.tell("player 1", "Psst".into());
        assert_eq!(listener.try_next(), Some(News::Players));
        for _ in 0..RESERVED {
            assert!(matches!(tell(), Ok(Some(_))));
        }
        assert_eq!(tell(), Err(TellError::Unavailable));
        let told = std::iter::from_fn(|| listener.try_next()).count();
        assert_eq!(told, RESERVED);
        assert!(tell().is_ok(), "there's room again");
    }

    #[test]
    fn a_flood_of_chat_leaves_room_for_other_events() {
        let world = Arc::new(World::new());
        let mut listener = enter(&world, fellow(1), 0);
        let speaker = enter(&world, fellow(2), 0);
        for _ in 0..MAILBOX_SIZE * 2 {
            speaker.speak(SpeechKind::Talk, "Spam".into()).unwrap();
        }
        speaker.act(
            0.0,
            Action::Create {
                name: "F".into(),
                share_xp: true,
            },
        );
        speaker.act(0.0, Action::Recruit { target: 1 });
        let news: Vec<News> = std::iter::from_fn(|| listener.try_next()).collect();
        let heard = news.iter().filter(|news| matches!(news, News::Heard(_)));
        assert!((1..=RESERVED).contains(&heard.count()));
        assert!(
            matches!(news.last(), Some(News::Fellowship(Event::Invite { .. }))),
            "{news:?}"
        );
        assert!(!world.lock().sessions[&1].behind);
    }

    #[test]
    fn a_replaced_character_is_a_new_object() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        let mut old = enter(&world, fellow(2), 0);
        assert_eq!(names(&watcher.look()), ["+2"]);
        let mut new = enter(&world, fellow(2), 0);
        assert_eq!(names(&watcher.look()), ["-2", "+2"]);
        assert_eq!(names(&old.look()), [""; 0]);
        assert_eq!(names(&new.look()), ["+1"]);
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
        let _presence = enter(&world, fellow(1), 0);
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
            let mut presence = enter(&world, fellow(id), 0);
            let mut joined = 0;
            for step in 0..3000 {
                let now = f64::from(step);
                while let Some(event) = presence.try_next() {
                    if let News::Fellowship(Event::Invite { context, .. }) = event {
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
                        presence = enter(&world, fellow(id), 0);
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
