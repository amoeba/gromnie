//! The chat channels for those who keep order.
//!
//! Which there are, what they're called and who may use them is like in ACE,
//! where boots, bans and gags are for what it calls Sentinels. Moderators have
//! that place here.

use std::collections::BTreeMap;

use asheron_rs::enums::Channel;

use super::Role;

/// What accounts may do now, according to the store. One that isn't here may do
/// nothing.
pub(crate) type Roles = BTreeMap<String, Role>;

#[derive(Debug, PartialEq)]
pub(crate) struct StaffChannel {
    /// Its number on the wire.
    pub(crate) id: Channel,
    pub(crate) name: &'static str,
    /// What to type to join it.
    pub(crate) tag: &'static str,
    /// The lowest role that can use it, for speaking and for listening.
    pub(crate) needs: Role,
}

const fn channel(id: Channel, name: &'static str, tag: &'static str, needs: Role) -> StaffChannel {
    StaffChannel {
        id,
        name,
        tag,
        needs,
    }
}

/// Where everyone who can moderate gets to know what others did.
pub(crate) static AUDIT: StaffChannel = channel(Channel::AUDIT, "Audit", "Audit", Role::Moderator);

static CHANNELS: [&StaffChannel; 7] = [
    &channel(Channel::ABUSE, "Abuse", "Abuse", Role::Advocate),
    &channel(Channel::ADMIN, "Admin", "Admin", Role::Admin),
    &AUDIT,
    &channel(Channel::ADVOCATE1, "Advocate1", "Av1", Role::Advocate),
    &channel(Channel::ADVOCATE2, "Advocate2", "Av2", Role::Advocate),
    &channel(Channel::ADVOCATE3, "Advocate3", "Av3", Role::Advocate),
    &channel(Channel::SENTINEL, "Sentinel", "Sentinel", Role::Moderator),
];

impl StaffChannel {
    /// The numbers are flags, but this doesn't take more than one at once.
    pub(crate) fn find(id: Channel) -> Option<&'static Self> {
        CHANNELS.into_iter().find(|channel| channel.id == id)
    }

    /// All channels that someone with `role` can use.
    pub(crate) fn open_to(role: Role) -> impl Iterator<Item = &'static Self> {
        CHANNELS
            .into_iter()
            .filter(move |channel| role >= channel.needs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_have_no_channels() {
        assert_eq!(StaffChannel::open_to(Role::Player).count(), 0);
        assert_eq!(StaffChannel::open_to(Role::Admin).count(), CHANNELS.len());
    }
}
