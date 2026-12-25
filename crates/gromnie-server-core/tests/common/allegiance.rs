//! What tests about allegiances have in common.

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
        let length = usize::from(data[0]);
        let units = data[1..1 + 2 * length].chunks(2);
        let units: Vec<u16> = units.map(|u| u16::from_le_bytes([u[0], u[1]])).collect();
        (String::from_utf16(&units).unwrap(), 1 + 2 * length)
    };
    chat.map(|(_, payload)| {
        let body = &payload[36..];
        let (speaker, size) = wide(&body[4..]);
        let (text, _) = wide(&body[4 + size..]);
        (word(body, 0), speaker, text, word(body, body.len() - 4))
    })
    .collect()
}

/// What was said to relatives: the channel, speaker and text.
pub fn broadcasts(received: &[Received]) -> Vec<(u32, String, String)> {
    let events = events(received, CHANNEL_BROADCAST).into_iter();
    let parse = |event: Vec<u8>| {
        let speaker = string(&event[4..]);
        let size = (2 + speaker.len()).next_multiple_of(4);
        (word(&event, 0), speaker, string(&event[4 + size..]))
    };
    events.map(parse).collect()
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

/// Read an AllegianceUpdate the way that retail messages are laid out.
/// asheron-rs can't: it expects the wrong size for the two ages.
pub fn profile(data: &[u8]) -> Profile {
    members_from(word(data, 0), &data[4..])
}

/// Read the part of it that an AllegianceInfoResponse also has. That one
/// doesn't say the `rank`.
pub fn members_from(rank: u32, data: &[u8]) -> Profile {
    let mut rest = data;
    let take = |rest: &mut &[u8], size: usize| {
        let (taken, left) = rest.split_at(size);
        *rest = left;
        taken.to_vec()
    };
    let int = |rest: &mut &[u8]| word(&take(rest, 4), 0);
    let short = |rest: &mut &[u8]| {
        let bytes = take(rest, 2);
        u16::from_le_bytes([bytes[0], bytes[1]])
    };
    let text = |rest: &mut &[u8]| {
        let text = string(rest);
        take(rest, (2 + text.len()).next_multiple_of(4));
        text
    };
    let (members, followers) = (int(&mut rest), int(&mut rest));
    let count = short(&mut rest);
    assert_eq!(short(&mut rest), 0xB);
    assert_eq!((short(&mut rest), short(&mut rest)), (0, 256), "officers");
    assert_eq!(int(&mut rest), 0, "officer titles");
    assert_eq!(take(&mut rest, 16), [0; 16], "broadcasts");
    assert_eq!((text(&mut rest), text(&mut rest)), ("".into(), "".into()));
    let room = int(&mut rest);
    assert_eq!(take(&mut rest, 16), [0; 16], "bindstone");
    assert_eq!(take(&mut rest, 4), 1f32.to_le_bytes(), "its rotation");
    assert_eq!(take(&mut rest, 12), [0; 12], "its rotation");
    let title = text(&mut rest);
    let named_at = int(&mut rest);
    assert!(title.is_empty() || named_at > 0);
    assert_eq!(take(&mut rest, 8), [0; 8], "lock and approved vassal");
    let mut listed = Vec::new();
    for index in 0..count {
        let parent = if index == 0 { 0 } else { int(&mut rest) };
        let id = int(&mut rest);
        assert_eq!(take(&mut rest, 8), [0; 8], "experience");
        let flags = int(&mut rest);
        assert_eq!(flags & !1, 0xC);
        let (gender, heritage) = (rest[0], rest[1]);
        assert_eq!((gender, heritage), (1, 1));
        take(&mut rest, 2);
        let (rank, level) = (short(&mut rest), int(&mut rest));
        take(&mut rest, 12); // Loyalty, leadership and ages
        listed.push(Member {
            parent,
            id,
            name: text(&mut rest),
            rank,
            level,
            online: flags & 1 != 0,
        });
    }
    assert!(rest.is_empty(), "{} bytes are left", rest.len());
    Profile {
        rank,
        members,
        followers,
        room,
        title,
        listed,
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
        body.push(text.len() as u8);
        body.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        body.extend(words(&[12, 0, 0, 1]));
        let size = body.len() as u32;
        let header = words(&[size + 32, 3, 2, 1, 0, 1, 0, 0, size]);
        self.send(message(TURBINE_CHAT, &[header, body].concat()))
            .await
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
