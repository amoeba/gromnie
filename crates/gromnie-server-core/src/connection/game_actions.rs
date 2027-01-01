//! Game actions carried by the ordered-game-action envelope: chat,
//! squelches, AFK mode, movement, teleports, training — and character creation.

use std::collections::BTreeSet;

use super::Connection;
use super::allegiance::parse_action;
use super::alterations;
use super::crafting;
use super::friends::APPEAR_OFFLINE;
use super::guests::Order;
use super::hand_ins;
use super::permits::Wish;
use super::staff;
use super::world_entry::{
    EVENT_COMMUNICATION_WEENIE_ERROR, EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
    encode_weenie_error, encode_weenie_error_with_string, push_u16, write_string16l, write_u32s,
};
use crate::experience::CharacterStats;
use crate::items::starting::starting;
use crate::name::format_character_name;
use crate::options::{
    ACCEPT_ALL_INVITATIONS, CHARGE, ClientOptions, SHARE_LOOT, SHOW_CLOAK, SHOW_HELM,
};
use crate::protocol;
use crate::protocol::GAME_ACTION_ABANDON_CONTRACT;
use crate::protocol::GAME_ACTION_ABUSE_LOG_REQUEST;
use crate::protocol::{
    GAME_ACTION_ACCEPT_TRADE, GAME_ACTION_ADD_FRIEND, GAME_ACTION_ADD_PAGE,
    GAME_ACTION_ADD_SHORTCUT, GAME_ACTION_ADD_SPELL_FAVORITE, GAME_ACTION_ADD_TO_TRADE,
    GAME_ACTION_APPRAISE, GAME_ACTION_BOOK_PAGE, GAME_ACTION_CAST_TARGETED,
    GAME_ACTION_CAST_UNTARGETED, GAME_ACTION_CHANNEL_BROADCAST,
    GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION, GAME_ACTION_CHARACTER_REQUEST_PING,
    GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE, GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE,
    GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA, GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA,
    GAME_ACTION_CLEAR_CONSENT, GAME_ACTION_CLEAR_FRIENDS, GAME_ACTION_CLOSE_TRADE,
    GAME_ACTION_COMMUNICATION_EMOTE, GAME_ACTION_COMMUNICATION_SOUL_EMOTE,
    GAME_ACTION_COMMUNICATION_TALK, GAME_ACTION_COMMUNICATION_TALK_DIRECT,
    GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME, GAME_ACTION_CONFIRMATION_RESPONSE,
    GAME_ACTION_DECLINE_TRADE, GAME_ACTION_DROP_ITEM, GAME_ACTION_FELLOWSHIP_ASSIGN_NEW_LEADER,
    GAME_ACTION_FELLOWSHIP_CHANGE_OPENNESS, GAME_ACTION_FELLOWSHIP_CREATE,
    GAME_ACTION_FELLOWSHIP_DISMISS, GAME_ACTION_FELLOWSHIP_QUIT, GAME_ACTION_FELLOWSHIP_RECRUIT,
    GAME_ACTION_FELLOWSHIP_UPDATE_REQUEST, GAME_ACTION_FINISH_BARBER, GAME_ACTION_GIVE,
    GAME_ACTION_HOUSE_ABANDON_HOUSE, GAME_ACTION_HOUSE_ADD_ALL_STORAGE_PERMISSION,
    GAME_ACTION_HOUSE_ADD_PERMANENT_GUEST, GAME_ACTION_HOUSE_BOOT_EVERYONE,
    GAME_ACTION_HOUSE_BOOT_SPECIFIC_HOUSE_GUEST, GAME_ACTION_HOUSE_BUY_HOUSE,
    GAME_ACTION_HOUSE_CHANGE_STORAGE_PERMISSION, GAME_ACTION_HOUSE_LIST_AVAILABLE,
    GAME_ACTION_HOUSE_QUERY_HOUSE, GAME_ACTION_HOUSE_QUERY_LORD,
    GAME_ACTION_HOUSE_REMOVE_ALL_PERMANENT_GUESTS, GAME_ACTION_HOUSE_REMOVE_ALL_STORAGE_PERMISSION,
    GAME_ACTION_HOUSE_REMOVE_PERMANENT_GUEST, GAME_ACTION_HOUSE_RENT_HOUSE,
    GAME_ACTION_HOUSE_REQUEST_FULL_GUEST_LIST, GAME_ACTION_HOUSE_SET_HOOKS_VISIBILITY,
    GAME_ACTION_HOUSE_SET_OPEN_HOUSE_STATUS, GAME_ACTION_HOUSE_TELE_TO_HOUSE,
    GAME_ACTION_HOUSE_TELE_TO_MANSION, GAME_ACTION_INSCRIBE, GAME_ACTION_LIST_CONSENT,
    GAME_ACTION_MERGE_STACKS, GAME_ACTION_MODIFY_ACCOUNT_SQUELCH,
    GAME_ACTION_MODIFY_CHARACTER_SQUELCH, GAME_ACTION_MODIFY_GLOBAL_SQUELCH,
    GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION, GAME_ACTION_MOVEMENT_JUMP,
    GAME_ACTION_MOVEMENT_MOVE_TO_STATE, GAME_ACTION_NO_LONGER_VIEWING, GAME_ACTION_OPEN_TRADE,
    GAME_ACTION_PERMIT, GAME_ACTION_PUT_ITEM_IN_CONTAINER, GAME_ACTION_QUERY_AGE,
    GAME_ACTION_QUERY_BIRTH, GAME_ACTION_REMOVE_CONSENT, GAME_ACTION_REMOVE_FRIEND,
    GAME_ACTION_REMOVE_PAGE, GAME_ACTION_REMOVE_SHORTCUT, GAME_ACTION_REMOVE_SPELL_FAVORITE,
    GAME_ACTION_RESET_TRADE, GAME_ACTION_REVOKE_PERMIT, GAME_ACTION_SALVAGE,
    GAME_ACTION_SET_AFK_MESSAGE, GAME_ACTION_SET_AFK_MODE, GAME_ACTION_SET_CHARACTER_OPTION,
    GAME_ACTION_SET_CHARACTER_OPTIONS, GAME_ACTION_SET_DISPLAY_TITLE, GAME_ACTION_SPELLBOOK_FILTER,
    GAME_ACTION_SPLIT_STACK, GAME_ACTION_SPLIT_TO_GROUND, GAME_ACTION_TRAIN_ATTRIBUTE,
    GAME_ACTION_TRAIN_ATTRIBUTE_2ND, GAME_ACTION_TRAIN_SKILL,
    GAME_ACTION_TRAIN_SKILL_ADVANCEMENT_CLASS, GAME_ACTION_USE, GAME_ACTION_USE_ON,
    GAME_ACTION_WEAR_ITEM, GAME_ACTION_WHOLE_BOOK, GAME_ACTION_WRITE_PAGE,
    OPCODE_COMMUNICATION_HEAR_EMOTE, OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE,
    OPCODE_COMMUNICATION_HEAR_SPEECH, OPCODE_COMMUNICATION_TURBINE_CHAT,
    OPCODE_QUALITIES_PRIVATE_UPDATE_BOOL, hex_preview, name_of_game_action_opcode,
};
use crate::protocol::{
    GAME_ACTION_BUY, GAME_ACTION_QUERY_HEALTH, GAME_ACTION_QUERY_ITEM_MANA, GAME_ACTION_SELL,
};
use crate::protocol::{
    GAME_ACTION_CANCEL_ATTACK, GAME_ACTION_CHANGE_COMBAT_MODE, GAME_ACTION_ENTER_PK_LITE,
    GAME_ACTION_MELEE_ATTACK, GAME_ACTION_MISSILE_ATTACK, GAME_ACTION_SUICIDE,
};
use crate::protocol::{ParsedCharGenResult, ParsedOrderedGameAction};
use crate::skills::Skills;
use crate::spells::Spellbook;
use crate::squelch::{Kinds, Person, Squelches};
use crate::store::{AddCharacter, CharacterKey};
use crate::titles::Titles;
use crate::world::DEFAULT_AFK_MESSAGE;
use crate::world::character_locks::CharacterLocks;
use crate::world::{MessageTooLong, Sent, Speech, SpeechKind, Tell, TellError};
use asheron_rs::enums::{
    Channel, CharGenResponseType, CharacterOptions2, ChatFragmentType, ChatType, GameMessageGroup,
    PropertyBool,
};
use asheron_rs::gameevents::CommunicationHearDirectSpeech;
use asheron_rs::messages::s2c::{
    CommunicationHearEmote, CommunicationHearSoulEmote, CommunicationHearSpeech,
    QualitiesPrivateUpdateBool,
};
use asheron_rs::types::ObjectId;

/// The chat channels that everyone can be in, by number.
pub(super) const OPEN_CHANNELS: [(u32, &str); 4] =
    [(2, "General"), (3, "Trade"), (4, "LFG"), (5, "Roleplay")];
/// The number of the option to listen to the first of `OPEN_CHANNELS`. The
/// others follow in the same order.
const LISTEN_TO_GENERAL: u32 = 0x23;

/// The option to listen to one of `OPEN_CHANNELS`, in the set of all options.
pub(super) fn listen_option(channel: u32) -> CharacterOptions2 {
    match channel {
        2 => CharacterOptions2::HEAR_GENERAL_CHAT,
        3 => CharacterOptions2::HEAR_TRADE_CHAT,
        4 => CharacterOptions2::HEAR_LFGCHAT,
        5 => CharacterOptions2::HEAR_ROLEPLAY_CHAT,
        _ => CharacterOptions2::empty(),
    }
}

const EVENT_COMMUNICATION_HEAR_DIRECT_SPEECH: u32 = 0x02BD;

const EVENT_COMMUNICATION_SET_SQUELCH_DB: u32 = 0x01F4;

/// WeenieError value from ACE.
const CHARACTER_NOT_AVAILABLE: u32 = 0x052B;
// WeenieErrorWithString values from ACE.
const MESSAGE_BLOCKED: u32 = 0x051F;
const AFK: u32 = 0x055E;

/// The payload of Communication_SetSquelchDB. asheron-rs can't write it: it
/// expects one kind of message where there's a set of them.
fn encode_squelches(squelches: &Squelches, filter: Kinds) -> Vec<u8> {
    let mut out = Vec::new();
    // Accounts by name. Like in retail, those go below by character.
    write_u32s(&mut out, &[0]);
    // Hash tables go out bucket by bucket, like ACE's.
    const BUCKETS: u32 = 32;
    let mut entries = squelches.entries();
    entries.sort_by_key(|entry| (entry.id % BUCKETS, entry.id));
    push_u16(&mut out, entries.len() as u16);
    push_u16(&mut out, BUCKETS as u16);
    for entry in entries {
        // According to ACE, the client needs the kinds four times.
        let kinds = entry.kinds.0;
        write_u32s(&mut out, &[entry.id, 4, kinds, kinds, kinds, kinds]);
        write_string16l(&mut out, entry.name);
        write_u32s(&mut out, &[entry.account.into()]);
    }
    // What's squelched for everyone. ACE sends the kinds only once here.
    if filter.is_empty() {
        write_u32s(&mut out, &[0]);
    } else {
        write_u32s(&mut out, &[1, filter.0]);
    }
    // An empty name, not an account
    write_u32s(&mut out, &[0, 0]);
    out
}

impl Connection {
    pub(crate) fn actor_identity(&self) -> (u32, String) {
        let id = self.flow.character_id.unwrap_or_default();
        let name = self.flow.character_name.clone().unwrap_or_default();
        (id, name)
    }

    /// Say something to everyone near. Returns what the client is told.
    fn handle_speech(&mut self, kind: SpeechKind, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(text) = protocol::parse_communication_talk(action_data) else {
            return Vec::new();
        };
        self.say(kind, text)
    }

    pub(super) fn say(&mut self, kind: SpeechKind, text: String) -> Vec<Vec<u8>> {
        if let Some(refusal) = self.refuse_gagged() {
            return refusal;
        }
        let (id, name) = self.actor_identity();
        self.log(&format!("{kind:?} from {name} ({id}): {text}"));
        if !self.presence.as_ref().is_some_and(|p| p.can_speak(kind)) {
            return self.build_textbox_string("You can't talk in that channel.");
        }
        let said = self.presence.as_ref().map(|p| p.speak(kind, text));
        let mut outputs = self.drain_mailbox();
        if said == Some(Err(MessageTooLong)) {
            outputs.extend(self.build_textbox_string("That message is too long."));
        }
        outputs
    }

    /// Say something in a chat channel. Returns what the client is told.
    pub(super) fn handle_channel_chat(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        let Some(chat) = protocol::parse_channel_chat(payload) else {
            self.log(&format!(
                "UNPARSEABLE_CHANNEL_CHAT size={} payload={}",
                payload.len(),
                hex_preview(payload)
            ));
            return Vec::new();
        };
        let is_open = OPEN_CHANNELS.iter().any(|(id, _)| *id == chat.channel);
        let kind = if is_open {
            SpeechKind::Channel(chat.channel)
        } else {
            SpeechKind::Allegiance(chat.channel)
        };
        let mut outputs = self.say(kind, chat.text);
        let done = protocol::encode_channel_chat_done(chat.context);
        outputs.extend(self.build_turbine_chat(&done));
        outputs
    }

    fn build_turbine_chat(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        self.build_s2c_message_in_group(
            OPCODE_COMMUNICATION_TURBINE_CHAT,
            payload,
            GameMessageGroup::Logon,
        )
    }

    /// Tell the client what someone said, or how they emoted.
    pub(super) fn build_heard(&mut self, speech: &Speech) -> Vec<Vec<u8>> {
        let sender_id = ObjectId(speech.speaker_id);
        let sender_name = speech.speaker.clone();
        let text = speech.text.clone();
        let mut turbine_chat = |room, chat_type| {
            let id = speech.speaker_id;
            let line = protocol::encode_channel_chat(room, chat_type, id, &sender_name, &text);
            self.build_turbine_chat(&line)
        };
        let (opcode, payload) = match speech.kind {
            SpeechKind::Channel(channel) => {
                // The channels that everyone can join have the number of their type.
                let chat_type = ChatType::try_from(channel).unwrap_or(ChatType::Undef);
                return turbine_chat(channel, chat_type);
            }
            SpeechKind::Allegiance(room) => return turbine_chat(room, ChatType::Allegiance),
            SpeechKind::Kin(kin) => {
                return self.build_kin_chat(kin, speech.speaker_id, &sender_name, &text);
            }
            SpeechKind::Staff(channel) => {
                let (id, _) = self.actor_identity();
                let is_own = speech.speaker_id == id;
                let speaker = if is_own { "" } else { &sender_name };
                let channel = Channel::from_bits_retain(channel);
                return self.build_channel_broadcast(channel, speaker, &text);
            }
            SpeechKind::Talk => (
                OPCODE_COMMUNICATION_HEAR_SPEECH,
                protocol::encode_message(&CommunicationHearSpeech {
                    message: text,
                    sender_name,
                    sender_id,
                    type_: ChatFragmentType::Speech,
                }),
            ),
            SpeechKind::Emote => (
                OPCODE_COMMUNICATION_HEAR_EMOTE,
                protocol::encode_message(&CommunicationHearEmote {
                    sender_id,
                    sender_name,
                    text,
                }),
            ),
            SpeechKind::SoulEmote => (
                OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE,
                protocol::encode_message(&CommunicationHearSoulEmote {
                    sender_id,
                    sender_name,
                    text,
                }),
            ),
        };
        self.build_ui_message(opcode, &payload)
    }

    /// Squelch another player, or stop doing so. Returns what the client is
    /// told.
    async fn handle_squelch(&mut self, opcode: u32, action_data: &[u8]) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        let Some(change) = protocol::parse_squelch(opcode, action_data) else {
            self.log(&format!(
                "UNPARSEABLE_SQUELCH opcode=0x{opcode:04x} size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if change.id == 0 && change.name.trim().is_empty() {
            return Vec::new();
        }
        self.log(&format!("Squelch by {name} ({id}): {change:?}"));
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        let away = if presence.meets(&change) {
            None
        } else {
            let key = match change.id {
                0 => CharacterKey::Name(change.name.trim()),
                id => CharacterKey::Id(id),
            };
            self.remove_deleted().await;
            match self.store.find_character(key).await {
                Ok(character) => character,
                Err(err) => {
                    self.log(&format!("STORE_ERROR find_character({key:?}): {err}"));
                    return self.build_textbox_string("Couldn't look up that player. Try again.");
                }
            }
        };
        let away = away.as_ref().map(|character| Person {
            id: character.id,
            name: &character.name,
            account: &character.account,
        });
        let result = presence.squelch(&change, away);
        self.finish_squelch(result).await
    }

    /// Squelch a kind of message from everyone, or stop doing so. Returns what
    /// the client is told.
    async fn handle_filter(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        let Some((add, kind)) = protocol::parse_filter(action_data) else {
            self.log(&format!("UNPARSEABLE_FILTER size={}", action_data.len()));
            return Vec::new();
        };
        self.log(&format!("Filter by {name} ({id}): add={add} kind={kind}"));
        let result = self.presence.as_ref().and_then(|p| p.filter(add, kind));
        self.finish_squelch(result).await
    }

    /// Tell the client what came of changing a squelch, and save it.
    async fn finish_squelch(
        &mut self,
        result: Option<(String, Option<(Squelches, Kinds)>)>,
    ) -> Vec<Vec<u8>> {
        let Some((text, changed)) = result else {
            return Vec::new();
        };
        let mut outputs = self.build_textbox_string(&text);
        if let Some((squelches, filter)) = changed {
            outputs.extend(self.build_squelches(&squelches, filter));
            self.save(|stats| {
                stats.squelches = squelches.clone();
                stats.filter = filter;
            })
            .await;
        }
        outputs
    }

    /// Change what's stored about this character. If that fails, the change
    /// still lasts until the player leaves. Returns whether it worked. If another
    /// connection plays the character by then, it doesn't know about the change, so
    /// that isn't stored.
    pub(super) async fn save(&self, change: impl Fn(&mut CharacterStats)) -> bool {
        match self.lock_items(None).await {
            Some(locks) => self.save_locked(&locks, change).await,
            None => false,
        }
    }

    /// The same for those who have the character's lock already.
    pub(super) async fn save_locked(
        &self,
        _: &CharacterLocks,
        change: impl Fn(&mut CharacterStats),
    ) -> bool {
        let (id, _) = self.actor_identity();
        self.update_stats(id, change).await.is_some()
    }

    /// Change one option. Only those for chat channels, allegiances, gifts, trades,
    /// invitations to fellowships, attacks, crafting, defeats, looting corpses, being
    /// examined, showing the helmet and the cloak, and appearing offline do something here. The
    /// others are only stored: see `options`. Returns what the client is told.
    async fn handle_set_option(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some((option, on)) = protocol::parse_character_option(action_data) else {
            self.log(&format!("UNPARSEABLE_OPTION size={}", action_data.len()));
            return Vec::new();
        };
        let (id, name) = self.actor_identity();
        self.log(&format!("Option 0x{option:x} of {name} ({id}): {on}"));
        if option == APPEAR_OFFLINE {
            return self.handle_appear_offline(on).await;
        }
        if let Some(outputs) = self.handle_allegiance_option(action_data).await {
            return outputs;
        }
        if self.handle_disclosure_option(action_data).await
            || self.handle_gift_option(option, on).await
            || self.handle_trade_option(option, on).await
            || self.handle_invitation_option(option, on).await
            || self.handle_attack_option(option, on).await
            || self.handle_craft_option(option, on).await
            || self.handle_defeat_option(option, on).await
            || self.handle_permit_option(option, on).await
        {
            return Vec::new();
        }
        // Whether it's one of those doesn't depend on what's stored.
        if ClientOptions::default().with(option, on).is_some() {
            self.save(|stats| {
                if let Some(changed) = stats.client_options.with(option, on) {
                    stats.client_options = changed;
                }
            })
            .await;
            return match option {
                SHOW_HELM => self.show_covers(Some(on), None),
                SHOW_CLOAK => self.show_covers(None, Some(on)),
                ACCEPT_ALL_INVITATIONS => {
                    self.accept_all_invitations(on);
                    Vec::new()
                }
                CHARGE => {
                    self.charge(on);
                    Vec::new()
                }
                SHARE_LOOT => {
                    self.offer_loot(on);
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }
        let index = option.checked_sub(LISTEN_TO_GENERAL);
        let Some((channel, channel_name)) =
            index.and_then(|index| OPEN_CHANNELS.get(index as usize).copied())
        else {
            return Vec::new();
        };
        let changed = self.mute_channels(|muted| {
            if on {
                muted.remove(&channel);
            } else {
                muted.insert(channel);
            }
        });
        if !changed.await {
            return Vec::new();
        }
        let mut outputs = if on {
            self.build_joined_chat_channel(id, channel_name)
        } else {
            self.build_left_chat_channel(id, channel_name)
        };
        outputs.extend(self.build_chat_room_tracker(id));
        outputs
    }

    /// Set all options at once. Like ACE, this doesn't tell the client about
    /// the channels. Returns what the client is told.
    async fn handle_set_options(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        if !self.flow.login_complete {
            // According to ACE, a client that quits while it's still loading
            // sends its defaults instead of the player's options.
            self.log("Ignoring options from a client that's still loading");
            return Vec::new();
        }
        let Some((first, options)) = protocol::parse_character_options(action_data) else {
            self.log(&format!("NO_OPTIONS size={}", action_data.len()));
            return Vec::new();
        };
        self.set_allegiance_options(first).await;
        self.set_disclosure_options(first, options).await;
        self.set_gift_option(first).await;
        self.set_trade_option(first).await;
        self.set_invitation_option(first).await;
        self.set_attack_option(first).await;
        self.set_craft_option(first).await;
        self.set_permit_option(first).await;
        self.set_defeat_option(options).await;
        let kept = ClientOptions::new(first, options);
        self.save(|stats| stats.client_options = kept).await;
        self.accept_all_invitations(kept.accepts_all_invitations());
        self.offer_loot(kept.shares_loot());
        self.charge(kept.charges());
        let mut outputs = self.show_covers(Some(kept.shows_helm()), Some(kept.shows_cloak()));
        self.mute_channels(|muted| {
            let channels = OPEN_CHANNELS.iter().map(|(channel, _)| *channel);
            *muted = channels
                .filter(|channel| !options.contains(listen_option(*channel)))
                .collect();
        })
        .await;
        let hide = options.contains(CharacterOptions2::APPEAR_OFFLINE);
        outputs.extend(self.handle_appear_offline(hide).await);
        outputs
    }

    /// Change and store which chat channels the player doesn't listen to.
    /// Returns whether it was still theirs to change.
    async fn mute_channels(&self, change: impl FnOnce(&mut BTreeSet<u32>)) -> bool {
        let presence = self.presence.as_ref();
        let Some(muted) = presence.and_then(|p| p.mute_channels(change)) else {
            return false;
        };
        self.save(|stats| stats.muted_channels = muted.clone())
            .await;
        true
    }

    /// Set whether the player is away. Returns what the client is told.
    fn handle_set_afk_mode(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(afk) = protocol::parse_set_afk_mode(action_data) else {
            self.log(&format!("UNPARSEABLE_AFK_MODE size={}", action_data.len()));
            return Vec::new();
        };
        let (id, name) = self.actor_identity();
        self.log(&format!("AFK mode of {name} ({id}): {afk}"));
        if !self.presence.as_ref().is_some_and(|p| p.set_afk(afk)) {
            return Vec::new();
        }
        self.flow.afk_sequence = self.flow.afk_sequence.wrapping_add(1);
        let payload = protocol::encode_message(&QualitiesPrivateUpdateBool {
            sequence: self.flow.afk_sequence,
            key: PropertyBool::Afk,
            value: afk,
        });
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_BOOL, &payload)
    }

    /// Set what others are told while the player is away. Returns what the
    /// client is told.
    async fn handle_set_afk_message(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(message) = protocol::parse_set_afk_message(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_AFK_MESSAGE size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if let Some(refusal) = self.refuse_gagged() {
            return refusal;
        }
        let message = Some(message).filter(|message| !message.trim().is_empty());
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        match presence.set_afk_message(message.clone()) {
            Ok(true) => {
                self.save(|stats| stats.afk_message = message.clone()).await;
            }
            Ok(false) => {}
            Err(MessageTooLong) => return self.build_textbox_string("That message is too long."),
        }
        Vec::new()
    }

    /// Give the client the list of everyone that its player squelched, and the
    /// kinds of messages that they don't want from anyone.
    pub(super) fn build_squelches(&mut self, squelches: &Squelches, filter: Kinds) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = encode_squelches(squelches, filter);
        self.build_ordered_game_event(id, EVENT_COMMUNICATION_SET_SQUELCH_DB, &payload)
    }

    /// Send a tell to another player. Returns what the client is told.
    fn handle_tell(&mut self, target: CharacterKey, text: String) -> Vec<Vec<u8>> {
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        if let Some(refusal) = self.gag_notice() {
            return self.build_textbox_string(&refusal);
        }
        let mut sent = presence.tell(target, text.clone());
        if let Ok(Some(Sent {
            recipient,
            afk_message: Some(message),
        })) = &mut sent
            && self.world.is_gagged(recipient, (self.now_fn)())
        {
            *message = DEFAULT_AFK_MESSAGE.into();
        }
        let (id, name) = self.actor_identity();
        // Tells are private, so what they say isn't logged.
        self.log(&format!(
            "Tell from {name} ({id}) to {target:?}: {:?}",
            sent.as_ref().map(|_| ())
        ));
        let mut outputs = self.drain_mailbox();
        // Someone who tells themselves something already got it.
        if let Ok(Some(Sent { recipient, .. })) | Err(TellError::Blocked(recipient)) = &sent
            && *recipient != name
        {
            outputs.extend(self.build_typed_textbox_string(
                &format!("You tell {recipient}, \"{text}\""),
                ChatFragmentType::OutgoingTell,
            ));
        }
        match sent {
            Ok(Some(Sent {
                recipient,
                afk_message: Some(message),
            })) => outputs.extend(self.build_ordered_game_event(
                id,
                EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
                &encode_weenie_error_with_string(AFK, &format!("{recipient} is away: {message}")),
            )),
            Ok(_) => {}
            Err(TellError::Blocked(recipient)) => outputs.extend(self.build_ordered_game_event(
                id,
                EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
                &encode_weenie_error_with_string(
                    MESSAGE_BLOCKED,
                    &format!("{recipient} has you squelched."),
                ),
            )),
            Err(TellError::TooLong) => {
                outputs.extend(self.build_textbox_string("That message is too long."));
            }
            Err(TellError::Unavailable) => outputs.extend(self.build_ordered_game_event(
                id,
                EVENT_COMMUNICATION_WEENIE_ERROR,
                &encode_weenie_error(CHARACTER_NOT_AVAILABLE),
            )),
        }
        outputs
    }

    /// Give the client a tell that someone sent it.
    pub(super) fn build_told(&mut self, tell: &Tell) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&CommunicationHearDirectSpeech {
            message: tell.text.clone(),
            sender_name: tell.sender.clone(),
            sender_id: ObjectId(tell.sender_id),
            target_id: ObjectId(id),
            type_: ChatFragmentType::Tell,
            secret_flags: 0,
        });
        self.build_ordered_game_event(id, EVENT_COMMUNICATION_HEAR_DIRECT_SPEECH, &payload)
    }

    /// Handle a Character_SendCharGenResult: add the character and re-send the roster.
    pub(crate) async fn handle_char_gen_result(
        &mut self,
        payload: &[u8],
        outputs: &mut Vec<Vec<u8>>,
    ) {
        // Use the account that logged in, not the one that the client names.
        let Some(account) = self.flow.account.clone() else {
            self.log("CHARGEN_REJECTED: not logged in");
            return;
        };
        if let Some(parsed) = ParsedCharGenResult::parse(payload) {
            let Some(name) = format_character_name(&parsed.name) else {
                self.log(&format!(
                    "CHARGEN_REJECTED: {:?} breaks the rules",
                    parsed.name
                ));
                outputs.extend(self.build_char_gen_refusal(CharGenResponseType::NameBanned));
                return;
            };
            let Some((looks, chosen)) = parsed.looks else {
                self.log(&format!(
                    "CHARGEN_REJECTED: {name:?} with heritage {} and gender {}",
                    parsed.heritage_group, parsed.gender
                ));
                outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt));
                return;
            };
            // ACE refuses it like this too. The client can't choose any other.
            let Some(starting_town) = parsed.starting_town else {
                self.log(&format!("CHARGEN_REJECTED: {name:?} in an unknown town"));
                outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt));
                return;
            };
            let base = CharacterStats::starting(parsed.heritage_group, parsed.attributes);
            let Some(base) = base else {
                self.log(&format!(
                    "CHARGEN_REJECTED: {name:?} with bad attributes: {:?}",
                    parsed.attributes
                ));
                outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt));
                return;
            };
            let skills = match Skills::choose(&parsed.skills, parsed.heritage_group) {
                Ok(skills) => skills,
                Err(err) => {
                    self.log(&format!(
                        "CHARGEN_REJECTED: {name:?} with bad skills: {err:?}"
                    ));
                    outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt));
                    return;
                }
            };
            let spells = match self.store.spells().await {
                Ok(spells) => Spellbook::starting(&skills, spells),
                Err(err) => {
                    self.log(&format!("STORE_ERROR spells: {err}"));
                    // ACE's DatabaseDown
                    outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt0x0006));
                    return;
                }
            };
            let stats = CharacterStats {
                skills,
                spells,
                titles: Titles::starting(parsed.heritage_group, parsed.template),
                looks: Some(looks),
                starting_town,
                ..base
            };
            let now = (self.now_fn)();
            let setup = crate::appearance::CharacterSetup {
                setup_id: parsed.setup_id,
                heritage_group: parsed.heritage_group,
                gender: parsed.gender,
            };
            let Ok(clothes) = self.new_clothes(setup, &chosen).await else {
                outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt0x0006));
                return;
            };
            let gear = starting(parsed.heritage_group, &stats.skills);
            let items = [clothes, gear].concat();
            self.remove_deleted().await; // They could have the name.
            let created =
                self.store
                    .create_character(&account, &name, setup, now, Some(&stats), &items);
            match created.await {
                Ok(AddCharacter::Added(id)) => {
                    self.log(&format!(
                        "Created character {} (id {}) for account {} heritage={} gender={} setup=0x{:08X}",
                        name,
                        id,
                        account,
                        parsed.heritage_group,
                        parsed.gender,
                        parsed.setup_id
                    ));
                    outputs.extend(self.build_char_gen_verification_response(id, &name));
                    match self.build_login_character_set(&account).await {
                        Ok(pkts) => outputs.extend(pkts),
                        Err(err) => {
                            self.log(&format!(
                                "STORE_ERROR login_character_set({account}): {err}"
                            ));
                        }
                    }
                }
                Ok(AddCharacter::NameInUse) => {
                    self.log(&format!("CHARGEN_REJECTED: {name:?} is already in use"));
                    outputs.extend(self.build_char_gen_refusal(CharGenResponseType::NameInUse));
                }
                Ok(AddCharacter::AccountFull) => {
                    self.log(&format!("CHARGEN_REJECTED: account {account} is full"));
                    outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt));
                }
                Ok(AddCharacter::NoAccount) => {
                    self.log(&format!(
                        "Failed to add character {} to unknown account {}",
                        name, account
                    ));
                }
                Err(err) => {
                    self.log(&format!("STORE_ERROR create_character({account}): {err}"));
                    // ACE's DatabaseDown
                    outputs.extend(self.build_char_gen_refusal(CharGenResponseType::Corrupt0x0006));
                }
            }
        } else {
            self.log(&format!(
                "UNPARSEABLE_CHARGEN_RESULT size={} payload={}",
                payload.len(),
                hex_preview(payload),
            ));
        }
    }

    /// Handle an Ordered_GameAction: chat, emotes, training, fellowships,
    /// allegiances, squelches, AFK mode, options, movement, and teleports.
    pub(crate) async fn handle_ordered_game_action(
        &mut self,
        payload: &[u8],
        outputs: &mut Vec<Vec<u8>>,
    ) {
        if let Some(action) = ParsedOrderedGameAction::parse(payload) {
            if let Some(action) = parse_action(action.action_opcode, &action.action_data) {
                outputs.extend(self.handle_allegiance_action(action).await);
                return;
            }
            if let Some(action) = staff::parse_action(action.action_opcode, &action.action_data) {
                outputs.extend(self.handle_staff_action(action).await);
                return;
            }
            if let Some(answer) = crafting::parse_answer(action.action_opcode, &action.action_data)
            {
                outputs.extend(self.handle_craft_answer(&answer).await);
                return;
            }
            if let Some(answer) =
                alterations::parse_answer(action.action_opcode, &action.action_data)
            {
                outputs.extend(self.handle_alteration_answer(&answer).await);
                return;
            }
            if let Some(answer) = hand_ins::parse_answer(action.action_opcode, &action.action_data)
            {
                outputs.extend(self.handle_npc_answer(&answer).await);
                return;
            }
            match action.action_opcode {
                GAME_ACTION_COMMUNICATION_TALK => {
                    outputs.extend(self.handle_talk(&action.action_data).await);
                }
                GAME_ACTION_COMMUNICATION_EMOTE => {
                    outputs.extend(self.handle_speech(SpeechKind::Emote, &action.action_data));
                }
                GAME_ACTION_COMMUNICATION_SOUL_EMOTE => {
                    outputs.extend(self.handle_speech(SpeechKind::SoulEmote, &action.action_data));
                }
                GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME => {
                    let tell =
                        protocol::parse_communication_talk_direct_by_name(&action.action_data);
                    if let Some((text, name)) = tell {
                        outputs.extend(self.handle_tell(CharacterKey::Name(&name), text));
                    }
                }
                GAME_ACTION_COMMUNICATION_TALK_DIRECT => {
                    let tell = protocol::parse_communication_talk_direct(&action.action_data);
                    if let Some((text, id)) = tell {
                        outputs.extend(self.handle_tell(CharacterKey::Id(id), text));
                    }
                }
                GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA
                | GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA
                | GAME_ACTION_HOUSE_TELE_TO_MANSION
                | GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE => {
                    let name = name_of_game_action_opcode(action.action_opcode);
                    outputs.extend(self.handle_recall(&name).await);
                }
                opcode @ (GAME_ACTION_MOVEMENT_MOVE_TO_STATE
                | GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION
                | GAME_ACTION_MOVEMENT_JUMP) => {
                    outputs.extend(
                        self.handle_movement(opcode, action.sequence, &action.action_data)
                            .await,
                    );
                }
                opcode @ (GAME_ACTION_MODIFY_CHARACTER_SQUELCH
                | GAME_ACTION_MODIFY_ACCOUNT_SQUELCH) => {
                    outputs.extend(self.handle_squelch(opcode, &action.action_data).await);
                }
                GAME_ACTION_MODIFY_GLOBAL_SQUELCH => {
                    outputs.extend(self.handle_filter(&action.action_data).await);
                }
                GAME_ACTION_SET_CHARACTER_OPTION => {
                    outputs.extend(self.handle_set_option(&action.action_data).await);
                }
                GAME_ACTION_SET_CHARACTER_OPTIONS => {
                    outputs.extend(self.handle_set_options(&action.action_data).await);
                }
                opcode @ (GAME_ACTION_ADD_FRIEND
                | GAME_ACTION_REMOVE_FRIEND
                | GAME_ACTION_CLEAR_FRIENDS) => {
                    outputs.extend(self.handle_friends(opcode, &action.action_data).await);
                }
                opcode @ (GAME_ACTION_PUT_ITEM_IN_CONTAINER
                | GAME_ACTION_MERGE_STACKS
                | GAME_ACTION_SPLIT_STACK
                | GAME_ACTION_DROP_ITEM
                | GAME_ACTION_SPLIT_TO_GROUND
                | GAME_ACTION_WEAR_ITEM) => {
                    outputs.extend(self.handle_item_move(opcode, &action.action_data).await);
                }
                GAME_ACTION_GIVE => {
                    outputs.extend(self.handle_gift(&action.action_data).await);
                }
                opcode @ (GAME_ACTION_OPEN_TRADE
                | GAME_ACTION_CLOSE_TRADE
                | GAME_ACTION_ADD_TO_TRADE
                | GAME_ACTION_RESET_TRADE
                | GAME_ACTION_ACCEPT_TRADE
                | GAME_ACTION_DECLINE_TRADE) => {
                    outputs.extend(self.handle_trade(opcode, &action.action_data).await);
                }
                GAME_ACTION_ADD_SHORTCUT => self.handle_add_shortcut(&action.action_data).await,
                GAME_ACTION_ADD_SPELL_FAVORITE => {
                    self.handle_add_spell_favorite(&action.action_data).await;
                }
                GAME_ACTION_REMOVE_SPELL_FAVORITE => {
                    self.handle_remove_spell_favorite(&action.action_data).await;
                }
                GAME_ACTION_SPELLBOOK_FILTER => {
                    self.handle_spellbook_filter(&action.action_data).await;
                }
                GAME_ACTION_REMOVE_SHORTCUT => {
                    self.handle_remove_shortcut(&action.action_data).await;
                }
                GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE => {
                    let name = name_of_game_action_opcode(action.action_opcode);
                    outputs.extend(self.handle_lifestone_recall(&name));
                }
                GAME_ACTION_HOUSE_TELE_TO_HOUSE => {
                    let name = name_of_game_action_opcode(action.action_opcode);
                    outputs.extend(self.handle_house_recall(&name).await);
                }
                GAME_ACTION_HOUSE_BUY_HOUSE => {
                    outputs.extend(self.handle_buy_house(&action.action_data).await);
                }
                GAME_ACTION_HOUSE_RENT_HOUSE => {
                    outputs.extend(self.handle_pay_rent(&action.action_data).await);
                }
                GAME_ACTION_HOUSE_ADD_PERMANENT_GUEST => {
                    let order = Order::with_name(&action.action_data, Order::Add);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_REMOVE_PERMANENT_GUEST => {
                    let order = Order::with_name(&action.action_data, Order::Remove);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_REMOVE_ALL_PERMANENT_GUESTS => {
                    let order = Some(Order::RemoveAll);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_SET_OPEN_HOUSE_STATUS => {
                    let order = Order::set_open(&action.action_data);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_SET_HOOKS_VISIBILITY => {
                    let order = Order::show_hooks(&action.action_data);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_CHANGE_STORAGE_PERMISSION => {
                    let order = Order::change_storage(&action.action_data);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_ADD_ALL_STORAGE_PERMISSION => {
                    let order = Some(Order::ShareStorage);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_REMOVE_ALL_STORAGE_PERMISSION => {
                    let order = Some(Order::KeepStorage);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_BOOT_SPECIFIC_HOUSE_GUEST => {
                    let order = Order::with_name(&action.action_data, Order::Boot);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_BOOT_EVERYONE => {
                    let order = Some(Order::BootAll);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_REQUEST_FULL_GUEST_LIST => {
                    let order = Some(Order::List);
                    outputs.extend(self.handle_house_order(order).await);
                }
                GAME_ACTION_HOUSE_ABANDON_HOUSE => {
                    outputs.extend(self.handle_abandon_house().await);
                }
                GAME_ACTION_HOUSE_QUERY_LORD => {
                    outputs.extend(self.handle_query_lord(&action.action_data).await);
                }
                GAME_ACTION_HOUSE_LIST_AVAILABLE => {
                    outputs.extend(self.handle_list_houses(&action.action_data).await);
                }
                GAME_ACTION_HOUSE_QUERY_HOUSE => {
                    outputs.extend(self.handle_query_house().await);
                }
                GAME_ACTION_NO_LONGER_VIEWING => {
                    self.handle_no_longer_viewing(&action.action_data);
                }
                GAME_ACTION_USE => outputs.extend(self.handle_use(&action.action_data).await),
                GAME_ACTION_ABANDON_CONTRACT => {
                    outputs.extend(self.handle_abandon_contract(&action.action_data).await);
                }
                GAME_ACTION_USE_ON => {
                    outputs.extend(self.handle_use_on(&action.action_data).await);
                }
                GAME_ACTION_SALVAGE => {
                    outputs.extend(self.handle_salvage(&action.action_data).await);
                }
                GAME_ACTION_BOOK_PAGE => {
                    outputs.extend(self.handle_page_request(&action.action_data).await);
                }
                GAME_ACTION_WHOLE_BOOK => {
                    outputs.extend(self.handle_book_request(&action.action_data).await);
                }
                GAME_ACTION_ADD_PAGE => {
                    outputs.extend(self.handle_add_page(&action.action_data).await);
                }
                GAME_ACTION_WRITE_PAGE => {
                    outputs.extend(self.handle_write_page(&action.action_data).await);
                }
                GAME_ACTION_REMOVE_PAGE => {
                    outputs.extend(self.handle_remove_page(&action.action_data).await);
                }
                GAME_ACTION_SET_DISPLAY_TITLE => {
                    outputs.extend(self.handle_set_title(&action.action_data).await);
                }
                GAME_ACTION_PERMIT => {
                    let wish = Wish::with_name(&action.action_data, Wish::Give);
                    outputs.extend(self.handle_permits(wish));
                }
                GAME_ACTION_REVOKE_PERMIT => {
                    let wish = Wish::with_name(&action.action_data, Wish::Revoke);
                    outputs.extend(self.handle_permits(wish));
                }
                GAME_ACTION_REMOVE_CONSENT => {
                    let wish = Wish::with_name(&action.action_data, Wish::Remove);
                    outputs.extend(self.handle_permits(wish));
                }
                GAME_ACTION_LIST_CONSENT => {
                    outputs.extend(self.handle_permits(Some(Wish::List)));
                }
                GAME_ACTION_CLEAR_CONSENT => {
                    outputs.extend(self.handle_permits(Some(Wish::Clear)));
                }
                GAME_ACTION_FINISH_BARBER => {
                    outputs.extend(self.handle_finish_barber(&action.action_data).await);
                }
                GAME_ACTION_SET_AFK_MODE => {
                    outputs.extend(self.handle_set_afk_mode(&action.action_data));
                }
                GAME_ACTION_SET_AFK_MESSAGE => {
                    outputs.extend(self.handle_set_afk_message(&action.action_data).await);
                }
                opcode @ (GAME_ACTION_QUERY_AGE | GAME_ACTION_QUERY_BIRTH) => {
                    let answer = self.handle_character_query(opcode, &action.action_data);
                    outputs.extend(answer.await);
                }
                GAME_ACTION_INSCRIBE => {
                    outputs.extend(self.handle_inscribe(&action.action_data).await);
                }
                GAME_ACTION_APPRAISE => {
                    outputs.extend(self.handle_examine(&action.action_data).await);
                }
                GAME_ACTION_QUERY_ITEM_MANA => {
                    outputs.extend(self.handle_query_item_mana(&action.action_data).await);
                }
                GAME_ACTION_QUERY_HEALTH => {
                    outputs.extend(self.handle_query_health(&action.action_data));
                }
                GAME_ACTION_CHANGE_COMBAT_MODE => {
                    outputs.extend(self.handle_combat_mode(&action.action_data));
                }
                opcode @ (GAME_ACTION_CAST_TARGETED | GAME_ACTION_CAST_UNTARGETED) => {
                    let targeted = opcode == GAME_ACTION_CAST_TARGETED;
                    outputs.extend(self.handle_cast(targeted, &action.action_data).await);
                }
                GAME_ACTION_MELEE_ATTACK => {
                    outputs.extend(self.handle_melee_attack(&action.action_data));
                }
                GAME_ACTION_MISSILE_ATTACK => {
                    outputs.extend(self.handle_missile_attack(&action.action_data));
                }
                GAME_ACTION_SUICIDE => outputs.extend(self.handle_suicide()),
                GAME_ACTION_ENTER_PK_LITE => outputs.extend(self.handle_pk_lite()),
                GAME_ACTION_CANCEL_ATTACK => outputs.extend(self.handle_cancel_attack()),
                opcode @ (GAME_ACTION_BUY | GAME_ACTION_SELL) => {
                    let answer = self.handle_deal(opcode, &action.action_data);
                    outputs.extend(answer.await);
                }
                GAME_ACTION_ABUSE_LOG_REQUEST => {
                    outputs.extend(self.handle_abuse_report(&action.action_data).await);
                }
                GAME_ACTION_TRAIN_ATTRIBUTE => {
                    match protocol::parse_train_attribute(&action.action_data) {
                        Some((id, experience)) => match Self::attribute_index_of(id) {
                            Some(index) => {
                                self.handle_train_attribute(index, experience, outputs)
                                    .await
                            }
                            None => self.log(&format!(
                                "INVALID_TRAIN_ATTRIBUTE id=0x{id:04x} (not a known attribute)"
                            )),
                        },
                        None => self.log(&format!(
                            "UNPARSEABLE_TRAIN_ATTRIBUTE size={}",
                            action.action_data.len()
                        )),
                    }
                }
                GAME_ACTION_TRAIN_ATTRIBUTE_2ND => {
                    match protocol::parse_train_attribute2nd(&action.action_data) {
                        Some((id, experience)) => match Self::vital_index_of(id) {
                            Some(index) => {
                                self.handle_train_vital(index, experience, outputs).await
                            }
                            None => self.log(&format!(
                                "INVALID_TRAIN_VITAL id=0x{id:04x} (not a known vital)"
                            )),
                        },
                        None => self.log(&format!(
                            "UNPARSEABLE_TRAIN_VITAL size={}",
                            action.action_data.len()
                        )),
                    }
                }
                opcode @ (GAME_ACTION_TRAIN_SKILL | GAME_ACTION_TRAIN_SKILL_ADVANCEMENT_CLASS) => {
                    outputs.extend(self.handle_train_skill(opcode, &action.action_data).await);
                }
                GAME_ACTION_FELLOWSHIP_CREATE
                | GAME_ACTION_FELLOWSHIP_QUIT
                | GAME_ACTION_FELLOWSHIP_DISMISS
                | GAME_ACTION_FELLOWSHIP_RECRUIT
                | GAME_ACTION_FELLOWSHIP_UPDATE_REQUEST
                | GAME_ACTION_FELLOWSHIP_ASSIGN_NEW_LEADER
                | GAME_ACTION_FELLOWSHIP_CHANGE_OPENNESS
                | GAME_ACTION_CONFIRMATION_RESPONSE
                | GAME_ACTION_CHANNEL_BROADCAST => {
                    match protocol::parse_fellowship_action(
                        action.action_opcode,
                        &action.action_data,
                    ) {
                        Some(action) => outputs.extend(self.handle_fellowship_action(action)),
                        None => self.log(&format!(
                            "IGNORED_FELLOWSHIP_ACTION opcode=0x{:04x} size={}",
                            action.action_opcode,
                            action.action_data.len()
                        )),
                    }
                }
                // The client times this for its Link Status panel.
                GAME_ACTION_CHARACTER_REQUEST_PING => {
                    let (id, _) = self.actor_identity();
                    outputs.extend(self.build_ping_response(id));
                }
                // The client has loaded the world, or the place where it was
                // teleported.
                GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION => {
                    self.flow.login_complete = true;
                    let (id, _) = self.actor_identity();
                    let account = self.flow.account.as_deref().unwrap_or_default();
                    self.log(&format!("WORLD_LOADED account={account} character_id={id}"));
                    outputs.extend(self.handle_loaded());
                }
                _ => {
                    self.log(&format!(
                        "UNHANDLED_ORDERED_GAME_ACTION opcode=0x{:04x} ({}) size={} payload={}",
                        action.action_opcode,
                        name_of_game_action_opcode(action.action_opcode),
                        action.action_data.len(),
                        hex_preview(&action.action_data),
                    ));
                }
            }
        } else {
            self.log(&format!(
                "UNPARSEABLE_ORDERED_GAME_ACTION size={} payload={}",
                payload.len(),
                hex_preview(payload),
            ));
        }
    }
}
