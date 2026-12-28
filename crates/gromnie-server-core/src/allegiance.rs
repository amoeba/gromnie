//! Allegiance rules: who can swear to whom, who is related to whom, and what
//! members see of each other.
//!
//! This is only the rules. Nothing here does I/O or reads the clock:
//! `crate::world` stores the oaths, and tells the players.
//!
//! An allegiance is a tree, with a monarch at the top. It exists as long as
//! there's an oath in it. Every member knows its monarch, so that who can hear
//! allegiance chat takes no walk through the tree; only changes to it do.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::charter::{Approved, CASTELLAN, Charter, MONARCH, NO_AUTHORITY, Order, SPEAKER};
use crate::examine::{self, Bond, Place};
use crate::passing_up::{self, Merits, Service};
use crate::store::{CharacterRecord, MemberRecord, Oath, PassedUp};

/// How many vassals a patron can have, as in retail.
pub(crate) const MAX_VASSALS: usize = 11;
/// How many levels of members there can be, the monarch included. Every change
/// goes through all of them.
pub(crate) const MAX_DEPTH: usize = 100;
const MAX_RANK: u32 = 10;
/// How long a patron has to answer an offer, in seconds, as in retail.
const OFFER_LIFETIME: f64 = 15.0;
/// How long the same account can't make an offer to a player who didn't accept
/// the last one, in seconds.
const COOLDOWN: f64 = 30.0;
/// Rooms for allegiance chat are numbered from here, by monarch. Those for
/// everyone have lower numbers.
const FIRST_ROOM: u32 = 0x1000;

/// What a player chose about allegiances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Doesn't want anyone to swear to them.
    pub(crate) ignore_offers: bool,
    /// Wants to know when relatives log in and out.
    pub(crate) show_logins: bool,
    /// Doesn't listen to allegiance chat.
    pub(crate) mute_chat: bool,
}

/// Something a player is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// What the player sees of the allegiance isn't the same anymore.
    Changed,
    /// Asks the player whether `name` may swear to them.
    Offer {
        context: u32,
        name: String,
    },
    /// That offer isn't pending anymore.
    OfferDone {
        context: u32,
    },
    Text(String),
    /// A relative logged in, or out.
    Login {
        member: u32,
        online: bool,
    },
    /// An officer turned off allegiance chat for the player.
    BootedFromChat,
}

/// The events of an operation, in order, and who gets them.
pub(crate) type Outbox = Vec<(u32, Event)>;

/// Relatives that a member can talk to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kin {
    Vassals,
    Patron,
    Monarch,
    /// The patron, and the patron's other vassals.
    CoVassals,
    /// Everyone in the allegiance. Only officers can talk to all of them.
    Everyone,
}

/// What it takes to follow an order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub(crate) monarch: u32,
    /// The charter as it has to be afterwards.
    pub(crate) charter: Charter,
    /// The vassals and patrons whose oaths end.
    pub(crate) ended: Vec<(u32, u32)>,
    /// What everyone is told once it's done. Without a change, that's only the
    /// answer to who gave the order.
    pub(crate) outbox: Outbox,
}

/// What a member sees of the allegiance.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Profile {
    pub(crate) rank: u32,
    pub(crate) members: u32,
    /// How many members are below this one.
    pub(crate) followers: u32,
    pub(crate) room: u32,
    /// The allegiance's name, or empty, and when it got one.
    pub(crate) name: String,
    pub(crate) named_at: f64,
    /// The monarch, the patron, the member and its vassals, without repeating
    /// anyone.
    pub(crate) listed: Vec<Listed>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) record: MemberRecord,
    /// Whom the client shows this member under, or 0 for the monarch.
    pub(crate) parent: u32,
    pub(crate) rank: u32,
    pub(crate) online: bool,
}

struct Member {
    record: MemberRecord,
    /// Longest-standing first.
    vassals: Vec<u32>,
    monarch: u32,
    rank: u32,
    followers: u32,
    /// How many levels there are from here down to the lowest follower.
    levels: usize,
}

impl Member {
    fn new(record: MemberRecord) -> Self {
        Self {
            monarch: record.id,
            record,
            vassals: Vec::new(),
            rank: 1,
            followers: 0,
            levels: 1,
        }
    }

    fn patron(&self) -> Option<u32> {
        self.record.oath.map(|oath| oath.patron)
    }
}

/// Everyone who may notice a change: these characters, and all members of the
/// allegiances with these monarchs.
pub(crate) type Affected = HashSet<u32>;

/// An offer that the patron hasn't answered yet.
struct Offer {
    context: u32,
    vassal: u32,
    /// The vassal's account.
    account: String,
    expires: f64,
}

/// Every allegiance, and the offers to swear.
#[derive(Default)]
pub(crate) struct Allegiances {
    members: HashMap<u32, Member>,
    /// By patron, so that a player has one at a time.
    offers: HashMap<u32, Offer>,
    next_context: u32,
    /// When an account can make a player another offer.
    cooldowns: HashMap<(String, u32), f64>,
    /// By monarch, or by character that isn't in an allegiance now.
    charters: HashMap<u32, Charter>,
    /// The time of the last call to `expire`.
    expired_at: f64,
}

impl Allegiances {
    /// The first offer's context is `context`.
    pub(crate) fn with_first_context(context: u32) -> Self {
        Self {
            next_context: context,
            ..Self::default()
        }
    }

    /// Replace all members and charters with these. Whoever is in a loop isn't
    /// in any allegiance. Call `prune` afterwards.
    pub(crate) fn load(&mut self, mut records: Vec<MemberRecord>, charters: Vec<(u32, Charter)>) {
        self.charters = charters.into_iter().collect();
        // The store can still have gags that ended here already.
        for charter in self.charters.values_mut() {
            charter.expire(self.expired_at);
        }
        let since = |record: &MemberRecord| record.oath.map_or(0.0, |oath| oath.sworn_at);
        records.sort_by(|a, b| since(a).total_cmp(&since(b)).then(a.id.cmp(&b.id)));
        let ids: Vec<u32> = records.iter().map(|record| record.id).collect();
        let members = records.into_iter().map(|r| (r.id, Member::new(r)));
        let mut members: HashMap<u32, Member> = members.collect();
        let mut monarchs = Vec::new();
        for id in ids {
            let patron = members.get(&id).and_then(Member::patron);
            match patron.and_then(|patron| members.get_mut(&patron)) {
                Some(patron) => patron.vassals.push(id),
                None => {
                    if let Some(member) = members.get_mut(&id) {
                        member.record.oath = None;
                        monarchs.push(id);
                    }
                }
            }
        }
        self.members = members;
        let mut reached = HashSet::new();
        for monarch in monarchs {
            let family = self.family(monarch);
            self.set_monarch(&family, monarch);
            // Whoever is further down comes later.
            for id in family.iter().rev() {
                self.count(*id);
            }
            reached.extend(family);
        }
        self.members.retain(|id, _| reached.contains(id));
        self.members
            .retain(|_, m| m.patron().is_some() || !m.vassals.is_empty());
        let members: Vec<u32> = self.members.keys().copied().collect();
        for member in members {
            self.catch_up(member);
        }
    }

    /// Update what's known about a member, if it's one.
    pub(crate) fn update(&mut self, id: u32, name: &str, level: u32) {
        if let Some(member) = self.members.get_mut(&id) {
            member.record.name = name.to_string();
            member.record.level = level;
        }
        self.catch_up(id);
    }

    /// Vassals of a higher level than their patron's don't pass up experience until the
    /// patron reaches that. In ACE, that's `AllegianceNode.OnLevelUp`.
    fn catch_up(&mut self, patron: u32) {
        let Some(patron) = self.members.get(&patron) else {
            return;
        };
        let level = patron.record.level;
        for vassal in patron.vassals.clone() {
            if let Some(vassal) = self.members.get_mut(&vassal)
                && vassal.record.level <= level
                && let Some(oath) = &mut vassal.record.oath
            {
                oath.passes_up = true;
            }
        }
    }

    /// Update what's known about passing up experience, if it's a member.
    pub(crate) fn set_merits(&mut self, id: u32, merits: Merits) {
        if let Some(member) = self.members.get_mut(&id) {
            member.record.merits = merits;
        }
    }

    /// This member has more experience waiting for it, or will once that's stored.
    pub(crate) fn wait(&mut self, id: u32, experience: u64) {
        if let Some(member) = self.members.get_mut(&id) {
            let more = u32::try_from(experience).unwrap_or(u32::MAX);
            member.record.waiting = member.record.waiting.saturating_add(more);
        }
    }

    /// This much of it doesn't wait anymore. The rest may still be on its way to the store.
    pub(crate) fn forget_waiting(&mut self, id: u32, experience: u64) {
        if let Some(member) = self.members.get_mut(&id) {
            let less = u32::try_from(experience).unwrap_or(u32::MAX);
            member.record.waiting = member.record.waiting.saturating_sub(less);
        }
    }

    /// How many seconds this member has been in the world in all.
    pub(crate) fn set_played(&mut self, id: u32, seconds: u32) {
        if let Some(member) = self.members.get_mut(&id) {
            member.record.merits.played = seconds;
        }
    }

    /// Everyone whose merits count when this member earns something.
    pub(crate) fn involved(&self, id: u32) -> Vec<u32> {
        let line: Vec<u32> = self.line(id).collect();
        let above = line.iter().skip(1).filter_map(|id| self.members.get(id));
        let vassals = above.flat_map(|patron| patron.vassals.iter().copied());
        line.iter().copied().chain(vassals).collect()
    }

    fn service(&self, vassal: u32, now: f64) -> Service {
        let record = self.members.get(&vassal).map(|member| &member.record);
        let service = record.and_then(|record| Some((record.oath?, record.merits.played)));
        let service = service.map(|(oath, played)| oath.service(played, now));
        service.unwrap_or_default()
    }

    /// This member earned experience. Returns what everyone from there up generates for
    /// their patron, and what the patron gets of that.
    pub(crate) fn pass_up(
        &mut self,
        now: f64,
        earner: u32,
        experience: u64,
    ) -> Vec<(PassedUp, u64)> {
        let first = self.pass_to_patron(now, earner, experience, false);
        std::iter::successors(first, |(step, received)| {
            self.pass_to_patron(now, step.patron, *received, true)
        })
        .collect()
    }

    /// One step of that. `is_received` is whether the experience came from the member's own
    /// vassals.
    fn pass_to_patron(
        &mut self,
        now: f64,
        vassal: u32,
        experience: u64,
        is_received: bool,
    ) -> Option<(PassedUp, u64)> {
        let service = self.service(vassal, now);
        let record = &self.members.get(&vassal)?.record;
        let loyalty = record.merits.loyalty;
        let patron = record.oath.filter(|oath| oath.passes_up)?.patron;
        let generated = passing_up::generated(experience, is_received, loyalty, service);
        if generated == 0 {
            return None;
        }
        let Member {
            record, vassals, ..
        } = self.members.get(&patron)?;
        let services: Vec<Service> = vassals.iter().map(|id| self.service(*id, now)).collect();
        let received = passing_up::received(generated, record.merits.leadership, &services);
        let oath = self.members.get_mut(&vassal)?.record.oath.as_mut()?;
        let more = u32::try_from(generated).unwrap_or(u32::MAX);
        oath.passed_up = oath.passed_up.saturating_add(more);
        let step = PassedUp {
            vassal,
            patron,
            generated,
            waits: 0,
        };
        Some((step, received))
    }

    /// `member` and all of its followers, from the top down.
    fn family(&self, member: u32) -> Vec<u32> {
        let mut found = Vec::new();
        let mut next = VecDeque::from([member]);
        while let Some(id) = next.pop_front() {
            if let Some(member) = self.members.get(&id) {
                next.extend(&member.vassals);
            }
            found.push(id);
        }
        found
    }

    fn set_monarch(&mut self, family: &[u32], monarch: u32) {
        for id in family {
            if let Some(member) = self.members.get_mut(id) {
                member.monarch = monarch;
            }
        }
    }

    /// Work out what a member has below it from what its vassals have.
    fn count(&mut self, id: u32) {
        let Some(member) = self.members.get(&id) else {
            return;
        };
        let vassals = member.vassals.iter().filter_map(|id| self.members.get(id));
        let followers = vassals.clone().fold(0u32, |sum, v| {
            sum.saturating_add(v.followers).saturating_add(1)
        });
        let levels = vassals.clone().map(|vassal| vassal.levels).max();
        let mut ranks: Vec<u32> = vassals.map(|vassal| vassal.rank).collect();
        ranks.sort_unstable_by(|a, b| b.cmp(a));
        // Two vassals of a rank make their patron the next one.
        let highest = ranks.first().copied().unwrap_or(1);
        let second = ranks.get(1).map_or(1, |rank| rank + 1);
        if let Some(member) = self.members.get_mut(&id) {
            member.followers = followers;
            member.levels = 1 + levels.unwrap_or(0);
            member.rank = highest.max(second).min(MAX_RANK);
        }
    }

    /// `member` and everyone above, from the bottom up.
    fn line(&self, member: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(member), |id| self.patron_of(*id))
    }

    fn count_line(&mut self, member: u32) {
        let line: Vec<u32> = self.line(member).collect();
        for id in line {
            self.count(id);
        }
    }

    fn patron_of(&self, id: u32) -> Option<u32> {
        self.members.get(&id)?.patron()
    }

    pub(crate) fn monarch_of(&self, id: u32) -> Option<u32> {
        Some(self.members.get(&id)?.monarch)
    }

    /// The number of the room for this member's allegiance chat, or 0.
    pub(crate) fn room_of(&self, id: u32) -> u32 {
        let monarch = self.monarch_of(id);
        monarch.map_or(0, |monarch| monarch.saturating_add(FIRST_ROOM))
    }

    /// Whether something about the member `id` shows in what `viewer` sees.
    pub(crate) fn sees(&self, viewer: u32, id: u32) -> bool {
        self.monarch_of(viewer) == Some(id)
            || self.patron_of(viewer) == Some(id)
            || self.patron_of(id) == Some(viewer)
    }

    pub(crate) fn is_affected(&self, id: u32, affected: &Affected) -> bool {
        let monarch = self.monarch_of(id);
        affected.contains(&id) || monarch.is_some_and(|monarch| affected.contains(&monarch))
    }

    /// Whether `listener` is one of these relatives of `speaker`.
    pub(crate) fn is_kin(&self, speaker: u32, kin: Kin, listener: u32) -> bool {
        let patron = self.patron_of(speaker);
        match kin {
            Kin::Vassals => self.patron_of(listener) == Some(speaker),
            Kin::Patron => patron == Some(listener),
            Kin::Monarch => self.monarch_of(speaker) == Some(listener),
            Kin::Everyone => {
                let monarch = self.monarch_of(speaker);
                monarch.is_some() && monarch == self.monarch_of(listener)
            }
            Kin::CoVassals => {
                patron.is_some() && (patron == Some(listener) || patron == self.patron_of(listener))
            }
        }
    }

    /// Whether there can be such relatives.
    pub(crate) fn has_kin(&self, id: u32, kin: Kin) -> bool {
        self.members.get(&id).is_some_and(|member| match kin {
            Kin::Vassals => !member.vassals.is_empty(),
            Kin::Patron | Kin::CoVassals => member.patron().is_some(),
            Kin::Monarch => true,
            Kin::Everyone => self.level_of(id) >= SPEAKER,
        })
    }

    /// The member called `name`, in any case, of the allegiance that `monarch`
    /// leads.
    pub(crate) fn find(&self, monarch: u32, name: &str) -> Option<u32> {
        let mut own = self.members.values().filter(|m| m.monarch == monarch);
        let found = own.find(|m| m.record.name.eq_ignore_ascii_case(name))?;
        Some(found.record.id)
    }

    /// This member's rank, or 0 for someone without an allegiance.
    pub(crate) fn rank_of(&self, id: u32) -> u32 {
        self.members.get(&id).map_or(0, |member| member.rank)
    }

    pub(crate) fn profile(&self, id: u32, is_online: impl Fn(u32) -> bool) -> Option<Profile> {
        let member = self.members.get(&id)?;
        let monarch = self.members.get(&member.monarch)?;
        let mut listed = Vec::new();
        let mut list = |id: u32, parent: u32| {
            if let Some(member) = self.members.get(&id) {
                listed.push(Listed {
                    record: member.record.clone(),
                    parent,
                    rank: member.rank,
                    online: is_online(id),
                });
            }
        };
        list(member.monarch, 0);
        if let Some(patron) = member.patron() {
            if patron != member.monarch {
                list(patron, member.monarch);
            }
            list(id, patron);
        }
        for vassal in &member.vassals {
            list(*vassal, id);
        }
        let charter = self.charters.get(&member.monarch);
        Some(Profile {
            rank: member.rank,
            members: monarch.followers.saturating_add(1),
            followers: member.followers,
            room: self.room_of(id),
            name: charter.map_or_else(String::new, |charter| charter.name.clone()),
            named_at: charter.map_or(0.0, |charter| charter.named_at),
            listed,
        })
    }

    /// Everyone who's listed in the `profile` of this member.
    pub(crate) fn seen_by(&self, id: u32) -> Vec<u32> {
        let Some(member) = self.members.get(&id) else {
            return Vec::new();
        };
        let above = [Some(member.monarch), member.patron(), Some(id)];
        let above = above.into_iter().flatten();
        above.chain(member.vassals.iter().copied()).collect()
    }

    /// What others see of this member's place. `None` for someone without an
    /// allegiance.
    pub(crate) fn bond(&self, id: u32) -> Option<Bond> {
        let member = self.members.get(&id)?;
        let titled = |id: u32| {
            let member = self.members.get(&id)?;
            let record = &member.record;
            Some(examine::titled(
                &record.name,
                record.heritage_group,
                record.gender,
                member.rank,
            ))
        };
        let place = match member.patron() {
            Some(patron) => Place::Vassal {
                monarch: titled(member.monarch)?,
                patron: titled(patron)?,
            },
            None => Place::Monarch {
                followers: member.followers,
            },
        };
        let charter = self.charters.get(&member.monarch);
        Some(Bond {
            name: charter.map_or_else(String::new, |charter| charter.name.clone()),
            rank: member.rank,
            place,
        })
    }

    /// Whether `vassal` could swear to `patron`, or what to say if not.
    pub(crate) fn check_oath(&self, vassal: u32, patron: u32, name: &str) -> Result<(), String> {
        if self.patron_of(vassal).is_some() {
            return Err("You've already sworn allegiance to someone.".into());
        }
        if vassal == patron {
            return Err("You can't swear allegiance to yourself.".into());
        }
        // Without a patron, a member is the monarch of all its followers.
        if self.monarch_of(patron) == Some(vassal) {
            return Err(format!("{name} is one of your followers."));
        }
        let vassals = self.members.get(&patron).map_or(0, |m| m.vassals.len());
        if vassals >= MAX_VASSALS {
            return Err(format!("{name} can't have any more vassals."));
        }
        let below = self.members.get(&vassal).map_or(1, |m| m.levels);
        let levels = self.line(patron).count() + below;
        if levels > MAX_DEPTH {
            return Err("That allegiance would have too many levels.".into());
        }
        Ok(())
    }

    /// `vassal` swore to `patron`. Returns who may notice.
    pub(crate) fn swear(
        &mut self,
        vassal: MemberRecord,
        patron: MemberRecord,
        oath: Oath,
    ) -> Affected {
        let (vassal_id, patron_id) = (vassal.id, patron.id);
        let member = self
            .members
            .entry(vassal_id)
            .or_insert_with(|| Member::new(vassal));
        member.record.oath = Some(oath);
        let patron = self
            .members
            .entry(patron_id)
            .or_insert_with(|| Member::new(patron));
        patron.vassals.push(vassal_id);
        let monarch = patron.monarch;
        let family = self.family(vassal_id);
        self.set_monarch(&family, monarch);
        self.count_line(patron_id);
        HashSet::from([monarch])
    }

    /// The oath of `vassal` ended. Returns who may notice.
    pub(crate) fn break_oath(&mut self, vassal: u32) -> Affected {
        let Some(patron) = self.patron_of(vassal) else {
            return HashSet::new();
        };
        if let Some(member) = self.members.get_mut(&vassal) {
            member.record.oath = None;
        }
        if let Some(member) = self.members.get_mut(&patron) {
            member.vassals.retain(|id| *id != vassal);
        }
        let family = self.family(vassal);
        self.set_monarch(&family, vassal);
        self.count_line(patron);
        let mut affected = HashSet::from([vassal, patron]);
        affected.extend(self.monarch_of(patron));
        for id in [vassal, patron] {
            let is_alone = |m: &Member| m.patron().is_none() && m.vassals.is_empty();
            if self.members.get(&id).is_some_and(is_alone) {
                self.members.remove(&id);
            }
        }
        affected
    }

    /// This character doesn't exist anymore. Its vassals become monarchs, unless
    /// they have no followers. Returns who may notice.
    pub(crate) fn remove(&mut self, id: u32) -> Affected {
        self.charters.remove(&id);
        for charter in self.charters.values_mut() {
            charter.forget(id);
        }
        let vassals = self.members.get(&id).map(|member| member.vassals.clone());
        let mut affected = self.break_oath(id);
        for vassal in vassals.unwrap_or_default() {
            affected.extend(self.break_oath(vassal));
        }
        affected
    }

    /// Which of these two is the vassal of the other.
    pub(crate) fn vassal_between(&self, one: u32, other: u32) -> Option<(u32, u32)> {
        if self.patron_of(one) == Some(other) {
            Some((one, other))
        } else if self.patron_of(other) == Some(one) {
            Some((other, one))
        } else {
            None
        }
    }

    pub(crate) fn name_of(&self, id: u32) -> &str {
        self.members.get(&id).map_or("", |m| &m.record.name)
    }

    /// Whether `patron` can be asked by `vassal` now, or what to say if not.
    pub(crate) fn check_offer(
        &self,
        now: f64,
        vassal: u32,
        account: &str,
        patron: u32,
        name: &str,
    ) -> Result<(), String> {
        if self.offers.values().any(|offer| offer.vassal == vassal) {
            return Err("You're already waiting for an answer.".into());
        }
        let key = (account.to_string(), patron);
        let waits = self.cooldowns.get(&key).is_some_and(|until| now < *until);
        if waits || self.offers.contains_key(&patron) {
            return Err(format!("{name} is busy. Try again later."));
        }
        Ok(())
    }

    /// Ask `patron` whether `vassal` may swear. Returns the context.
    pub(crate) fn offer(&mut self, now: f64, vassal: u32, account: &str, patron: u32) -> u32 {
        let context = self.next_context;
        self.next_context = context.wrapping_add(1);
        let offer = Offer {
            context,
            vassal,
            account: account.to_string(),
            expires: now + OFFER_LIFETIME,
        };
        self.offers.insert(patron, offer);
        context
    }

    /// The context and vassal of the offer that `patron` has to answer.
    pub(crate) fn pending(&self, patron: u32) -> Option<(u32, u32)> {
        let offer = self.offers.get(&patron)?;
        Some((offer.context, offer.vassal))
    }

    /// End the offer to `patron` with this context, because it was answered.
    /// Returns the vassal.
    pub(crate) fn answer(
        &mut self,
        now: f64,
        patron: u32,
        context: u32,
        accept: bool,
    ) -> Option<u32> {
        let offer = self.offers.get(&patron)?;
        if offer.context != context || now >= offer.expires {
            return None;
        }
        let offer = self.offers.remove(&patron)?;
        if !accept {
            self.cool_down(now, offer.account, patron);
        }
        Some(offer.vassal)
    }

    fn cool_down(&mut self, now: f64, account: String, patron: u32) {
        self.cooldowns.insert((account, patron), now + COOLDOWN);
    }

    /// End the offers that are out of date at `now`. Returns their patrons,
    /// vassals and contexts.
    pub(crate) fn expire(&mut self, now: f64) -> Vec<(u32, u32, u32)> {
        self.cooldowns.retain(|_, until| now < *until);
        self.expired_at = now;
        for charter in self.charters.values_mut() {
            charter.expire(now);
        }
        // Someone without any other charter doesn't lead an allegiance.
        self.charters.retain(|_, c| *c != Charter::default());
        let expired = self.offers.iter().filter(|(_, o)| now >= o.expires);
        let expired: Vec<u32> = expired.map(|(patron, _)| *patron).collect();
        self.end(expired)
    }

    /// End the offers from and to a character that leaves the world. Returns the
    /// same as `expire`.
    pub(crate) fn leave(&mut self, id: u32) -> Vec<(u32, u32, u32)> {
        let own = self
            .offers
            .iter()
            .filter(|(patron, offer)| **patron == id || offer.vassal == id);
        let own: Vec<u32> = own.map(|(patron, _)| *patron).collect();
        self.end(own)
    }

    /// Someone can only be asked again some time after the offer would have
    /// expired, even if it's ended earlier or if that's noticed later.
    fn end(&mut self, patrons: Vec<u32>) -> Vec<(u32, u32, u32)> {
        let mut ended = Vec::new();
        for patron in patrons {
            if let Some(offer) = self.offers.remove(&patron) {
                ended.push((patron, offer.vassal, offer.context));
                self.cool_down(offer.expires, offer.account, patron);
            }
        }
        ended
    }
}

/// Officers, and what they can do.
impl Allegiances {
    /// The level of a member, 0 for those who aren't officers.
    pub(crate) fn level_of(&self, id: u32) -> u32 {
        let Some(monarch) = self.monarch_of(id) else {
            return 0;
        };
        if monarch == id {
            return MONARCH;
        }
        let officers = self.charters.get(&monarch).map(|charter| &charter.officers);
        officers.and_then(|o| o.get(&id)).copied().unwrap_or(0)
    }

    pub(crate) fn charter_of(&self, id: u32) -> Option<&Charter> {
        self.charters.get(&self.monarch_of(id)?)
    }

    pub(crate) fn is_gagged(&self, id: u32) -> bool {
        self.charter_of(id).is_some_and(|c| c.is_gagged(id))
    }

    /// Whether an officer booted this member from chat, and it didn't rejoin.
    pub(crate) fn is_booted_from_chat(&self, id: u32) -> bool {
        self.charter_of(id)
            .is_some_and(|c| c.chat_boots.contains(&id))
    }

    /// Make the charters agree with the oaths: someone who left isn't an officer
    /// anymore, even if they come back. Returns the charters that changed, by
    /// monarch. They have to get to the store before any other oath does.
    pub(crate) fn prune(&mut self) -> Vec<(u32, Charter)> {
        let mut changed = Vec::new();
        let mut charters = std::mem::take(&mut self.charters);
        for (monarch, charter) in &mut charters {
            let before = charter.clone();
            if self.patron_of(*monarch).is_some() {
                *charter = Charter::default();
            } else {
                let is_member = |id: u32| self.monarch_of(id) == Some(*monarch);
                charter.officers.retain(|id, _| is_member(*id));
                charter.chat_boots.retain(|id| is_member(*id));
                let approved = charter.approved.take();
                charter.approved = approved.filter(|a| !is_member(a.id));
                // Nobody uses the name now, so another allegiance may.
                if !is_member(*monarch) {
                    charter.name.clear();
                }
            }
            if *charter != before {
                changed.push((*monarch, charter.clone()));
            }
        }
        charters.retain(|_, charter| *charter != Charter::default());
        self.charters = charters;
        changed
    }

    /// Whether the charter of the patron's allegiance lets `vassal` and its
    /// followers in, or what to say if not.
    pub(crate) fn check_charter(
        &self,
        vassal: u32,
        account: &str,
        patron: u32,
    ) -> Result<(), String> {
        let monarch = self.monarch_of(patron).unwrap_or(patron);
        let Some(charter) = self.charters.get(&monarch) else {
            return Ok(());
        };
        if charter.has_bans() {
            let family = self.family(vassal).into_iter();
            let mut others = family.filter_map(|id| self.members.get(&id));
            if charter.is_banned(account) || others.any(|m| charter.is_banned(&m.record.account)) {
                let text = "You or one of your followers is banned from that allegiance.";
                return Err(text.into());
            }
        }
        let is_approved = charter.approved.as_ref().is_some_and(|a| a.id == vassal);
        let decides = monarch == patron || self.level_of(patron) >= CASTELLAN;
        if charter.locked && !is_approved && !decides {
            return Err("That allegiance is locked.".into());
        }
        Ok(())
    }

    /// Whether `actor`, of this level, can end the oaths of all these members.
    /// It would also make those leave who are below them, so none of these can
    /// be the actor or anyone of the same level.
    fn can_boot(&self, actor: u32, level: u32, members: &[u32]) -> bool {
        let officers = self.charter_of(actor).map(|charter| &charter.officers);
        let mut equals = officers
            .into_iter()
            .flatten()
            .filter(|(_, other)| **other >= level);
        let is_monarch = |id: &u32| self.monarch_of(*id) == Some(*id);
        !members.iter().any(is_monarch)
            && !equals.any(|(id, _)| self.line(*id).any(|id| members.contains(&id)))
    }

    /// The members of this allegiance that belong to an account.
    fn members_of(&self, monarch: u32, account: &str) -> Vec<u32> {
        let own = self.members.values().filter(|m| m.monarch == monarch);
        let own = own.filter(|member| member.record.account == account);
        own.map(|member| member.record.id).collect()
    }

    /// Whether `actor` may give this order at all. Returns their monarch and
    /// level, or what to say if not.
    pub(crate) fn authorize(&self, actor: u32, order: &Order) -> Result<(u32, u32), String> {
        let Some(monarch) = self.monarch_of(actor) else {
            let charter = self.charters.get(&actor);
            if order.works_alone() && charter.is_some_and(Charter::restricts) {
                return Ok((actor, MONARCH));
            }
            return Err("You aren't in an allegiance.".into());
        };
        let level = self.level_of(actor);
        if level < order.level() {
            return Err(NO_AUTHORITY.into());
        }
        Ok((monarch, level))
    }

    /// Work out how to follow an order, or what to say if that's impossible.
    /// `stranger` is the character that `order.stranger()` names, if it exists.
    pub(crate) fn plan(
        &self,
        now: f64,
        actor: u32,
        order: &Order,
        stranger: Option<&CharacterRecord>,
    ) -> Result<Plan, String> {
        let (monarch, level) = self.authorize(actor, order)?;
        let mut charter = self.charters.get(&monarch).cloned().unwrap_or_default();
        let mut ended = Vec::new();
        let mut outbox = Vec::new();
        // The member that an order is about, who has to be of a lower level.
        let inferior = |name: &str| {
            let found = self.find(monarch, name.trim());
            let found = found.ok_or("That player isn't in your allegiance.")?;
            if self.level_of(found) >= level {
                return Err(NO_AUTHORITY);
            }
            Ok((found, self.name_of(found)))
        };
        let stranger = || stranger.ok_or("There's no such player.");
        let mut boot = |members: Vec<u32>, outbox: &mut Outbox| {
            if !self.can_boot(actor, level, &members) {
                return Err(NO_AUTHORITY);
            }
            for id in members {
                let text = "You have been booted from your allegiance!";
                outbox.push((id, Event::Text(text.into())));
                ended.extend(self.patron_of(id).map(|patron| (id, patron)));
            }
            Ok(())
        };
        let answer = match order {
            Order::ShowName => charter.describe_name(),
            Order::SetName(name) => {
                let is_taken = |(owner, other): (&u32, &Charter)| {
                    *owner != monarch && other.name.eq_ignore_ascii_case(name.trim())
                };
                if !name.trim().is_empty() && self.charters.iter().any(is_taken) {
                    return Err("That name is in use.".into());
                }
                charter.set_name(now, name)?
            }
            Order::ClearName => {
                charter.name.clear();
                "Your allegiance has no name anymore.".into()
            }
            Order::ShowMotd => {
                let none = || "Your allegiance has no message of the day.".into();
                charter.motd().unwrap_or_else(none)
            }
            Order::SetMotd(text) => charter.set_motd(text, self.name_of(actor))?,
            Order::ClearMotd => charter.clear_motd(),
            Order::ListOfficers => {
                let officers = charter.officers.iter();
                let officers = officers.map(|(id, level)| (*id, *level));
                let mut all: Vec<(u32, u32)> = officers.collect();
                all.push((monarch, MONARCH));
                all.sort_by_key(|(id, level)| (std::cmp::Reverse(*level), self.name_of(*id)));
                let line = |(id, level): &(u32, u32)| {
                    format!(
                        "
{} ({})",
                        self.name_of(*id),
                        charter.title(*level)
                    )
                };
                let lines: String = all.iter().map(line).collect();
                format!("Allegiance officers:{lines}")
            }
            Order::SetOfficer { name, level: new } => {
                let (id, name) = inferior(name)?;
                charter.set_officer(level, id, *new)?;
                let title = charter.title(*new);
                let text = format!("You are now {title} of your allegiance.");
                outbox.push((id, Event::Text(text)));
                format!("{name} is now {title}.")
            }
            Order::RemoveOfficer(name) => {
                let (id, name) = inferior(name)?;
                if charter.officers.remove(&id).is_none() {
                    return Err("That player isn't an officer.".into());
                }
                let text = "You aren't an officer of your allegiance anymore.";
                outbox.push((id, Event::Text(text.into())));
                format!("{name} isn't an officer anymore.")
            }
            Order::ClearOfficers => {
                for id in std::mem::take(&mut charter.officers).into_keys() {
                    let text = "You aren't an officer of your allegiance anymore.";
                    outbox.push((id, Event::Text(text.into())));
                }
                "There are no more officers.".into()
            }
            Order::ListTitles => charter.describe_titles(),
            Order::SetTitle { level, title } => charter.set_title(*level, title)?,
            Order::ClearTitles => charter.clear_titles(),
            Order::ShowLock => charter.describe_lock(),
            Order::SetLock(locked) => {
                charter.locked = locked.unwrap_or(!charter.locked);
                match charter.locked {
                    true => "Your allegiance is locked now.".into(),
                    false => "Your allegiance isn't locked anymore.".into(),
                }
            }
            Order::Approve(_) => {
                let character = stranger()?;
                if self.monarch_of(character.id) == Some(monarch) {
                    return Err("That player is in your allegiance already.".into());
                }
                charter.approved = Some(Approved {
                    id: character.id,
                    name: character.name.clone(),
                });
                charter.describe_approved()
            }
            Order::ShowApproved => charter.describe_approved(),
            Order::ClearApproved => {
                charter.approved = None;
                charter.describe_approved()
            }
            Order::Gag { name, on: true } => {
                let (id, name) = inferior(name)?;
                charter.gag(now, id)?;
                let text = "gagged in allegiance chat for 5 minutes.";
                outbox.push((id, Event::Text(format!("You are {text}"))));
                format!("{name} is {text}")
            }
            Order::Gag { name, on: false } => {
                let (id, name) = inferior(name)?;
                charter.ungag(id)?;
                let text = "gagged in allegiance chat anymore.";
                outbox.push((id, Event::Text(format!("You aren't {text}"))));
                format!("{name} isn't {text}")
            }
            Order::BootFromChat(name) => {
                let (id, name) = inferior(name)?;
                if !charter.chat_boots.insert(id) {
                    return Err("That player isn't in allegiance chat.".into());
                }
                outbox.push((id, Event::BootedFromChat));
                format!("{name} is booted from allegiance chat.")
            }
            Order::RejoinChat => {
                charter.chat_boots.remove(&actor);
                "You can use allegiance chat again.".into()
            }
            Order::Boot { name, account } => {
                let (id, name) = inferior(name)?;
                let record = self.members.get(&id).map(|member| &member.record);
                let members = match record {
                    Some(record) if *account => self.members_of(monarch, &record.account),
                    _ => vec![id],
                };
                boot(members, &mut outbox)?;
                format!("{name} is booted from the allegiance.")
            }
            Order::Ban(_) => {
                let character = stranger()?;
                let members = self.members_of(monarch, &character.account);
                boot(members, &mut outbox)?;
                charter.ban(&character.account, &character.name)?;
                format!("{} is banned from your allegiance.", character.name)
            }
            Order::Unban(name) => {
                let name = charter.unban(name)?;
                format!("{name} isn't banned from your allegiance anymore.")
            }
            Order::ListBans => charter.describe_bans(),
        };
        outbox.insert(0, (actor, Event::Text(answer)));
        Ok(Plan {
            monarch,
            charter,
            ended,
            outbox,
        })
    }

    /// Whether following this plan changes anything about the allegiance.
    pub(crate) fn changes(&self, plan: &Plan) -> bool {
        let old = self.charters.get(&plan.monarch);
        let same = old.map_or(plan.charter == Charter::default(), |old| {
            *old == plan.charter
        });
        !same || !plan.ended.is_empty()
    }

    /// The store has done what's in the plan. Returns who may notice.
    pub(crate) fn follow(&mut self, plan: &Plan) -> Affected {
        let old = self.charters.insert(plan.monarch, plan.charter.clone());
        let mut affected = HashSet::new();
        if old.map_or(String::new(), |old| old.name) != plan.charter.name {
            affected.insert(plan.monarch);
        }
        for (vassal, _) in &plan.ended {
            affected.extend(self.break_oath(*vassal));
        }
        affected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: u32, patron: Option<u32>) -> MemberRecord {
        MemberRecord {
            id,
            account: format!("account {id}"),
            name: format!("P{id}"),
            level: 1,
            heritage_group: 1,
            gender: 1,
            oath: patron.map(|patron| oath(id, patron)),
            merits: Merits::default(),
            waiting: 0,
        }
    }

    fn oath(vassal: u32, patron: u32) -> Oath {
        Oath {
            patron,
            sworn_at: f64::from(vassal),
            played_at: 0,
            passes_up: true,
            passed_up: 0,
        }
    }

    fn load(oaths: &[(u32, u32)]) -> Allegiances {
        let mut patrons: HashMap<u32, Option<u32>> = HashMap::new();
        for (vassal, patron) in oaths {
            patrons.insert(*vassal, Some(*patron));
            patrons.entry(*patron).or_default();
        }
        let mut allegiances = Allegiances::default();
        let records = patrons.iter().map(|(id, p)| record(*id, *p));
        allegiances.load(records.collect(), Vec::new());
        allegiances
    }

    fn swear(allegiances: &mut Allegiances, vassal: u32, patron: u32) -> Result<(), String> {
        allegiances.check_oath(vassal, patron, "They")?;
        let oath = oath(vassal, patron);
        allegiances.swear(record(vassal, None), record(patron, None), oath);
        Ok(())
    }

    /// Everything about everyone, to compare.
    fn all(allegiances: &Allegiances) -> Vec<(u32, Option<u32>, Vec<u32>, String)> {
        let members = allegiances.members.iter();
        let mut all: Vec<_> = members
            .map(|(id, m)| {
                let vassals = m.vassals.clone();
                let rest = (m.monarch, m.rank, m.followers, m.levels);
                (*id, m.patron(), vassals, format!("{rest:?}"))
            })
            .collect();
        all.sort_unstable();
        all
    }

    /// The store can take a while. What a vassal earns while its patron collects the rest
    /// still waits.
    #[test]
    fn only_what_was_collected_stops_waiting() {
        let mut allegiances = load(&[(1, 2)]);
        allegiances.wait(2, 100);
        allegiances.wait(2, 30);
        allegiances.forget_waiting(2, 100);
        assert_eq!(allegiances.members[&2].record.waiting, 30);
        allegiances.forget_waiting(2, 40);
        assert_eq!(allegiances.members[&2].record.waiting, 0);
    }

    fn rank(allegiances: &Allegiances, id: u32) -> u32 {
        allegiances.profile(id, |_| false).unwrap().rank
    }

    #[test]
    fn two_vassals_of_a_rank_make_a_higher_one() {
        let mut allegiances = load(&[(2, 1)]);
        assert_eq!((rank(&allegiances, 1), rank(&allegiances, 2)), (1, 1));
        swear(&mut allegiances, 3, 1).unwrap();
        assert_eq!(rank(&allegiances, 1), 2);
        swear(&mut allegiances, 1, 4).unwrap();
        assert_eq!(rank(&allegiances, 4), 2, "a rank is worth as much above");
        swear(&mut allegiances, 5, 4).unwrap();
        assert_eq!(rank(&allegiances, 4), 2);
        for (vassal, patron) in [(6, 5), (7, 5)] {
            swear(&mut allegiances, vassal, patron).unwrap();
        }
        assert_eq!(rank(&allegiances, 4), 3);

        // Rank 10 takes 1023 members like that, and there's no 11.
        let tree: Vec<(u32, u32)> = (2..4096).map(|id| (id, id / 2)).collect();
        let allegiances = load(&tree);
        assert_eq!((rank(&allegiances, 1), rank(&allegiances, 8)), (10, 9));
    }

    #[test]
    fn changes_leave_the_same_as_loading_does() {
        let oaths = [(2, 1), (3, 1), (4, 2), (5, 2), (6, 4), (7, 6), (8, 3)];
        let expected = all(&load(&oaths));
        // From the bottom up, monarchs swear, and from the top down, others do.
        let mut top_down = Allegiances::default();
        let mut bottom_up = Allegiances::default();
        for (vassal, patron) in oaths {
            swear(&mut top_down, vassal, patron).unwrap();
        }
        for (vassal, patron) in oaths.iter().rev() {
            swear(&mut bottom_up, *vassal, *patron).unwrap();
        }
        for member in bottom_up.members.values_mut() {
            member.vassals.sort_unstable();
        }
        assert_eq!(all(&top_down), expected);
        assert_eq!(all(&bottom_up), expected);

        for gone in 0..oaths.len() {
            let mut allegiances = load(&oaths);
            let affected = allegiances.break_oath(oaths[gone].0);
            let mut left = oaths.to_vec();
            left.remove(gone);
            assert_eq!(all(&allegiances), all(&load(&left)));
            for id in 1..=8 {
                assert!(allegiances.is_affected(id, &affected), "{id}");
            }
        }
        for gone in 1..=8 {
            let mut allegiances = load(&oaths);
            let affected = allegiances.remove(gone);
            let left: Vec<_> = oaths
                .into_iter()
                .filter(|(vassal, patron)| ![vassal, patron].contains(&&gone))
                .collect();
            assert_eq!(all(&allegiances), all(&load(&left)));
            for id in (1..=8).filter(|id| *id != gone) {
                assert!(allegiances.is_affected(id, &affected), "{id}");
            }
        }
    }

    #[test]
    fn loops_and_strays_in_the_store_are_left_out() {
        // 1 and 2 swore to each other, 3 swore to 2, and 5 to 4.
        let mut records = vec![record(1, Some(2)), record(2, Some(1)), record(3, Some(2))];
        records.extend([record(4, None), record(5, Some(4)), record(6, Some(99))]);
        let mut allegiances = Allegiances::default();
        allegiances.load(records, Vec::new());
        assert_eq!(all(&allegiances), all(&load(&[(5, 4)])));
        assert!(!allegiances.remove(4).is_empty());
        assert!(allegiances.members.is_empty());
    }

    #[test]
    fn oaths_that_break_the_rules_are_refused() {
        let chain: Vec<(u32, u32)> = (1..100).map(|id| (id, id + 1)).collect();
        let mut allegiances = load(&chain);
        for id in 1..100 {
            assert!(swear(&mut allegiances, 100, id).is_err(), "a loop at {id}");
            assert!(swear(&mut allegiances, id, 200).is_err(), "sworn already");
        }
        assert!(swear(&mut allegiances, 100, 200).is_err(), "101 levels");
        assert!(swear(&mut allegiances, 200, 1).is_err(), "101 levels");
        for id in 200..210 {
            swear(&mut allegiances, id, 100).unwrap();
        }
        assert!(swear(&mut allegiances, 210, 100).is_err(), "12 vassals");
        assert!(swear(&mut allegiances, 300, 300).is_err());
        assert_eq!(allegiances.monarch_of(300), None);
    }

    #[test]
    fn relatives_are_the_next_ones_up_and_down() {
        // 1 leads 2 and 3, and 2 leads 4 and 5. 7 leads 6.
        let allegiances = load(&[(2, 1), (3, 1), (4, 2), (5, 2), (6, 7)]);
        let kin = |speaker, kin| {
            let related = (1..=8).filter(|id| allegiances.is_kin(speaker, kin, *id));
            related.collect::<Vec<u32>>()
        };
        assert_eq!(kin(1, Kin::Vassals), [2, 3]);
        assert_eq!(kin(4, Kin::Patron), [2]);
        assert_eq!(kin(4, Kin::Monarch), [1]);
        assert_eq!(kin(4, Kin::CoVassals), [2, 4, 5]);
        for (id, none) in [(1, Kin::Patron), (1, Kin::CoVassals), (4, Kin::Vassals)] {
            assert_eq!(kin(id, none), [0; 0]);
            assert!(!allegiances.has_kin(id, none));
        }
        for none in [Kin::Vassals, Kin::Patron, Kin::Monarch, Kin::CoVassals] {
            assert_eq!(kin(8, none), [0; 0], "not in an allegiance");
            assert!(!allegiances.has_kin(8, none));
        }
        let viewers = |id| (1..=8).filter(|v| allegiances.sees(*v, id)).count();
        assert_eq!(viewers(1), 5, "everyone sees the monarch");
        assert_eq!(viewers(4), 1, "only the patron does");
    }

    #[test]
    fn an_offer_has_one_end() {
        let mut allegiances = Allegiances::with_first_context(u32::MAX);
        let check = |a: &Allegiances, now, patron| a.check_offer(now, 1, "a", patron, "They");
        let context = allegiances.offer(0.0, 1, "a", 2);
        assert_eq!(context, u32::MAX);
        assert!(check(&allegiances, 0.0, 3).is_err(), "one at a time");
        assert_eq!(allegiances.answer(14.9, 2, 0, true), None);
        assert_eq!(allegiances.answer(15.0, 2, context, true), None);
        assert_eq!(allegiances.expire(14.9), []);
        assert_eq!(allegiances.expire(15.0), [(2, 1, context)]);
        assert_eq!(allegiances.expire(15.0), []);
        assert!(check(&allegiances, 44.0, 2).is_err());
        assert!(check(&allegiances, 44.0, 3).is_ok());
        assert!(check(&allegiances, 45.0, 2).is_ok());

        let context = allegiances.offer(50.0, 1, "a", 2);
        assert_eq!(context, 0);
        assert_eq!(allegiances.leave(3), []);
        assert_eq!(allegiances.leave(1), [(2, 1, 0)]);
        assert!(check(&allegiances, 60.0, 2).is_err());
        let context = allegiances.offer(100.0, 1, "a", 2);
        assert_eq!(allegiances.answer(100.0, 2, context, true), Some(1));
        assert_eq!(allegiances.answer(100.0, 2, context, true), None);
        assert!(check(&allegiances, 100.0, 2).is_ok());
        // It counts from the end of the offer, not from when someone noticed.
        allegiances.offer(200.0, 1, "a", 2);
        assert_eq!(allegiances.expire(300.0).len(), 1);
        assert!(check(&allegiances, 300.0, 2).is_ok());
        allegiances.expire(1000.0);
        assert!(allegiances.cooldowns.is_empty());
    }
}
