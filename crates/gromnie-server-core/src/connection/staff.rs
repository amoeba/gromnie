//! The channels for staff: advocates, moderators and admins.
//!
//! Players can send all of these too. They get the same answer whatever they
//! try, without a use of the store, and nothing about who is on a channel.

use std::collections::BTreeSet;
use std::io::Cursor;

use asheron_rs::gameactions::{
    CommunicationAddToChannel, CommunicationChannelBroadcast,
    CommunicationChannelList as ListRequest, CommunicationRemoveFromChannel,
};
use asheron_rs::gameevents::{CommunicationChannelIndex, CommunicationChannelList};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::PackableList;

use super::Connection;
use super::world_entry::{EVENT_COMMUNICATION_WEENIE_ERROR, encode_weenie_error};
use crate::moderation::{Role, Roles, StaffChannel};
use crate::protocol::{
    GAME_ACTION_ADD_TO_CHANNEL, GAME_ACTION_CHANNEL_BROADCAST, GAME_ACTION_CHANNEL_INDEX,
    GAME_ACTION_CHANNEL_LIST, GAME_ACTION_REMOVE_FROM_CHANNEL, encode_message,
};

const EVENT_COMMUNICATION_CHANNEL_LIST: u32 = 0x0148;
const EVENT_COMMUNICATION_CHANNEL_INDEX: u32 = 0x0149;

/// WeenieError value from ACE.
const YOU_CANT_USE_THAT_CHANNEL: u32 = 0x0423;

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Say(&'static StaffChannel, String),
    Join(&'static StaffChannel),
    Leave(&'static StaffChannel),
    /// Ask who is on a channel.
    List(&'static StaffChannel),
    /// Ask which channels there are.
    Index,
}

/// `None` if it isn't about a channel for staff, or is malformed.
pub(super) fn parse_action(opcode: u32, data: &[u8]) -> Option<Action> {
    let mut cursor = Cursor::new(data);
    match opcode {
        GAME_ACTION_CHANNEL_BROADCAST => {
            let chat = CommunicationChannelBroadcast::read(&mut cursor).ok()?;
            Some(Action::Say(StaffChannel::find(chat.channel)?, chat.message))
        }
        GAME_ACTION_ADD_TO_CHANNEL => {
            let request = CommunicationAddToChannel::read(&mut cursor).ok()?;
            StaffChannel::find(request.channel).map(Action::Join)
        }
        GAME_ACTION_REMOVE_FROM_CHANNEL => {
            let request = CommunicationRemoveFromChannel::read(&mut cursor).ok()?;
            StaffChannel::find(request.channel).map(Action::Leave)
        }
        GAME_ACTION_CHANNEL_LIST => {
            let request = ListRequest::read(&mut cursor).ok()?;
            StaffChannel::find(request.channel).map(Action::List)
        }
        GAME_ACTION_CHANNEL_INDEX => Some(Action::Index),
        _ => None,
    }
}

impl Action {
    fn needs(&self) -> Role {
        match self {
            Self::Say(channel, _)
            | Self::Join(channel)
            | Self::Leave(channel)
            | Self::List(channel) => channel.needs,
            Self::Index => Role::Advocate,
        }
    }
}

fn to_list(list: Vec<String>) -> PackableList<String> {
    PackableList {
        count: list.len() as u32,
        list,
    }
}

impl Connection {
    /// Do what the client asked for, if its account may. Returns what it's told.
    pub(super) async fn handle_staff_action(&mut self, action: Action) -> Vec<Vec<u8>> {
        if self.presence.is_none() {
            return Vec::new();
        }
        let speaks = matches!(action, Action::Say(..));
        if speaks && let Some(refusal) = self.refuse_gagged() {
            return refusal;
        }
        if self.flow.role < action.needs() {
            return self.refuse_staff_channel(speaks);
        }
        let account = self.flow.account.clone().unwrap_or_default();
        let now = (self.now_fn)();
        if !self.world.accounts.may_use_staff_channel(now, &account) {
            return self.build_textbox_string("You're doing that too often. Wait a few seconds.");
        }
        let roles = match &action {
            Action::Say(channel, _) | Action::List(channel) => self.staff_roles(channel).await,
            _ => Roles::new(),
        };
        // This comes last, since the rest took time.
        match self.role_of(&account).await {
            Ok(role) => self.flow.role = role.min(self.flow.role),
            Err(line) => return self.build_textbox_string(&line),
        }
        if !self.presence.as_ref().is_some_and(|p| p.is_current()) {
            return self.drain_mailbox();
        }
        if self.flow.role < action.needs() {
            return self.refuse_staff_channel(speaks);
        }
        self.do_staff_action(action, &roles).await
    }

    /// Like ACE, this only answers players who try to speak.
    fn refuse_staff_channel(&mut self, speaks: bool) -> Vec<Vec<u8>> {
        if !speaks {
            return Vec::new();
        }
        let (id, _) = self.actor_identity();
        let payload = encode_weenie_error(YOU_CANT_USE_THAT_CHANNEL);
        self.build_ordered_game_event(id, EVENT_COMMUNICATION_WEENIE_ERROR, &payload)
    }

    async fn do_staff_action(&mut self, action: Action, roles: &Roles) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        match action {
            Action::Say(channel, text) => {
                if let Some(refusal) = self.refuse_gagged() {
                    return refusal;
                }
                // Like in ACE, nothing happens if they left it.
                let Some(presence) = self.presence.as_ref().filter(|p| p.is_on(channel)) else {
                    return Vec::new();
                };
                let said = presence.tell_staff(channel, text, roles);
                // What they say is private, so it isn't logged.
                self.log(&format!("{name} ({id}) on {}: {said:?}", channel.name));
                let mut outputs = self.drain_mailbox();
                if said.is_err() {
                    outputs.extend(self.build_textbox_string("That message is too long."));
                }
                outputs
            }
            Action::Join(channel) => {
                let changed = presence.switch_staff_channel(channel, true);
                self.save_staff_channels(changed).await;
                self.build_joined_chat_channel(id, channel.name)
            }
            Action::Leave(channel) => {
                let changed = presence.switch_staff_channel(channel, false);
                if changed.is_none() {
                    return Vec::new();
                }
                self.save_staff_channels(changed).await;
                self.build_left_chat_channel(id, channel.name)
            }
            Action::List(channel) => {
                let characters = to_list(presence.staff_on(channel, roles));
                let payload = encode_message(&CommunicationChannelList { characters });
                self.build_ordered_game_event(id, EVENT_COMMUNICATION_CHANNEL_LIST, &payload)
            }
            Action::Index => {
                let open = StaffChannel::open_to(self.flow.role);
                let channels = to_list(open.map(|channel| channel.tag.into()).collect());
                let payload = encode_message(&CommunicationChannelIndex { channels });
                self.build_ordered_game_event(id, EVENT_COMMUNICATION_CHANNEL_INDEX, &payload)
            }
        }
    }

    async fn save_staff_channels(&self, left: Option<BTreeSet<u32>>) {
        if let Some(left) = left {
            self.save(|stats| stats.left_staff_channels = left.clone())
                .await;
        }
    }

    /// The current roles of everyone who could be on `channel`. Those that can't
    /// be read are missing.
    async fn staff_roles(&self, channel: &StaffChannel) -> Roles {
        let accounts = self.presence.as_ref().map(|p| p.staff_accounts(channel));
        let mut roles = Roles::new();
        for account in accounts.unwrap_or_default() {
            if let Ok(role) = self.role_of(&account).await {
                roles.insert(account, role);
            }
        }
        roles
    }

    /// Say something on a channel for this character, whether or not the player
    /// is on it.
    pub(super) async fn announce_to_staff(&self, channel: &StaffChannel, text: String) {
        let roles = self.staff_roles(channel).await;
        if let Some(presence) = &self.presence
            && presence.tell_staff(channel, text, &roles).is_err()
        {
            self.log("A line for staff was too long");
        }
    }
}
