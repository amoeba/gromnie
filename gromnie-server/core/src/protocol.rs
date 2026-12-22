//! AC wire-protocol helpers for the prototype server.
//!
//! Hand-rolled framing + asheron-rs message payloads, matching what the
//! native gromnie client expects on the wire.

use std::io::Cursor;

use asheron_rs::readers::{ACDataType, ACReader, read_i32, read_string, read_u32, read_u64};
use asheron_rs::writers::ACWritable;

pub const PACKET_HEADER_SIZE: usize = 20;
pub const FRAGMENT_HEADER_SIZE: usize = 16;

pub const FLAG_BLOB_FRAGMENTS: u32 = 0x00000004;
/// The checksum is encrypted: plain payload checksum is xored with the key
/// taken from the server's ISAAC generator (ACE: PacketHeaderFlags.EncryptedChecksum).
pub const FLAG_ENCRYPTED_CHECKSUM: u32 = 0x00000002;
pub const FLAG_CONNECT_REQUEST: u32 = 0x00040000;
pub const FLAG_LOGIN_REQUEST: u32 = 0x00010000;
/// Client-sent time-sync ping. Ignore silently.
pub const FLAG_TIME_SYNC: u32 = 0x01000000;
pub const FLAG_CONNECT_RESPONSE: u32 = 0x00080000;

pub const OPCODE_DDD_INTERROGATION: u32 = 0xF7E5;
pub const OPCODE_LOGIN_LOGIN_CHARACTER_SET: u32 = 0xF658;
pub const OPCODE_LOGIN_CREATE_PLAYER: u32 = 0xF746;
pub const OPCODE_CHARACTER_CHARACTER_ERROR: u32 = 0xF659;
pub const OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST: u32 = 0xF7C8;
pub const OPCODE_DDD_RESPONSE_UP_TO_DATE: u32 = 0xF7E6;
pub const OPCODE_LOGIN_ENTER_GAME_SERVER_READY: u32 = 0xF7DF;
pub const OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT: u32 = 0xF656;
pub const OPCODE_LOGIN_SEND_ENTER_WORLD: u32 = 0xF657;
pub const OPCODE_ORDERED_GAME_ACTION: u32 = 0xF7B1;
pub const OPCODE_LOGIN_WORLD_INFO: u32 = 0xF7E1;
pub const OPCODE_MOVEMENT_POSITION_EVENT: u32 = 0xF748;
pub const OPCODE_COMMUNICATION_HEAR_SPEECH: u32 = 0x2BB;

/// GameAction opcodes (nested inside OrderedGameAction payloads).
pub const GAME_ACTION_COMMUNICATION_TALK: u32 = 0x15;
pub const GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME: u32 = 0x5D;
pub const GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION: u32 = 0xA1;
pub const GAME_ACTION_COMMUNICATION_EMOTE: u32 = 0x1DF;
pub const GAME_ACTION_COMMUNICATION_SOUL_EMOTE: u32 = 0x1E1;
pub const GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA: u32 = 0x26;
pub const GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA: u32 = 0x27;
pub const GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE: u32 = 0x63;
pub const GAME_ACTION_HOUSE_TELE_TO_HOUSE: u32 = 0x262;
pub const GAME_ACTION_SET_AFK_MODE: u32 = 0xF;
pub const GAME_ACTION_SET_AFK_MESSAGE: u32 = 0x10;
pub const GAME_ACTION_MODIFY_CHARACTER_SQUELCH: u32 = 0x58;
pub const GAME_ACTION_MODIFY_ACCOUNT_SQUELCH: u32 = 0x59;
pub const GAME_ACTION_HOUSE_TELE_TO_MANSION: u32 = 0x278;
pub const GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE: u32 = 0x28D;
pub const GAME_ACTION_TRAIN_ATTRIBUTE_2ND: u32 = 0x44;
pub const GAME_ACTION_TRAIN_ATTRIBUTE: u32 = 0x45;
pub const OPCODE_COMMUNICATION_HEAR_EMOTE: u32 = 0x1E0;
pub const OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE: u32 = 0x1E2;
pub const OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT: u32 = 0xF619;
pub const OPCODE_EFFECTS_PLAYER_TELEPORT: u32 = 0xF751;
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE: u32 = 0x2E3;
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND: u32 = 0x2E7;
pub const OPCODE_QUALITIES_PRIVATE_UPDATE_INT64: u32 = 0x2CF;

/// Every C2S message opcode known to the protocol, for logging purposes.
pub fn name_of_c2s_opcode(opcode: u32) -> &'static str {
    match opcode {
        0xF653 => "Login_LogOffCharacter",
        0xF655 => "Character_CharacterDelete",
        0xF656 => "Character_SendCharGenResult",
        0xF657 => "Login_SendEnterWorld",
        0xF6EA => "Object_SendForceObjdesc",
        0xF7B1 => "Ordered_GameAction",
        0xF7C8 => "Login_SendEnterWorldRequest",
        0xF7CC => "Admin_SendAdminGetServerVersion",
        0xF7CD => "Social_SendFriendsCommand",
        0xF7D9 => "Admin_SendAdminRestoreCharacter",
        0xF7DE => "Communication_TurbineChat",
        0xF7E3 => "DDD_RequestDataMessage",
        0xF7E6 => "DDD_InterrogationResponseMessage",
        0xF7EA => "DDD_OnEndDDD",
        0xF7EB => "DDD_EndDDDMessage",
        _ => "UNKNOWN",
    }
}

/// Name lookup for nested OrderedGameAction game-action opcodes.
pub fn name_of_game_action_opcode(opcode: u32) -> &'static str {
    match opcode {
        0x15 => "Communication_Talk",
        0x32 => "Communication_TalkDirect",
        0x5D => "Communication_TalkDirectByName",
        0xA1 => "Character_LoginCompleteNotification",
        0xF => "Communication_SetAFKMode",
        0x10 => "Communication_SetAFKMessage",
        0x58 => "Communication_ModifyCharacterSquelch",
        0x59 => "Communication_ModifyAccountSquelch",
        0x1DF => "Communication_Emote",
        0x1E1 => "Communication_SoulEmote",
        0x26 => "Character_TeleToPKLArena",
        0x27 => "Character_TeleToPKArena",
        0x63 => "Character_TeleToLifestone",
        0x262 => "House_TeleToHouse",
        0x278 => "House_TeleToMansion",
        0x28D => "Character_TeleToMarketplace",
        0x44 => "Train_TrainAttribute2nd",
        0x45 => "Train_TrainAttribute",
        _ => "UNKNOWN",
    }
}

/// Parse a `Train_TrainAttribute` (0x45) game action: `AttributeId` (u32) +
/// `experience` (u32) spend amount.
pub fn parse_train_attribute(action_data: &[u8]) -> Option<(u32, u32)> {
    if action_data.len() != 8 {
        return None;
    }
    let id = u32::from_le_bytes(action_data[0..4].try_into().unwrap());
    let experience = u32::from_le_bytes(action_data[4..8].try_into().unwrap());
    Some((id, experience))
}

/// Parse a `Train_TrainAttribute2nd` (0x44) game action: `VitalId` (u32) +
/// `experience` (u32) spend amount.
pub fn parse_train_attribute2nd(action_data: &[u8]) -> Option<(u32, u32)> {
    if action_data.len() != 8 {
        return None;
    }
    let id = u32::from_le_bytes(action_data[0..4].try_into().unwrap());
    let experience = u32::from_le_bytes(action_data[4..8].try_into().unwrap());
    Some((id, experience))
}

/// Hex preview of the first 32 bytes of a payload, for unhandled-message logs.
pub fn hex_preview(payload: &[u8]) -> String {
    let mut out = String::new();
    for (i, b) in payload.iter().take(32).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{:02x}", b));
    }
    if payload.len() > 32 {
        out.push_str(&format!(" ... (+{} more bytes)", payload.len() - 32));
    }
    out
}

/// Magic-number checksum (same algorithm as gromnie-client's crypto.rs).
pub fn magic_number(buffer: &[u8], size: usize, include_size: bool) -> u32 {
    let mut magic: u32 = 0;
    if include_size {
        magic += (size as u32) << 16;
    }
    let mut i: i32 = 0;
    for _ in 0..(size / 4) {
        let start = (i * 4) as usize;
        magic = magic.wrapping_add(u32::from_le_bytes([
            buffer[start],
            buffer[start + 1],
            buffer[start + 2],
            buffer[start + 3],
        ]));
        i += 1;
    }
    let mut shift = 3;
    i *= 4;
    for j in i..(size as i32) {
        magic = magic.wrapping_add((buffer[j as usize] as u32) << (shift * 8));
        shift -= 1;
    }
    magic
}

/// Build a 20-byte packet header + payload, patching in the checksum.
pub fn build_packet(
    sequence: u32,
    flags: u32,
    id: u16,
    time: u16,
    size: u16,
    iteration: u16,
    payload: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(PACKET_HEADER_SIZE + payload.len());
    buf.extend_from_slice(&sequence.to_le_bytes());
    buf.extend_from_slice(&flags.to_le_bytes());
    buf.extend_from_slice(&0xbadd70dd_u32.to_le_bytes()); // checksum placeholder
    buf.extend_from_slice(&id.to_le_bytes());
    buf.extend_from_slice(&time.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&iteration.to_le_bytes());

    let header_snapshot = buf.clone();
    let header_checksum = magic_number(&header_snapshot, PACKET_HEADER_SIZE, true);
    let payload_checksum = magic_number(payload, payload.len(), true);
    let checksum = header_checksum.wrapping_add(payload_checksum);
    buf[8..12].copy_from_slice(&checksum.to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

/// Build a single-fragment BlobFragments S2C packet.
///
/// Wire format: 20-byte packet header + 16-byte fragment header + opcode+payload.
/// `encrypted_key` is the key from the server's ISAAC generator; when `Some`
/// (the usual case after the connect request) the checksum is encrypted and
/// the header carries FLAG_ENCRYPTED_CHECKSUM.
pub fn build_blob_fragment_packet(
    sequence: u32,
    table: u16,
    server_id: u16,
    fragment_sequence: u32,
    message_opcode: u32,
    message_payload: &[u8],
    encrypted_key: Option<u32>,
) -> Vec<u8> {
    let mut msg_data = Vec::with_capacity(4 + message_payload.len());
    msg_data.extend_from_slice(&message_opcode.to_le_bytes());
    msg_data.extend_from_slice(message_payload);

    let frag_size = FRAGMENT_HEADER_SIZE + msg_data.len();

    // Fragment header (16 bytes): sequence, id, count, size, index, group
    let mut frag = Vec::with_capacity(frag_size);
    frag.extend_from_slice(&fragment_sequence.to_le_bytes()); // sequence
    // Fragment id: ephemeral blob marker, as ACE writes it (0x80000000). The
    // retail client keys multi-fragment messages off this, count == 1 ignores it.
    frag.extend_from_slice(&0x80000000u32.to_le_bytes()); // id
    frag.extend_from_slice(&1u16.to_le_bytes()); // count = 1 fragment
    frag.extend_from_slice(&(frag_size as u16).to_le_bytes()); // size = 16 + data
    frag.extend_from_slice(&0u16.to_le_bytes()); // index = 0
    frag.extend_from_slice(&0x0Au16.to_le_bytes()); // group = Object
    frag.extend_from_slice(&msg_data);

    // Packet header
    let mut flags = FLAG_BLOB_FRAGMENTS;
    if encrypted_key.is_some() {
        flags |= FLAG_ENCRYPTED_CHECKSUM;
    }
    let mut buf = Vec::with_capacity(PACKET_HEADER_SIZE + frag_size);
    buf.extend_from_slice(&sequence.to_le_bytes());
    buf.extend_from_slice(&flags.to_le_bytes());
    buf.extend_from_slice(&0xbadd70dd_u32.to_le_bytes()); // checksum placeholder
    buf.extend_from_slice(&server_id.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // time
    buf.extend_from_slice(&(frag_size as u16).to_le_bytes()); // size
    buf.extend_from_slice(&table.to_le_bytes()); // iteration
    buf.extend_from_slice(&frag);

    // Checksum: header(placeholder) + fragment_header + fragment_data
    let header_checksum = magic_number(&buf[0..PACKET_HEADER_SIZE], PACKET_HEADER_SIZE, true);
    let fragment_header_checksum =
        magic_number(&frag[0..FRAGMENT_HEADER_SIZE], FRAGMENT_HEADER_SIZE, true);
    let fragment_data_checksum = magic_number(
        &frag[FRAGMENT_HEADER_SIZE..],
        frag.len() - FRAGMENT_HEADER_SIZE,
        true,
    );
    let payload_checksum = fragment_header_checksum.wrapping_add(fragment_data_checksum);
    let total = match encrypted_key {
        Some(key) => header_checksum.wrapping_add(payload_checksum ^ key),
        None => header_checksum.wrapping_add(payload_checksum),
    };
    buf[8..12].copy_from_slice(&total.to_le_bytes());

    buf
}

/// Encode a message payload using asheron-rs writers.
pub fn encode_message<W: ACWritable>(msg: &W) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    msg.write(&mut cursor).expect("message encode failed");
    cursor.into_inner()
}

/// Connection handshake payload (ConnectRequestHeader: 32 bytes).
pub fn encode_connect_request(
    server_time: f64,
    cookie: u64,
    net_id: u32,
    outgoing_seed: u32,
    incoming_seed: u32,
    unknown: u32,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(32);
    payload.extend_from_slice(&server_time.to_le_bytes());
    payload.extend_from_slice(&cookie.to_le_bytes());
    payload.extend_from_slice(&net_id.to_le_bytes());
    payload.extend_from_slice(&outgoing_seed.to_le_bytes());
    payload.extend_from_slice(&incoming_seed.to_le_bytes());
    payload.extend_from_slice(&unknown.to_le_bytes());
    payload
}

#[allow(dead_code)]
pub struct ParsedLoginRequest {
    pub client_version: String,
    pub length: u32,
    pub login_type: u32,
    pub timestamp: i32,
    pub account: String,
    pub password: String,
}

/// Parse a CustomLoginRequest (everything after the 20-byte packet header).
///
/// Implements the LoginRequestHeader layout from protocol.xml:
///   ClientVersion (string) | Length (uint) | AuthType (NetAuthType) |
///   Flags (AuthFlags) | Sequence (uint) | Account (string) |
///   AccountToLoginAs (string) | Password (string32l, WString)
pub fn parse_login_request(datagram: &[u8]) -> Option<ParsedLoginRequest> {
    use asheron_rs::readers::read_string32l;
    if datagram.len() < PACKET_HEADER_SIZE {
        return None;
    }
    let flags = u32::from_le_bytes(datagram[4..8].try_into().ok()?);
    if flags & FLAG_LOGIN_REQUEST == 0 {
        return None;
    }
    let payload = &datagram[PACKET_HEADER_SIZE..];
    let mut cursor = Cursor::new(payload);

    let client_version = read_string(&mut cursor).ok()?;
    let length = read_u32(&mut cursor).ok()?;
    let login_type = read_u32(&mut cursor).ok()?;
    let _auth_flags = read_u32(&mut cursor).ok()?;
    let timestamp = read_i32(&mut cursor).ok()?;
    let account = read_string(&mut cursor).ok()?;
    let _account_to_login_as = read_string(&mut cursor).ok()?;
    let password = read_string32l(&mut cursor, false).ok()?;

    Some(ParsedLoginRequest {
        client_version,
        length,
        login_type,
        timestamp,
        account,
        password,
    })
}

/// Parse a ConnectResponse packet. Payload is a single u64 cookie.
/// Returns `Some(cookie)` or `None` if the packet is not a ConnectResponse.
pub fn parse_connect_response(datagram: &[u8]) -> Option<u64> {
    use asheron_rs::readers::ACDataType;
    let flags = u32::from_le_bytes(datagram[4..8].try_into().ok()?);
    if flags & FLAG_CONNECT_RESPONSE == 0 {
        return None;
    }
    let mut cursor = Cursor::new(datagram);
    let packet = asheron_rs::packets::c2s_packet::C2SPacket::read(&mut cursor).ok()?;
    packet.connect_response
}

/// Parse a received BlobFragments packet. Returns (fragment_id, opcode, payload).
pub fn parse_fragment(datagram: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if datagram.len() < PACKET_HEADER_SIZE + FRAGMENT_HEADER_SIZE {
        return None;
    }
    let flags = u32::from_le_bytes(datagram[4..8].try_into().ok()?);
    if flags & FLAG_BLOB_FRAGMENTS == 0 {
        return None;
    }
    // Optional payload fields precede the fragment header, per flag:
    let mut offset = PACKET_HEADER_SIZE;
    if flags & 0x4000 != 0 {
        // ACK_SEQUENCE: u32
        offset += 4;
    }
    if datagram.len() < offset + FRAGMENT_HEADER_SIZE {
        return None;
    }
    let frag_data = &datagram[offset..];
    let id = u32::from_le_bytes(frag_data[4..8].try_into().ok()?);
    let count = u16::from_le_bytes(frag_data[8..10].try_into().ok()?);
    let _size = u16::from_le_bytes(frag_data[10..12].try_into().ok()?);
    let group = u16::from_le_bytes(frag_data[14..16].try_into().ok()?);
    if count != 1 || group != 0x0A {
        return None;
    }
    let payload = &frag_data[FRAGMENT_HEADER_SIZE..];
    let opcode = u32::from_le_bytes(payload[0..4].try_into().ok()?);
    Some((id, opcode, payload[4..].to_vec()))
}

/// Assert the ACReader trait is in scope for generic reads through `Cursor<&[u8]>`.
#[allow(dead_code)]
fn _assert_acreader<T: ACReader>() {}

/// Parsed `Character_SendCharGenResult` (0xF656) — account + character name.
pub struct ParsedCharGenResult {
    pub account: String,
    pub name: String,
}

/// Parse a Character_SendCharGenResult payload (outer account string +
/// standard-protocol CharGenResult with the redundant inner account string).
/// Returns None if the payload is unparseable.
pub fn parse_char_gen_result(payload: &[u8]) -> Option<ParsedCharGenResult> {
    parse_char_gen_result_any(payload)
}

/// Parsed `Login_SendEnterWorld` (0xF657) — character id + account.
pub struct ParsedSendEnterWorld {
    pub character_id: u32,
    pub account: String,
}

pub fn parse_send_enter_world(payload: &[u8]) -> Option<ParsedSendEnterWorld> {
    let mut cursor = Cursor::new(payload);
    let character_id = read_u32(&mut cursor).ok()?;
    let account = read_string(&mut cursor).ok()?;
    Some(ParsedSendEnterWorld {
        character_id,
        account,
    })
}

/// Parsed OrderedGameAction (0xF7B1) — sequence + GameAction opcode + action data.
pub struct ParsedOrderedGameAction {
    pub action_opcode: u32,
    pub action_data: Vec<u8>,
}

pub fn parse_ordered_game_action(payload: &[u8]) -> Option<ParsedOrderedGameAction> {
    if payload.len() < 8 {
        return None;
    }
    let _sequence = u32::from_le_bytes(payload[0..4].try_into().ok()?);
    let action_opcode = u32::from_le_bytes(payload[4..8].try_into().ok()?);
    Some(ParsedOrderedGameAction {
        action_opcode,
        action_data: payload[8..].to_vec(),
    })
}

/// Extract the character name from a Communication_Talk payload.
pub fn parse_communication_talk(action_data: &[u8]) -> Option<String> {
    let mut cursor = Cursor::new(action_data);
    read_string(&mut cursor).ok()
}

/// Extract (message, target) from a Communication_TalkDirectByName payload.
pub fn parse_communication_talk_direct_by_name(action_data: &[u8]) -> Option<(String, String)> {
    let mut cursor = Cursor::new(action_data);
    let message = read_string(&mut cursor).ok()?;
    let target = read_string(&mut cursor).ok()?;
    Some((message, target))
}

/// Best-effort parse of an ACE-format `Character_SendCharGenResult` payload.
///
/// ACE does not include the redundant inner account string and encodes
/// heritage/gender as u32. We only need the character name, so we skip the
/// known field layout and read the name string.
fn parse_char_gen_result_ace(payload: &[u8]) -> Option<ParsedCharGenResult> {
    let mut cursor = Cursor::new(payload);
    let outer_account = read_string(&mut cursor).ok()?;

    // one, heritage, gender, then 14 more u32 style/color fields
    for _ in 0..17 {
        let _ = read_u32(&mut cursor).ok()?;
    }
    // six u64 shades
    for _ in 0..6 {
        let _ = read_u64(&mut cursor).ok()?;
    }
    // nine attribute/class u32s
    for _ in 0..9 {
        let _ = read_u32(&mut cursor).ok()?;
    }
    // skills: u32 count + u32 per skill
    let count = read_u32(&mut cursor).ok()? as usize;
    for _ in 0..count {
        let _ = read_u32(&mut cursor).ok()?;
    }
    let name = read_string(&mut cursor).ok()?;
    Some(ParsedCharGenResult {
        account: outer_account,
        name,
    })
}

impl ParsedCharGenResult {
    fn from_standard(payload: &[u8]) -> Option<ParsedCharGenResult> {
        let mut cursor = Cursor::new(payload);
        let outer_account = read_string(&mut cursor).ok()?;
        let result = asheron_rs::types::CharGenResult::read(&mut cursor).ok()?;
        Some(ParsedCharGenResult {
            account: outer_account,
            name: result.name,
        })
    }
}

/// Parse either standard (retail) or ACE-format Character_SendCharGenResult.
pub fn parse_char_gen_result_any(payload: &[u8]) -> Option<ParsedCharGenResult> {
    ParsedCharGenResult::from_standard(payload).or_else(|| parse_char_gen_result_ace(payload))
}
