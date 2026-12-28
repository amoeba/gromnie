//! Allegiances in the world: storing the oaths, and telling the players.
//!
//! The store is what counts. The world has a copy of all oaths, which only
//! changes after the store did. One lock covers both steps, so changes happen
//! one after the other, and each is checked against the result of the last. If
//! the store fails, nobody knows what it did, so the copy is loaded again
//! before anything else changes.
//!
//! The same goes for the charters. When an oath changes, some of them have to
//! change too, which is another step. No oath changes before that's done, even
//! if the world ends in between, because loading everything does it too.

use std::ops::{Deref, DerefMut};

use tokio::sync::MutexGuard;

use super::{News, Presence, Session, SpeechKind, State, World};
use crate::allegiance::{Affected, Event, Options, Outbox, Plan, Profile};
use crate::charter::{NO_AUTHORITY, Order, SENESCHAL};
use crate::squelch;
use crate::store::{CharacterKey, MemberRecord, Oath, Store, StoreError};

/// What the client has to know about its player's allegiance.
#[derive(Debug, PartialEq)]
pub(crate) struct Standing {
    /// `None` without an allegiance.
    pub(crate) profile: Option<Profile>,
    /// Whether the player listens to allegiance chat.
    pub(crate) listens: bool,
}

const TOO_OFTEN: &str = "You can't do that so often. Try again later.";
const NOT_SAVED: &str = "Couldn't save that. Try again later.";
const NOT_RELATED: &str = "That player isn't your patron or vassal.";

/// The turn to change oaths. Its value is whether the world knows the current
/// ones: set it to `false` until both the store and the world have a change. If
/// it still is when the turn ends, for any reason, clients aren't told anything
/// from the world's copy until it's loaded again.
struct Turn<'a> {
    world: &'a World,
    known: MutexGuard<'a, bool>,
}

impl Deref for Turn<'_> {
    type Target = bool;

    fn deref(&self) -> &bool {
        &self.known
    }
}

impl DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut bool {
        &mut self.known
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.world.lock().doubts_oaths = !*self.known;
    }
}

impl World {
    async fn turn(&self) -> Turn<'_> {
        let known = self.oaths_known.lock().await;
        Turn { world: self, known }
    }

    /// Wait for the turn to change oaths, and make sure that the world knows
    /// the current ones.
    async fn oaths(&self, store: &dyn Store) -> Result<Turn<'_>, StoreError> {
        let mut known = self.turn().await;
        if !*known {
            let members = store.allegiance_members().await?;
            let charters = store.allegiance_charters().await?;
            self.lock().allegiances.load(members, charters);
            self.prune_charters(store).await?;
            let mut state = self.lock();
            state.doubts_oaths = false;
            let everyone = state.sessions.keys().copied().collect();
            state.tell_affected(&everyone);
            *known = true;
        }
        Ok(known)
    }

    /// Make the charters agree with the oaths, here and in the store.
    async fn prune_charters(&self, store: &dyn Store) -> Result<(), StoreError> {
        let changed = self.lock().allegiances.prune();
        for (monarch, charter) in changed {
            if !store.change_allegiance(monarch, &charter, &[]).await? {
                return Err(StoreError::new("couldn't change a charter"));
            }
        }
        Ok(())
    }

    /// Load the oaths unless the world knows them already. While someone changes them, it
    /// still knows the old ones, so this doesn't wait for that: the store may take long.
    /// Everyone in the world who's affected is told about the change later.
    pub(crate) async fn load_oaths(&self, store: &dyn Store) -> Result<(), StoreError> {
        if !self.lock().doubts_oaths {
            return Ok(());
        }
        self.oaths(store).await.map(|_| ())
    }

    /// The character's rank, or 0 without an allegiance or while nobody knows.
    pub(crate) fn rank_of(&self, character: u32) -> u32 {
        let state = self.lock();
        if state.doubts_oaths {
            return 0;
        }
        state.allegiances.rank_of(character)
    }

    /// Remove the deleted characters whose time has come, also from their
    /// allegiances. While someone changes oaths, that waits for the next time: the store may
    /// take long, and nobody can log in before this is done. Someone who loads them is worth
    /// waiting for, as nobody can enter the world without them.
    pub(crate) async fn remove_deleted(
        &self,
        store: &dyn Store,
        now: f64,
    ) -> Result<(), StoreError> {
        let loading = self.lock().doubts_oaths;
        let mut known = match self.oaths_known.try_lock() {
            Ok(known) => Turn { world: self, known },
            Err(_) if loading => self.turn().await,
            Err(_) => return self.refresh_homes(store, now).await,
        };
        let before = std::mem::take(&mut *known);
        let removed = store.remove_deleted(now).await;
        let removed = removed.inspect_err(|_| self.doubt_homes())?;
        self.forget_owners(&removed);
        // Otherwise, the next one to need the oaths loads them without these.
        if !removed.is_empty() && before {
            self.lock().remove_members(&removed);
            self.prune_charters(store).await?;
        }
        *known = before;
        self.refresh_homes(store, now).await
    }
}

impl State {
    pub(super) fn deliver_allegiance(&mut self, outbox: Outbox) {
        for (character, event) in outbox {
            let Some(session) = self.sessions.get_mut(&character) else {
                continue;
            };
            if event == Event::Changed {
                if session.has_allegiance_news {
                    continue;
                }
                session.has_allegiance_news = true;
            }
            let changed = event == Event::Changed;
            if let Event::Login { .. } = event {
                // Nothing depends on this, so it's only worth as much as chat.
                session.chat(News::Allegiance(event));
            } else if session.mailbox.try_send(News::Allegiance(event)).is_err() {
                session.has_allegiance_news &= !changed;
                session.behind = true;
            }
        }
    }

    /// Give a client that missed something what it has to know.
    pub(super) fn resend_allegiance(&mut self, character: u32) {
        let mut outbox = vec![(character, Event::Changed)];
        if let Some((context, vassal)) = self.allegiances.pending(character) {
            let name = self.name_of(vassal);
            outbox.push((character, Event::Offer { context, name }));
        }
        self.deliver_allegiance(outbox);
    }

    fn name_of(&self, character: u32) -> String {
        let session = self.sessions.get(&character);
        session.map_or_else(String::new, |session| session.avatar.name.clone())
    }

    /// These characters don't exist anymore.
    fn remove_members(&mut self, removed: &[u32]) {
        for character in removed {
            let affected = self.allegiances.remove(*character);
            self.tell_affected(&affected);
        }
    }

    /// The store has this oath now.
    fn swear(&mut self, vassal: MemberRecord, patron: MemberRecord, oath: Oath) {
        let to_vassal = format!("{} has accepted your oath of Allegiance!", patron.name);
        let to_patron = format!("{} has sworn Allegiance to you.", vassal.name);
        self.deliver_allegiance(vec![
            (vassal.id, Event::Text(to_vassal)),
            (patron.id, Event::Text(to_patron)),
        ]);
        let affected = self.allegiances.swear(vassal, patron, oath);
        self.tell_affected(&affected);
    }

    /// The store has done what's in the plan, if that `changes` anything.
    fn follow(&mut self, plan: Plan, changes: bool) {
        let affected = changes.then(|| self.allegiances.follow(&plan));
        self.deliver_allegiance(plan.outbox);
        self.tell_affected(&affected.unwrap_or_default());
    }

    fn tell_affected(&mut self, affected: &Affected) {
        let online = self.sessions.keys().copied();
        let told = online.filter(|id| self.allegiances.is_affected(*id, affected));
        let outbox = told.map(|id| (id, Event::Changed)).collect();
        self.deliver_allegiance(outbox);
    }

    /// Tell those who can see this character's place in the allegiance that it
    /// came or went.
    fn tell_relatives(&mut self, character: u32, online: bool) {
        // They may not be relatives. Everyone is told once that's clear.
        if self.doubts_oaths {
            return;
        }
        let mut outbox = Vec::new();
        for (id, session) in &self.sessions {
            if *id != character && self.allegiances.sees(*id, character) {
                outbox.push((*id, Event::Changed));
                if session.allegiance_options.show_logins {
                    let member = character;
                    outbox.push((*id, Event::Login { member, online }));
                }
            }
        }
        self.deliver_allegiance(outbox);
    }

    pub(super) fn enter_allegiance(&mut self, character: u32, name: &str, level: u32) {
        self.allegiances.update(character, name, level);
        self.tell_relatives(character, true);
    }

    /// `name` is the one of `character`, which isn't in the world anymore.
    pub(super) fn leave_allegiance(&mut self, character: u32, name: &str) {
        for (patron, vassal, context) in self.allegiances.leave(character) {
            let text = format!("{name} did not respond to your offer of allegiance.");
            self.deliver_allegiance(vec![
                (patron, Event::OfferDone { context }),
                (vassal, Event::OfferDone { context }),
                (vassal, Event::Text(text)),
            ]);
        }
        self.tell_relatives(character, false);
    }

    /// End the offers that nobody answered in time, and tell the players.
    pub(super) fn expire_offers(&mut self, now: f64) {
        for (patron, vassal, context) in self.allegiances.expire(now) {
            let to_patron = format!(
                "You waited too long to confirm the allegiance that {} offered to you.",
                self.name_of(vassal)
            );
            let to_vassal = format!(
                "{} did not respond to your offer of allegiance.",
                self.name_of(patron)
            );
            self.deliver_allegiance(vec![
                (patron, Event::OfferDone { context }),
                (patron, Event::Text(to_patron)),
                (vassal, Event::OfferDone { context }),
                (vassal, Event::Text(to_vassal)),
            ]);
        }
    }

    /// Whether `listener` can hear `speaker` say this kind of thing.
    pub(super) fn reaches(&self, speaker: u32, kind: SpeechKind, listener: u32) -> bool {
        let is_gagged = |id| self.allegiances.is_gagged(id);
        let is_booted = |id| self.allegiances.is_booted_from_chat(id);
        match kind {
            SpeechKind::Allegiance(_) | SpeechKind::Kin(_)
                if is_gagged(speaker) || is_gagged(listener) =>
            {
                false
            }
            SpeechKind::Allegiance(_) if is_booted(speaker) || is_booted(listener) => false,
            SpeechKind::Allegiance(room) => {
                let room_of = |id| self.allegiances.room_of(id);
                let session = self.sessions.get(&speaker);
                // Who isn't in the room can't talk there either.
                let is_in = session.is_some_and(|s| !s.allegiance_options.mute_chat);
                room != 0 && is_in && room_of(speaker) == room && room_of(listener) == room
            }
            SpeechKind::Kin(kin) => {
                self.allegiances.has_kin(speaker, kin)
                    && (speaker == listener || self.allegiances.is_kin(speaker, kin, listener))
            }
            SpeechKind::Channel(_) => true,
            // This needs their roles. See `Presence::tell_staff`.
            SpeechKind::Staff(_) => false,
            SpeechKind::Talk | SpeechKind::Emote | SpeechKind::SoulEmote => {
                match (self.sessions.get(&speaker), self.sessions.get(&listener)) {
                    (Some(speaker), Some(listener)) => listener.is_near(speaker),
                    _ => false,
                }
            }
        }
    }

    /// Whether `vassal` can swear to `patron`, who are both here. Returns their
    /// records, or what to tell the vassal.
    fn check_oath(
        &self,
        now: f64,
        vassal: u32,
        patron: u32,
    ) -> Result<(MemberRecord, MemberRecord), String> {
        let unavailable = || "That player isn't available.".to_string();
        let from = self.sessions.get(&vassal).ok_or_else(unavailable)?;
        let to = self.sessions.get(&patron).ok_or_else(unavailable)?;
        let name = &to.avatar.name;
        self.allegiances.check_oath(vassal, patron, name)?;
        if from.account == to.account {
            return Err("You can't swear allegiance to a character on your own account.".into());
        }
        let record = |session: &Session| MemberRecord {
            merits: session.details.merits(Some(now)),
            ..session.member.clone()
        };
        Ok((record(from), record(to)))
    }

    fn offer_oath(&mut self, now: f64, vassal: u32, patron: u32) -> Result<(), String> {
        self.check_oath(now, vassal, patron)?;
        let (Some(from), Some(to)) = (self.sessions.get(&vassal), self.sessions.get(&patron))
        else {
            return Ok(());
        };
        let name = &to.avatar.name;
        if !from.body.position().can_reach(to.body.position()) {
            return Err(format!("You have to be closer to {name}."));
        }
        // This doesn't say whether it's because of a squelch.
        if to.allegiance_options.ignore_offers || to.blocks(from.person(), squelch::ALLEGIANCE) {
            return Err(format!("{name} isn't accepting offers."));
        }
        let account = &from.account;
        self.allegiances
            .check_offer(now, vassal, account, patron, name)?;
        if !self.offers.allow(now, account) {
            return Err(TOO_OFTEN.into());
        }
        self.allegiances.check_charter(vassal, account, patron)?;
        let context = self.allegiances.offer(now, vassal, account, patron);
        let name = from.avatar.name.clone();
        self.deliver_allegiance(vec![(patron, Event::Offer { context, name })]);
        Ok(())
    }

    /// `patron` answered. Returns both if there's an oath to store now.
    fn answer_offer(
        &mut self,
        now: f64,
        patron: u32,
        context: u32,
        accept: bool,
    ) -> Option<(MemberRecord, MemberRecord)> {
        let vassal = self.allegiances.answer(now, patron, context, accept)?;
        self.deliver_allegiance(vec![
            (patron, Event::OfferDone { context }),
            (vassal, Event::OfferDone { context }),
        ]);
        if !accept {
            let name = self.name_of(patron);
            let text = format!("{name} has declined your offer of allegiance.");
            self.deliver_allegiance(vec![(vassal, Event::Text(text))]);
            return None;
        }
        // A lot can have changed since the offer.
        let allowed = self.check_oath(now, vassal, patron).and_then(|both| {
            let account = &both.0.account;
            self.allegiances.check_charter(vassal, account, patron)?;
            Ok(both)
        });
        match allowed {
            Ok(both) => Some(both),
            Err(text) => {
                let name = self.name_of(vassal);
                let to_patron = format!("{name} can't swear allegiance to you anymore.");
                self.deliver_allegiance(vec![
                    (vassal, Event::Text(text)),
                    (patron, Event::Text(to_patron)),
                ]);
                None
            }
        }
    }
}

impl Presence {
    fn tell_self(&self, text: &str) {
        if let Some(mut state) = self.world() {
            state.deliver_allegiance(vec![(self.character, Event::Text(text.into()))]);
        }
    }

    /// Tell the player that the oaths couldn't be loaded or changed.
    fn blame_store(&self, err: StoreError) -> StoreError {
        self.tell_self(NOT_SAVED);
        err
    }

    /// Ask `patron` whether this character may swear allegiance to them.
    pub(crate) async fn offer_oath(
        &self,
        store: &dyn Store,
        now: f64,
        patron: u32,
    ) -> Result<(), StoreError> {
        let loaded = self.world.load_oaths(store).await;
        loaded.map_err(|err| self.blame_store(err))?;
        if let Some(mut state) = self.world() {
            state.expire_offers(now);
            if let Err(text) = state.offer_oath(now, self.character, patron) {
                state.deliver_allegiance(vec![(self.character, Event::Text(text))]);
            }
        }
        Ok(())
    }

    /// Accept or decline the oath that someone offered to this character.
    pub(crate) async fn answer_offer(
        &self,
        store: &dyn Store,
        now: f64,
        context: u32,
        accept: bool,
    ) -> Result<(), StoreError> {
        let known = self.world.oaths(store).await;
        let mut known = known.map_err(|err| self.blame_store(err))?;
        let agreed = self.world().and_then(|mut state| {
            state.expire_offers(now);
            state.answer_offer(now, self.character, context, accept)
        });
        let Some((vassal, patron)) = agreed else {
            return Ok(());
        };
        *known = false;
        let mut oath = Oath {
            patron: patron.id,
            sworn_at: now,
            played_at: vassal.merits.played,
            passes_up: vassal.level <= patron.level,
            passed_up: 0,
        };
        let stored = store.swear(vassal.id, oath).await;
        if let Ok(Some(passed_up)) = stored {
            oath.passed_up = passed_up;
        } else {
            let ids = [vassal.id, patron.id];
            let texts = ids.map(|id| (id, Event::Text(NOT_SAVED.into())));
            self.world.lock().deliver_allegiance(texts.into());
            return stored.map(|_| ());
        }
        self.world.lock().swear(vassal, patron, oath);
        self.world.prune_charters(store).await?;
        *known = true;
        Ok(())
    }

    /// End the oath between this character and its patron or vassal `other`,
    /// who doesn't have to be in the world.
    pub(crate) async fn break_oath(&self, store: &dyn Store, other: u32) -> Result<(), StoreError> {
        let known = self.world.oaths(store).await;
        let mut known = known.map_err(|err| self.blame_store(err))?;
        let own = self.world().map(|state| {
            let oath = state.allegiances.vassal_between(self.character, other);
            let name = |id| state.allegiances.name_of(id).to_string();
            oath.map(|oath| (oath, name(self.character), name(other)))
        });
        let Some(((vassal, patron), own_name, other_name)) = own.flatten() else {
            self.tell_self(NOT_RELATED);
            return Ok(());
        };
        *known = false;
        let stored = store.break_oath(vassal, patron).await;
        if !matches!(stored, Ok(true)) {
            self.tell_self(NOT_SAVED);
            return stored.map(|_| ());
        }
        {
            let mut state = self.world.lock();
            let to_other = format!("{own_name} has broken their Allegiance to you!");
            let to_self = format!("You have broken your Allegiance to {other_name}!");
            state.deliver_allegiance(vec![
                (self.character, Event::Text(to_self)),
                (other, Event::Text(to_other)),
            ]);
            let affected = state.allegiances.break_oath(vassal);
            state.tell_affected(&affected);
        }
        self.world.prune_charters(store).await?;
        *known = true;
        Ok(())
    }

    /// Ask for something about the allegiance, or change how it's run. The
    /// player is told how that went.
    pub(crate) async fn order(
        &self,
        store: &dyn Store,
        now: f64,
        order: &Order,
    ) -> Result<(), StoreError> {
        if !self.may_look_up(now) {
            self.tell_self(TOO_OFTEN);
            return Ok(());
        }
        let known = self.world.oaths(store).await;
        let mut known = known.map_err(|err| self.blame_store(err))?;
        // Only those with the authority get to look for other players.
        let allowed = self.world();
        let allowed = allowed.map(|state| state.allegiances.authorize(self.character, order));
        if let Some(Err(text)) = allowed {
            self.tell_self(&text);
            return Ok(());
        }
        let stranger = match order.stranger() {
            Some(name) => store.find_character(CharacterKey::Name(name)).await,
            None => Ok(None),
        };
        let stranger = stranger.map_err(|err| self.blame_store(err))?;
        let plan = self.world().map(|mut state| {
            state.expire_offers(now);
            let allegiances = &state.allegiances;
            let plan = allegiances.plan(now, self.character, order, stranger.as_ref())?;
            let changes = allegiances.changes(&plan);
            if changes {
                let account = state.sessions.get(&self.character);
                let account = account.map_or_else(String::new, |s| s.account.clone());
                if !state.orders.allow(now, &account) {
                    return Err(TOO_OFTEN.to_string());
                }
            }
            Ok((plan, changes))
        });
        let (plan, changes) = match plan {
            None => return Ok(()),
            Some(Err(text)) => {
                self.tell_self(&text);
                return Ok(());
            }
            Some(Ok(plan)) => plan,
        };
        if changes {
            *known = false;
            let stored = store.change_allegiance(plan.monarch, &plan.charter, &plan.ended);
            let stored = stored.await;
            if !matches!(stored, Ok(true)) {
                self.tell_self(NOT_SAVED);
                return stored.map(|_| ());
            }
        }
        self.world.lock().follow(plan, changes);
        if changes {
            self.world.prune_charters(store).await?;
            *known = true;
        }
        Ok(())
    }

    /// The message of the day of this character's allegiance.
    pub(crate) fn motd(&self) -> Option<String> {
        self.world()?.allegiances.charter_of(self.character)?.motd()
    }

    /// Whether this player may ask for something about the allegiance, or did so
    /// too often lately. If they may, this counts as once.
    pub(crate) fn may_look_up(&self, now: f64) -> bool {
        self.world().is_some_and(|mut state| {
            let account = state.sessions.get(&self.character);
            let account = account.map(|session| session.account.clone());
            account.is_some_and(|account| state.lookups.allow(now, &account))
        })
    }

    /// Whether what this character sees of its allegiance changed since the last
    /// time that it looked.
    pub(crate) fn has_allegiance_news(&self) -> bool {
        let mut state = self.world();
        let doubts = state.as_ref().is_some_and(|state| state.doubts_oaths);
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session.is_some_and(|session| {
            // There will be other news once that's clear.
            session.has_allegiance_news &= !doubts;
            session.has_allegiance_news
        })
    }

    /// What this character sees of its allegiance now.
    pub(crate) fn standing(&self, now: f64) -> Option<Standing> {
        let mut state = self.world()?;
        state.refresh_merits(now, self.character);
        let session = state.sessions.get_mut(&self.character)?;
        session.has_allegiance_news = false;
        let mutes = session.allegiance_options.mute_chat;
        let listens = !mutes && !state.allegiances.is_booted_from_chat(self.character);
        let is_online = |id| state.sessions.contains_key(&id);
        let profile = state.allegiances.profile(self.character, is_online);
        Some(Standing { profile, listens })
    }

    /// Look up a member of the allegiance that this character helps to lead.
    /// Returns its ID and what it sees, or what to say instead.
    pub(crate) async fn look_up(
        &self,
        store: &dyn Store,
        now: f64,
        name: &str,
    ) -> Result<Result<(u32, Profile), &'static str>, StoreError> {
        if !self.may_look_up(now) {
            return Ok(Err(TOO_OFTEN));
        }
        self.world.load_oaths(store).await?;
        Ok(self.find(now, name))
    }

    fn find(&self, now: f64, name: &str) -> Result<(u32, Profile), &'static str> {
        const NOBODY: &str = "That player isn't in your allegiance.";
        let mut state = self.world().ok_or(NOBODY)?;
        if state.allegiances.level_of(self.character) < SENESCHAL {
            return Err(NO_AUTHORITY);
        }
        let monarch = state.allegiances.monarch_of(self.character);
        let found = monarch.and_then(|m| state.allegiances.find(m, name.trim()));
        let found = found.ok_or(NOBODY)?;
        state.refresh_merits(now, found);
        let is_online = |id| state.sessions.contains_key(&id);
        let profile = state.allegiances.profile(found, is_online);
        Ok((found, profile.ok_or(NOBODY)?))
    }

    pub(crate) fn is_booted_from_chat(&self) -> bool {
        self.world()
            .is_some_and(|state| state.allegiances.is_booted_from_chat(self.character))
    }

    /// Change what the player chose about allegiances. Returns the new choice,
    /// if it's still theirs to change.
    pub(crate) fn choose(&self, change: impl FnOnce(&mut Options)) -> Option<Options> {
        let mut state = self.world()?;
        let options = &mut state.sessions.get_mut(&self.character)?.allegiance_options;
        change(options);
        Some(*options)
    }

    /// Whether this character can say this kind of thing at all.
    pub(crate) fn can_speak(&self, kind: SpeechKind) -> bool {
        self.world()
            .is_some_and(|state| state.reaches(self.character, kind, self.character))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::store::{AddCharacter, MemoryStore};

    async fn enter(world: &Arc<World>, store: &MemoryStore, account: &str) -> (u32, Presence) {
        let setup = CharacterSetup::default();
        store.create_account(account, "pw", 0.0).await.unwrap();
        let added = store.add_character(account, account, setup, 0.0).await;
        let Ok(AddCharacter::Added(id)) = added else {
            panic!("couldn't add {account}: {added:?}");
        };
        world.load_oaths(store).await.unwrap();
        (id, enter_again(world, id, account))
    }

    fn enter_again(world: &Arc<World>, id: u32, account: &str) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, account, &stats);
        world.enter(
            0.0,
            fellow,
            CharacterSetup::default(),
            account.into(),
            stats,
            crate::store::Played::default(),
        )
    }

    fn offers(presence: &mut Presence) -> Vec<u32> {
        let news = std::iter::from_fn(|| presence.try_next());
        news.filter_map(|news| match news {
            News::Allegiance(Event::Offer { context, .. }) => Some(context),
            _ => None,
        })
        .collect()
    }

    #[tokio::test]
    async fn a_full_mailbox_does_not_hide_an_offer() {
        let world = Arc::new(World::new());
        let store = MemoryStore::new();
        let (_, vassal) = enter(&world, &store, "a").await;
        let (id, mut patron) = enter(&world, &store, "b").await;
        while patron.try_next().is_some() {}
        for _ in 0..100 {
            patron.tell_self("Something");
        }
        vassal.offer_oath(&store, 0.0, id).await.unwrap();
        assert_eq!(offers(&mut patron).len(), 1);
        assert!(offers(&mut patron).is_empty());
    }

    /// The one who reloads the oaths may keep the turn for long afterwards. Until
    /// then, nobody may miss the news.
    #[tokio::test]
    async fn news_count_as_soon_as_the_oaths_are_loaded() {
        let world = Arc::new(World::new());
        let store = MemoryStore::new();
        let (id, vassal) = enter(&world, &store, "a").await;
        let (patron_id, patron) = enter(&world, &store, "b").await;
        let oath = Oath {
            patron: patron_id,
            sworn_at: 0.0,
            played_at: 0,
            passes_up: true,
            passed_up: 0,
        };
        assert_eq!(store.swear(id, oath).await.unwrap(), Some(0));
        *world.turn().await = false;
        assert!(world.lock().doubts_oaths);
        let turn = world.oaths(&store).await.unwrap();
        assert!(vassal.has_allegiance_news() && patron.has_allegiance_news());
        drop(turn);
        assert!(patron.has_allegiance_news());
    }

    #[tokio::test]
    async fn many_changes_take_one_event() {
        let world = Arc::new(World::new());
        let store = MemoryStore::new();
        let (_, vassal) = enter(&world, &store, "a").await;
        let (id, mut patron) = enter(&world, &store, "b").await;
        for round in 0..50 {
            let now = f64::from(round) * 100.0;
            vassal.offer_oath(&store, now, id).await.unwrap();
            let context = world.lock().allegiances.pending(id).unwrap().0;
            let answered = patron.answer_offer(&store, now, context, true).await;
            answered.unwrap();
            vassal.break_oath(&store, id).await.unwrap();
        }
        let news: Vec<News> = std::iter::from_fn(|| patron.try_next()).collect();
        let changes = news
            .iter()
            .filter(|news| matches!(news, News::Allegiance(Event::Changed)));
        assert!(changes.count() <= 2, "one more for what was lost");
        assert_eq!(patron.standing(0.0).unwrap().profile, None);
    }

    /// Everyone swears to and breaks with everyone, while logging in and out.
    /// In the end, the world and the store have to agree.
    #[tokio::test]
    async fn the_world_agrees_with_the_store() {
        let world = Arc::new(World::new());
        let store = MemoryStore::new();
        let mut players = Vec::new();
        for account in ["a", "b", "c", "d", "e", "f"] {
            let (id, presence) = enter(&world, &store, account).await;
            players.push((id, account, presence));
        }
        let (mut random, mut sworn, mut officers) = (1u64, 0, 0);
        let mut roll = |sides: usize| {
            random = random
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695);
            (random >> 33) as usize % sides
        };
        for step in 0..3000 {
            let now = f64::from(step) * 20.0;
            let (one, other) = (roll(6), roll(6));
            let target = players[other].0;
            match roll(12) {
                0..7 => {
                    let offered = players[one].2.offer_oath(&store, now, target).await;
                    offered.unwrap();
                    for context in offers(&mut players[other].2) {
                        let patron = &players[other].2;
                        patron
                            .answer_offer(&store, now, context, true)
                            .await
                            .unwrap();
                        sworn += 1;
                    }
                }
                7..9 => players[one].2.break_oath(&store, target).await.unwrap(),
                9 => {
                    let (id, account, _) = players[one];
                    players[one].2 = enter_again(&world, id, account);
                }
                _ => {
                    let name = players[other].1.to_string();
                    let order = match roll(6) {
                        0 => Order::Boot {
                            name,
                            account: true,
                        },
                        1 => Order::RemoveOfficer(name),
                        2 => Order::SetName(name),
                        _ => Order::SetOfficer {
                            name,
                            level: 1 + roll(3) as u32,
                        },
                    };
                    let presence = &players[one].2;
                    presence.order(&store, now, &order).await.unwrap();
                }
            }
            let mut fresh = crate::allegiance::Allegiances::default();
            let charters = store.allegiance_charters().await.unwrap();
            fresh.load(store.allegiance_members().await.unwrap(), charters);
            assert!(fresh.prune().is_empty(), "the store is behind");
            for (id, ..) in &players {
                let sorted = |allegiances: &crate::allegiance::Allegiances| {
                    let mut profile = allegiances.profile(*id, |_| true)?;
                    profile.listed.sort_by_key(|listed| listed.record.id);
                    Some(profile)
                };
                assert_eq!(sorted(&world.lock().allegiances), sorted(&fresh));
                let level = fresh.level_of(*id);
                assert_eq!(world.lock().allegiances.level_of(*id), level);
                officers += u32::from((1..=3).contains(&level));
            }
        }
        assert!(sworn > 100, "only {sworn} oaths");
        assert!(officers > 100, "only {officers} times an officer");
    }
}
