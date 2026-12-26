//! Who is on the channels for staff.
//!
//! The world only knows which role someone logged in with, and the operator can
//! have taken it away since. So all of this also needs what the store says now.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{MessageTooLong, News, Presence, Session, Speech, SpeechKind, check_length};
use crate::moderation::{Role, Roles, StaffChannel};

impl Session {
    fn is_on(&self, channel: &StaffChannel) -> bool {
        self.role >= channel.needs && !self.left_staff_channels.contains(&channel.id.bits())
    }

    /// The same, if the account still has the role for it.
    fn is_still_on(&self, channel: &StaffChannel, roles: &Roles) -> bool {
        self.is_on(channel)
            && roles
                .get(&self.account)
                .is_some_and(|r| *r >= channel.needs)
    }
}

impl Presence {
    /// Let this character use the channels for `role`, which its account had
    /// when it logged in.
    pub(crate) fn serve_as(&self, role: Role) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            session.role = role;
        }
    }

    /// The accounts of everyone who could be on `channel`. Their roles have to be
    /// checked.
    pub(crate) fn staff_accounts(&self, channel: &StaffChannel) -> BTreeSet<String> {
        let state = self.world.lock();
        let sessions = state.sessions.values();
        sessions
            .filter(|session| session.is_on(channel))
            .map(|session| session.account.clone())
            .collect()
    }

    /// Whether this character didn't leave `channel`.
    pub(crate) fn is_on(&self, channel: &StaffChannel) -> bool {
        self.world().is_some_and(|state| {
            let session = state.sessions.get(&self.character);
            session.is_some_and(|session| session.is_on(channel))
        })
    }

    /// The names of everyone on `channel`, in order.
    pub(crate) fn staff_on(&self, channel: &StaffChannel, roles: &Roles) -> Vec<String> {
        let state = self.world.lock();
        let sessions = state.sessions.values();
        let mut names: Vec<String> = sessions
            .filter(|session| session.is_still_on(channel, roles))
            .map(|session| session.avatar.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Say something to everyone on `channel`, this character included. It's up
    /// to the caller whether this character may.
    pub(crate) fn tell_staff(
        &self,
        channel: &StaffChannel,
        text: String,
        roles: &Roles,
    ) -> Result<(), MessageTooLong> {
        check_length(&text)?;
        if text.trim().is_empty() {
            return Ok(());
        }
        if let Some(state) = self.world()
            && let Some(speaker) = state.sessions.get(&self.character)
        {
            let kind = SpeechKind::Staff(channel.id.bits());
            let speech = Arc::new(Speech {
                kind,
                speaker_id: self.character,
                speaker: speaker.avatar.name.clone(),
                text,
            });
            for session in state.sessions.values() {
                if session.is_still_on(channel, roles) && session.listens(speaker.person(), kind) {
                    session.chat(News::Heard(speech.clone()));
                }
            }
        }
        Ok(())
    }

    /// Join `channel` or leave it. Returns the new set of channels that the
    /// player left, or `None` if there's nothing to change.
    pub(crate) fn switch_staff_channel(
        &self,
        channel: &StaffChannel,
        on: bool,
    ) -> Option<BTreeSet<u32>> {
        let mut state = self.world()?;
        let left = &mut state.sessions.get_mut(&self.character)?.left_staff_channels;
        let id = channel.id.bits();
        let changed = if on {
            left.remove(&id)
        } else {
            left.insert(id)
        };
        changed.then(|| left.clone())
    }
}
