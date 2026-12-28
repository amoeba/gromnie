//! Fellowship rules: who can create, join, leave and run a fellowship.
//!
//! This is only the rules. Nothing here does I/O or reads the clock: every
//! operation says which character gets which [`Event`], and `crate::world`
//! delivers them.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::experience::{CharacterStats, VITALS_COUNT, experience_to_next_level};
use crate::protocol;

const MAX_NAME_LENGTH: usize = 32;
const MAX_MEMBERS: usize = 9;
/// The longest chat message, in characters. Every fellow gets a copy.
pub(crate) const MAX_MESSAGE_LENGTH: usize = 1000;
/// How long an invitation is valid, in seconds. It's what retail's captures have: 14.9 to
/// 15.1 seconds, five times. ACE has 30.
const INVITATION_LIFETIME: f64 = 15.0;
/// The least time between two updates about the vitals of the same player, in
/// seconds. Retail's were about this far apart.
const VITALS_INTERVAL: f64 = 5.0;
/// If everyone has this level, fellows share experience evenly, whatever their levels are.
const EVEN_FROM: u32 = 50;
/// How far a member's level can be from the leader's if fellows share experience evenly.
const EVEN_WITHIN: u32 = 5;
/// How far it can be if they share it at all.
const SHARED_WITHIN: u32 = 10;
/// What each member gets if they share experience evenly, by how many members there are. The
/// captures have all of these, and so does the client, which shows them. ACE has 0.3 for nine.
const EVEN_SHARES: [f64; MAX_MEMBERS] = [1.0, 0.75, 0.6, 0.55, 0.5, 0.45, 0.4, 0.35, 2.8 / 9.0];

/// What a member's fellows can see about them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fellow {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) level: u32,
    pub(crate) max_vitals: [u32; VITALS_COUNT],
    pub(crate) vitals: [u32; VITALS_COUNT],
    /// Whether this member shares loot: see `Fellowships::offer_loot`.
    pub(crate) shares_loot: bool,
}

impl Fellow {
    pub(crate) fn new(id: u32, name: &str, stats: &CharacterStats) -> Self {
        Self {
            id,
            // Nothing limits the names of new characters, and every fellow gets
            // this one again and again.
            name: name.chars().take(MAX_NAME_LENGTH).collect(),
            level: stats.level.max(1),
            max_vitals: std::array::from_fn(|index| stats.max_vital(index)),
            vitals: stats.vitals.each_ref().map(|vital| vital.current),
            shares_loot: false,
        }
    }
}

/// How the members of a fellowship share the experience that they get for monsters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Sharing {
    /// Everyone keeps their own.
    Nothing,
    /// Those with higher levels get more.
    ByLevel,
    Evenly,
}

/// Something a player asks for. Everything in it comes from the client.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Create {
        name: String,
        share_xp: bool,
    },
    Recruit {
        target: u32,
    },
    /// Leave the fellowship, or end it for everyone.
    Quit {
        disband: bool,
    },
    Dismiss {
        target: u32,
    },
    SetOpen(bool),
    SetLeader {
        target: u32,
    },
    /// The client shows the fellowship panel now, or doesn't anymore. If it
    /// does, it needs the state of the fellowship.
    RequestUpdate(bool),
    /// Accept or decline an invitation.
    Answer {
        context: u32,
        accept: bool,
    },
    /// Chat with the fellowship.
    Say(String),
}

/// Something a player is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// The complete state of the player's fellowship.
    Update(Arc<Snapshot>),
    UpdateDone,
    /// This player joined the fellowship.
    Joined(Arc<Fellow>),
    /// This member's vitals changed. It can be the player.
    Vitals(Arc<Fellow>),
    /// This member reached a new level. It can be the player.
    Level(Arc<Fellow>),
    /// A member left. It can be the player.
    Quit(u32),
    /// The leader removed a member. It can be the player.
    Dismiss(u32),
    Disband,
    /// Whose kills the player can loot now, and who can loot theirs.
    Loot(Loot),
    /// The fellowship with this name is open or closed now.
    SetOpen(bool, String),
    /// The member with this name leads the fellowship now.
    NewLeader(String),
    /// Like `NewLeader`, but for the member who led it before.
    PassedLeadership(String),
    /// Asks the player whether to join `inviter`.
    Invite {
        context: u32,
        inviter: String,
    },
    /// The invitation isn't pending anymore.
    InviteDone {
        context: u32,
    },
    /// Someone said something to the fellowship. The speaker's own copy has no
    /// `sender`, which clients show as "You say".
    Chat {
        sender: String,
        message: Arc<str>,
    },
    /// The player with this name can't be invited.
    NotInvited(NotInvited, String),
    /// The player with this name didn't want to join.
    Declined(String),
    /// The player with this name didn't answer in time.
    Unanswered(String),
    /// This player didn't answer the one with this name in time.
    TooLate(String),
    Error(Error),
}

/// What changed about looting the corpses of each other's kills. The names are those of other
/// members.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Loot {
    /// They and the player can loot each other's kills.
    Shared(String),
    /// They left, or someone else dismissed them, so the player can't loot their kills anymore.
    Lost(String),
    /// The same, but the player dismissed them.
    Ended(String),
    /// The player isn't in a fellowship anymore.
    AllEnded,
    /// The player left, so this one can't loot the player's kills anymore.
    Revoked(String),
    /// The player left, and this one couldn't loot their kills before either.
    NeverShared(String),
}

/// Why someone can't be invited. Retail told the inviter so in a line with their name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NotInvited {
    /// They don't want any invitations, or none from the inviter.
    Unwilling,
    /// They're in the inviter's own fellowship.
    OwnFellow,
    /// They're in another one.
    OthersFellow,
    /// They're doing something, or have another invitation to answer.
    Busy,
}

/// A fellowship as its members see it.
#[derive(Debug, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) name: String,
    pub(crate) leader: u32,
    pub(crate) sharing: Sharing,
    pub(crate) open: bool,
    pub(crate) members: Vec<Fellow>,
}

/// Why an action was refused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Error {
    NameNotPermitted,
    AlreadyInFellowship,
    NotInFellowship,
    MustBeLeader,
    Full,
    TargetIsSelf,
    TargetUnavailable,
    TargetNotFellow,
    /// Someone whom the player invited hasn't answered yet.
    AlreadyInviting,
    TimedOut,
    MessageTooLong,
}

/// The events of an operation, in order, and who gets them.
pub(crate) type Outbox = Vec<(u32, Event)>;

struct Fellowship {
    name: String,
    /// Whether they want to share experience. Their levels decide whether they do.
    share_xp: bool,
    /// How they share it since the members or the leader changed.
    sharing: Sharing,
    open: bool,
    leader: u32,
    /// Longest-standing first.
    members: Vec<u32>,
}

/// A question that a player hasn't answered yet.
struct Invitation {
    context: u32,
    fellowship: u64,
    inviter: u32,
    expires: f64,
}

/// Every fellowship, and the characters that could be in one.
#[derive(Default)]
pub(crate) struct Fellowships {
    online: HashMap<u32, Fellow>,
    /// Those who are online and can be invited.
    accepting: HashSet<u32>,
    /// Those who join without being asked, if they can be invited.
    joining: HashSet<u32>,
    /// Those who share loot in the next fellowship that they're in.
    offering_loot: HashSet<u32>,
    /// Those who can't be invited until they've done what they're doing.
    busy: HashSet<u32>,
    /// Those who squelched the player who invited them last.
    squelching: HashSet<u32>,
    fellowships: HashMap<u64, Fellowship>,
    /// The fellowship that each member is in.
    membership: HashMap<u32, u64>,
    last_id: u64,
    /// By invitee, so that a player has one at a time.
    invitations: HashMap<u32, Invitation>,
    next_context: u32,
    /// Whose clients show the fellowship panel. It stays open when they leave a
    /// fellowship, and they don't say so again in the next one.
    watching: HashSet<u32>,
    /// Whose vitals changed since their fellows were told.
    changed_vitals: HashSet<u32>,
    /// When fellows can be told about someone's vitals again.
    vitals_due: HashMap<u32, f64>,
}

impl Fellowships {
    /// The first invitation's context is `context`. They repeat once all of
    /// the others have been used, so start somewhere that's hard to guess.
    pub(crate) fn with_first_context(context: u32) -> Self {
        Self {
            next_context: context,
            ..Self::default()
        }
    }

    /// Drop the invitations that are out of date at `now`, and tell fellows about vitals that they couldn't be told about before.
    pub(crate) fn expire(&mut self, now: f64) -> Outbox {
        let mut outbox = Vec::new();
        let expired = self.invitations.extract_if(|_, it| now >= it.expires);
        let expired: Vec<_> = expired.collect();
        for (
            invitee,
            Invitation {
                context, inviter, ..
            },
        ) in expired
        {
            outbox.push((invitee, Event::TooLate(self.name_of(inviter))));
            outbox.push((invitee, Event::InviteDone { context }));
            outbox.push((inviter, Event::Unanswered(self.name_of(invitee))));
        }
        outbox.extend(self.tell_vitals(now));
        outbox
    }

    /// Bring a character into the world, who may accept invitations.
    pub(crate) fn enter(&mut self, fellow: Fellow, accepts_invitations: bool) {
        self.accept_invitations(fellow.id, accepts_invitations);
        self.online.insert(fellow.id, fellow);
    }

    /// Set whether others can invite a character who is in the world. An invitation that
    /// they have already stays.
    pub(crate) fn accept_invitations(&mut self, character: u32, on: bool) {
        if on {
            self.accepting.insert(character);
        } else {
            self.accepting.remove(&character);
        }
    }

    /// Set whether a character who is in the world joins without being asked.
    pub(crate) fn accept_at_once(&mut self, character: u32, on: bool) {
        if on {
            self.joining.insert(character);
        } else {
            self.joining.remove(&character);
        }
    }

    /// Set whether a character who is in the world wants to share loot. That counts from the
    /// next fellowship on: in a capture, turning the option on did nothing until the player had
    /// founded a new one.
    pub(crate) fn offer_loot(&mut self, character: u32, on: bool) {
        if on {
            self.offering_loot.insert(character);
        } else {
            self.offering_loot.remove(&character);
        }
    }

    /// Whether these two can loot each other's kills. Both have to share loot, as in the
    /// captures. In ACE, whoever founded the fellowship decides for everyone.
    pub(crate) fn share_loot(&self, one: u32, other: u32) -> bool {
        let id = self.membership.get(&one);
        id.is_some() && id == self.membership.get(&other) && self.both_share_loot(one, other)
    }

    fn both_share_loot(&self, one: u32, other: u32) -> bool {
        let shares = |id| self.online.get(&id).is_some_and(|it| it.shares_loot);
        shares(one) && shares(other)
    }

    /// The character is in a new fellowship.
    fn settle_loot(&mut self, character: u32) {
        let offers = self.offering_loot.contains(&character);
        if let Some(fellow) = self.online.get_mut(&character) {
            fellow.shares_loot = offers;
        }
    }

    /// Set whether a character who is in the world is doing something.
    pub(crate) fn set_busy(&mut self, character: u32, on: bool) {
        if on {
            self.busy.insert(character);
        } else {
            self.busy.remove(&character);
        }
    }

    /// Set whether a character who is in the world squelched whoever invites them next.
    pub(crate) fn set_squelching(&mut self, character: u32, on: bool) {
        if on {
            self.squelching.insert(character);
        } else {
            self.squelching.remove(&character);
        }
    }

    /// A character has other vitals now.
    pub(crate) fn set_vitals(
        &mut self,
        now: f64,
        character: u32,
        vitals: [u32; VITALS_COUNT],
    ) -> Outbox {
        let fellow = self.online.get(&character).cloned();
        let fellow = fellow.map(|fellow| Fellow { vitals, ..fellow });
        fellow.map_or_else(Outbox::new, |fellow| self.change(now, fellow))
    }

    #[cfg(test)]
    pub(crate) fn vitals_of(&self, character: u32) -> Option<[u32; VITALS_COUNT]> {
        Some(self.online.get(&character)?.vitals)
    }

    #[cfg(test)]
    pub(crate) fn max_vitals_of(&self, character: u32) -> Option<[u32; VITALS_COUNT]> {
        Some(self.online.get(&character)?.max_vitals)
    }

    /// Change what others see of a character.
    pub(crate) fn change(&mut self, now: f64, mut fellow: Fellow) -> Outbox {
        let (id, level) = (fellow.id, fellow.level);
        let old = self.online.get(&id);
        fellow.shares_loot = old.is_some_and(|old| old.shares_loot);
        let vitals = (fellow.max_vitals, fellow.vitals);
        let Some(old) = self.online.insert(id, fellow) else {
            return self.tell_vitals(now);
        };
        if (old.max_vitals, old.vitals) != vitals {
            self.changed_vitals.insert(id);
        }
        let mut outbox = if old.level < level {
            self.tell_level(id)
        } else {
            Outbox::new()
        };
        outbox.extend(self.tell_vitals(now));
        outbox
    }

    /// Tell everyone in the character's fellowship about its new level, whether or not their
    /// panels are open. Someone who gains several at once is told about once. The captures
    /// have both.
    fn tell_level(&self, character: u32) -> Outbox {
        let id = self.membership.get(&character);
        let fellowship = id.and_then(|id| self.fellowships.get(id));
        let (Some(fellowship), Some(fellow)) = (fellowship, self.online.get(&character)) else {
            return Outbox::new();
        };
        let fellow = Arc::new(fellow.clone());
        let members = fellowship.members.iter();
        members
            .map(|member| (*member, Event::Level(fellow.clone())))
            .collect()
    }

    /// Tell fellows whose panels are open about vitals that changed, unless they
    /// were told about the same player a moment ago.
    fn tell_vitals(&mut self, now: f64) -> Outbox {
        // The second part is for a clock that was set back.
        self.vitals_due
            .retain(|_, due| now < *due && *due <= now + VITALS_INTERVAL);
        let due = &self.vitals_due;
        let ready = self.changed_vitals.extract_if(|id| !due.contains_key(id));
        let ready: Vec<u32> = ready.collect();
        let mut outbox = Vec::new();
        for id in ready {
            let fellowship = self.membership.get(&id);
            let fellowship = fellowship.and_then(|id| self.fellowships.get(id));
            let (Some(fellowship), Some(fellow)) = (fellowship, self.online.get(&id)) else {
                continue;
            };
            let fellow = Arc::new(fellow.clone());
            let members = fellowship.members.iter();
            let watching = members.filter(|member| self.watching.contains(member));
            let told = outbox.len();
            outbox.extend(watching.map(|member| (*member, Event::Vitals(fellow.clone()))));
            // Players who open the panel later get everything then.
            if outbox.len() > told {
                self.vitals_due.insert(id, now + VITALS_INTERVAL);
            }
        }
        outbox
    }

    /// Do what a character asks for, or tell them why not.
    pub(crate) fn act(&mut self, now: f64, actor: u32, action: Action) -> Outbox {
        let mut outbox = self.expire(now);
        let result = match action {
            Action::Create { name, share_xp } => self.create(actor, &name, share_xp),
            Action::Recruit { target } => self.recruit(now, actor, target),
            Action::Quit { disband: false } => self.quit(actor),
            Action::Quit { disband: true } => self.disband(actor),
            Action::Dismiss { target } => self.dismiss(actor, target),
            Action::SetOpen(open) => self.set_open(actor, open),
            Action::SetLeader { target } => self.set_leader(actor, target),
            Action::RequestUpdate(wanted) => {
                if wanted {
                    self.watching.insert(actor);
                } else {
                    self.watching.remove(&actor);
                }
                Ok(self.request_update(actor, wanted))
            }
            Action::Answer { context, accept } => self.answer(actor, context, accept),
            Action::Say(message) => self.say(actor, &message),
        };
        outbox.extend(result.unwrap_or_else(|error| vec![(actor, Event::Error(error))]));
        outbox
    }

    /// Everything that a client which missed some events has to know.
    pub(crate) fn resend(&self, character: u32) -> Outbox {
        let mut outbox = self.request_update(character, true);
        if outbox.is_empty() {
            outbox.push((character, Event::Disband));
        }
        if let Some(invitation) = self.invitations.get(&character) {
            let context = invitation.context;
            let inviter = self.name_of(invitation.inviter);
            outbox.push((character, Event::Invite { context, inviter }));
        }
        outbox
    }

    /// Take a character out of the world. They quit their fellowship.
    pub(crate) fn leave(&mut self, character: u32) -> Outbox {
        self.invitations.remove(&character);
        let outbox = self.quit(character).unwrap_or_default();
        self.online.remove(&character);
        self.accepting.remove(&character);
        self.joining.remove(&character);
        self.offering_loot.remove(&character);
        self.busy.remove(&character);
        self.squelching.remove(&character);
        self.watching.remove(&character);
        self.changed_vitals.remove(&character);
        outbox
    }

    fn create(&mut self, actor: u32, name: &str, share_xp: bool) -> Result<Outbox, Error> {
        if self.membership.contains_key(&actor) {
            return Err(Error::AlreadyInFellowship);
        }
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_NAME_LENGTH
            || name.chars().any(char::is_control)
            || !protocol::is_encodable(name)
        {
            return Err(Error::NameNotPermitted);
        }
        self.last_id += 1;
        let id = self.last_id;
        self.fellowships.insert(
            id,
            Fellowship {
                name: name.to_string(),
                share_xp,
                sharing: Sharing::Nothing,
                open: false,
                leader: actor,
                members: vec![actor],
            },
        );
        self.membership.insert(actor, id);
        self.settle_loot(actor);
        self.decide_sharing(id);
        let mut outbox = Vec::new();
        if let Some(Invitation { context, .. }) = self.invitations.remove(&actor) {
            outbox.push((actor, Event::InviteDone { context }));
        }
        outbox.extend(self.update(id));
        outbox.push((actor, Event::UpdateDone));
        Ok(outbox)
    }

    fn recruit(&mut self, now: f64, actor: u32, target: u32) -> Result<Outbox, Error> {
        let id = self.fellowship_of(actor)?;
        if target == actor {
            return Err(Error::TargetIsSelf);
        }
        self.check_can_add_member(id, actor)?;
        if !self.online.contains_key(&target) {
            return Err(Error::TargetUnavailable);
        }
        if self.invitations.values().any(|it| it.inviter == actor) {
            return Err(Error::AlreadyInviting);
        }
        if let Some(obstacle) = self.obstacle_to(id, target) {
            let event = Event::NotInvited(obstacle, self.name_of(target));
            return Ok(vec![(actor, event)]);
        }
        if self.joining.contains(&target) {
            return self.join(id, target);
        }
        let context = self.next_context;
        self.next_context = context.wrapping_add(1);
        self.invitations.insert(
            target,
            Invitation {
                context,
                fellowship: id,
                inviter: actor,
                expires: now + INVITATION_LIFETIME,
            },
        );
        let inviter = self.name_of(actor);
        Ok(vec![(target, Event::Invite { context, inviter })])
    }

    /// Why someone who's online can't be invited to a fellowship now. The order is ACE's.
    fn obstacle_to(&self, id: u64, target: u32) -> Option<NotInvited> {
        if !self.accepting.contains(&target) || self.squelching.contains(&target) {
            return Some(NotInvited::Unwilling);
        }
        if let Some(theirs) = self.membership.get(&target) {
            return Some(if *theirs == id {
                NotInvited::OwnFellow
            } else {
                NotInvited::OthersFellow
            });
        }
        let is_busy = self.busy.contains(&target) || self.invitations.contains_key(&target);
        is_busy.then_some(NotInvited::Busy)
    }

    /// Whether `inviter` can currently add someone to a fellowship.
    fn check_can_add_member(&self, id: u64, inviter: u32) -> Result<(), Error> {
        if self.membership.get(&inviter) != Some(&id) {
            return Err(Error::NotInFellowship);
        }
        let fellowship = self.fellowships.get(&id).ok_or(Error::NotInFellowship)?;
        if !fellowship.open && fellowship.leader != inviter {
            return Err(Error::MustBeLeader);
        }
        if fellowship.members.len() >= MAX_MEMBERS {
            return Err(Error::Full);
        }
        Ok(())
    }

    fn answer(&mut self, actor: u32, context: u32, accept: bool) -> Result<Outbox, Error> {
        let Entry::Occupied(entry) = self.invitations.entry(actor) else {
            return Err(Error::TimedOut);
        };
        if entry.get().context != context {
            return Err(Error::TimedOut);
        }
        let invitation = entry.remove();
        let (id, inviter) = (invitation.fellowship, invitation.inviter);
        if !accept {
            return Ok(vec![(inviter, Event::Declined(self.name_of(actor)))]);
        }
        // A lot can have changed since the invitation.
        if self.membership.contains_key(&actor) {
            return Err(Error::AlreadyInFellowship);
        }
        self.check_can_add_member(id, inviter)
            .map_err(|error| match error {
                Error::Full => Error::Full,
                // The rest is about the inviter, which isn't this player's
                // business.
                _ => Error::TimedOut,
            })?;
        self.join(id, actor)
    }

    /// Add someone who can join a fellowship.
    fn join(&mut self, id: u64, character: u32) -> Result<Outbox, Error> {
        let fellowship = self.fellowships.get_mut(&id).ok_or(Error::TimedOut)?;
        let others = fellowship.members.clone();
        fellowship.members.push(character);
        self.membership.insert(character, id);
        self.settle_loot(character);
        self.decide_sharing(id);
        let mut outbox = self.request_update(character, true);
        // In a capture, the others weren't told either that this changed how they share. Their
        // clients found out with the next full update.
        if let Some(fellow) = self.online.get(&character).cloned().map(Arc::new) {
            let tell = |member: &u32| (*member, Event::Joined(fellow.clone()));
            outbox.extend(others.iter().map(tell));
        }
        for other in others {
            if self.both_share_loot(character, other) {
                for (to, from) in [(character, other), (other, character)] {
                    outbox.push((to, Event::Loot(Loot::Shared(self.name_of(from)))));
                }
            }
        }
        Ok(outbox)
    }

    fn quit(&mut self, actor: u32) -> Result<Outbox, Error> {
        let id = self.fellowship_of(actor)?;
        Ok(self.remove_member(id, actor, Event::Quit(actor)))
    }

    fn disband(&mut self, actor: u32) -> Result<Outbox, Error> {
        let id = self.fellowship_led_by(actor)?;
        let mut outbox = self.cancel_invitations(|invitation| invitation.fellowship == id);
        let members = self.fellowships.remove(&id).map(|f| f.members);
        for member in members.unwrap_or_default() {
            self.membership.remove(&member);
            outbox.push((member, Event::Disband));
            outbox.push((member, Event::Loot(Loot::AllEnded)));
        }
        Ok(outbox)
    }

    fn dismiss(&mut self, actor: u32, target: u32) -> Result<Outbox, Error> {
        let id = self.fellowship_led_by(actor)?;
        self.check_other_member(id, actor, target)?;
        Ok(self.remove_member(id, target, Event::Dismiss(target)))
    }

    fn set_open(&mut self, actor: u32, open: bool) -> Result<Outbox, Error> {
        let id = self.fellowship_led_by(actor)?;
        let fellowship = self
            .fellowships
            .get_mut(&id)
            .ok_or(Error::NotInFellowship)?;
        let event = Event::SetOpen(open, fellowship.name.clone());
        if fellowship.open == open {
            // Only the leader needs an answer.
            let mut outbox = vec![(actor, event)];
            outbox.extend(self.request_update(actor, true));
            return Ok(outbox);
        }
        fellowship.open = open;
        let tell = |member: &u32| (*member, event.clone());
        let mut outbox: Outbox = fellowship.members.iter().map(tell).collect();
        outbox.extend(self.update(id));
        Ok(outbox)
    }

    fn set_leader(&mut self, actor: u32, target: u32) -> Result<Outbox, Error> {
        let id = self.fellowship_led_by(actor)?;
        self.check_other_member(id, actor, target)?;
        let name = self.name_of(target);
        let fellowship = self
            .fellowships
            .get_mut(&id)
            .ok_or(Error::NotInFellowship)?;
        fellowship.leader = target;
        let tell = |member: &u32| {
            let event = if *member == actor {
                Event::PassedLeadership(name.clone())
            } else {
                Event::NewLeader(name.clone())
            };
            (*member, event)
        };
        let mut outbox: Outbox = fellowship.members.iter().map(tell).collect();
        self.decide_sharing(id);
        outbox.extend(self.update(id));
        Ok(outbox)
    }

    fn say(&self, actor: u32, message: &str) -> Result<Outbox, Error> {
        let id = self.fellowship_of(actor)?;
        if message.trim().is_empty() {
            return Ok(Vec::new());
        }
        if message.chars().count() > MAX_MESSAGE_LENGTH {
            return Err(Error::MessageTooLong);
        }
        let fellowship = self.fellowships.get(&id).ok_or(Error::NotInFellowship)?;
        let name = self.name_of(actor);
        let message: Arc<str> = message.into();
        let tell = |member: &u32| {
            let sender = if *member == actor {
                String::new()
            } else {
                name.clone()
            };
            let message = message.clone();
            (*member, Event::Chat { sender, message })
        };
        Ok(fellowship.members.iter().map(tell).collect())
    }

    fn request_update(&self, actor: u32, wanted: bool) -> Outbox {
        let id = self.membership.get(&actor).filter(|_| wanted);
        let snapshot = id.and_then(|id| self.snapshot(*id));
        snapshot
            .map(|snapshot| (actor, Event::Update(Arc::new(snapshot))))
            .into_iter()
            .collect()
    }

    fn fellowship_of(&self, character: u32) -> Result<u64, Error> {
        let id = self.membership.get(&character);
        id.copied().ok_or(Error::NotInFellowship)
    }

    fn fellowship_led_by(&self, character: u32) -> Result<u64, Error> {
        let id = self.fellowship_of(character)?;
        match self.fellowships.get(&id) {
            Some(fellowship) if fellowship.leader == character => Ok(id),
            _ => Err(Error::MustBeLeader),
        }
    }

    fn check_other_member(&self, id: u64, actor: u32, target: u32) -> Result<(), Error> {
        if target == actor {
            return Err(Error::TargetIsSelf);
        }
        if self.membership.get(&target) != Some(&id) {
            return Err(Error::TargetNotFellow);
        }
        Ok(())
    }

    fn name_of(&self, character: u32) -> String {
        let fellow = self.online.get(&character);
        fellow.map(|fellow| fellow.name.clone()).unwrap_or_default()
    }

    /// Take a member out of a fellowship, and send everyone `event`.
    fn remove_member(&mut self, id: u64, character: u32, event: Event) -> Outbox {
        let mut outbox = self.cancel_invitations(|invitation| invitation.inviter == character);
        self.membership.remove(&character);
        outbox.push((character, event.clone()));
        outbox.push((character, Event::Loot(Loot::AllEnded)));
        let leaver = self.name_of(character);
        let shares = |member: &u32| self.both_share_loot(character, *member);
        let members = self.fellowships.get(&id).map(|it| it.members.clone());
        let others = members.into_iter().flatten().filter(|it| *it != character);
        let others: Vec<(u32, bool)> = others.map(|it| (it, shares(&it))).collect();
        for (other, shared) in &others {
            let name = self.name_of(*other);
            let loot = if *shared {
                Loot::Revoked(name)
            } else {
                Loot::NeverShared(name)
            };
            outbox.push((character, Event::Loot(loot)));
        }
        let Some(fellowship) = self.fellowships.get_mut(&id) else {
            return outbox;
        };
        fellowship.members.retain(|member| *member != character);
        let Some(&longest_standing) = fellowship.members.first() else {
            self.fellowships.remove(&id);
            return outbox;
        };
        let everyone = fellowship.members.clone();
        for (other, shared) in others {
            outbox.push((other, event.clone()));
            if shared {
                // Only the leader can dismiss someone.
                let is_theirs = matches!(event, Event::Dismiss(_)) && other == fellowship.leader;
                let loot = if is_theirs { Loot::Ended } else { Loot::Lost };
                outbox.push((other, Event::Loot(loot(leaver.clone()))));
            }
        }
        if fellowship.leader == character {
            fellowship.leader = longest_standing;
            let event = Event::NewLeader(self.name_of(longest_standing));
            outbox.extend(everyone.iter().map(|member| (*member, event.clone())));
        }
        self.decide_sharing(id);
        outbox.extend(self.update(id));
        outbox
    }

    /// Take back the invitations that `cancelled` picks.
    fn cancel_invitations(&mut self, cancelled: impl Fn(&Invitation) -> bool) -> Outbox {
        let mut outbox = Vec::new();
        self.invitations.retain(|invitee, invitation| {
            if !cancelled(invitation) {
                return true;
            }
            let context = invitation.context;
            outbox.push((*invitee, Event::InviteDone { context }));
            false
        });
        outbox
    }

    /// Decide how the members share experience from now on. In a capture, a leader and a fellow
    /// whose levels were 10 apart went on sharing when it became 11, so new levels alone
    /// don't change it. In ACE, they do.
    fn decide_sharing(&mut self, id: u64) {
        let fellowship = self.fellowships.get(&id);
        let Some(sharing) = fellowship.map(|it| self.sharing_for(it)) else {
            return;
        };
        if let Some(fellowship) = self.fellowships.get_mut(&id) {
            fellowship.sharing = sharing;
        }
    }

    /// How members with these levels share experience. The captures have all of these cases,
    /// and ACE has the same rules (`CalculateXPSharing` in `Entity/Fellowship.cs`).
    fn sharing_for(&self, fellowship: &Fellowship) -> Sharing {
        let level = |id: &u32| self.online.get(id).map(|fellow| fellow.level);
        let Some(leader) = level(&fellowship.leader).filter(|_| fellowship.share_xp) else {
            return Sharing::Nothing;
        };
        let levels = || fellowship.members.iter().filter_map(level);
        let furthest = levels().map(|it| it.abs_diff(leader)).max();
        let furthest = furthest.unwrap_or_default();
        if furthest <= EVEN_WITHIN || levels().all(|it| it >= EVEN_FROM) {
            Sharing::Evenly
        } else if furthest <= SHARED_WITHIN {
            Sharing::ByLevel
        } else {
            Sharing::Nothing
        }
    }

    /// Who gets how much of the experience that a character earned with a monster, from 0 to 1,
    /// before it counts how far away they are.
    pub(crate) fn shares(&self, earner: u32) -> Vec<(u32, f64)> {
        let id = self.membership.get(&earner);
        let fellowship = id.and_then(|id| self.fellowships.get(id));
        let Some(fellowship) = fellowship else {
            return vec![(earner, 1.0)];
        };
        let members = fellowship.members.iter();
        match fellowship.sharing {
            Sharing::Nothing => vec![(earner, 1.0)],
            Sharing::Evenly => {
                let share = EVEN_SHARES.get(fellowship.members.len().saturating_sub(1));
                let share = share.copied().unwrap_or_default();
                members.map(|member| (*member, share)).collect()
            }
            Sharing::ByLevel => {
                let next = members.filter_map(|id| {
                    let level = self.online.get(id)?.level;
                    Some((*id, experience_to_next_level(level) as f64))
                });
                let next: Vec<_> = next.collect();
                let total: f64 = next.iter().map(|it| it.1).sum();
                next.into_iter().map(|(id, it)| (id, it / total)).collect()
            }
        }
    }

    /// The others in the fellowship of this character, whether or not they share experience.
    pub(crate) fn fellows(&self, character: u32) -> Vec<u32> {
        let id = self.membership.get(&character);
        let fellowship = id.and_then(|id| self.fellowships.get(id));
        let members = fellowship.map_or(&[][..], |it| &it.members);
        let others = members.iter().filter(|it| **it != character);
        others.copied().collect()
    }

    /// The name of the fellowship that this character is in.
    pub(crate) fn fellowship_name(&self, character: u32) -> Option<&str> {
        let id = self.fellowship_of(character).ok()?;
        Some(&self.fellowships.get(&id)?.name)
    }

    fn snapshot(&self, id: u64) -> Option<Snapshot> {
        let fellowship = self.fellowships.get(&id)?;
        Some(Snapshot {
            name: fellowship.name.clone(),
            leader: fellowship.leader,
            sharing: fellowship.sharing,
            open: fellowship.open,
            members: fellowship
                .members
                .iter()
                .filter_map(|member| self.online.get(member).cloned())
                .collect(),
        })
    }

    /// Send every member the state of their fellowship.
    fn update(&self, id: u64) -> Outbox {
        let Some(snapshot) = self.snapshot(id).map(Arc::new) else {
            return Vec::new();
        };
        let event = |member: &Fellow| (member.id, Event::Update(snapshot.clone()));
        snapshot.members.iter().map(event).collect()
    }
}

#[cfg(test)]
impl Fellowships {
    /// Put characters who are in the world in a fellowship. The first one leads it.
    pub(crate) fn found(&mut self, members: &[u32], share_xp: bool) {
        self.last_id += 1;
        let fellowship = Fellowship {
            name: "F".into(),
            share_xp,
            sharing: Sharing::Nothing,
            open: false,
            leader: members[0],
            members: members.to_vec(),
        };
        self.fellowships.insert(self.last_id, fellowship);
        let id = self.last_id;
        self.membership.extend(members.iter().map(|it| (*it, id)));
        self.decide_sharing(id);
        self.assert_consistent();
    }

    pub(crate) fn assert_consistent(&self) {
        let mut members = 0;
        for (id, fellowship) in &self.fellowships {
            assert!((1..=MAX_MEMBERS).contains(&fellowship.members.len()));
            assert!(fellowship.members.contains(&fellowship.leader));
            for member in &fellowship.members {
                assert_eq!(self.membership.get(member), Some(id));
                assert!(self.online.contains_key(member));
            }
            members += fellowship.members.len();
        }
        // So nobody is in two of them, or in one twice.
        assert_eq!(members, self.membership.len());
        for (invitee, invitation) in &self.invitations {
            assert!(self.online.contains_key(invitee));
            assert!(!self.membership.contains_key(invitee));
            let inviter = self.membership.get(&invitation.inviter);
            assert_eq!(inviter, Some(&invitation.fellowship));
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.online.is_empty() && self.fellowships.is_empty() && self.invitations.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1000.0;

    fn fellow(id: u32) -> Fellow {
        Fellow::new(id, &format!("Player {id}"), &CharacterStats::new())
    }

    fn online(ids: impl IntoIterator<Item = u32>) -> Fellowships {
        let mut fellowships = Fellowships::default();
        for id in ids {
            fellowships.enter(fellow(id), true);
        }
        fellowships
    }

    fn create(name: &str) -> Action {
        Action::Create {
            name: name.into(),
            share_xp: true,
        }
    }

    #[test]
    fn long_character_names_are_cut_off() {
        let fellow = Fellow::new(1, &"é".repeat(10_000), &CharacterStats::new());
        assert_eq!(fellow.name, "é".repeat(32));
    }

    #[test]
    fn creator_is_the_only_member_and_leads() {
        let mut f = online([1]);
        let snapshot = Snapshot {
            name: "Roadhouse".into(),
            leader: 1,
            sharing: Sharing::Evenly,
            open: false,
            members: vec![fellow(1)],
        };
        assert_eq!(
            f.act(NOW, 1, create("  Roadhouse ")),
            [
                (1, Event::Update(Arc::new(snapshot))),
                (1, Event::UpdateDone)
            ]
        );
    }

    /// A fellowship of characters with these levels, whose leader is the first one.
    fn with_levels(levels: &[u32], share_xp: bool) -> Fellowships {
        let ids: Vec<u32> = (1..=levels.len() as u32).collect();
        let mut f = Fellowships::default();
        for (id, level) in ids.iter().zip(levels) {
            let fellow = Fellow {
                level: *level,
                ..fellow(*id)
            };
            f.enter(fellow, true);
        }
        f.found(&ids, share_xp);
        f
    }

    /// The levels are from the captures, apart from the limits.
    #[test]
    fn levels_decide_how_fellows_share_experience() {
        for (levels, expected) in [
            (&[8][..], Sharing::Evenly),
            (&[20, 15, 25], Sharing::Evenly),
            (&[19, 12], Sharing::ByLevel),
            (&[19, 11, 17, 18, 20], Sharing::ByLevel),
            (&[20, 30], Sharing::ByLevel),
            (&[20, 31], Sharing::Nothing),
            (&[20, 9], Sharing::Nothing),
            (&[275, 47], Sharing::Nothing),
            (&[50, 275], Sharing::Evenly),
            // Only how far they are from the leader counts.
            (&[20, 11, 30], Sharing::ByLevel),
        ] {
            let sharing = |f: Fellowships| f.snapshot(1).unwrap().sharing;
            assert_eq!(sharing(with_levels(levels, true)), expected, "{levels:?}");
            assert_eq!(sharing(with_levels(levels, false)), Sharing::Nothing);
        }
    }

    #[test]
    fn fellows_who_share_evenly_get_more_together() {
        let share = |members| {
            let shares = with_levels(&vec![60; members], true).shares(1);
            assert_eq!(shares.len(), members);
            assert!(shares.iter().all(|it| it.1 == shares[0].1));
            shares[0].1
        };
        let shares: Vec<f64> = (1..=9).map(share).collect();
        assert_eq!(shares[..8], [1.0, 0.75, 0.6, 0.55, 0.5, 0.45, 0.4, 0.35]);
        assert_eq!((shares[8] * 18_000.0).round(), 5600.0);
    }

    /// In the captures, players got this much of the 1000 for a Carrion Shreth.
    #[test]
    fn fellows_with_other_levels_share_by_level() {
        for (levels, expected) in [(&[19, 11, 17, 18, 20][..], 254.0), (&[18, 18, 8], 474.0)] {
            let shares = with_levels(levels, true).shares(1);
            assert_eq!((shares[0].1 * 1000.0).round(), expected);
            let total: f64 = shares.iter().map(|it| it.1).sum();
            assert!((total - 1.0).abs() < 1e-9);
        }
    }

    /// As in a capture, where that player got 474 of 1000 before, and 516 after.
    #[test]
    fn new_levels_change_the_shares_but_not_whether_fellows_share() {
        let mut f = with_levels(&[18, 18, 8], true);
        let risen = Fellow {
            level: 19,
            ..fellow(1)
        };
        f.change(NOW, risen);
        assert_eq!((f.shares(1)[0].1 * 1000.0).round(), 516.0);
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::ByLevel);
        // They're too far apart once the other one leaves.
        f.act(NOW, 2, Action::Quit { disband: false });
        assert_eq!(f.shares(1), [(1, 1.0)]);
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::Nothing);
    }

    #[test]
    fn whoever_joins_can_change_how_fellows_share() {
        for (level, sharing, shares) in [
            (25, Sharing::Evenly, 2),
            (28, Sharing::ByLevel, 2),
            (31, Sharing::Nothing, 1),
        ] {
            let mut f = Fellowships::default();
            for (id, level) in [(1, 20), (2, level)] {
                let fellow = Fellow {
                    level,
                    ..fellow(id)
                };
                f.enter(fellow, true);
            }
            f.act(NOW, 1, create("F"));
            assert_eq!(f.shares(1), [(1, 1.0)]);
            let invite = f.act(NOW, 1, Action::Recruit { target: 2 });
            let [(2, Event::Invite { context, .. })] = invite[..] else {
                panic!("{invite:?}");
            };
            let accept = true;
            let told = f.act(NOW, 2, Action::Answer { context, accept });
            let [(2, Event::Update(update)), (1, Event::Joined(_))] = &told[..] else {
                panic!("{told:?}");
            };
            assert_eq!(update.sharing, sharing);
            assert_eq!(f.shares(1).len(), shares);
        }
    }

    #[test]
    fn a_new_leader_can_change_how_fellows_share() {
        let mut f = with_levels(&[20, 10, 31], true);
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::Nothing);
        f.act(NOW, 3, Action::Quit { disband: false });
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::ByLevel);

        let mut f = with_levels(&[10, 18, 26], true);
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::Nothing);
        f.act(NOW, 1, Action::SetLeader { target: 2 });
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::ByLevel);
    }

    #[test]
    fn without_sharing_everyone_keeps_their_experience() {
        assert_eq!(with_levels(&[10, 10], false).shares(2), [(2, 1.0)]);
        assert_eq!(with_levels(&[10, 90], true).shares(2), [(2, 1.0)]);
        assert_eq!(online([1]).shares(1), [(1, 1.0)]);
    }

    #[test]
    fn cannot_create_a_second_fellowship() {
        let mut f = online([1]);
        f.act(NOW, 1, create("First"));
        assert_eq!(
            f.act(NOW, 1, create("Second")),
            [(1, Event::Error(Error::AlreadyInFellowship))]
        );
    }

    #[test]
    fn names_are_checked() {
        let mut f = online([1]);
        let refused = [(1, Event::Error(Error::NameNotPermitted))];
        for name in ["", " \t ", "a\nb", "\u{7f}", "\u{81}", "日本", "😀"] {
            assert_eq!(f.act(NOW, 1, create(name)), refused, "{name:?}");
        }
        assert_eq!(f.act(NOW, 1, create(&"é".repeat(33))), refused);
        assert_eq!(f.act(NOW, 1, create(&"é€".repeat(16))).len(), 2);
    }

    /// A fellow whose maximum health is this much higher.
    fn healthier(id: u32, by: u32) -> Fellow {
        let mut fellow = fellow(id);
        fellow.max_vitals[0] += by;
        fellow
    }

    fn vitals(fellow: Fellow) -> Event {
        Event::Vitals(Arc::new(fellow))
    }

    #[test]
    fn only_the_latest_vitals_are_told_after_a_while() {
        let mut f = led_by_1(1..=3, &[2]);
        f.act(NOW, 1, Action::RequestUpdate(true));
        let told = |by| vec![(1, vitals(healthier(2, by)))];
        assert_eq!(f.change(NOW, healthier(2, 1)), told(1));
        assert_eq!(f.change(NOW + 1.0, healthier(2, 2)), []);
        assert_eq!(f.change(NOW + 2.0, healthier(2, 3)), []);
        // Each player has their own limit.
        let own = [(1, vitals(healthier(1, 1)))];
        assert_eq!(f.change(NOW + 2.0, healthier(1, 1)), own);
        assert_eq!(f.expire(NOW + 4.9), []);
        assert_eq!(f.expire(NOW + 5.0), told(3));
        assert_eq!(f.expire(NOW + 100.0), []);
        assert_eq!(f.change(NOW + 100.0, healthier(2, 3)), [], "the same");

        // It's not for long if the clock is set back.
        assert_eq!(f.change(NOW + 100.0, healthier(2, 4)), told(4));
        assert_eq!(f.change(0.0, healthier(2, 5)), told(5));
        f.expire(200.0);
        assert!(f.vitals_due.is_empty() && f.changed_vitals.is_empty());
    }

    #[test]
    fn fellows_see_who_gets_hurt() {
        let mut f = led_by_1(1..=2, &[2]);
        f.act(NOW, 1, Action::RequestUpdate(true));
        let hurt = Fellow {
            vitals: [7, 8, 9],
            ..healthier(2, 0)
        };
        assert_eq!(f.set_vitals(NOW, 2, [7, 8, 9]), [(1, vitals(hurt))]);
        assert_eq!(f.set_vitals(NOW, 5, [7, 8, 9]), [], "nobody's here");
    }

    #[test]
    fn a_new_level_is_told_to_everyone_in_the_fellowship() {
        let mut f = with_levels(&[20, 30, 20], true);
        f.enter(fellow(4), true);
        let at = |id, level| Fellow {
            level,
            ..fellow(id)
        };
        let expected = |member| (member, Event::Level(Arc::new(at(2, 33))));
        assert_eq!(f.change(NOW, at(2, 33)), [1, 2, 3].map(expected));
        // Nothing changed, or nobody's there to be told.
        assert_eq!(f.change(NOW, at(2, 33)), []);
        assert_eq!(f.change(NOW, at(4, 9)), []);
        // They still share as before, as in a capture.
        assert_eq!(f.snapshot(1).unwrap().sharing, Sharing::ByLevel);
    }

    /// Fellowship 1 with the players 1 to 4, of whom all but 3 share loot.
    fn looters() -> Fellowships {
        let mut f = online(1..=4);
        for id in [1, 2, 4] {
            f.offer_loot(id, true);
        }
        f.act(NOW, 1, create("Roadhouse"));
        for id in 2..=4 {
            join(&mut f, 1, id);
        }
        f
    }

    /// Who is told what about loot.
    fn loot(outbox: Outbox) -> Vec<(u32, Loot)> {
        let loot = outbox.into_iter().filter_map(|(to, event)| match event {
            Event::Loot(loot) => Some((to, loot)),
            _ => None,
        });
        loot.collect()
    }

    fn name(id: u32) -> String {
        fellow(id).name
    }

    #[test]
    fn two_fellows_share_loot_if_both_want_that() {
        let f = looters();
        for (one, other, expected) in [
            (1, 2, true),
            (4, 2, true),
            (1, 3, false),
            (3, 2, false),
            (1, 9, false),
            (8, 9, false),
        ] {
            assert_eq!(f.share_loot(one, other), expected, "{one} {other}");
            assert_eq!(f.share_loot(other, one), expected, "{other} {one}");
        }
        let members = f.snapshot(1).unwrap().members;
        let flags: Vec<bool> = members.iter().map(|it| it.shares_loot).collect();
        assert_eq!(flags, [true, true, false, true]);
    }

    #[test]
    fn a_new_fellow_and_those_who_share_loot_are_told() {
        let mut f = looters();
        f.leave(4);
        f.enter(fellow(4), true);
        f.offer_loot(4, true);
        let context = invite(&mut f, NOW, 1, 4);
        let told = loot(f.act(NOW, 4, answer(context, true)));
        let shared = |to, from| (to, Loot::Shared(name(from)));
        let expected = [shared(4, 1), shared(1, 4), shared(4, 2), shared(2, 4)];
        assert_eq!(told, expected);
    }

    #[test]
    fn changing_the_option_counts_from_the_next_fellowship_on() {
        let mut f = looters();
        f.offer_loot(3, true);
        f.offer_loot(2, false);
        f.change(NOW, healthier(2, 1));
        f.change(NOW, healthier(3, 1));
        assert!(f.share_loot(1, 2) && !f.share_loot(1, 3));
        f.act(NOW, 2, QUIT);
        f.act(NOW, 3, QUIT);
        assert!(!f.share_loot(1, 2), "not in the same one");
        join(&mut f, 1, 2);
        join(&mut f, 1, 3);
        assert!(!f.share_loot(1, 2) && f.share_loot(1, 3));
    }

    #[test]
    fn everyone_is_told_whose_kills_they_cannot_loot_anymore() {
        let leaver = |id, others: [(u32, bool); 3]| {
            let others = others.map(|(other, shared)| match shared {
                true => (id, Loot::Revoked(name(other))),
                false => (id, Loot::NeverShared(name(other))),
            });
            [vec![(id, Loot::AllEnded)], others.to_vec()].concat()
        };
        let mut told = leaver(2, [(1, true), (3, false), (4, true)]);
        told.extend([1, 4].map(|it| (it, Loot::Lost(name(2)))));
        assert_eq!(loot(looters().act(NOW, 2, QUIT)), told);

        // Whoever dismissed them reads something else.
        let mut told = leaver(2, [(1, true), (3, false), (4, true)]);
        told.extend([(1, Loot::Ended(name(2))), (4, Loot::Lost(name(2)))]);
        let dismiss = Action::Dismiss { target: 2 };
        assert_eq!(loot(looters().act(NOW, 1, dismiss)), told);

        let told = leaver(3, [(1, false), (2, false), (4, false)]);
        assert_eq!(loot(looters().act(NOW, 3, QUIT)), told);

        let end = Action::Quit { disband: true };
        let told = [1, 2, 3, 4].map(|it| (it, Loot::AllEnded));
        assert_eq!(loot(looters().act(NOW, 1, end)), told);
    }

    #[test]
    fn vitals_that_nobody_was_told_about_do_not_delay_the_next() {
        let mut f = led_by_1(1..=2, &[]);
        f.act(NOW, 1, Action::RequestUpdate(true));
        assert_eq!(f.change(NOW, healthier(2, 1)), [], "not a fellow yet");
        join(&mut f, 1, 2);
        let told = [(1, vitals(healthier(2, 2)))];
        assert_eq!(f.change(NOW + 1.0, healthier(2, 2)), told);

        // The same goes for a fellow while no panel is open.
        f.act(NOW + 10.0, 1, Action::RequestUpdate(false));
        assert_eq!(f.change(NOW + 10.0, healthier(2, 3)), []);
        f.act(NOW + 11.0, 1, Action::RequestUpdate(true));
        let told = [(1, vitals(healthier(2, 4)))];
        assert_eq!(f.change(NOW + 11.0, healthier(2, 4)), told);
    }

    #[test]
    fn panels_stay_open_between_fellowships() {
        let mut f = led_by_1(1..=3, &[2]);
        f.act(NOW, 3, create("Rivals"));
        f.act(NOW, 2, Action::RequestUpdate(true));
        f.act(NOW, 2, QUIT);
        assert_eq!(f.change(NOW, healthier(1, 1)), []);
        join(&mut f, 3, 2);
        let told = [(2, vitals(healthier(3, 1)))];
        assert_eq!(f.change(NOW, healthier(3, 1)), told);
    }

    #[test]
    fn nobody_watches_after_logging_in_again() {
        let mut f = led_by_1(1..=3, &[2]);
        f.act(NOW, 3, Action::RequestUpdate(true));
        f.leave(3);
        f.enter(fellow(3), true);
        join(&mut f, 1, 3);
        assert_eq!(f.change(NOW, healthier(2, 1)), []);
        f.leave(2);
        assert!(f.watching.is_empty() && f.changed_vitals.is_empty());
    }

    /// What `inviter` gets if `target` is busy.
    fn busy(inviter: u32, target: u32) -> Outbox {
        let name = fellow(target).name;
        vec![(inviter, Event::NotInvited(NotInvited::Busy, name))]
    }

    fn error(character: u32, error: Error) -> Outbox {
        vec![(character, Event::Error(error))]
    }

    fn recruit(target: u32) -> Action {
        Action::Recruit { target }
    }

    fn answer(context: u32, accept: bool) -> Action {
        Action::Answer { context, accept }
    }

    /// Have `inviter` invite `target`. Returns the context of the invitation.
    fn invite(f: &mut Fellowships, now: f64, inviter: u32, target: u32) -> u32 {
        match &f.act(now, inviter, recruit(target))[..] {
            [
                (
                    to,
                    Event::Invite {
                        context,
                        inviter: name,
                    },
                ),
            ] if *to == target && *name == f.online[&inviter].name => *context,
            other => panic!("expected an invitation: {other:?}"),
        }
    }

    fn join(f: &mut Fellowships, inviter: u32, target: u32) {
        let context = invite(f, NOW, inviter, target);
        f.act(NOW, target, answer(context, true));
        assert_eq!(f.membership.get(&inviter), f.membership.get(&target));
    }

    /// Fellowship 1's leader is player 1. Everyone in `ids` is online.
    fn led_by_1(ids: impl IntoIterator<Item = u32>, members: &[u32]) -> Fellowships {
        let mut f = online(ids);
        f.act(NOW, 1, create("Roadhouse"));
        for member in members {
            join(&mut f, 1, *member);
        }
        f
    }

    #[test]
    fn accepting_joins_the_fellowship() {
        let mut f = led_by_1(1..=2, &[]);
        let context = invite(&mut f, NOW, 1, 2);
        let outbox = f.act(NOW, 2, answer(context, true));
        let [(2, Event::Update(snapshot)), (1, Event::Joined(joined))] = &outbox[..] else {
            panic!("{outbox:?}")
        };
        assert_eq!(snapshot.members, [fellow(1), fellow(2)]);
        assert_eq!(snapshot.leader, 1);
        assert_eq!(**joined, fellow(2));
        assert_eq!(
            f.act(NOW, 2, answer(context, true)),
            error(2, Error::TimedOut)
        );
    }

    #[test]
    fn an_answer_must_match_the_invitation() {
        let mut f = led_by_1(1..=3, &[]);
        let context = invite(&mut f, NOW, 1, 2);
        let timed_out = |id| error(id, Error::TimedOut);
        assert_eq!(f.act(NOW, 3, answer(context, true)), timed_out(3));
        assert_eq!(f.act(NOW, 1, answer(context, true)), timed_out(1));
        let wrong = context.wrapping_add(1);
        assert_eq!(f.act(NOW, 2, answer(wrong, true)), timed_out(2));
        assert_eq!(f.act(NOW, 2, answer(wrong, false)), timed_out(2));
        // None of that used the invitation up.
        assert_eq!(f.act(NOW, 2, answer(context, true)).len(), 2);
    }

    #[test]
    fn contexts_are_not_reused() {
        let mut f = led_by_1(1..=2, &[]);
        let first = invite(&mut f, NOW, 1, 2);
        f.act(NOW, 2, answer(first, false));
        let second = invite(&mut f, NOW + 60.0, 1, 2);
        assert_ne!(first, second);
        assert_eq!(
            f.act(NOW + 60.0, 2, answer(first, true)),
            error(2, Error::TimedOut)
        );
    }

    #[test]
    fn recruiting_needs_a_fellowship_a_target_and_the_right_to() {
        let mut f = led_by_1(1..=4, &[2]);
        f.act(NOW, 4, create("Rivals"));
        for (actor, target, reason) in [
            (3, 2, Error::NotInFellowship),
            (1, 1, Error::TargetIsSelf),
            (2, 3, Error::MustBeLeader),
            (1, 99, Error::TargetUnavailable),
        ] {
            let outbox = f.act(NOW, actor, recruit(target));
            assert_eq!(outbox, error(actor, reason));
        }
    }

    #[test]
    fn some_cannot_be_invited() {
        let mut f = led_by_1(1..=4, &[2]);
        f.act(NOW, 4, create("Rivals"));
        f.accept_invitations(3, false);
        let mut refuses = |target, reason| {
            let event = Event::NotInvited(reason, fellow(target).name);
            assert_eq!(f.act(NOW, 1, recruit(target)), [(1, event)]);
            f.accept_invitations(target, false);
        };
        refuses(2, NotInvited::OwnFellow);
        refuses(3, NotInvited::Unwilling);
        refuses(4, NotInvited::OthersFellow);
        // They don't want any now, and that comes first.
        refuses(2, NotInvited::Unwilling);
        refuses(4, NotInvited::Unwilling);
        f.accept_invitations(3, true);
        invite(&mut f, NOW, 1, 3);
        f.leave(3);
        assert!(!f.accepting.contains(&3));
    }

    #[test]
    fn a_player_has_one_pending_invitation() {
        let mut f = led_by_1(1..=4, &[]);
        f.act(NOW, 3, create("Rivals"));
        let context = invite(&mut f, NOW, 1, 2);
        assert_eq!(f.act(NOW, 3, recruit(2)), busy(3, 2));
        // The inviter has to wait for the answer too.
        for target in [2, 4] {
            let waits = error(1, Error::AlreadyInviting);
            assert_eq!(f.act(NOW, 1, recruit(target)), waits);
        }
        let declined = [(1, Event::Declined(fellow(2).name))];
        assert_eq!(f.act(NOW, 2, answer(context, false)), declined);
        invite(&mut f, NOW, 1, 2);
    }

    #[test]
    fn some_join_without_being_asked() {
        let mut f = led_by_1(1..=3, &[]);
        f.accept_at_once(2, true);
        f.set_busy(2, true);
        assert_eq!(f.act(NOW, 1, recruit(2)), busy(1, 2));
        f.set_busy(2, false);
        let outbox = f.act(NOW, 1, recruit(2));
        expect(outbox[..1].to_vec(), &[(2, "update: 1 leads [1, 2]")]);
        assert_eq!(outbox[1..], [(1, Event::Joined(Arc::new(fellow(2))))]);

        f.leave(2);
        assert!(f.joining.is_empty());
        f.accept_at_once(3, true);
        f.accept_at_once(3, false);
        invite(&mut f, NOW, 1, 3);
    }

    #[test]
    fn invitations_expire() {
        let mut f = led_by_1(1..=2, &[]);
        let context = invite(&mut f, NOW, 1, 2);
        assert_eq!(f.expire(NOW + 14.9), []);
        let expired = |context| {
            [
                (2, Event::TooLate(fellow(1).name)),
                (2, Event::InviteDone { context }),
                (1, Event::Unanswered(fellow(2).name)),
            ]
        };
        assert_eq!(f.expire(NOW + 15.0), expired(context));
        assert!(f.invitations.is_empty());

        // Acting expires them too, before anything else happens.
        let context = invite(&mut f, NOW + 15.0, 1, 2);
        let outbox = f.act(NOW + 30.0, 2, answer(context, true));
        assert_eq!(outbox[..3], expired(context));
        assert_eq!(outbox[3..], error(2, Error::TimedOut));
    }

    #[test]
    fn a_fellowship_has_nine_members() {
        let mut f = led_by_1(1..=12, &[2, 3, 4, 5, 6, 7, 8]);
        f.act(NOW, 1, Action::SetOpen(true));
        let first = invite(&mut f, NOW, 1, 9);
        let second = invite(&mut f, NOW, 2, 10);
        assert_eq!(f.act(NOW, 9, answer(first, true)).len(), 9);
        assert_eq!(f.act(NOW, 10, answer(second, true)), error(10, Error::Full));
        assert_eq!(f.act(NOW, 1, recruit(11)), error(1, Error::Full));
    }

    #[test]
    fn creating_a_fellowship_cancels_your_invitation() {
        let mut f = led_by_1(1..=2, &[]);
        let context = invite(&mut f, NOW, 1, 2);
        let outbox = f.act(NOW, 2, create("Mine"));
        assert_eq!(outbox[0], (2, Event::InviteDone { context }));
        assert_eq!(
            f.act(NOW, 2, answer(context, true)),
            error(2, Error::TimedOut)
        );
    }

    const QUIT: Action = Action::Quit { disband: false };
    const DISBAND: Action = Action::Quit { disband: true };

    fn dismiss(target: u32) -> Action {
        Action::Dismiss { target }
    }

    /// Who gets which events, without the contents of the updates.
    fn summary(outbox: &[(u32, Event)]) -> Vec<(u32, String)> {
        let name = |event: &Event| match event {
            Event::Update(f) => {
                let ids: Vec<u32> = f.members.iter().map(|m| m.id).collect();
                format!("update: {} leads {ids:?}", f.leader)
            }
            other => format!("{other:?}"),
        };
        outbox.iter().map(|(id, e)| (*id, name(e))).collect()
    }

    /// Compares everything apart from what they read about loot.
    fn expect(mut outbox: Outbox, expected: &[(u32, &str)]) {
        outbox.retain(|(_, event)| !matches!(event, Event::Loot(_)));
        let expected: Vec<_> = expected
            .iter()
            .map(|(id, e)| (*id, e.to_string()))
            .collect();
        assert_eq!(summary(&outbox), expected);
    }

    #[test]
    fn quitting_passes_leadership_to_the_longest_standing_member() {
        let mut f = led_by_1(1..=9, &[7, 3]);
        expect(
            f.act(NOW, 1, QUIT),
            &[
                (1, "Quit(1)"),
                (7, "Quit(1)"),
                (3, "Quit(1)"),
                (7, "NewLeader(\"Player 7\")"),
                (3, "NewLeader(\"Player 7\")"),
                (7, "update: 7 leads [7, 3]"),
                (3, "update: 7 leads [7, 3]"),
            ],
        );
        expect(
            f.act(NOW, 3, QUIT),
            &[(3, "Quit(3)"), (7, "Quit(3)"), (7, "update: 7 leads [7]")],
        );
        expect(f.act(NOW, 7, QUIT), &[(7, "Quit(7)")]);
        assert!(f.fellowships.is_empty() && f.membership.is_empty());
        assert_eq!(f.act(NOW, 7, QUIT), error(7, Error::NotInFellowship));
    }

    #[test]
    fn disbanding_is_for_the_leader() {
        let mut f = led_by_1(1..=2, &[2]);
        assert_eq!(f.act(NOW, 2, DISBAND), error(2, Error::MustBeLeader));
        expect(f.act(NOW, 1, DISBAND), &[(1, "Disband"), (2, "Disband")]);
        assert!(f.fellowships.is_empty() && f.membership.is_empty());
    }

    #[test]
    fn dismissing_is_for_the_leader_and_only_covers_other_members() {
        let mut f = led_by_1(1..=4, &[2, 3]);
        f.act(NOW, 4, create("Rivals"));
        for (actor, target, reason) in [
            (2, 3, Error::MustBeLeader),
            (4, 3, Error::TargetNotFellow),
            (1, 4, Error::TargetNotFellow),
            (1, 99, Error::TargetNotFellow),
            (1, 1, Error::TargetIsSelf),
        ] {
            assert_eq!(f.act(NOW, actor, dismiss(target)), error(actor, reason));
        }
        expect(
            f.act(NOW, 1, dismiss(2)),
            &[
                (2, "Dismiss(2)"),
                (1, "Dismiss(2)"),
                (3, "Dismiss(2)"),
                (1, "update: 1 leads [1, 3]"),
                (3, "update: 1 leads [1, 3]"),
            ],
        );
        assert_eq!(f.act(NOW, 2, dismiss(1)), error(2, Error::NotInFellowship));
    }

    #[test]
    fn opening_is_for_the_leader() {
        let mut f = led_by_1(1..=2, &[2]);
        let open = Action::SetOpen(true);
        assert_eq!(f.act(NOW, 2, open.clone()), error(2, Error::MustBeLeader));
        expect(
            f.act(NOW, 1, open.clone()),
            &[
                (1, "SetOpen(true, \"Roadhouse\")"),
                (2, "SetOpen(true, \"Roadhouse\")"),
                (1, "update: 1 leads [1, 2]"),
                (2, "update: 1 leads [1, 2]"),
            ],
        );
        // Doing it again changes nothing, so it's no way to spam the others.
        expect(
            f.act(NOW, 1, open),
            &[
                (1, "SetOpen(true, \"Roadhouse\")"),
                (1, "update: 1 leads [1, 2]"),
            ],
        );
    }

    #[test]
    fn leadership_goes_to_another_member() {
        let mut f = led_by_1(1..=4, &[2, 3]);
        let lead = |target| Action::SetLeader { target };
        assert_eq!(f.act(NOW, 2, lead(2)), error(2, Error::MustBeLeader));
        assert_eq!(f.act(NOW, 1, lead(4)), error(1, Error::TargetNotFellow));
        assert_eq!(f.act(NOW, 1, lead(1)), error(1, Error::TargetIsSelf));
        expect(
            f.act(NOW, 1, lead(3)),
            &[
                (1, "PassedLeadership(\"Player 3\")"),
                (2, "NewLeader(\"Player 3\")"),
                (3, "NewLeader(\"Player 3\")"),
                (1, "update: 3 leads [1, 2, 3]"),
                (2, "update: 3 leads [1, 2, 3]"),
                (3, "update: 3 leads [1, 2, 3]"),
            ],
        );
    }

    #[test]
    fn updates_are_sent_on_request() {
        let mut f = led_by_1(1..=3, &[2]);
        let request = Action::RequestUpdate;
        expect(
            f.act(NOW, 2, request(true)),
            &[(2, "update: 1 leads [1, 2]")],
        );
        expect(f.act(NOW, 2, request(false)), &[]);
        expect(f.act(NOW, 3, request(true)), &[]);
    }

    /// Whatever takes away the inviter's right to recruit also makes their
    /// invitations useless.
    #[test]
    fn invitations_are_checked_again_when_accepted() {
        type Change = fn(&mut Fellowships) -> Outbox;
        // Player 2 invites player 3 to player 1's open fellowship.
        let changes: [(&str, Change); 8] = [
            ("inviter quits", |f| f.act(NOW, 2, QUIT)),
            ("inviter is dismissed", |f| f.act(NOW, 1, dismiss(2))),
            ("inviter logs out", |f| f.leave(2)),
            ("disbanded", |f| f.act(NOW, 1, DISBAND)),
            ("closed", |f| f.act(NOW, 1, Action::SetOpen(false))),
            ("inviter starts another", |f| {
                f.act(NOW, 2, QUIT);
                f.act(NOW, 2, create("Other"))
            }),
            ("disbanded and created again", |f| {
                f.act(NOW, 1, DISBAND);
                f.act(NOW, 2, create("Roadhouse"))
            }),
            ("invitee logs in again", |f| {
                f.leave(3);
                f.enter(fellow(3), true);
                Vec::new()
            }),
        ];
        for (what, change) in changes {
            let mut f = led_by_1(1..=3, &[2]);
            f.act(NOW, 1, Action::SetOpen(true));
            let context = invite(&mut f, NOW, 2, 3);
            change(&mut f);
            assert_eq!(
                f.act(NOW, 3, answer(context, true)),
                error(3, Error::TimedOut),
                "{what}"
            );
            assert!(!f.membership.contains_key(&3), "{what}");
        }
    }

    #[test]
    fn whoever_quits_takes_their_invitation_back() {
        let mut f = led_by_1(1..=2, &[]);
        let context = invite(&mut f, NOW, 1, 2);
        expect(
            f.act(NOW, 1, QUIT),
            &[
                (2, &format!("InviteDone {{ context: {context} }}")),
                (1, "Quit(1)"),
            ],
        );
        f.act(NOW, 1, create("Again"));
        invite(&mut f, NOW, 1, 2);
    }

    #[test]
    fn the_current_state_can_be_sent_again() {
        let mut f = led_by_1(1..=3, &[2]);
        expect(f.resend(2), &[(2, "update: 1 leads [1, 2]")]);
        expect(f.resend(3), &[(3, "Disband")]);
        let context = invite(&mut f, NOW, 1, 3);
        let inviter = "Player 1".to_string();
        assert_eq!(
            f.resend(3),
            [(3, Event::Disband), (3, Event::Invite { context, inviter })]
        );
    }

    #[test]
    fn logging_out_quits() {
        let mut f = led_by_1(1..=3, &[2, 3]);
        expect(
            f.leave(1),
            &[
                (1, "Quit(1)"),
                (2, "Quit(1)"),
                (3, "Quit(1)"),
                (2, "NewLeader(\"Player 2\")"),
                (3, "NewLeader(\"Player 2\")"),
                (2, "update: 2 leads [2, 3]"),
                (3, "update: 2 leads [2, 3]"),
            ],
        );
        f.leave(2);
        f.leave(3);
        assert!(f.online.is_empty() && f.fellowships.is_empty() && f.membership.is_empty());
        expect(f.leave(3), &[]);
    }

    #[test]
    fn chat_reaches_everyone_and_the_speaker_has_no_name() {
        let mut f = online([1, 2, 3]);
        f.act(NOW, 1, create("Roadhouse"));
        let context = match &f.act(NOW, 1, Action::Recruit { target: 2 })[..] {
            [(2, Event::Invite { context, .. })] => *context,
            other => panic!("{other:?}"),
        };
        let accept = true;
        f.act(NOW, 2, Action::Answer { context, accept });

        let chat = |sender: &str| Event::Chat {
            sender: sender.into(),
            message: "Hi".into(),
        };
        assert_eq!(
            f.act(NOW, 2, Action::Say("Hi".into())),
            [(1, chat("Player 2")), (2, chat(""))]
        );
        assert_eq!(
            f.act(NOW, 3, Action::Say("Hi".into())),
            [(3, Event::Error(Error::NotInFellowship))]
        );
    }

    #[test]
    fn chat_has_to_say_something_and_be_short() {
        let mut f = online([1]);
        f.act(NOW, 1, create("Roadhouse"));
        assert_eq!(f.act(NOW, 1, Action::Say(" ".into())), []);
        let longest = "é".repeat(MAX_MESSAGE_LENGTH);
        assert_eq!(f.act(NOW, 1, Action::Say(longest.clone())).len(), 1);
        assert_eq!(
            f.act(NOW, 1, Action::Say(longest + "!")),
            [(1, Event::Error(Error::MessageTooLong))]
        );
    }
}
