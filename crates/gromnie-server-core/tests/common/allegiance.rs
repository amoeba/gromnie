//! What tests about allegiances have in common.

use asheron_rs::gameevents::{
    AllegianceAllegianceInfoResponseEvent, AllegianceAllegianceUpdate,
    CommunicationChannelBroadcast,
};
use asheron_rs::readers::read_wstring;
use asheron_rs::types::{AllegianceData, AllegianceProfile};
use asheron_rs::writers::write_wstring;

use super::*;

pub const SWEAR: u32 = 0x1D;
pub const BREAK: u32 = 0x1E;
pub const UPDATE_REQUEST: u32 = 0x1F;
pub const INFO_REQUEST: u32 = 0x27B;
pub const CONFIRMATION_RESPONSE: u32 = 0x275;
pub const CHANNEL_BROADCAST: u32 = 0x147;
pub const SET_OPTION: u32 = 0x5;
pub const SQUELCH: u32 = 0x58;
pub const FILTER: u32 = 0x5B;
pub const FELLOWSHIP_CREATE: u32 = 0xA2;
pub const FELLOWSHIP_RECRUIT: u32 = 0xA5;

pub const PLAYER_DESCRIPTION: u32 = 0x13;
pub const UPDATE: u32 = 0x20;
pub const UPDATE_DONE: u32 = 0x1C8;
pub const CONFIRM: u32 = 0x274;
pub const CONFIRM_DONE: u32 = 0x276;
pub const LOGIN_NOTICE: u32 = 0x27A;
pub const INFO: u32 = 0x27C;
pub const ERROR_WITH_STRING: u32 = 0x28B;
pub const ROOMS: u32 = 0x295;

pub const TEXT: u32 = 0xF7E0;
pub const TURBINE_CHAT: u32 = 0xF7DE;

pub const OATH: u32 = 1;
pub const VASSALS: u32 = 0x1000;
pub const PATRON: u32 = 0x2000;
pub const MONARCH: u32 = 0x4000;
pub const CO_VASSALS: u32 = 0x0100_0000;

pub const IGNORE_REQUESTS: u32 = 0x01;
pub const SHOW_LOGONS: u32 = 0x18;
pub const LISTEN: u32 = 0x1B;

pub fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

/// The payloads of the game events of this kind.
pub fn events(received: &[Received], kind: u32) -> Vec<Vec<u8>> {
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let events = events.filter(|(_, payload)| word(payload, 8) == kind);
    events.map(|(_, payload)| payload[12..].to_vec()).collect()
}

pub fn string(data: &[u8]) -> String {
    let length = usize::from(u16::from_le_bytes([data[0], data[1]]));
    String::from_utf8(data[2..2 + length].to_vec()).unwrap()
}

pub fn texts(received: &[Received]) -> Vec<String> {
    let texts = received.iter().filter(|(opcode, _)| *opcode == TEXT);
    texts.map(|(_, payload)| string(payload)).collect()
}

/// The contexts and names of the oaths that the player is asked about.
pub fn requests(received: &[Received]) -> Vec<(u32, String)> {
    let events = events(received, CONFIRM).into_iter();
    let oaths = events.filter(|event| word(event, 0) == OATH);
    oaths.map(|e| (word(&e, 4), string(&e[8..]))).collect()
}

/// AllegianceRank, a property of the player's character
const RANK: u32 = 30;

/// The ranks that the client was told since it entered the world.
pub fn ranks(received: &[Received]) -> Vec<u32> {
    let updates = received.iter().filter(|(opcode, _)| *opcode == 0x2CD);
    let ranks = updates.filter(|(_, payload)| word(payload, 1) == RANK);
    ranks.map(|(_, payload)| word(payload, 5)).collect()
}

/// The rank in the character's description, which the client gets first.
pub fn first_rank(received: &[Received]) -> Option<u32> {
    let descriptions = events(received, 0x13);
    let description = &descriptions[0];
    let count = usize::from(u16::from_le_bytes([description[8], description[9]]));
    let mut ints = description[12..].chunks(8).take(count);
    ints.find(|int| word(int, 0) == RANK)
        .map(|int| word(int, 4))
}

/// The rooms for allegiance chat that the client was told, 0 for none.
pub fn rooms(received: &[Received]) -> Vec<u32> {
    let events = events(received, ROOMS).into_iter();
    events.map(|event| word(&event, 0)).collect()
}

/// What was said in turbine chat: the room, speaker, text and chat type.
pub fn heard(received: &[Received]) -> Vec<(u32, String, String, u32)> {
    let chat = received.iter().filter(|(opcode, payload)| {
        *opcode == TURBINE_CHAT && word(payload, 4) == 1 // An event
    });
    let wide = |data: &[u8]| {
        let mut reader = Cursor::new(data);
        let text = read_wstring(&mut reader).unwrap();
        (text, reader.position() as usize)
    };
    chat.map(|(_, payload)| {
        let body = &payload[36..];
        let (speaker, size) = wide(&body[4..]);
        let (text, _) = wide(&body[4 + size..]);
        (word(body, 0), speaker, text, word(body, body.len() - 4))
    })
    .collect()
}

/// Read all of a payload.
fn read<T: ACDataType>(data: &[u8]) -> T {
    let mut reader = Cursor::new(data);
    let read = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), data.len() as u64, "bytes are left");
    read
}

/// What was said to relatives: the channel, speaker and text.
pub fn broadcasts(received: &[Received]) -> Vec<(u32, String, String)> {
    let events = events(received, CHANNEL_BROADCAST).into_iter();
    let chat = events.map(|event| read::<CommunicationChannelBroadcast>(&event));
    chat.map(|chat| (chat.channel.bits(), chat.sender_name, chat.message))
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct Member {
    /// Whom they're listed under, or 0 for the monarch.
    pub parent: u32,
    pub id: u32,
    pub name: String,
    pub rank: u16,
    pub level: u32,
    pub online: bool,
    /// Whether the patron gets some of what they earn, and how much they passed up.
    pub passes_up: bool,
    pub passed_up: u32,
    /// Experience from vassals that they get when they enter the world.
    pub waits: u32,
    /// How long ago they swore, and how much of that they were in the world, in seconds.
    pub sworn_for: u32,
    pub played: u64,
}

#[derive(Debug, PartialEq)]
pub struct Profile {
    pub rank: u32,
    pub members: u32,
    pub followers: u32,
    pub room: u32,
    /// The allegiance's own name.
    pub title: String,
    pub listed: Vec<Member>,
}

impl Profile {
    pub fn names(&self) -> Vec<&str> {
        self.listed.iter().map(|m| m.name.as_str()).collect()
    }
}

/// Read an AllegianceUpdate.
pub fn profile(data: &[u8]) -> Profile {
    let update: AllegianceAllegianceUpdate = read(data);
    members_from(update.rank, update.profile)
}

/// Read an AllegianceInfoResponse: whom it's about, and the rest, which doesn't
/// say the rank.
pub fn info(data: &[u8]) -> (u32, Profile) {
    let info: AllegianceAllegianceInfoResponseEvent = read(data);
    (info.target_id.0, members_from(0, info.profile))
}

fn members_from(rank: u32, profile: AllegianceProfile) -> Profile {
    let tree = profile.hierarchy;
    assert_eq!(tree.old_version, 0xB);
    assert!(tree.allegiance_name.is_empty() || tree.name_last_set_time > 0);
    let monarch = tree.monarch_data.map(|monarch| (0, monarch));
    let rest = tree.records.into_iter();
    let rest = rest.map(|record| (record.tree_parent.0, record.allegiance_data));
    let member = |(parent, member): (u32, AllegianceData)| {
        assert_eq!(member.flags & !0x11, 0xC);
        assert_eq!((member.gender as u8, member.heritage as u8), (1, 1));
        Member {
            parent,
            id: member.character_id.0,
            name: member.name,
            rank: member.rank,
            level: member.level.unwrap(),
            online: member.flags & 1 != 0,
            passes_up: member.flags & 0x10 != 0,
            passed_up: member.xp_tithed,
            waits: member.xp_cached,
            sworn_for: member.allegiance_age.unwrap(),
            played: member.time_online.unwrap(),
        }
    };
    Profile {
        rank,
        members: profile.total_members,
        followers: profile.total_vassals,
        room: tree.chat_room_id,
        title: tree.allegiance_name,
        listed: monarch.into_iter().chain(rest).map(member).collect(),
    }
}

/// What the client knows about its allegiance after these messages.
pub fn update(received: &[Received]) -> Profile {
    let updates = events(received, UPDATE);
    let last = updates.last().unwrap_or_else(|| {
        panic!("no update in {:04x?}", opcodes(received));
    });
    profile(last)
}

impl Player {
    pub async fn swear(&mut self, patron: u32) -> Vec<Received> {
        self.send(game_action(SWEAR, &words(&[patron]))).await
    }

    pub async fn answer(&mut self, context: u32, accept: bool) -> Vec<Received> {
        self.confirm(OATH, context, accept).await
    }

    pub async fn confirm(&mut self, kind: u32, context: u32, accept: bool) -> Vec<Received> {
        let data = words(&[kind, context, accept.into()]);
        self.send(game_action(CONFIRMATION_RESPONSE, &data)).await
    }

    pub async fn break_from(&mut self, other: u32) -> Vec<Received> {
        self.send(game_action(BREAK, &words(&[other]))).await
    }

    pub async fn profile(&mut self) -> Profile {
        let received = self.send(game_action(UPDATE_REQUEST, &words(&[1]))).await;
        assert_eq!(events(&received, UPDATE_DONE), [words(&[0])]);
        update(&received)
    }

    pub async fn say(&mut self, room: u32, text: &str) -> Vec<Received> {
        let mut body = words(&[7, 2, 2, room]);
        let mut wide = Cursor::new(Vec::new());
        write_wstring(&mut wide, text).unwrap();
        body.extend(wide.into_inner());
        body.extend(words(&[12, 0, 0, 1]));
        let size = body.len() as u32;
        let header = words(&[size + 32, 3, 2, 1, 0, 1, 0, 0, size]);
        let data = [words(&[TURBINE_CHAT]), header, body].concat();
        let parts: Vec<&[u8]> = data.chunks(448).collect(); // Each in its own packet
        let mut received = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let part = fragment(parts.len() as u16, index as u16, part);
            received.extend(self.send(packet(4, &part)).await);
        }
        received
    }

    pub async fn broadcast(&mut self, channel: u32, text: &str) -> Vec<Received> {
        let data = [words(&[channel]), string_bytes(text)].concat();
        self.send(game_action(CHANNEL_BROADCAST, &data)).await
    }

    pub async fn option(&mut self, option: u32, on: bool) -> Vec<Received> {
        let data = words(&[option, on.into()]);
        self.send(game_action(SET_OPTION, &data)).await
    }

    pub async fn squelch(&mut self, name: &str, kind: u32) {
        let data = [words(&[1, 0]), string_bytes(name), words(&[kind])].concat();
        self.send(game_action(SQUELCH, &data)).await;
    }

    pub async fn info(&mut self, name: &str) -> Vec<Received> {
        self.send(game_action(INFO_REQUEST, &string_bytes(name)))
            .await
    }
}

/// The context of the only oath that the player is asked about by now.
pub fn asked(patron: &mut Player) -> u32 {
    let requests = requests(&patron.pushed());
    assert_eq!(requests.len(), 1, "{requests:?}");
    requests[0].0
}

/// Have one player swear to another, and check that it worked.
pub async fn sworn(vassal: &mut Player, patron: &mut Player, patron_id: u32) {
    let refused = texts(&vassal.swear(patron_id).await);
    assert_eq!(refused, [""; 0]);
    let context = asked(patron);
    patron.answer(context, true).await;
    let told = texts(&vassal.pushed());
    assert!(told.iter().any(|t| t.contains("has accepted")), "{told:?}");
}

/// Players with one character each, all in the world. The accounts are "a",
/// "b" and so on, and the characters "Char a", "Char b"...
pub async fn crowd(server: &Server, count: u8) -> (Vec<Player>, Vec<u32>) {
    let (mut players, mut ids) = (Vec::new(), Vec::new());
    for index in 0..count {
        let account = char::from(b'a' + index).to_string();
        let id = server.add(&account, &format!("Char {account}")).await;
        players.push(server.enter(&account, id).await);
        ids.push(id);
    }
    quiet(&mut players);
    (players, ids)
}

/// Let everyone get what's waiting for them.
pub fn quiet(players: &mut [Player]) {
    for player in players {
        player.pushed();
    }
}

/// The patrons in the store, by vassal.
pub async fn oaths(store: &dyn Store) -> Vec<(u32, u32)> {
    let members = store.allegiance_members().await.unwrap();
    let oaths = members.iter().filter_map(|m| Some((m.id, m.oath?.patron)));
    let mut oaths: Vec<_> = oaths.collect();
    oaths.sort_unstable();
    oaths
}
