//! AC wire-protocol helpers for the prototype server.
//!
//! AC packet helpers built around asheron-rs's generated network types.

use std::collections::BTreeMap;
use std::io::Cursor;

use asheron_rs::enums::{
    C2SMessage, Channel, CharacterOptions1, CharacterOptions2, ChatType, ConfirmationType,
    GameAction, GameMessageGroup, NetAuthType, PacketHeaderFlags, S2CMessage,
};
use asheron_rs::gameactions::{
    CharacterFinishBarber, CombatQueryHealth, CommunicationChannelBroadcast,
    CommunicationTalkDirect, InventoryUseEvent, ItemAppraise, ItemQueryItemMana,
    SocialAbandonContract,
};
use asheron_rs::messages::{
    c2s::{self, CommunicationTurbineChatType3BlobDispatchTypeVariant as ChatRequest},
    s2c::{
        self, CommunicationTurbineChatType1BlobDispatchTypeVariant as ChatEvent,
        CommunicationTurbineChatType1BlobDispatchTypeVariantType1 as ChatLine,
        CommunicationTurbineChatType5BlobDispatchTypeVariant as ChatReply,
        CommunicationTurbineChatType5BlobDispatchTypeVariantType1 as ChatDone,
    },
};
use asheron_rs::network::crypto::checksum;
use asheron_rs::network::packet::PacketHeader;
use asheron_rs::packets::{c2s_packet::C2SPacket, s2c_packet::S2CPacket};
use asheron_rs::readers::{
    ACDataType, read_bool, read_i32, read_string, read_string32l, read_u32, read_u64,
};
use asheron_rs::types::{
    BlobFragments, ConnectRequestHeader, EchoResponseHeader, ObjectId, PackableList, WString,
};
use asheron_rs::writers::{ACWritable, write_string};

use crate::experience::ATTRIBUTES_COUNT;
use crate::fellowship::Action;
use crate::looks::{ChosenClothes, Looks};
use crate::squelch;
use crate::towns::StartingTown;

pub const PACKET_HEADER_SIZE: usize = PacketHeader::BASE_SIZE;
const FRAGMENT_HEADER_SIZE: usize = 16;
/// What the header's checksum is worked out with, instead of the checksum itself.
const CHECKSUM_PLACEHOLDER: u32 = 0xBADD_70DD;
/// Retail clients never sent more than 484 bytes in a packet. ACE takes 1,024.
pub const MAX_C2S_PACKET_SIZE: usize = 1024;
// Kept for the unchanged local binary API; all core parsing uses the typed
// PacketHeaderFlags value directly.
pub const FLAG_CONNECT_RESPONSE: u32 = PacketHeaderFlags::CONNECT_RESPONSE.bits();

/// Parse untrusted input without panicking. Any failure — including a panic
/// inside one of asheron-rs's generated readers — is reported as `None`.
pub(crate) fn safe_parse<T, F>(f: F) -> Option<T>
where
    F: FnOnce() -> Option<T>,
{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()?
}

macro_rules! message_opcode {
    ($name:ident) => {
        S2CMessage::$name as u32
    };
}

pub const OPCODE_DDD_INTERROGATION: u32 = message_opcode!(DDDInterrogationMessage);
pub const OPCODE_DDD_END_DDD: u32 = message_opcode!(DDDOnEndDDD);
pub const OPCODE_LOGIN_LOGIN_CHARACTER_SET: u32 = message_opcode!(LoginLoginCharacterSet);
pub const OPCODE_LOGIN_CREATE_PLAYER: u32 = message_opcode!(LoginCreatePlayer);
pub const OPCODE_ITEM_CREATE_OBJECT: u32 = message_opcode!(ItemCreateObject);
pub const OPCODE_ITEM_DELETE_OBJECT: u32 = message_opcode!(ItemDeleteObject);
pub const OPCODE_CHARACTER_CHARACTER_ERROR: u32 = message_opcode!(CharacterCharacterError);
pub const OPCODE_CHARACTER_CHAR_GEN_VERIFICATION_RESPONSE: u32 =
    message_opcode!(CharacterCharGenVerificationResponse);
pub const OPCODE_LOGIN_ENTER_GAME_SERVER_READY: u32 = message_opcode!(LoginEnterGameServerReady);
pub const OPCODE_LOGIN_WORLD_INFO: u32 = message_opcode!(LoginWorldInfo);
pub const OPCODE_LOGIN_ACCOUNT_BANNED: u32 = message_opcode!(LoginAccountBanned);
pub const OPCODE_LOGIN_ACCOUNT_BOOTED: u32 = message_opcode!(LoginAccountBooted);
pub const OPCODE_ORDERED_GAME_EVENT: u32 = message_opcode!(OrderedGameEvent);
pub const OPCODE_COMMUNICATION_TEXTBOX_STRING: u32 = message_opcode!(CommunicationTextboxString);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_INT: u32 = message_opcode!(QualitiesPrivateUpdateInt);
pub const OPCODE_MOVEMENT_POSITION_EVENT: u32 = message_opcode!(MovementPositionEvent);
pub const OPCODE_COMMUNICATION_HEAR_SPEECH: u32 = message_opcode!(CommunicationHearSpeech);
pub const OPCODE_COMMUNICATION_HEAR_EMOTE: u32 = message_opcode!(CommunicationHearEmote);
pub const OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE: u32 = message_opcode!(CommunicationHearSoulEmote);
pub const OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT: u32 = message_opcode!(MovementSetObjectMovement);
pub const OPCODE_MOVEMENT_VECTOR_UPDATE: u32 = message_opcode!(MovementVectorUpdate);
pub const OPCODE_EFFECTS_PLAYER_TELEPORT: u32 = message_opcode!(EffectsPlayerTeleport);
pub const OPCODE_EFFECTS_SOUND_EVENT: u32 = message_opcode!(EffectsSoundEvent);
pub const OPCODE_EFFECTS_PLAY_SCRIPT_TYPE: u32 = message_opcode!(EffectsPlayScriptType);
pub const OPCODE_ITEM_OBJ_DESC_EVENT: u32 = message_opcode!(ItemObjDescEvent);
pub const OPCODE_ITEM_SET_STATE: u32 = message_opcode!(ItemSetState);
pub const OPCODE_QUALITIES_UPDATE_INT: u32 = message_opcode!(QualitiesUpdateInt);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE: u32 =
    message_opcode!(QualitiesPrivateUpdateAttribute);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND: u32 =
    message_opcode!(QualitiesPrivateUpdateAttribute2nd);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_BOOL: u32 = message_opcode!(QualitiesPrivateUpdateBool);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_DATA_ID: u32 =
    message_opcode!(QualitiesPrivateUpdateDataId);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_INT64: u32 = message_opcode!(QualitiesPrivateUpdateInt64);
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_SKILL: u32 = message_opcode!(QualitiesPrivateUpdateSkill);

pub const OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT: u32 =
    C2SMessage::CharacterSendCharGenResult as u32;
pub const OPCODE_LOGIN_SEND_ENTER_WORLD: u32 = C2SMessage::LoginSendEnterWorld as u32;
pub const OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST: u32 =
    C2SMessage::LoginSendEnterWorldRequest as u32;
/// Both ways.
pub const OPCODE_CHARACTER_DELETE: u32 = C2SMessage::CharacterCharacterDelete as u32;
/// asheron-rs calls this an admin message, but it's what players send too.
pub const OPCODE_CHARACTER_RESTORE: u32 = C2SMessage::AdminSendAdminRestoreCharacter as u32;
/// Both ways.
pub const OPCODE_LOGIN_LOG_OFF_CHARACTER: u32 = C2SMessage::LoginLogOffCharacter as u32;
pub const OPCODE_DDD_RESPONSE_UP_TO_DATE: u32 = C2SMessage::DDDInterrogationResponseMessage as u32;
pub const OPCODE_DDD_ON_END_DDD: u32 = C2SMessage::DDDOnEndDDD as u32;
pub const OPCODE_ORDERED_GAME_ACTION: u32 = C2SMessage::OrderedGameAction as u32;
pub const OPCODE_SOCIAL_SEND_FRIENDS_COMMAND: u32 = C2SMessage::SocialSendFriendsCommand as u32;
/// A client asks about an item that it knows.
pub const OPCODE_OBJECT_SEND_FORCE_OBJDESC: u32 = C2SMessage::ObjectSendForceObjdesc as u32;
/// Both ways.
pub const OPCODE_COMMUNICATION_TURBINE_CHAT: u32 = C2SMessage::CommunicationTurbineChat as u32;

macro_rules! action_opcode {
    ($name:ident) => {
        GameAction::$name as u32
    };
}

pub const GAME_ACTION_ENTER_PK_LITE: u32 = action_opcode!(CharacterEnterPKLite);
pub const GAME_ACTION_PERMIT: u32 = action_opcode!(CharacterAddPlayerPermission);
pub const GAME_ACTION_REVOKE_PERMIT: u32 = action_opcode!(CharacterRemovePlayerPermission);
pub const GAME_ACTION_REMOVE_CONSENT: u32 = action_opcode!(CharacterRemoveFromPlayerConsentList);
pub const GAME_ACTION_LIST_CONSENT: u32 = action_opcode!(CharacterDisplayPlayerConsentList);
pub const GAME_ACTION_CLEAR_CONSENT: u32 = action_opcode!(CharacterClearPlayerConsentList);
pub const GAME_ACTION_SUICIDE: u32 = action_opcode!(CharacterSuicide);
pub const GAME_ACTION_FINISH_BARBER: u32 = action_opcode!(CharacterFinishBarber);
pub const GAME_ACTION_APPRAISE: u32 = action_opcode!(ItemAppraise);
pub const GAME_ACTION_QUERY_ITEM_MANA: u32 = action_opcode!(ItemQueryItemMana);
pub const GAME_ACTION_QUERY_HEALTH: u32 = action_opcode!(CombatQueryHealth);
pub const GAME_ACTION_CHANGE_COMBAT_MODE: u32 = action_opcode!(CombatChangeCombatMode);
pub const GAME_ACTION_CAST_TARGETED: u32 = action_opcode!(MagicCastTargetedSpell);
pub const GAME_ACTION_CAST_UNTARGETED: u32 = action_opcode!(MagicCastUntargetedSpell);
pub const GAME_ACTION_MELEE_ATTACK: u32 = action_opcode!(CombatTargetedMeleeAttack);
pub const GAME_ACTION_MISSILE_ATTACK: u32 = action_opcode!(CombatTargetedMissileAttack);
pub const GAME_ACTION_CANCEL_ATTACK: u32 = action_opcode!(CombatCancelAttack);
pub const GAME_ACTION_USE: u32 = action_opcode!(InventoryUseEvent);
pub const GAME_ACTION_NO_LONGER_VIEWING: u32 = action_opcode!(InventoryNoLongerViewingContents);
pub const GAME_ACTION_USE_ON: u32 = action_opcode!(InventoryUseWithTargetEvent);
pub const GAME_ACTION_SALVAGE: u32 = action_opcode!(InventoryCreateTinkeringTool);
pub const GAME_ACTION_BUY: u32 = action_opcode!(VendorBuy);
pub const GAME_ACTION_SELL: u32 = action_opcode!(VendorSell);
pub const GAME_ACTION_COMMUNICATION_TALK: u32 = action_opcode!(CommunicationTalk);
pub const GAME_ACTION_COMMUNICATION_TALK_DIRECT: u32 = action_opcode!(CommunicationTalkDirect);
pub const GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME: u32 =
    action_opcode!(CommunicationTalkDirectByName);
pub const GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION: u32 =
    action_opcode!(CharacterLoginCompleteNotification);
pub const GAME_ACTION_CHARACTER_REQUEST_PING: u32 = action_opcode!(CharacterRequestPing);
pub const GAME_ACTION_COMMUNICATION_EMOTE: u32 = action_opcode!(CommunicationEmote);
pub const GAME_ACTION_COMMUNICATION_SOUL_EMOTE: u32 = action_opcode!(CommunicationSoulEmote);
pub const GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA: u32 = action_opcode!(CharacterTeleToPKLArena);
pub const GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA: u32 = action_opcode!(CharacterTeleToPKArena);
pub const GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE: u32 = action_opcode!(CharacterTeleToLifestone);
pub const GAME_ACTION_HOUSE_QUERY_HOUSE: u32 = action_opcode!(HouseQueryHouse);
pub const GAME_ACTION_HOUSE_LIST_AVAILABLE: u32 = action_opcode!(HouseListAvailableHouses);
pub const GAME_ACTION_HOUSE_BUY_HOUSE: u32 = action_opcode!(HouseBuyHouse);
pub const GAME_ACTION_HOUSE_RENT_HOUSE: u32 = action_opcode!(HouseRentHouse);
pub const GAME_ACTION_HOUSE_ABANDON_HOUSE: u32 = action_opcode!(HouseAbandonHouse);
pub const GAME_ACTION_HOUSE_QUERY_LORD: u32 = action_opcode!(HouseQueryLord);
pub const GAME_ACTION_HOUSE_ADD_PERMANENT_GUEST: u32 = action_opcode!(HouseAddPermanentGuest);
pub const GAME_ACTION_HOUSE_REMOVE_PERMANENT_GUEST: u32 = action_opcode!(HouseRemovePermanentGuest);
pub const GAME_ACTION_HOUSE_REMOVE_ALL_PERMANENT_GUESTS: u32 =
    action_opcode!(HouseRemoveAllPermanentGuests);
pub const GAME_ACTION_HOUSE_CHANGE_STORAGE_PERMISSION: u32 =
    action_opcode!(HouseChangeStoragePermission);
pub const GAME_ACTION_HOUSE_ADD_ALL_STORAGE_PERMISSION: u32 =
    action_opcode!(HouseAddAllStoragePermission);
pub const GAME_ACTION_HOUSE_REMOVE_ALL_STORAGE_PERMISSION: u32 =
    action_opcode!(HouseRemoveAllStoragePermission);
pub const GAME_ACTION_HOUSE_SET_OPEN_HOUSE_STATUS: u32 = action_opcode!(HouseSetOpenHouseStatus);
pub const GAME_ACTION_HOUSE_BOOT_SPECIFIC_HOUSE_GUEST: u32 =
    action_opcode!(HouseBootSpecificHouseGuest);
pub const GAME_ACTION_HOUSE_BOOT_EVERYONE: u32 = action_opcode!(HouseBootEveryone);
pub const GAME_ACTION_HOUSE_REQUEST_FULL_GUEST_LIST: u32 =
    action_opcode!(HouseRequestFullGuestList);
pub const GAME_ACTION_HOUSE_SET_HOOKS_VISIBILITY: u32 = action_opcode!(HouseSetHooksVisibility);
pub const GAME_ACTION_HOUSE_TELE_TO_HOUSE: u32 = action_opcode!(HouseTeleToHouse);
pub const GAME_ACTION_SET_CHARACTER_OPTION: u32 = action_opcode!(CharacterPlayerOptionChangedEvent);
pub const GAME_ACTION_SET_CHARACTER_OPTIONS: u32 = action_opcode!(CharacterCharacterOptionsEvent);
pub const GAME_ACTION_SET_DISPLAY_TITLE: u32 = action_opcode!(SocialSetDisplayCharacterTitle);
pub const GAME_ACTION_SET_AFK_MODE: u32 = action_opcode!(CommunicationSetAFKMode);
pub const GAME_ACTION_SET_AFK_MESSAGE: u32 = action_opcode!(CommunicationSetAFKMessage);
pub const GAME_ACTION_MODIFY_CHARACTER_SQUELCH: u32 =
    action_opcode!(CommunicationModifyCharacterSquelch);
pub const GAME_ACTION_MODIFY_ACCOUNT_SQUELCH: u32 =
    action_opcode!(CommunicationModifyAccountSquelch);
pub const GAME_ACTION_MODIFY_GLOBAL_SQUELCH: u32 = action_opcode!(CommunicationModifyGlobalSquelch);
pub const GAME_ACTION_HOUSE_TELE_TO_MANSION: u32 = action_opcode!(HouseTeleToMansion);
pub const GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE: u32 =
    action_opcode!(CharacterTeleToMarketplace);
pub const GAME_ACTION_QUERY_AGE: u32 = action_opcode!(CharacterQueryAge);
pub const GAME_ACTION_QUERY_BIRTH: u32 = action_opcode!(CharacterQueryBirth);
pub const GAME_ACTION_TRAIN_ATTRIBUTE_2ND: u32 = action_opcode!(TrainTrainAttribute2nd);
pub const GAME_ACTION_MOVEMENT_MOVE_TO_STATE: u32 = action_opcode!(MovementMoveToState);
pub const GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION: u32 =
    action_opcode!(MovementAutonomousPosition);
pub const GAME_ACTION_MOVEMENT_JUMP: u32 = action_opcode!(MovementJump);
pub const GAME_ACTION_TRAIN_ATTRIBUTE: u32 = action_opcode!(TrainTrainAttribute);
pub const GAME_ACTION_TRAIN_SKILL: u32 = action_opcode!(TrainTrainSkill);
pub const GAME_ACTION_TRAIN_SKILL_ADVANCEMENT_CLASS: u32 =
    action_opcode!(TrainTrainSkillAdvancementClass);

pub const GAME_ACTION_ABANDON_CONTRACT: u32 = action_opcode!(SocialAbandonContract);
pub const GAME_ACTION_WEAR_ITEM: u32 = action_opcode!(InventoryGetAndWieldItem);
pub const GAME_ACTION_DROP_ITEM: u32 = action_opcode!(InventoryDropItem);
pub const GAME_ACTION_OPEN_TRADE: u32 = action_opcode!(TradeOpenTradeNegotiations);
pub const GAME_ACTION_CLOSE_TRADE: u32 = action_opcode!(TradeCloseTradeNegotiations);
pub const GAME_ACTION_ADD_TO_TRADE: u32 = action_opcode!(TradeAddToTrade);
pub const GAME_ACTION_RESET_TRADE: u32 = action_opcode!(TradeResetTrade);
pub const GAME_ACTION_ACCEPT_TRADE: u32 = action_opcode!(TradeAcceptTrade);
pub const GAME_ACTION_DECLINE_TRADE: u32 = action_opcode!(TradeDeclineTrade);
pub const GAME_ACTION_ADD_SHORTCUT: u32 = action_opcode!(CharacterAddShortCut);
pub const GAME_ACTION_REMOVE_SHORTCUT: u32 = action_opcode!(CharacterRemoveShortCut);
pub const GAME_ACTION_ADD_SPELL_FAVORITE: u32 = action_opcode!(CharacterAddSpellFavorite);
pub const GAME_ACTION_REMOVE_SPELL_FAVORITE: u32 = action_opcode!(CharacterRemoveSpellFavorite);
pub const GAME_ACTION_SPELLBOOK_FILTER: u32 = action_opcode!(CharacterSpellbookFilterEvent);
pub const GAME_ACTION_GIVE: u32 = action_opcode!(InventoryGiveObjectRequest);
pub const GAME_ACTION_SPLIT_TO_GROUND: u32 = action_opcode!(InventoryStackableSplitTo3D);
pub const GAME_ACTION_PUT_ITEM_IN_CONTAINER: u32 = action_opcode!(InventoryPutItemInContainer);
pub const GAME_ACTION_MERGE_STACKS: u32 = action_opcode!(InventoryStackableMerge);
pub const GAME_ACTION_SPLIT_STACK: u32 = action_opcode!(InventoryStackableSplitToContainer);
pub const GAME_ACTION_BOOK_PAGE: u32 = action_opcode!(WritingBookPageData);
pub const GAME_ACTION_INSCRIBE: u32 = action_opcode!(WritingSetInscription);
pub const GAME_ACTION_WHOLE_BOOK: u32 = action_opcode!(WritingBookData);
pub const GAME_ACTION_ADD_PAGE: u32 = action_opcode!(WritingBookAddPage);
pub const GAME_ACTION_WRITE_PAGE: u32 = action_opcode!(WritingBookModifyPage);
pub const GAME_ACTION_REMOVE_PAGE: u32 = action_opcode!(WritingBookDeletePage);

pub const GAME_ACTION_ADD_FRIEND: u32 = action_opcode!(SocialAddFriend);
pub const GAME_ACTION_REMOVE_FRIEND: u32 = action_opcode!(SocialRemoveFriend);
pub const GAME_ACTION_CLEAR_FRIENDS: u32 = action_opcode!(SocialClearFriends);
pub const GAME_ACTION_FELLOWSHIP_CREATE: u32 = action_opcode!(FellowshipCreate);
pub const GAME_ACTION_FELLOWSHIP_QUIT: u32 = action_opcode!(FellowshipQuit);
pub const GAME_ACTION_FELLOWSHIP_DISMISS: u32 = action_opcode!(FellowshipDismiss);
pub const GAME_ACTION_FELLOWSHIP_UPDATE_REQUEST: u32 = action_opcode!(FellowshipUpdateRequest);
pub const GAME_ACTION_FELLOWSHIP_ASSIGN_NEW_LEADER: u32 = action_opcode!(FellowshipAssignNewLeader);
pub const GAME_ACTION_FELLOWSHIP_CHANGE_OPENNESS: u32 =
    action_opcode!(FellowshipChangeFellowOpeness);
pub const GAME_ACTION_FELLOWSHIP_RECRUIT: u32 = action_opcode!(FellowshipRecruit);
pub const GAME_ACTION_CONFIRMATION_RESPONSE: u32 = action_opcode!(CharacterConfirmationResponse);

pub const GAME_ACTION_ABUSE_LOG_REQUEST: u32 = action_opcode!(CharacterAbuseLogRequest);
pub const GAME_ACTION_ALLEGIANCE_SWEAR: u32 = action_opcode!(AllegianceSwearAllegiance);
pub const GAME_ACTION_ALLEGIANCE_BREAK: u32 = action_opcode!(AllegianceBreakAllegiance);
pub const GAME_ACTION_ALLEGIANCE_UPDATE_REQUEST: u32 = action_opcode!(AllegianceUpdateRequest);
pub const GAME_ACTION_ALLEGIANCE_INFO_REQUEST: u32 =
    action_opcode!(AllegianceAllegianceInfoRequest);

pub const GAME_ACTION_CHANNEL_BROADCAST: u32 = action_opcode!(CommunicationChannelBroadcast);
pub const GAME_ACTION_ADD_TO_CHANNEL: u32 = action_opcode!(CommunicationAddToChannel);
pub const GAME_ACTION_REMOVE_FROM_CHANNEL: u32 = action_opcode!(CommunicationRemoveFromChannel);
pub const GAME_ACTION_CHANNEL_LIST: u32 = action_opcode!(CommunicationChannelList);
pub const GAME_ACTION_CHANNEL_INDEX: u32 = action_opcode!(CommunicationChannelIndex);

pub(crate) const CONFIRMATION_TYPE_FELLOWSHIP: u32 = ConfirmationType::Fellowship as u32;

pub fn name_of_c2s_opcode(opcode: u32) -> String {
    C2SMessage::try_from(opcode)
        .map(|message| message.to_string())
        .unwrap_or_else(|_| "UNKNOWN".to_string())
}

pub fn name_of_game_action_opcode(opcode: u32) -> String {
    GameAction::try_from(opcode)
        .map(|action| action.to_string())
        .unwrap_or_else(|_| "UNKNOWN".to_string())
}

/// Parse a `Train_TrainAttribute` (0x45) game action: `AttributeId` (u32) +
/// `experience` (u32) spend amount.
pub fn parse_train_attribute(action_data: &[u8]) -> Option<(u32, u32)> {
    safe_parse(|| parse_train_attribute_inner(action_data))
}

fn parse_train_attribute_inner(action_data: &[u8]) -> Option<(u32, u32)> {
    use asheron_rs::gameactions::TrainTrainAttribute;
    let mut cursor = Cursor::new(action_data);
    if let Ok(action) = TrainTrainAttribute::read(&mut cursor) {
        return Some((action.type_ as u32, action.experience));
    }
    // Preserve the server's invalid-id diagnostic: generated enum parsing
    // quite correctly rejects an unknown AttributeId before exposing it.
    raw_training_fields(action_data)
}

/// Parse a `Train_TrainAttribute2nd` (0x44) game action: `VitalId` (u32) +
/// `experience` (u32) spend amount.
pub fn parse_train_attribute2nd(action_data: &[u8]) -> Option<(u32, u32)> {
    safe_parse(|| parse_train_attribute2nd_inner(action_data))
}

fn parse_train_attribute2nd_inner(action_data: &[u8]) -> Option<(u32, u32)> {
    use asheron_rs::gameactions::TrainTrainAttribute2nd;
    let mut cursor = Cursor::new(action_data);
    if let Ok(action) = TrainTrainAttribute2nd::read(&mut cursor) {
        return Some((action.type_ as u32, action.experience));
    }
    raw_training_fields(action_data)
}

fn raw_training_fields(action_data: &[u8]) -> Option<(u32, u32)> {
    if action_data.len() != 8 {
        return None;
    }
    Some((
        u32::from_le_bytes(action_data[0..4].try_into().ok()?),
        u32::from_le_bytes(action_data[4..8].try_into().ok()?),
    ))
}

/// Hex preview of the first 32 bytes of a payload, for unhandled-message logs.
pub fn hex_preview(payload: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (i, b) in payload.iter().take(32).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02x}");
    }
    if payload.len() > 32 {
        let _ = write!(out, " ... (+{} more bytes)", payload.len() - 32);
    }
    out
}

// ACE's ServerPacket.MaxPacketSize / PacketFragment.MaxFragmentDataSize.
// A packet body holds at most 464 bytes; a single message fragment carries at
// most 448 bytes of message data (16-byte fragment header + 448 = 464).
pub const MAX_PACKET_BODY_SIZE: usize = 464;
pub const MAX_FRAGMENT_DATA_SIZE: usize = 448;

/// S2C packet header metadata (one key and one server sequence per packet).
#[derive(Clone, Copy, Debug)]
pub struct S2CPacketMeta {
    pub sequence: u32,
    pub table: u16,
    pub server_id: u16,
    pub time: u16,
    pub encrypted_key: Option<u32>,
}

/// An application-level message to place on a queue/group.
#[derive(Clone, Debug)]
pub struct OutgoingMessage<'a> {
    pub opcode: u32,
    pub payload: &'a [u8],
    pub group: GameMessageGroup,
}

/// One serialized BlobFragments fragment (header fields plus its data bytes).
#[derive(Clone, Debug, PartialEq)]
pub struct S2CFragment {
    pub sequence: u32,
    pub id: u32,
    pub count: u16,
    pub size: u16,
    pub index: u16,
    pub group: GameMessageGroup,
    pub data: Vec<u8>,
}

struct MessageFragmentState {
    sequence: u32,
    group: GameMessageGroup,
    data: Vec<u8>,
    offset: usize,
    index: u16,
    count: u16,
}

impl MessageFragmentState {
    fn remaining(&self) -> usize {
        self.data.len() - self.offset
    }
}

/// Pack a batch of queued messages into packets using ACE's `SendBundle`
/// algorithm (`NetworkSession.SendBundle`).
///
/// Messages belong to a queue (`group`); ACE keeps one current bundle per
/// queue and never coalesces different queues into one packet. Within each
/// queue bundle:
/// - a packet body is capped at 464 bytes (ACE `ServerPacket.MaxPacketSize`);
/// - each message is split into fragments of at most 448 data bytes
///   (`MAX_FRAGMENT_DATA_SIZE`), with `count`/`index` describing the split
///   and one fragment sequence number per message;
/// - messages are packed in enqueue order while they fit; `UIQueue`
///   stops at the first message that does not fit to preserve UI ordering,
///   while other queues may skip ahead to a smaller later message (matching
///   ACE's packing loop).
///
/// Queues are flushed in ascending numeric order, like ACE's
/// `currentBundles` array walk.
pub fn pack_s2c_messages(
    messages: &[OutgoingMessage<'_>],
    first_fragment_sequence: u32,
) -> Vec<Vec<S2CFragment>> {
    let mut by_group: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    for (i, msg) in messages.iter().enumerate() {
        by_group
            .entry(msg.group.clone() as u16)
            .or_default()
            .push(i);
    }

    let mut next_fragment_sequence = first_fragment_sequence;
    let mut packets = Vec::new();

    for indices in by_group.into_values() {
        let mut states: Vec<MessageFragmentState> = Vec::with_capacity(indices.len());
        for i in indices {
            let msg = messages[i].clone();
            let mut data = Vec::with_capacity(4 + msg.payload.len());
            data.extend_from_slice(&msg.opcode.to_le_bytes());
            data.extend_from_slice(msg.payload);
            let count = data.len().div_ceil(MAX_FRAGMENT_DATA_SIZE).max(1) as u16;
            states.push(MessageFragmentState {
                sequence: next_fragment_sequence,
                group: msg.group.clone(),
                data,
                offset: 0,
                index: 0,
                count,
            });
            next_fragment_sequence += 1;
        }

        let is_ui_queue = states
            .first()
            .is_some_and(|s| s.group.clone() as u16 == 0x09);

        while states.iter().any(|s| s.remaining() > 0) {
            let mut fragments = Vec::new();
            let mut available = MAX_PACKET_BODY_SIZE;

            // ACE: if the first pending message has at least a full packet's
            // data left, send only one fragment for it in this packet.
            let first_index = states.iter().position(|s| s.remaining() > 0);
            let first_large = first_index.filter(|&i| states[i].remaining() >= available);
            if let Some(i) = first_large {
                let state = &mut states[i];
                let chunk_len = state.remaining().min(MAX_FRAGMENT_DATA_SIZE);
                let data = state.data[state.offset..state.offset + chunk_len].to_vec();
                let size = 16 + data.len();
                fragments.push(S2CFragment {
                    sequence: state.sequence,
                    id: 0x8000_0000,
                    count: state.count,
                    size: size as u16,
                    index: state.index,
                    group: state.group.clone(),
                    data,
                });
                state.offset += chunk_len;
                state.index += 1;
            } else {
                for state in states.iter_mut() {
                    if state.remaining() == 0 {
                        continue;
                    }
                    let chunk_len = state.remaining().min(MAX_FRAGMENT_DATA_SIZE);
                    let size = 16 + chunk_len;
                    if available >= size {
                        let data = state.data[state.offset..state.offset + chunk_len].to_vec();
                        fragments.push(S2CFragment {
                            sequence: state.sequence,
                            id: 0x8000_0000,
                            count: state.count,
                            size: size as u16,
                            index: state.index,
                            group: state.group.clone(),
                            data,
                        });
                        state.offset += chunk_len;
                        state.index += 1;
                        available -= size;
                    } else if is_ui_queue {
                        // UIQueue must go out in order; don't skip over a
                        // message that didn't fit to pack a later one.
                        break;
                    }
                }
            }

            debug_assert!(!fragments.is_empty());
            packets.push(fragments);
        }
    }

    packets
}

/// Serialize one S2C packet from one or more already-built fragments. The
/// encrypted checksum sums each fragment header and data checksum separately,
/// matching ACE's `ServerPacket.CreateReadyToSendPacket`.
pub fn build_s2c_fragment_packet_from_fragments(
    meta: S2CPacketMeta,
    fragments: &[S2CFragment],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(fragments.iter().map(|f| f.size as usize).sum());
    for frag in fragments {
        body.extend_from_slice(&frag.sequence.to_le_bytes());
        body.extend_from_slice(&frag.id.to_le_bytes());
        body.extend_from_slice(&frag.count.to_le_bytes());
        body.extend_from_slice(&frag.size.to_le_bytes());
        body.extend_from_slice(&frag.index.to_le_bytes());
        body.extend_from_slice(&(frag.group.clone() as u16).to_le_bytes());
        body.extend_from_slice(&frag.data);
    }

    let flags = if meta.encrypted_key.is_some() {
        PacketHeaderFlags::BLOB_FRAGMENTS | PacketHeaderFlags::ENCRYPTED_CHECKSUM
    } else {
        PacketHeaderFlags::BLOB_FRAGMENTS
    };
    let mut buf = Vec::with_capacity(PACKET_HEADER_SIZE + body.len());
    buf.extend_from_slice(&meta.sequence.to_le_bytes());
    buf.extend_from_slice(&flags.bits().to_le_bytes());
    buf.extend_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());
    buf.extend_from_slice(&meta.server_id.to_le_bytes());
    buf.extend_from_slice(&meta.time.to_le_bytes());
    buf.extend_from_slice(&(body.len() as u16).to_le_bytes());
    buf.extend_from_slice(&meta.table.to_le_bytes());
    buf.extend_from_slice(&body);

    let header_checksum = checksum(&buf[..PACKET_HEADER_SIZE]);
    let mut payload_checksum = 0u32;
    let mut offset = PACKET_HEADER_SIZE;
    for frag in fragments {
        let size = frag.size as usize;
        payload_checksum = payload_checksum
            .wrapping_add(checksum(&buf[offset..offset + 16]))
            .wrapping_add(checksum(&buf[offset + 16..offset + size]));
        offset += size;
    }
    let total = match meta.encrypted_key {
        Some(key) => header_checksum.wrapping_add(payload_checksum ^ key),
        None => header_checksum.wrapping_add(payload_checksum),
    };
    buf[8..12].copy_from_slice(&total.to_le_bytes());
    buf
}

/// A packet that was sent before, to send it again at `time`. Only the header
/// changes, with the flag that says so. The payload's checksum stays encrypted with
/// the same key.
///
/// In the retail captures, these had the time when they were sent again. ACE leaves
/// the old one.
pub(crate) fn resend_s2c_packet(datagram: &[u8], time: u16) -> Option<Vec<u8>> {
    let mut header = PacketHeader::read(&mut Cursor::new(datagram)).ok()?;
    let sealed = header.checksum;
    header.checksum = CHECKSUM_PLACEHOLDER;
    let payload = sealed.wrapping_sub(checksum(&encode_message(&header)));
    header.flags |= PacketHeaderFlags::RETRANSMISSION;
    header.time = time;
    header.checksum = payload.wrapping_add(checksum(&encode_message(&header)));
    let mut again = encode_message(&header);
    again.extend_from_slice(datagram.get(PACKET_HEADER_SIZE..)?);
    Some(again)
}

/// Build a plain (unencrypted) C2S packet: 20-byte header + payload.
/// Used by the headless test client; framing stays in core.
pub fn build_c2s_packet(
    sequence: u32,
    flags: PacketHeaderFlags,
    recipient_id: u16,
    time: u16,
    size: u16,
    iteration: u16,
    payload: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(PACKET_HEADER_SIZE + payload.len());
    buf.extend_from_slice(&sequence.to_le_bytes());
    buf.extend_from_slice(&flags.bits().to_le_bytes());
    buf.extend_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());
    buf.extend_from_slice(&recipient_id.to_le_bytes());
    buf.extend_from_slice(&time.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&iteration.to_le_bytes());

    let header_checksum = checksum(&buf[..PACKET_HEADER_SIZE]);
    let payload_checksum = checksum(payload);
    let checksum = header_checksum.wrapping_add(payload_checksum);
    buf[8..12].copy_from_slice(&checksum.to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

/// Build a single-fragment C2S BlobFragments packet (plain checksum).
/// The wire layout matches the S2C fragment packet; flags are C2S-side.
pub fn build_c2s_fragment_packet(
    sequence: u32,
    table: u16,
    client_id: u16,
    fragment_sequence: u32,
    message_opcode: u32,
    message_payload: &[u8],
) -> Vec<u8> {
    let mut msg_data = Vec::with_capacity(4 + message_payload.len());
    msg_data.extend_from_slice(&message_opcode.to_le_bytes());
    msg_data.extend_from_slice(message_payload);

    let fragment_size = 16 + msg_data.len();
    let packet = C2SPacket {
        sequence,
        flags: PacketHeaderFlags::BLOB_FRAGMENTS,
        checksum: CHECKSUM_PLACEHOLDER,
        recipient_id: client_id,
        time_since_last_packet: 0,
        size: fragment_size as u16,
        iteration: table,
        server_switch: None,
        retransmit_sequences: None,
        reject_sequences: None,
        ack_sequence: None,
        login_request: None,
        world_login_request: None,
        connect_response: None,
        cicmd_command: None,
        time: None,
        echo_time: None,
        flow: None,
        fragments: Some(BlobFragments {
            sequence: fragment_sequence,
            id: 0x8000_0000,
            count: 1,
            size: fragment_size as u16,
            index: 0,
            group: GameMessageGroup::SmartBox,
            data: msg_data,
        }),
    };
    let mut buf = encode_message(&packet);

    let header_checksum = checksum(&buf[..PACKET_HEADER_SIZE]);
    let fragment_header_checksum = checksum(&buf[PACKET_HEADER_SIZE..PACKET_HEADER_SIZE + 16]);
    let fragment_data_checksum = checksum(&buf[PACKET_HEADER_SIZE + 16..]);
    let total = header_checksum.wrapping_add(fragment_header_checksum);
    let total = total.wrapping_add(fragment_data_checksum);
    buf[8..12].copy_from_slice(&total.to_le_bytes());
    buf
}

/// Build a connect request with the generated S2CPacket and
/// ConnectRequestHeader types from asheron-rs.
pub struct ConnectRequestParams {
    pub sequence: u32,
    pub server_time: f64,
    pub cookie: u64,
    pub net_id: u32,
    pub outgoing_seed: u32,
    pub incoming_seed: u32,
    pub unknown: u32,
    pub server_id: u16,
    pub time: u16,
    pub iteration: u16,
}

/// What packets start from, to fill in only what they have.
fn empty_s2c_packet() -> S2CPacket {
    S2CPacket {
        sequence: 0,
        flags: PacketHeaderFlags::empty(),
        checksum: CHECKSUM_PLACEHOLDER,
        recipient_id: 0,
        time_since_last_packet: 0,
        size: 0,
        iteration: 0,
        server_switch: None,
        retransmit_sequences: None,
        reject_sequences: None,
        ack_sequence: None,
        logon_server_addr: None,
        referral: None,
        connect_request: None,
        net_error: None,
        net_error_disconnect: None,
        time: None,
        echo_response: None,
        flow: None,
        fragments: None,
    }
}

/// Encode a packet without fragments, with its checksum. A `key` of 0 leaves it plain.
fn seal_s2c_packet(packet: &S2CPacket, key: u32) -> Vec<u8> {
    let mut buf = encode_message(packet);
    let header_checksum = checksum(&buf[..PACKET_HEADER_SIZE]);
    let body_checksum = checksum(&buf[PACKET_HEADER_SIZE..]);
    let total = header_checksum.wrapping_add(body_checksum ^ key);
    buf[8..12].copy_from_slice(&total.to_le_bytes());
    buf
}

pub fn build_connect_request_packet(params: ConnectRequestParams) -> Vec<u8> {
    let packet = S2CPacket {
        sequence: params.sequence,
        flags: PacketHeaderFlags::CONNECT_REQUEST,
        recipient_id: params.server_id,
        time_since_last_packet: params.time,
        size: 32,
        iteration: params.iteration,
        connect_request: Some(ConnectRequestHeader {
            server_time: params.server_time,
            cookie: params.cookie,
            net_id: params.net_id as i32,
            outgoing_seed: params.outgoing_seed,
            incoming_seed: params.incoming_seed,
            unknown: params.unknown,
        }),
        ..empty_s2c_packet()
    };
    seal_s2c_packet(&packet, 0)
}

/// Build an ACK packet: an S2C header carrying the ACK_SEQUENCE flag and a
/// single u32 body holding the client's packet sequence number. Sent in reply
/// to a C2S message the server has consumed; without it the client keeps
/// waiting (and re-sending keeps keep-alive ACKs).
pub fn build_s2c_ack_packet(
    sequence: u32,
    table: u16,
    server_id: u16,
    time: u16,
    ack_sequence: u32,
    encrypted_key: Option<u32>,
) -> Vec<u8> {
    let packet = S2CPacket {
        sequence,
        flags: PacketHeaderFlags::ACK_SEQUENCE,
        recipient_id: server_id,
        time_since_last_packet: time,
        size: 4,
        iteration: table,
        ack_sequence: Some(ack_sequence),
        ..empty_s2c_packet()
    };
    seal_s2c_packet(&packet, encrypted_key.unwrap_or(0))
}

/// What the server tells the client about lost packets.
pub(crate) enum Lost {
    /// It won't get these anymore, so that it stops asking.
    Gone(Vec<u32>),
    /// The server misses these, and asks for them.
    Missing(Vec<u32>),
}

/// Retail servers sent those that held nothing else with a plain checksum, and
/// mostly with the last sequence number again.
pub(crate) fn build_s2c_lost(
    sequence: u32,
    table: u16,
    server_id: u16,
    time: u16,
    lost: Lost,
) -> Vec<u8> {
    let list = |list: Vec<u32>| PackableList {
        count: list.len() as u32,
        list,
    };
    let (flags, rejected, missing) = match lost {
        Lost::Gone(gone) => (PacketHeaderFlags::REJECT_RETRANSMIT, Some(list(gone)), None),
        Lost::Missing(missing) => (
            PacketHeaderFlags::REQUEST_RETRANSMIT,
            None,
            Some(list(missing)),
        ),
    };
    let count = rejected.iter().chain(&missing).map(|list| list.list.len());
    let packet = S2CPacket {
        sequence,
        flags,
        recipient_id: server_id,
        time_since_last_packet: time,
        size: 4 + 4 * count.sum::<usize>() as u16,
        iteration: table,
        retransmit_sequences: missing,
        reject_sequences: rejected,
        ..empty_s2c_packet()
    };
    seal_s2c_packet(&packet, 0)
}

/// Build ACE's initial post-connect TimeSync packet. ACE sends this at
/// sequence 2 before its first game message (the DDD interrogation at seq 3).
pub fn build_s2c_time_sync_packet(
    sequence: u32,
    table: u16,
    server_id: u16,
    server_time: f64,
    encrypted_key: u32,
) -> Vec<u8> {
    let packet = S2CPacket {
        sequence,
        flags: PacketHeaderFlags::TIME_SYNC | PacketHeaderFlags::ENCRYPTED_CHECKSUM,
        recipient_id: server_id,
        time_since_last_packet: server_time as u64 as u16,
        size: 8,
        iteration: table,
        time: Some(server_time),
        ..empty_s2c_packet()
    };
    seal_s2c_packet(&packet, encrypted_key)
}

/// Build the answer to a client's echo request, which the client measures its
/// ping with: `now - client_time - holding_time`. So `holding_time` is how
/// many seconds we had the request for, as in ACE and on retail servers.
pub fn build_s2c_echo_response_packet(
    sequence: u32,
    table: u16,
    server_id: u16,
    time: u16,
    client_time: f32,
    holding_time: f32,
    encrypted_key: u32,
) -> Vec<u8> {
    let packet = S2CPacket {
        sequence,
        flags: PacketHeaderFlags::ECHO_RESPONSE | PacketHeaderFlags::ENCRYPTED_CHECKSUM,
        recipient_id: server_id,
        time_since_last_packet: time,
        size: 8,
        iteration: table,
        echo_response: Some(EchoResponseHeader {
            local_time: client_time,
            holding_time,
        }),
        ..empty_s2c_packet()
    };
    seal_s2c_packet(&packet, encrypted_key)
}

/// Encode a message payload using asheron-rs writers.
#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
pub fn encode_message<W: ACWritable>(msg: &W) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    msg.write(&mut cursor)
        .expect("writing to a Vec cannot fail");
    cursor.into_inner()
}

/// How a client proves whose account it is.
#[derive(Clone, PartialEq)]
pub enum Secret {
    Password(String),
    /// What it got from whoever hands out login tickets.
    Ticket(String),
}

pub struct ParsedLoginRequest {
    pub client_version: String,
    pub length: u32,
    pub login_type: u32,
    pub timestamp: i32,
    pub account: String,
    /// `None` for the types of login that don't use one.
    pub secret: Option<Secret>,
}

impl ParsedLoginRequest {
    /// Parse a login request (everything after the 20-byte packet header).
    ///
    /// Implements the LoginRequestHeader layout from protocol.xml:
    ///   ClientVersion (string) | Length (uint) | AuthType (NetAuthType) |
    ///   Flags (AuthFlags) | Sequence (uint) | Account (string) |
    ///   AccountToLoginAs (string) | Password or ticket (string32l)
    ///
    /// asheron-rs can only read the types that end with a password or a
    /// ticket, so this doesn't use its `LoginRequestHeader`.
    pub fn parse(datagram: &[u8]) -> Option<ParsedLoginRequest> {
        safe_parse(|| Self::from_datagram(datagram))
    }

    fn from_datagram(datagram: &[u8]) -> Option<ParsedLoginRequest> {
        let mut cursor = Cursor::new(datagram);
        let header = PacketHeader::read(&mut cursor).ok()?;
        if !header.flags.contains(PacketHeaderFlags::LOGIN_REQUEST) {
            return None;
        }
        let client_version = read_string(&mut cursor).ok()?;
        let length = read_u32(&mut cursor).ok()?;
        let login_type = read_u32(&mut cursor).ok()?;
        let _auth_flags = read_u32(&mut cursor).ok()?;
        let timestamp = read_i32(&mut cursor).ok()?;
        let account = read_string(&mut cursor).ok()?;
        let _account_to_login_as = read_string(&mut cursor).ok()?;
        let secret = if login_type == NetAuthType::AccountPassword as u32 {
            Some(Secret::Password(read_string32l(&mut cursor, false).ok()?))
        } else if login_type == NetAuthType::GlsTicket as u32 {
            Some(Secret::Ticket(read_string32l(&mut cursor, false).ok()?))
        } else {
            None
        };
        Some(ParsedLoginRequest {
            client_version,
            length,
            login_type,
            timestamp,
            account,
            secret,
        })
    }
}

/// Read a login request that has the right checksum. It's the only thing that a
/// host should start a connection for.
pub fn parse_login_request(datagram: &[u8]) -> Option<ParsedLoginRequest> {
    if !is_handshake(datagram, PacketHeaderFlags::LOGIN_REQUEST) {
        return None;
    }
    ParsedLoginRequest::parse(datagram)
}

/// Whether this is the packet of the handshake that has only `flag`. Clients
/// send them without anything else.
fn is_handshake(datagram: &[u8], flag: PacketHeaderFlags) -> bool {
    // Hosts ask this about every datagram, so don't read all of it for nothing.
    datagram.get(4..8) == Some(&flag.bits().to_le_bytes())
        && ClientPacket::read(datagram).is_some_and(|packet| packet.is_plain())
}

/// Parse a ConnectResponse packet. Payload is a single u64 cookie.
/// Returns `Some(cookie)` or `None` if the packet is not a ConnectResponse, or
/// has the wrong checksum.
pub fn parse_connect_response(datagram: &[u8]) -> Option<u64> {
    if !is_handshake(datagram, PacketHeaderFlags::CONNECT_RESPONSE) {
        return None;
    }
    safe_parse(|| parse_connect_response_inner(datagram))
}

fn parse_connect_response_inner(datagram: &[u8]) -> Option<u64> {
    let header = PacketHeader::read(&mut Cursor::new(datagram)).ok()?;
    if !header.flags.contains(PacketHeaderFlags::CONNECT_RESPONSE) {
        return None;
    }
    let packet = C2SPacket::read(&mut Cursor::new(datagram)).ok()?;
    packet.connect_response
}

/// Everything in a packet from a client, but only the first of its fragments. All of
/// that can come together.
pub(crate) fn read_c2s_packet(datagram: &[u8]) -> Option<C2SPacket> {
    safe_parse(|| C2SPacket::read(&mut Cursor::new(datagram)).ok())
}

/// Whether all that a packet holds is how many bytes the client received, and
/// in which interval. Like ACE, the server has no use for that.
pub(crate) fn is_only_flow(datagram: &[u8]) -> bool {
    let rest = PacketHeaderFlags::ENCRYPTED_CHECKSUM | PacketHeaderFlags::RETRANSMISSION;
    safe_parse(|| {
        let mut cursor = Cursor::new(datagram);
        let packet = C2SPacket::read(&mut cursor).ok()?;
        let whole = cursor.position() == datagram.len() as u64;
        Some(whole && packet.flags.difference(rest) == PacketHeaderFlags::FLOW)
    })
    .unwrap_or(false)
}

/// Parse a received BlobFragments packet that holds one whole message.
/// Returns (fragment_id, opcode, payload).
pub fn parse_fragment(datagram: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (fragments, _) = safe_parse(|| read_fragments(datagram))?;
    let [fragment] = <[_; 1]>::try_from(fragments).ok()?;
    if fragment.count != 1 || fragment.index != 0 {
        return None;
    }
    let (opcode, payload) = split_opcode(&fragment.data)?;
    Some((fragment.id, opcode, payload.to_vec()))
}

/// Split a message into its opcode and payload.
pub(crate) fn split_opcode(message: &[u8]) -> Option<(u32, &[u8])> {
    let (opcode, payload) = message.split_first_chunk()?;
    Some((u32::from_le_bytes(*opcode), payload))
}

/// The checksums of the two parts of a packet. A packet has their sum, but if
/// it's encrypted, the payload's is combined with a key first.
pub(crate) struct Checksums {
    header: u32,
    payload: u32,
}

impl Checksums {
    /// `None` if the packet makes no sense. This doesn't look at the checksum
    /// that it has.
    pub(crate) fn of(datagram: &[u8]) -> Option<Self> {
        ClientPacket::read(datagram).map(|packet| packet.checksums)
    }

    /// The checksum for a packet with this key, which is 0 for a plain one.
    pub(crate) fn seal(&self, key: u32) -> u32 {
        self.header.wrapping_add(self.payload ^ key)
    }

    /// The key that would lead to this checksum.
    fn key(&self, checksum: u32) -> u32 {
        checksum.wrapping_sub(self.header) ^ self.payload
    }
}

/// A packet from a client, or from someone who pretends to be one.
pub(crate) struct ClientPacket {
    pub(crate) header: PacketHeader,
    /// `None` if it isn't for any.
    pub(crate) fragments: Option<Vec<BlobFragments>>,
    checksums: Checksums,
}

impl ClientPacket {
    pub(crate) fn read(datagram: &[u8]) -> Option<Self> {
        safe_parse(|| Self::read_inner(datagram))
    }

    fn read_inner(datagram: &[u8]) -> Option<Self> {
        let header = PacketHeader::read(&mut Cursor::new(datagram)).ok()?;
        let body = datagram.get(PACKET_HEADER_SIZE..)?;
        if datagram.len() > MAX_C2S_PACKET_SIZE || usize::from(header.size) != body.len() {
            return None;
        }
        let mut plain_header = [0; PACKET_HEADER_SIZE];
        plain_header.copy_from_slice(&datagram[..PACKET_HEADER_SIZE]);
        plain_header[8..12].copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());

        let has_fragments = header.flags.contains(PacketHeaderFlags::BLOB_FRAGMENTS);
        let (fragments, payload) = if has_fragments {
            let (fragments, payload) = read_fragments(datagram)?;
            (Some(fragments), payload)
        } else {
            (None, checksum(body))
        };
        Some(Self {
            header,
            fragments,
            checksums: Checksums {
                header: checksum(&plain_header),
                payload,
            },
        })
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        let encrypted = PacketHeaderFlags::ENCRYPTED_CHECKSUM;
        self.header.flags.contains(encrypted)
    }

    /// The key that its checksum was encrypted with, if it's from the client.
    /// Without one, it should be 0.
    pub(crate) fn key(&self) -> u32 {
        self.checksums.key(self.header.checksum)
    }

    /// Whether it has a plain checksum that's right. Anyone can make those.
    pub(crate) fn is_plain(&self) -> bool {
        !self.is_encrypted() && self.key() == 0
    }
}

/// Every fragment in a packet, and the checksum of its payload. What comes
/// before the fragments is one part of that, and so are each fragment's header
/// and data.
fn read_fragments(datagram: &[u8]) -> Option<(Vec<BlobFragments>, u32)> {
    let mut cursor = Cursor::new(datagram);
    // This only reads the first fragment.
    let packet = C2SPacket::read(&mut cursor).ok()?;
    if usize::from(packet.size) != datagram.len().checked_sub(PACKET_HEADER_SIZE)? {
        return None;
    }
    let first = packet.fragments?;
    let mut end = cursor.position() as usize;
    let start = end.checked_sub(usize::from(first.size))?;
    let mut sum = checksum(datagram.get(PACKET_HEADER_SIZE..start)?);
    let mut fragments = vec![first];
    loop {
        let size = usize::from(fragments.last()?.size);
        let fragment = datagram.get(end.checked_sub(size)?..end)?;
        let (header, data) = fragment.split_at_checked(FRAGMENT_HEADER_SIZE)?;
        sum = sum.wrapping_add(checksum(header));
        sum = sum.wrapping_add(checksum(data));
        if end >= datagram.len() {
            return Some((fragments, sum));
        }
        fragments.push(BlobFragments::read(&mut cursor).ok()?);
        end = cursor.position() as usize;
    }
}

/// Parsed `Login_SendEnterWorld` (0xF657) — character id + account.
pub struct ParsedSendEnterWorld {
    pub character_id: u32,
    pub account: String,
}

impl ParsedSendEnterWorld {
    pub fn parse(payload: &[u8]) -> Option<ParsedSendEnterWorld> {
        safe_parse(|| Self::from_payload(payload))
    }

    fn from_payload(payload: &[u8]) -> Option<ParsedSendEnterWorld> {
        use asheron_rs::messages::c2s::LoginSendEnterWorld;
        let mut cursor = Cursor::new(payload);
        let message = LoginSendEnterWorld::read(&mut cursor).ok()?;
        Some(ParsedSendEnterWorld {
            character_id: message.character_id.0,
            account: message.account,
        })
    }
}

/// Parse Character_CharacterDelete: the account, and a place in its list of
/// characters.
pub(crate) fn parse_character_delete(payload: &[u8]) -> Option<(String, u32)> {
    safe_parse(|| {
        let mut cursor = Cursor::new(payload);
        let account = read_short_string(&mut cursor)?;
        Some((account, read_u32(&mut cursor).ok()?))
    })
}

/// Parse a request to restore a character: its ID. asheron-rs expects two names
/// after it, but ACE doesn't, and they wouldn't matter.
pub(crate) fn parse_character_restore(payload: &[u8]) -> Option<u32> {
    read_u32(&mut Cursor::new(payload)).ok()
}

/// Parsed OrderedGameAction (0xF7B1) — sequence + GameAction opcode + action data.
pub struct ParsedOrderedGameAction {
    /// Clients count their actions.
    pub sequence: u32,
    pub action_opcode: u32,
    pub action_data: Vec<u8>,
}

impl ParsedOrderedGameAction {
    pub fn parse(payload: &[u8]) -> Option<ParsedOrderedGameAction> {
        // asheron-rs exposes typed GameAction variants, but not a raw ordered
        // wrapper preserving unknown action bytes. Keep this eight-byte envelope
        // parser so the server can continue logging/ignoring future actions.
        if payload.len() < 8 {
            return None;
        }
        let sequence = u32::from_le_bytes(payload[0..4].try_into().ok()?);
        let action_opcode = u32::from_le_bytes(payload[4..8].try_into().ok()?);
        Some(ParsedOrderedGameAction {
            sequence,
            action_opcode,
            action_data: payload[8..].to_vec(),
        })
    }
}

/// Extract the character name from a Communication_Talk payload.
pub fn parse_communication_talk(action_data: &[u8]) -> Option<String> {
    safe_parse(|| read_short_string(&mut Cursor::new(action_data)))
}

/// Extract (message, target) from a Communication_TalkDirectByName payload.
pub fn parse_communication_talk_direct_by_name(action_data: &[u8]) -> Option<(String, String)> {
    safe_parse(|| {
        let mut cursor = Cursor::new(action_data);
        let message = read_short_string(&mut cursor)?;
        Some((message, read_short_string(&mut cursor)?))
    })
}

/// Extract (message, target's ID) from a Communication_TalkDirect payload.
pub(crate) fn parse_communication_talk_direct(action_data: &[u8]) -> Option<(String, u32)> {
    safe_parse(|| {
        // asheron-rs also reads strings with a 32-bit length, so check it first.
        read_short_string(&mut Cursor::new(action_data))?;
        let tell = CommunicationTalkDirect::read(&mut Cursor::new(action_data)).ok()?;
        Some((tell.message, tell.target_id.0))
    })
}

/// Both sets of options in Character_CharacterOptionsEvent. That's enough
/// for now, and the lists before it are skipped without reading them.
pub(crate) fn parse_character_options(
    action_data: &[u8],
) -> Option<(CharacterOptions1, CharacterOptions2)> {
    let mut cursor = Cursor::new(action_data);
    let flags = read_u32(&mut cursor).ok()?;
    let first = CharacterOptions1::from_bits_retain(read_u32(&mut cursor).ok()?);
    let has = |flag| flags & flag != 0;
    let mut skip_list = |count_mask: u32, item_size: u64| {
        let count = read_u32(&mut cursor).ok()? & count_mask;
        cursor.set_position(cursor.position() + u64::from(count) * item_size);
        Some(())
    };
    if has(0x1) {
        skip_list(u32::MAX, 12)?; // Shortcuts
    }
    // ACE knows three ways to send the spell tabs after the first.
    let tabs = [(0x4, 4), (0x10, 6), (0x400, 7)];
    let tabs = tabs.iter().filter(|(flag, _)| has(*flag));
    for _ in 0..1 + tabs.map(|(_, count)| count).sum::<u32>() {
        skip_list(u32::MAX, 4)?;
    }
    if has(0x8) {
        skip_list(0xFFFF, 8)?; // Components to buy, in a hash table
    }
    if has(0x20) {
        skip_list(0, 0)?; // Spellbook filters
    }
    if !has(0x40) {
        return None;
    }
    let second = CharacterOptions2::from_bits_retain(read_u32(&mut cursor).ok()?);
    Some((first, second))
}

/// Parse Character_PlayerOptionChangedEvent: the option's number, and whether
/// it's on.
pub(crate) fn parse_character_option(action_data: &[u8]) -> Option<(u32, bool)> {
    let mut cursor = Cursor::new(action_data);
    let option = read_u32(&mut cursor).ok()?;
    Some((option, read_u32(&mut cursor).ok()? != 0))
}

pub(crate) fn parse_set_afk_mode(action_data: &[u8]) -> Option<bool> {
    safe_parse(|| Some(read_u32(&mut Cursor::new(action_data)).ok()? != 0))
}

pub(crate) fn parse_set_afk_message(action_data: &[u8]) -> Option<String> {
    safe_parse(|| read_short_string(&mut Cursor::new(action_data)))
}

/// The name in Social_AddFriend.
pub(crate) fn parse_add_friend(action_data: &[u8]) -> Option<String> {
    safe_parse(|| read_short_string(&mut Cursor::new(action_data)))
}

/// The name in an action that only has one.
pub(crate) fn parse_name(action_data: &[u8]) -> Option<String> {
    parse_add_friend(action_data)
}

/// The ID in Social_RemoveFriend.
pub(crate) fn parse_remove_friend(action_data: &[u8]) -> Option<u32> {
    read_u32(&mut Cursor::new(action_data)).ok()
}

/// Parse Character_AbuseLogRequest: the name of a character, and a complaint.
/// The number between them is always 1.
pub(crate) fn parse_abuse_report(action_data: &[u8]) -> Option<(String, String)> {
    safe_parse(|| {
        let mut cursor = Cursor::new(action_data);
        let character = read_short_string(&mut cursor)?;
        read_u32(&mut cursor).ok()?;
        Some((character, read_short_string(&mut cursor)?))
    })
}

/// Parse a game action that changes a character or account squelch.
/// asheron-rs doesn't know the number that stands for all kinds of messages.
pub(crate) fn parse_squelch(opcode: u32, action_data: &[u8]) -> Option<squelch::Change> {
    safe_parse(|| {
        let mut cursor = Cursor::new(action_data);
        let add = read_u32(&mut cursor).ok()? != 0;
        let of_character = opcode == GAME_ACTION_MODIFY_CHARACTER_SQUELCH;
        let id = if of_character {
            read_u32(&mut cursor).ok()?
        } else {
            0
        };
        let name = read_short_string(&mut cursor)?;
        let scope = if of_character {
            squelch::Scope::Character(read_u32(&mut cursor).ok()?)
        } else {
            squelch::Scope::Account
        };
        Some(squelch::Change {
            add,
            id,
            name,
            scope,
        })
    })
}

/// Parse a game action that squelches a kind of message from everyone, or
/// stops doing so: whether to add it, and the client's number for the kind.
pub(crate) fn parse_filter(action_data: &[u8]) -> Option<(bool, u32)> {
    let mut cursor = Cursor::new(action_data);
    let add = read_u32(&mut cursor).ok()? != 0;
    Some((add, read_u32(&mut cursor).ok()?))
}

/// A line that a client wants to say in a chat channel.
#[derive(Debug, PartialEq)]
pub(crate) struct ChannelChat {
    /// The client's number for this line, which the answer repeats.
    pub(crate) context: u32,
    pub(crate) channel: u32,
    pub(crate) text: String,
}

/// Parse a Communication_TurbineChat request to talk in a channel. Its other
/// form, which names the channel, isn't something that the retail client sends.
pub(crate) fn parse_channel_chat(payload: &[u8]) -> Option<ChannelChat> {
    safe_parse(|| {
        let message = c2s::CommunicationTurbineChat::read(&mut Cursor::new(payload)).ok()?;
        let c2s::CommunicationTurbineChat::Type3(request) = message else {
            return None;
        };
        // The server knows better who the speaker is.
        let ChatRequest::Type2(chat) = request.blob_dispatch_type;
        Some(ChannelChat {
            context: chat.context_id,
            channel: chat.room_id,
            text: chat.text.0,
        })
    })
}

/// IDs that ACE sends for the target and the transport, also in a reply.
const CHAT_TARGET_TYPE: i32 = 1;
const CHAT_TARGET_ID: i32 = 0xB_00B5;

/// The size of a Communication_TurbineChat's header, which has two sizes: of
/// everything after the first, and of everything after the header.
const CHAT_HEADER_SIZE: usize = 36;

/// Encode a Communication_TurbineChat. `message` makes it with its two sizes.
fn encode_turbine_chat(message: impl Fn(u32, u32) -> s2c::CommunicationTurbineChat) -> Vec<u8> {
    let size = encode_message(&message(0, 0)).len();
    encode_message(&message(size as u32 - 4, (size - CHAT_HEADER_SIZE) as u32))
}

/// A line that `speaker` said in a chat channel, as ACE encodes it.
pub(crate) fn encode_channel_chat(
    channel: u32,
    chat_type: ChatType,
    speaker_id: u32,
    speaker: &str,
    text: &str,
) -> Vec<u8> {
    encode_turbine_chat(|message_size, payload_size| {
        s2c::CommunicationTurbineChat::Type1(s2c::CommunicationTurbineChatType1 {
            message_size,
            target_type: CHAT_TARGET_TYPE,
            target_id: CHAT_TARGET_ID,
            transport_type: CHAT_TARGET_TYPE,
            transport_id: CHAT_TARGET_ID,
            cookie: 0,
            payload_size,
            blob_dispatch_type: ChatEvent::Type1(ChatLine {
                room_id: channel,
                display_name: WString(speaker.to_string()),
                text: WString(text.to_string()),
                extra_data_size: 12, // The rest of the fields
                speaker_id: ObjectId(speaker_id),
                h_result: 0,
                chat_type: chat_type.clone(),
            }),
        })
    })
}

/// The kind of request that `parse_channel_chat` accepts, which the answer repeats.
const CHAT_BY_ROOM_ID: u32 = 2;

/// The answer to the `ChannelChat` with this context.
pub(crate) fn encode_channel_chat_done(context: u32) -> Vec<u8> {
    encode_turbine_chat(|message_size, payload_size| {
        s2c::CommunicationTurbineChat::Type5(s2c::CommunicationTurbineChatType5 {
            message_size,
            target_type: CHAT_TARGET_TYPE,
            target_id: CHAT_TARGET_ID,
            transport_type: CHAT_TARGET_TYPE,
            transport_id: CHAT_TARGET_ID,
            cookie: 0,
            payload_size,
            blob_dispatch_type: ChatReply::Type1(ChatDone {
                context_id: context,
                response_id: CHAT_BY_ROOM_ID,
                method_id: CHAT_BY_ROOM_ID,
                h_result: 0,
            }),
        })
    })
}

/// Parsed `Character_SendCharGenResult` (0xF656) — account, character name and
/// the appearance setup selected by heritage/gender.
pub struct ParsedCharGenResult {
    pub account: String,
    pub name: String,
    pub heritage_group: u32,
    pub gender: u32,
    pub setup_id: u32,
    /// The `SkillAdvancementClass` of every skill, by number.
    pub skills: Vec<u32>,
    /// Which template the character started from, by number.
    pub template: u32,
    /// The attributes that it chose, in the order of `CharacterStats::attributes`.
    pub attributes: [u32; ATTRIBUTES_COUNT],
    /// `None` if there's no such heritage or gender.
    pub looks: Option<(Looks, ChosenClothes)>,
    /// `None` if there's no such town.
    pub starting_town: Option<StartingTown>,
}

impl ParsedCharGenResult {
    /// Parse a Character_SendCharGenResult in the layout of protocol.xml or
    /// the one that ACE reads. asheron-rs can't read the skills: numbers that
    /// aren't skills have class 0, which its `SkillAdvancementClass` lacks.
    pub fn parse(payload: &[u8]) -> Option<ParsedCharGenResult> {
        safe_parse(|| {
            let mut cursor = Cursor::new(payload);
            let account = read_string(&mut cursor).ok()?;
            // Only protocol.xml repeats the account.
            let mut standard = cursor.clone();
            if read_string(&mut standard).is_ok_and(|inner| inner == account)
                && let Some(parsed) = Self::read(&account, standard, true)
            {
                return Some(parsed);
            }
            Self::read(&account, cursor, false)
        })
    }

    /// Read what follows the account. The heritage and gender are bytes in
    /// protocol.xml (`narrow`), and u32s for ACE.
    fn read(account: &str, mut cursor: Cursor<&[u8]>, narrow: bool) -> Option<Self> {
        let _one = read_u32(&mut cursor).ok()?;
        let mut next = || {
            if narrow {
                asheron_rs::readers::read_u8(&mut cursor)
                    .ok()
                    .map(u32::from)
            } else {
                read_u32(&mut cursor).ok()
            }
        };
        let (heritage_group, gender) = (next()?, next()?);
        let mut styles = [0; 14];
        for style in &mut styles {
            *style = read_u32(&mut cursor).ok()?;
        }
        let mut hues = [0; 6];
        for hue in &mut hues {
            *hue = read_u64(&mut cursor).ok()?;
        }
        let template = read_u32(&mut cursor).ok()?;
        let mut points = [0; 8];
        for value in &mut points {
            *value = read_u32(&mut cursor).ok()?;
        }
        // Here, coordination comes before quickness.
        let [
            strength,
            endurance,
            coordination,
            quickness,
            focus,
            self_,
            _slot,
            _class,
        ] = points;
        // skills: u32 count + u32 per skill. Reject a count that's far too
        // large before the loop rather than trusting the wire.
        let count = read_u32(&mut cursor).ok()? as usize;
        if count > 1024 {
            return None;
        }
        let skills = (0..count).map(|_| read_u32(&mut cursor).ok());
        let skills = skills.collect::<Option<_>>()?;
        let name = read_string(&mut cursor).ok()?;
        let town = read_u32(&mut cursor).ok()?;
        Some(ParsedCharGenResult {
            account: account.to_string(),
            name,
            heritage_group,
            gender,
            template,
            attributes: [strength, endurance, quickness, coordination, focus, self_],
            setup_id: crate::appearance::setup_id_for(heritage_group, gender),
            skills,
            looks: Looks::chosen(heritage_group, gender, styles, hues),
            starting_town: StartingTown::from_number(town),
        })
    }
}

/// Parse `TrainTrainSkill` or `TrainTrainSkillAdvancementClass`: a skill's
/// number, and the experience or credits to spend.
pub(crate) fn parse_train_skill(data: &[u8]) -> Option<(u32, u32)> {
    let mut cursor = Cursor::new(data);
    let skill = read_u32(&mut cursor).ok()?;
    Some((skill, read_u32(&mut cursor).ok()?))
}

/// Parse `SocialSetDisplayCharacterTitle`: the number of a title.
pub(crate) fn parse_set_display_title(action_data: &[u8]) -> Option<u32> {
    read_u32(&mut Cursor::new(action_data)).ok()
}

/// Parse `CharacterFinishBarber`: what the character should look like.
pub(crate) fn parse_finish_barber(action_data: &[u8]) -> Option<CharacterFinishBarber> {
    CharacterFinishBarber::read(&mut Cursor::new(action_data)).ok()
}

/// Parse `ItemAppraise`: the ID of what to examine, or 0 for nothing.
pub(crate) fn parse_appraise(action_data: &[u8]) -> Option<u32> {
    let appraise = ItemAppraise::read(&mut Cursor::new(action_data)).ok()?;
    Some(appraise.object_id.0)
}

/// Parse `ItemQueryItemMana`: whose mana to tell, or 0 for nothing.
pub(crate) fn parse_query_item_mana(action_data: &[u8]) -> Option<u32> {
    let query = ItemQueryItemMana::read(&mut Cursor::new(action_data)).ok()?;
    Some(query.object_id.0)
}

/// Parse `CombatQueryHealth`: whose health to tell, or 0 for nobody.
pub(crate) fn parse_query_health(action_data: &[u8]) -> Option<u32> {
    let query = CombatQueryHealth::read(&mut Cursor::new(action_data)).ok()?;
    Some(query.object_id.0)
}

/// Parse `InventoryUseEvent`: what to use.
pub(crate) fn parse_use(action_data: &[u8]) -> Option<u32> {
    let event = InventoryUseEvent::read(&mut Cursor::new(action_data)).ok()?;
    Some(event.object_id.0)
}

/// Parse `SocialAbandonContract`: the number of the contract.
pub(crate) fn parse_abandon_contract(action_data: &[u8]) -> Option<u32> {
    let event = SocialAbandonContract::read(&mut Cursor::new(action_data)).ok()?;
    Some(event.contract_id as u32)
}

/// Parse `CharacterQueryAge` or `CharacterQueryBirth`: whom it's about, or 0 for
/// the player's own character. ACE reads a string here, but the retail client
/// writes an object ID.
pub(crate) fn parse_character_query(action_data: &[u8]) -> Option<u32> {
    read_u32(&mut Cursor::new(action_data)).ok()
}

/// Parse a fellowship game action. `None` if it isn't one or is malformed.
pub(crate) fn parse_fellowship_action(opcode: u32, data: &[u8]) -> Option<Action> {
    let mut cursor = Cursor::new(data);
    Some(match opcode {
        GAME_ACTION_FELLOWSHIP_CREATE => Action::Create {
            name: read_short_string(&mut cursor)?,
            share_xp: read_bool(&mut cursor).ok()?,
        },
        GAME_ACTION_FELLOWSHIP_QUIT => Action::Quit {
            disband: read_bool(&mut cursor).ok()?,
        },
        GAME_ACTION_FELLOWSHIP_DISMISS => Action::Dismiss {
            target: read_u32(&mut cursor).ok()?,
        },
        GAME_ACTION_FELLOWSHIP_UPDATE_REQUEST => {
            Action::RequestUpdate(read_bool(&mut cursor).ok()?)
        }
        GAME_ACTION_FELLOWSHIP_ASSIGN_NEW_LEADER => Action::SetLeader {
            target: read_u32(&mut cursor).ok()?,
        },
        GAME_ACTION_FELLOWSHIP_CHANGE_OPENNESS => Action::SetOpen(read_bool(&mut cursor).ok()?),
        GAME_ACTION_FELLOWSHIP_RECRUIT => Action::Recruit {
            target: read_u32(&mut cursor).ok()?,
        },
        GAME_ACTION_CONFIRMATION_RESPONSE
            if read_u32(&mut cursor).ok()? == CONFIRMATION_TYPE_FELLOWSHIP =>
        {
            Action::Answer {
                context: read_u32(&mut cursor).ok()?,
                accept: read_bool(&mut cursor).ok()?,
            }
        }
        GAME_ACTION_CHANNEL_BROADCAST => {
            let chat = CommunicationChannelBroadcast::read(&mut cursor).ok()?;
            (chat.channel == Channel::FELLOW).then_some(Action::Say(chat.message))?
        }
        _ => return None,
    })
}

/// `read_string`, but only for strings with a 16-bit length. Nothing that a
/// client sends has to be longer.
pub(crate) fn read_short_string(cursor: &mut Cursor<&[u8]>) -> Option<String> {
    let rest = cursor.get_ref().get(cursor.position() as usize..)?;
    let (length, text) = rest.split_first_chunk()?;
    let length = usize::try_from(i16::from_le_bytes(*length)).ok()?;
    if length > text.len() {
        return None;
    }
    read_string(cursor).ok()
}

/// Whether the client can show every character of `text`. Strings are
/// Windows-1252 on the wire, and other characters turn into escapes.
#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
pub(crate) fn is_encodable(text: &str) -> bool {
    let mut cursor = Cursor::new(Vec::new());
    write_string(&mut cursor, text).expect("writing to a Vec cannot fail");
    cursor.set_position(0);
    read_string(&mut cursor).is_ok_and(|read| read == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_bytes(name: &str) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        write_string(&mut cursor, name).unwrap();
        cursor.into_inner()
    }

    #[test]
    fn a_fragment_packet_has_the_size_that_it_says() {
        let packet = build_c2s_fragment_packet(2, 0, 0, 1, 0xF7C8, &[]);
        assert!(parse_fragment(&packet).is_some());
        for difference in [-1, 1] {
            let mut wrong = packet.clone();
            let size = u16::from_le_bytes([wrong[16], wrong[17]]);
            let size = size.checked_add_signed(difference).unwrap();
            wrong[16..18].copy_from_slice(&size.to_le_bytes());
            assert!(parse_fragment(&wrong).is_none(), "{difference}");
        }
    }

    #[test]
    fn a_long_length_in_chat_is_not_trusted() {
        assert_eq!(parse_communication_talk(b"\x02\0Hi"), Some("Hi".into()));
        let long_form = b"\xFF\xFF\x02\0\0\0Hi"; // Can ask for 2 GiB
        assert_eq!(parse_communication_talk(long_form), None);
        assert_eq!(parse_communication_talk(b"\x09\0Hi"), None);
    }

    #[test]
    fn a_filter_is_whether_to_add_and_a_kind() {
        assert_eq!(parse_filter(b"\x01\0\0\0\x03\0\0\0"), Some((true, 3)));
        assert_eq!(parse_filter(&[0; 8]), Some((false, 0)));
        assert_eq!(parse_filter(&[0; 7]), None);
    }

    #[test]
    fn long_lengths_in_tells_are_not_trusted() {
        let parse = parse_communication_talk_direct_by_name;
        let tell = b"\x02\0Hi\x03\0Bob\0\0\0"; // Both are padded to 4 bytes
        assert_eq!(parse(tell), Some(("Hi".into(), "Bob".into())));
        assert_eq!(parse(b"\xFF\xFF\x02\0\0\0Hi\x03\0Bob\0\0\0"), None);
        assert_eq!(parse(b"\x02\0Hi\xFF\xFF\x03\0\0\0Bob\0\0\0"), None);
        assert_eq!(parse(b"\x02\0Hi"), None);
    }

    #[test]
    fn a_tell_by_id_is_a_text_and_an_id() {
        let parse = parse_communication_talk_direct;
        let tell = b"\x03\0Hey\0\0\0\x01\0\0\x50"; // The text is padded to 4 bytes
        assert_eq!(parse(tell), Some(("Hey".into(), 0x5000_0001)));
        for length in 0..tell.len() {
            assert_eq!(parse(&tell[..length]), None, "{length}");
        }
        let long_form = b"\xFF\xFF\xFF\xFF\xFF\x7FHi\x01\0\0\x50"; // Asks for 2 GiB
        assert_eq!(parse(long_form), None);
    }

    #[test]
    fn channel_chat_is_encoded_like_ace() {
        let header = |size: u32, kind: u32| {
            [size + 32, kind, 1, 1, 0xB_00B5, 1, 0xB_00B5, 0, size]
                .map(u32::to_le_bytes)
                .concat()
        };
        let mut event = header(28, 1);
        event.extend_from_slice(b"\x02\0\0\0\x01B\0\x02H\0i\0");
        event.extend_from_slice(b"\x0C\0\0\0\x09\0\0\0\0\0\0\0\x02\0\0\0");
        assert_eq!(
            encode_channel_chat(2, ChatType::General, 9, "B", "Hi"),
            event[..]
        );

        let mut done = header(16, 5);
        done.extend_from_slice(b"\x07\0\0\0\x02\0\0\0\x02\0\0\0\0\0\0\0");
        assert_eq!(encode_channel_chat_done(7), done[..]);
    }

    #[test]
    fn only_chat_requests_by_room_id_are_channel_chat() {
        let request = |kind: u32, dispatch: u32| {
            let mut data = [0, kind, dispatch, 1, 0, 1, 0, 0, 0, 7, 2, 2, 3]
                .map(u32::to_le_bytes)
                .concat();
            data.extend_from_slice(b"\x02H\0i\0");
            data.extend_from_slice(&[0; 16]); // Size, speaker, result and type
            data
        };
        let chat = ChannelChat {
            context: 7,
            channel: 3,
            text: "Hi".into(),
        };
        assert_eq!(parse_channel_chat(&request(3, 2)), Some(chat));
        for (kind, dispatch) in [(1, 2), (3, 1), (3, 3), (5, 2)] {
            assert_eq!(parse_channel_chat(&request(kind, dispatch)), None);
        }
        let mut lone_surrogate = request(3, 2);
        lone_surrogate[53..55].copy_from_slice(&[0x00, 0xD8]);
        assert_eq!(parse_channel_chat(&lone_surrogate), None);
    }

    #[test]
    fn parses_fellowship_creation() {
        let data = [name_bytes("Café"), 1u32.to_le_bytes().to_vec()].concat();
        assert_eq!(
            parse_fellowship_action(GAME_ACTION_FELLOWSHIP_CREATE, &data),
            Some(Action::Create {
                name: "Café".into(),
                share_xp: true
            })
        );
        // Every truncation of it is refused, without panicking.
        for end in 0..data.len() {
            assert_eq!(
                parse_fellowship_action(GAME_ACTION_FELLOWSHIP_CREATE, &data[..end]),
                None,
                "{end} bytes"
            );
        }
    }

    #[test]
    fn parses_other_fellowship_actions() {
        let actions = [
            (
                GAME_ACTION_FELLOWSHIP_QUIT,
                vec![1],
                Action::Quit { disband: true },
            ),
            (
                GAME_ACTION_FELLOWSHIP_DISMISS,
                vec![7],
                Action::Dismiss { target: 7 },
            ),
            (
                GAME_ACTION_FELLOWSHIP_UPDATE_REQUEST,
                vec![1],
                Action::RequestUpdate(true),
            ),
            (
                GAME_ACTION_FELLOWSHIP_ASSIGN_NEW_LEADER,
                vec![7],
                Action::SetLeader { target: 7 },
            ),
            (
                GAME_ACTION_FELLOWSHIP_CHANGE_OPENNESS,
                vec![0],
                Action::SetOpen(false),
            ),
            (
                GAME_ACTION_FELLOWSHIP_RECRUIT,
                vec![7],
                Action::Recruit { target: 7 },
            ),
            (
                GAME_ACTION_CONFIRMATION_RESPONSE,
                vec![4, 9, 1],
                Action::Answer {
                    context: 9,
                    accept: true,
                },
            ),
        ];
        for (opcode, values, action) in actions {
            let data: Vec<u8> = values.iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
            assert_eq!(parse_fellowship_action(opcode, &data), Some(action));
            for end in 0..data.len() {
                assert_eq!(parse_fellowship_action(opcode, &data[..end]), None);
            }
        }
        // An answer to some other question.
        let data = [1u32, 9, 1].map(u32::to_le_bytes).concat();
        assert_eq!(
            parse_fellowship_action(GAME_ACTION_CONFIRMATION_RESPONSE, &data),
            None
        );
    }

    #[test]
    fn parses_fellowship_chat() {
        let data = |channel: u32| [channel.to_le_bytes().to_vec(), name_bytes("Hello")].concat();
        let parse = |data: &[u8]| parse_fellowship_action(GAME_ACTION_CHANNEL_BROADCAST, data);
        assert_eq!(parse(&data(0x800)), Some(Action::Say("Hello".into())));
        for end in 0..data(0x800).len() {
            assert_eq!(parse(&data(0x800)[..end]), None);
        }
        assert_eq!(parse(&data(0x1000)), None);
    }

    #[test]
    fn string_lengths_are_not_trusted() {
        for length in [-1i16, -2, i16::MIN, i16::MAX, 100] {
            for long in [i32::MAX, -1, i32::MIN, 4] {
                let data = [&length.to_le_bytes()[..], &long.to_le_bytes(), &[0; 16]].concat();
                assert_eq!(
                    read_short_string(&mut Cursor::new(&data[..])),
                    None,
                    "{length}"
                );
            }
        }
    }

    #[test]
    fn only_windows_1252_is_encodable() {
        assert!(is_encodable("Café €5"));
        assert!(!is_encodable("日本"));
        assert!(!is_encodable("&#26085;日"));
    }

    #[test]
    fn options_are_found_behind_all_kinds_of_lists() {
        let bytes = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let options = (
            CharacterOptions1::from_bits_retain(7),
            CharacterOptions2::from_bits_retain(0x123),
        );
        let mut words = vec![0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x400, 7];
        words.extend([2, 9, 9, 9, 9, 9, 9]); // Shortcuts
        words.extend([1, 9]); // The first spell tab
        words.extend([0, 1, 9, 0, 2, 9, 9]); // 4 tabs
        words.extend([0; 6]);
        words.extend([1, 9, 0, 0, 0, 0, 0, 1, 9]); // 7 tabs
        words.extend([0x20_0002, 9, 9, 9, 9]); // Components
        words.extend([9, 0x123]); // Spellbook filters
        let data = bytes(&words);
        assert_eq!(parse_character_options(&data), Some(options));
        for length in 0..data.len() {
            assert_eq!(parse_character_options(&data[..length]), None);
        }

        let least = bytes(&[0x40, 7, 0, 0x123, 9]);
        assert_eq!(parse_character_options(&least), Some(options));
        assert_eq!(parse_character_options(&bytes(&[0, 7, 0, 0x123])), None);
        let hostile = bytes(&[0x41, 7, u32::MAX, 0, 0x123]);
        assert_eq!(parse_character_options(&hostile), None);
    }
}
