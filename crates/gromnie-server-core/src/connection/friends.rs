//! Friends lists: changing them, and telling the client about them.

use super::Connection;
use super::world_entry::{
    EVENT_COMMUNICATION_WEENIE_ERROR, EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
    encode_weenie_error, encode_weenie_error_with_string,
};
use crate::protocol::{self, GAME_ACTION_ADD_FRIEND, GAME_ACTION_REMOVE_FRIEND};
use crate::store::{AddFriend, CharacterKey, FriendRecord, StoreError};
use crate::world::Friend;
use asheron_rs::enums::FriendsUpdateType;
use asheron_rs::gameevents::SocialFriendsUpdate;
use asheron_rs::types::{FriendData, ObjectId, PackableList};

/// How many friends a player can have in the retail game.
const MAX_FRIENDS: u32 = 50;
/// The longest name that a character can have. Nobody has a longer one.
pub(super) const MAX_NAME_LENGTH: usize = 32;
/// The number of the option to appear offline.
pub(super) const APPEAR_OFFLINE: u32 = 0x27;

const EVENT_SOCIAL_FRIENDS_UPDATE: u32 = 0x0021;

// WeenieError and WeenieErrorWithString values from ACE.
const LIST_IS_FULL: u32 = 0x0561;
const ALREADY_A_FRIEND: u32 = 0x0562;
const NOT_A_FRIEND: u32 = 0x0563;

const YOURSELF: &str = "Sorry, but you can't be friends with yourself.";
const NOBODY: &str = "That character does not exist.";
const TOO_QUICKLY: &str = "You're using your friends list too quickly. Try again in a moment.";
const FAILED: &str = "Couldn't change your friends list. Try again.";

/// The payload of Social_FriendsUpdate. It has fields for whether a friend
/// hides, and for who has whom as a friend. Those stay empty, because that's
/// nobody else's business.
fn encode_friends(friends: &[Friend], kind: FriendsUpdateType) -> Vec<u8> {
    let nobody = || PackableList {
        count: 0,
        list: Vec::new(),
    };
    let friends = friends.iter().map(|friend| FriendData {
        friend_id: ObjectId(friend.id),
        online: friend.online,
        appear_offline: false,
        name: friend.name.clone(),
        out_friends: nobody(),
        in_friends: nobody(),
    });
    let list: Vec<FriendData> = friends.collect();
    protocol::encode_message(&SocialFriendsUpdate {
        friends: PackableList {
            count: list.len() as u32,
            list,
        },
        type_: kind,
    })
}

impl Connection {
    /// Load a character's friends. `None` if that failed.
    pub(super) async fn load_friends(&self, id: u32) -> Option<Vec<FriendRecord>> {
        let friends = self.store.list_friends(id).await;
        friends
            .map_err(|err| self.log(&format!("STORE_ERROR list_friends({id}): {err}")))
            .ok()
    }

    /// Give the client its whole list.
    pub(super) fn build_friends(&mut self, friends: &[Friend]) -> Vec<Vec<u8>> {
        self.build_friends_update(friends, FriendsUpdateType::FULL)
    }

    fn build_friends_update(
        &mut self,
        friends: &[Friend],
        kind: FriendsUpdateType,
    ) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = encode_friends(friends, kind);
        self.build_ordered_game_event(id, EVENT_SOCIAL_FRIENDS_UPDATE, &payload)
    }

    /// Tell the client which friends came or went.
    pub(super) fn build_changed_friends(&mut self) -> Vec<Vec<u8>> {
        let friends = self.presence.as_ref().map(|p| p.changed_friends());
        let mut outputs = Vec::new();
        for friend in friends.unwrap_or_default() {
            let how = if friend.online {
                "come online"
            } else {
                "gone offline"
            };
            let text = format!("{} has {how}.", friend.name);
            outputs.extend(self.build_friends_update(&[friend], FriendsUpdateType::LOGIN_CHANGE));
            outputs.extend(self.build_textbox_string(&text));
        }
        outputs
    }

    /// Add or remove a friend, or remove all of them. Returns what the client
    /// is told.
    pub(super) async fn handle_friends(&mut self, opcode: u32, data: &[u8]) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let clock = &*self.now_fn;
        let _lock = self.world.lock_characters(&[id], clock).await;
        // What the client wants, if it says so correctly.
        let (add, remove) = match opcode {
            GAME_ACTION_ADD_FRIEND => (protocol::parse_add_friend(data), None),
            GAME_ACTION_REMOVE_FRIEND => (None, protocol::parse_remove_friend(data)),
            _ => return self.clear_friends().await,
        };
        if let Some(name) = add {
            self.add_friend(name.trim()).await
        } else if let Some(id) = remove {
            self.remove_friend(id).await
        } else {
            self.log(&format!(
                "UNPARSEABLE_FRIEND opcode=0x{opcode:04x} size={}",
                data.len()
            ));
            Vec::new()
        }
    }

    /// Check whether the player can use the list now. Otherwise, this returns
    /// what the client is told.
    fn use_friends(&mut self) -> Result<(), Vec<Vec<u8>>> {
        let now = (self.now_fn)();
        match self.presence.as_ref().and_then(|p| p.may_use_friends(now)) {
            Some(true) => Ok(()),
            Some(false) => Err(self.build_textbox_string(TOO_QUICKLY)),
            None => Err(Vec::new()),
        }
    }

    async fn add_friend(&mut self, name: &str) -> Vec<Vec<u8>> {
        if let Err(outputs) = self.use_friends() {
            return outputs;
        }
        let (id, own_name) = self.actor_identity();
        if name.eq_ignore_ascii_case(&own_name) {
            return self.build_textbox_string(YOURSELF);
        }
        if name.is_empty() || name.len() > MAX_NAME_LENGTH {
            return self.build_textbox_string(NOBODY);
        }
        self.remove_deleted().await; // They could have the name.
        let key = CharacterKey::Name(name);
        let friend = match self.store.find_character(key).await {
            Ok(Some(friend)) if friend.id == id => return self.build_textbox_string(YOURSELF),
            Ok(Some(friend)) => FriendRecord {
                id: friend.id,
                name: friend.name,
            },
            Ok(None) => return self.build_textbox_string(NOBODY),
            Err(err) => return self.friends_failed("find_character", &err),
        };
        let known = self.presence.as_ref();
        let known = known.and_then(|p| p.friend_name(friend.id));
        if known.as_ref() == Some(&friend.name) {
            let payload = encode_weenie_error_with_string(ALREADY_A_FRIEND, &friend.name);
            return self.build_ordered_game_event(
                id,
                EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
                &payload,
            );
        }
        match self.store.add_friend(id, &friend, MAX_FRIENDS).await {
            Ok(AddFriend::Full) => {
                let payload = encode_weenie_error(LIST_IS_FULL);
                return self.build_ordered_game_event(
                    id,
                    EVENT_COMMUNICATION_WEENIE_ERROR,
                    &payload,
                );
            }
            Ok(AddFriend::Added | AddFriend::AlreadyAdded) => {}
            Err(err) => return self.friends_failed("add_friend", &err),
        }
        self.log(&format!("{own_name} ({id}) added friend {}", friend.id));
        // Someone who doesn't exist anymore may have had this ID before.
        let mut outputs = self.forget_friend(friend.id);
        let added = self.presence.as_ref().and_then(|p| p.add_friend(friend));
        if let Some(friend) = added {
            let text = format!("{} has been added to your friends list.", friend.name);
            outputs.extend(self.build_friends_update(&[friend], FriendsUpdateType::ADDED));
            outputs.extend(self.build_textbox_string(&text));
        }
        outputs
    }

    async fn remove_friend(&mut self, friend: u32) -> Vec<Vec<u8>> {
        if let Err(outputs) = self.use_friends() {
            return outputs;
        }
        let (id, own_name) = self.actor_identity();
        let known = self.presence.as_ref();
        let Some(name) = known.and_then(|p| p.friend_name(friend)) else {
            let payload = encode_weenie_error(NOT_A_FRIEND);
            return self.build_ordered_game_event(id, EVENT_COMMUNICATION_WEENIE_ERROR, &payload);
        };
        if let Err(err) = self.store.remove_friend(id, friend).await {
            return self.friends_failed("remove_friend", &err);
        }
        self.log(&format!("{own_name} ({id}) removed friend {friend}"));
        let mut outputs = self.forget_friend(friend);
        let text = format!("{name} has been removed from your friends list.");
        outputs.extend(self.build_textbox_string(&text));
        outputs
    }

    /// Remove a friend from the world's list, if they're on it. Returns what
    /// the client is told.
    fn forget_friend(&mut self, friend: u32) -> Vec<Vec<u8>> {
        let friend = self.presence.as_ref().and_then(|p| p.remove_friend(friend));
        friend.map_or_else(Vec::new, |friend| {
            self.build_friends_update(&[friend], FriendsUpdateType::REMOVED)
        })
    }

    async fn clear_friends(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = match self.use_friends() {
            Ok(()) => {
                let (id, name) = self.actor_identity();
                match self.store.clear_friends(id).await {
                    Ok(()) => {
                        self.log(&format!("{name} ({id}) removed all friends"));
                        if let Some(presence) = &self.presence {
                            presence.clear_friends();
                        }
                        Vec::new()
                    }
                    Err(err) => self.friends_failed("clear_friends", &err),
                }
            }
            // Nothing, if the player isn't in the world.
            Err(outputs) if outputs.is_empty() => return outputs,
            Err(outputs) => outputs,
        };
        // ACE doesn't answer, so the client may clear its list by itself. This
        // makes sure that it has the right one, whatever happened.
        outputs.extend(self.build_current_friends());
        outputs
    }

    /// Answer the friends command from before 2006. Nobody seems to know what
    /// it did exactly, so whatever it says, the client gets its list.
    pub(super) fn handle_friends_command(&mut self) -> Vec<Vec<u8>> {
        match self.use_friends() {
            Ok(()) => self.build_current_friends(),
            Err(outputs) => outputs,
        }
    }

    fn build_current_friends(&mut self) -> Vec<Vec<u8>> {
        let friends = self.presence.as_ref().map(|p| p.friends());
        self.build_friends(&friends.unwrap_or_default())
    }

    fn friends_failed(&mut self, operation: &str, err: &StoreError) -> Vec<Vec<u8>> {
        self.log(&format!("STORE_ERROR {operation}: {err}"));
        self.build_textbox_string(FAILED)
    }

    /// Set whether friends are told that the player isn't here. Returns what
    /// the client is told.
    pub(super) async fn handle_appear_offline(&mut self, on: bool) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let clock = &*self.now_fn;
        let locks = self.world.lock_characters(&[id], clock).await;
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        if !presence.is_some_and(|p| p.appear_offline(now, on)) {
            return Vec::new();
        }
        // Nobody is refused to hide, but saving it all the time is too much.
        let may_save = presence.and_then(|p| p.may_use_friends(now)) == Some(true);
        if may_save
            && self
                .save_locked(&locks, |stats| stats.appear_offline = on)
                .await
        {
            return Vec::new();
        }
        self.build_textbox_string(
            "Couldn't save whether you appear offline. Check that option the next time you log in.",
        )
    }
}
