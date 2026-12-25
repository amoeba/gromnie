//! Allegiances, as clients see them.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::store::{CharacterKey, MemoryStore, Store};

const SWEAR: u32 = 0x1D;
const BREAK: u32 = 0x1E;
const UPDATE_REQUEST: u32 = 0x1F;
const INFO_REQUEST: u32 = 0x27B;
const CONFIRMATION_RESPONSE: u32 = 0x275;
const CHANNEL_BROADCAST: u32 = 0x147;
const SET_OPTION: u32 = 0x5;
const SQUELCH: u32 = 0x58;
const FILTER: u32 = 0x5B;
const FELLOWSHIP_CREATE: u32 = 0xA2;
const FELLOWSHIP_RECRUIT: u32 = 0xA5;

const PLAYER_DESCRIPTION: u32 = 0x13;
const UPDATE: u32 = 0x20;
const UPDATE_DONE: u32 = 0x1C8;
const CONFIRM: u32 = 0x274;
const CONFIRM_DONE: u32 = 0x276;
const LOGIN_NOTICE: u32 = 0x27A;
const INFO: u32 = 0x27C;
const ERROR_WITH_STRING: u32 = 0x28B;
const ROOMS: u32 = 0x295;

const TEXT: u32 = 0xF7E0;
const TURBINE_CHAT: u32 = 0xF7DE;

const OATH: u32 = 1;
const VASSALS: u32 = 0x1000;
const PATRON: u32 = 0x2000;
const MONARCH: u32 = 0x4000;
const CO_VASSALS: u32 = 0x0100_0000;

const IGNORE_REQUESTS: u32 = 0x01;
const SHOW_LOGONS: u32 = 0x18;
const LISTEN: u32 = 0x1B;

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

/// The payloads of the game events of this kind.
fn events(received: &[Received], kind: u32) -> Vec<Vec<u8>> {
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let events = events.filter(|(_, payload)| word(payload, 8) == kind);
    events.map(|(_, payload)| payload[12..].to_vec()).collect()
}

fn string(data: &[u8]) -> String {
    let length = usize::from(u16::from_le_bytes([data[0], data[1]]));
    String::from_utf8(data[2..2 + length].to_vec()).unwrap()
}

fn texts(received: &[Received]) -> Vec<String> {
    let texts = received.iter().filter(|(opcode, _)| *opcode == TEXT);
    texts.map(|(_, payload)| string(payload)).collect()
}

/// The contexts and names of the oaths that the player is asked about.
fn requests(received: &[Received]) -> Vec<(u32, String)> {
    let events = events(received, CONFIRM).into_iter();
    let oaths = events.filter(|event| word(event, 0) == OATH);
    oaths.map(|e| (word(&e, 4), string(&e[8..]))).collect()
}

/// The rooms for allegiance chat that the client was told, 0 for none.
fn rooms(received: &[Received]) -> Vec<u32> {
    let events = events(received, ROOMS).into_iter();
    events.map(|event| word(&event, 0)).collect()
}

/// What was said in turbine chat: the room, speaker, text and chat type.
fn heard(received: &[Received]) -> Vec<(u32, String, String, u32)> {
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
fn broadcasts(received: &[Received]) -> Vec<(u32, String, String)> {
    let events = events(received, CHANNEL_BROADCAST).into_iter();
    let parse = |event: Vec<u8>| {
        let speaker = string(&event[4..]);
        let size = (2 + speaker.len()).next_multiple_of(4);
        (word(&event, 0), speaker, string(&event[4 + size..]))
    };
    events.map(parse).collect()
}

#[derive(Debug, PartialEq)]
struct Member {
    /// Whom they're listed under, or 0 for the monarch.
    parent: u32,
    id: u32,
    name: String,
    rank: u16,
    level: u32,
    online: bool,
}

#[derive(Debug, PartialEq)]
struct Profile {
    rank: u32,
    members: u32,
    followers: u32,
    room: u32,
    listed: Vec<Member>,
}

impl Profile {
    fn names(&self) -> Vec<&str> {
        self.listed.iter().map(|m| m.name.as_str()).collect()
    }
}

/// Read an AllegianceUpdate the way that retail messages are laid out.
/// asheron-rs can't: it expects the wrong size for the two ages.
fn profile(data: &[u8]) -> Profile {
    members_from(word(data, 0), &data[4..])
}

/// Read the part of it that an AllegianceInfoResponse also has. That one
/// doesn't say the `rank`.
fn members_from(rank: u32, data: &[u8]) -> Profile {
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
    assert_eq!(text(&mut rest), "", "the allegiance's name");
    assert_eq!(take(&mut rest, 12), [0; 12], "name time, lock, approved");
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
        listed,
    }
}

/// What the client knows about its allegiance after these messages.
fn update(received: &[Received]) -> Profile {
    let updates = events(received, UPDATE);
    let last = updates.last().unwrap_or_else(|| {
        panic!("no update in {:04x?}", opcodes(received));
    });
    profile(last)
}

impl Player {
    async fn swear(&mut self, patron: u32) -> Vec<Received> {
        self.send(game_action(SWEAR, &words(&[patron]))).await
    }

    async fn answer(&mut self, context: u32, accept: bool) -> Vec<Received> {
        self.confirm(OATH, context, accept).await
    }

    async fn confirm(&mut self, kind: u32, context: u32, accept: bool) -> Vec<Received> {
        let data = words(&[kind, context, accept.into()]);
        self.send(game_action(CONFIRMATION_RESPONSE, &data)).await
    }

    async fn break_from(&mut self, other: u32) -> Vec<Received> {
        self.send(game_action(BREAK, &words(&[other]))).await
    }

    async fn profile(&mut self) -> Profile {
        let received = self.send(game_action(UPDATE_REQUEST, &words(&[1]))).await;
        assert_eq!(events(&received, UPDATE_DONE), [words(&[0])]);
        update(&received)
    }

    async fn say(&mut self, room: u32, text: &str) -> Vec<Received> {
        let mut body = words(&[7, 2, 2, room]);
        body.push(text.len() as u8);
        body.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        body.extend(words(&[12, 0, 0, 1]));
        let size = body.len() as u32;
        let header = words(&[size + 32, 3, 2, 1, 0, 1, 0, 0, size]);
        self.send(message(TURBINE_CHAT, &[header, body].concat()))
            .await
    }

    async fn broadcast(&mut self, channel: u32, text: &str) -> Vec<Received> {
        let data = [words(&[channel]), string_bytes(text)].concat();
        self.send(game_action(CHANNEL_BROADCAST, &data)).await
    }

    async fn option(&mut self, option: u32, on: bool) -> Vec<Received> {
        let data = words(&[option, on.into()]);
        self.send(game_action(SET_OPTION, &data)).await
    }

    async fn squelch(&mut self, name: &str, kind: u32) {
        let data = [words(&[1, 0]), string_bytes(name), words(&[kind])].concat();
        self.send(game_action(SQUELCH, &data)).await;
    }

    async fn info(&mut self, name: &str) -> Vec<Received> {
        self.send(game_action(INFO_REQUEST, &string_bytes(name)))
            .await
    }
}

/// The context of the only oath that the player is asked about by now.
fn asked(patron: &mut Player) -> u32 {
    let requests = requests(&patron.pushed());
    assert_eq!(requests.len(), 1, "{requests:?}");
    requests[0].0
}

/// Have one player swear to another, and check that it worked.
async fn sworn(vassal: &mut Player, patron: &mut Player, patron_id: u32) {
    let refused = texts(&vassal.swear(patron_id).await);
    assert_eq!(refused, [""; 0]);
    let context = asked(patron);
    patron.answer(context, true).await;
    let told = texts(&vassal.pushed());
    assert!(told.iter().any(|t| t.contains("has accepted")), "{told:?}");
}

/// Players with one character each, all in the world. The accounts are "a",
/// "b" and so on, and the characters "Char a", "Char b"...
async fn crowd(server: &Server, count: u8) -> (Vec<Player>, Vec<u32>) {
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
fn quiet(players: &mut [Player]) {
    for player in players {
        player.pushed();
    }
}

/// The patrons in the store, by vassal.
async fn oaths(store: &dyn Store) -> Vec<(u32, u32)> {
    let members = store.allegiance_members().await.unwrap();
    let oaths = members.iter().filter_map(|m| Some((m.id, m.oath?.patron)));
    let mut oaths: Vec<_> = oaths.collect();
    oaths.sort_unstable();
    oaths
}

#[tokio::test]
async fn a_player_swears_with_the_patrons_consent() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    let [vassal, patron, other] = &mut players[..] else {
        unreachable!()
    };
    let told = vassal.swear(ids[1]).await;
    assert!(told.is_empty(), "{told:?}");
    let requests = requests(&patron.pushed());
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].1, "Char a");
    assert_eq!(vassal.profile().await.members, 0, "nobody answered yet");

    let context = requests[0].0;
    let to_patron = patron.answer(context, true).await;
    let to_vassal = vassal.pushed();
    assert_eq!(
        texts(&to_patron),
        ["Char a has sworn Allegiance to you.".to_string()]
    );
    assert_eq!(
        texts(&to_vassal),
        ["Char b has accepted your oath of Allegiance!".to_string()]
    );
    for received in [&to_patron, &to_vassal] {
        let joined = [words(&[0x51B]), string_bytes("Allegiance")].concat();
        assert_eq!(events(received, ERROR_WITH_STRING), [joined]);
        assert_eq!(rooms(received), [update(received).room]);
        assert!(update(received).room > 12, "it's not a public room");
    }
    let member = |parent, id, name: &str, rank| Member {
        parent,
        id,
        name: name.into(),
        rank,
        level: 1,
        online: true,
    };
    let listed = || {
        vec![
            member(0, ids[1], "Char b", 1),
            member(ids[1], ids[0], "Char a", 1),
        ]
    };
    let mut expected = Profile {
        rank: 1,
        members: 2,
        followers: 0,
        room: update(&to_patron).room,
        listed: listed(),
    };
    for member in &mut expected.listed {
        member.level = update(&to_vassal).listed[0].level;
        assert!(member.level > 1, "they got experience for logging in");
    }
    assert_eq!(update(&to_vassal), expected);
    expected.followers = 1;
    assert_eq!(update(&to_patron), expected);
    let to_other = other.pushed();
    assert!(to_other.is_empty(), "{to_other:?}");
    assert_eq!(oaths(&*server.store).await, [(ids[0], ids[1])]);
}

#[tokio::test]
async fn an_allegiance_outlasts_the_world() {
    let store = Arc::new(MemoryStore::new());
    let server = Server::with_store(store.clone());
    let (mut players, ids) = crowd(&server, 2).await;
    let [vassal, patron] = &mut players[..] else {
        unreachable!()
    };
    sworn(vassal, patron, ids[1]).await;
    drop(players);

    let server = Server::with_store(store);
    let mut vassal = server.log_in("a").await;
    let received = vassal.enter(ids[0]).await;
    let profile = update(&received);
    assert_eq!(profile.names(), ["Char b", "Char a"]);
    assert!(!profile.listed[0].online && profile.listed[1].online);
    assert_eq!(rooms(&received).last(), Some(&profile.room));

    // They get to know when the patron is there, and when not anymore.
    let patron = server.enter("b", ids[1]).await;
    assert!(update(&vassal.pushed()).listed[0].online);
    drop(patron);
    assert!(!update(&vassal.pushed()).listed[0].online);

    // Someone without an allegiance isn't told about one.
    let id = server.add("c", "Char c").await;
    let received = server.log_in("c").await.enter(id).await;
    assert!(events(&received, UPDATE).is_empty());
    assert!(rooms(&received).iter().all(|room| *room == 0));
}

#[tokio::test]
async fn only_the_patron_can_answer_and_only_once() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    for (player, context) in [(0, context), (2, context), (1, context.wrapping_add(1))] {
        let told = players[player].answer(context, true).await;
        assert!(told.is_empty(), "{told:?}");
    }
    // An answer to an invitation to a fellowship isn't one to an oath.
    players[1].confirm(4, context, true).await;
    assert!(oaths(&*server.store).await.is_empty());

    players[1].answer(context, false).await;
    let told = texts(&players[0].pushed());
    assert_eq!(told, ["Char b has declined your offer of allegiance."]);
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());

    server.wait(60);
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    players[1].answer(context, true).await;
    assert_eq!(oaths(&*server.store).await, [(ids[0], ids[1])]);
    players[0].break_from(ids[1]).await;
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());
}

#[tokio::test]
async fn an_oath_does_not_answer_an_invitation_to_a_fellowship() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let create = [string_bytes("Us"), words(&[1])].concat();
    players[0]
        .send(game_action(FELLOWSHIP_CREATE, &create))
        .await;
    let recruit = game_action(FELLOWSHIP_RECRUIT, &words(&[ids[1]]));
    players[0].send(recruit).await;
    players[0].swear(ids[1]).await;
    let received = players[1].pushed();
    let asked = events(&received, CONFIRM);
    let contexts: Vec<(u32, u32)> = asked.iter().map(|e| (word(e, 0), word(e, 4))).collect();
    let [(4, invitation), (OATH, oath)] = contexts[..] else {
        panic!("{contexts:?}");
    };
    players[1].confirm(4, oath, true).await;
    players[1].confirm(OATH, invitation, true).await;
    if oath != invitation {
        assert!(oaths(&*server.store).await.is_empty());
    }
    players[1].confirm(OATH, oath, true).await;
    assert_eq!(oaths(&*server.store).await, [(ids[0], ids[1])]);
}

#[tokio::test]
async fn an_offer_that_nobody_answers_expires() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    server.wait(15);
    server.world.expire(server.now());
    let to_vassal = players[0].pushed();
    let to_patron = players[1].pushed();
    assert_eq!(
        texts(&to_vassal),
        ["Char b did not respond to your offer of allegiance."]
    );
    assert_eq!(
        texts(&to_patron),
        ["You waited too long to confirm the allegiance that Char a offered to you."]
    );
    assert_eq!(events(&to_patron, CONFIRM_DONE), [words(&[OATH, context])]);
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());

    // Even if the server didn't notice yet
    server.wait(60);
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    server.wait(15);
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());
}

#[tokio::test]
async fn an_offer_ends_when_either_player_leaves() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    players[0].log_off().await;
    let received = players[1].pushed();
    assert_eq!(events(&received, CONFIRM_DONE), [words(&[OATH, context])]);
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());

    players[2].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    players[1].log_off().await;
    let told = texts(&players[2].pushed());
    assert_eq!(
        told,
        ["Char b did not respond to your offer of allegiance."]
    );
    players[1].enter(ids[1]).await;
    players[1].answer(context, true).await;
    assert!(oaths(&*server.store).await.is_empty());
}

#[tokio::test]
async fn offers_cannot_be_used_to_harass() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 9).await;
    // Someone has one offer at a time to answer, and one to make.
    players[0].swear(ids[1]).await;
    let told = texts(&players[0].swear(ids[2]).await);
    assert_eq!(told, ["You're already waiting for an answer."]);
    let told = texts(&players[2].swear(ids[1]).await);
    assert_eq!(told, ["Char b is busy. Try again later."]);
    let context = asked(&mut players[1]);

    // Whoever is turned down has to wait, also with another character.
    players[1].answer(context, false).await;
    players[0].pushed();
    let told = texts(&players[0].swear(ids[1]).await);
    assert_eq!(told, ["Char b is busy. Try again later."]);
    let alt = server.add("a", "Alt").await;
    players[0].log_off().await;
    players[0].enter(alt).await;
    players[0].swear(ids[1]).await;
    assert!(requests(&players[1].pushed()).is_empty());
    server.wait(31);
    players[0].swear(ids[1]).await;
    asked(&mut players[1]);
    server.wait(120);

    // Nobody can go around and ask everyone.
    let mut asked = 0;
    for id in &ids[2..] {
        players[0].swear(*id).await;
        for player in &mut players[2..] {
            for (context, _) in requests(&player.pushed()) {
                asked += 1;
                player.answer(context, false).await;
            }
        }
    }
    assert_eq!(asked, 5);
    let told = texts(&players[0].swear(ids[8]).await);
    assert_eq!(told, ["You can't do that so often. Try again later."]);
}

#[tokio::test]
async fn players_can_refuse_all_offers() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    players[1].squelch("Char a", 18).await;
    players[2].send(game_action(FILTER, &words(&[1, 18]))).await;
    players[3].option(IGNORE_REQUESTS, true).await;
    for (id, name) in ids[1..].iter().zip(["Char b", "Char c", "Char d"]) {
        // They all look the same, so nobody learns who squelched them.
        let told = texts(&players[0].swear(*id).await);
        assert_eq!(told, [format!("{name} isn't accepting offers.")]);
    }
    for player in &mut players[1..] {
        assert!(player.pushed().is_empty());
    }
    // The option is remembered, and the client is told.
    players[3].log_off().await;
    let received = players[3].enter(ids[3]).await;
    let description = &events(&received, PLAYER_DESCRIPTION)[0];
    let options = word(description, description.len() - 4 * (2 + 2 + 8 + 1));
    assert_eq!(options, 0x4000_0004);
    let told = texts(&players[0].swear(ids[3]).await);
    assert_eq!(told, ["Char d isn't accepting offers."]);
    players[3].option(IGNORE_REQUESTS, false).await;
    players[0].swear(ids[3]).await;
    asked(&mut players[3]);
}

/// Clients also send all options at once.
#[tokio::test]
async fn all_options_together_count_and_are_remembered() {
    const LOGIN_COMPLETE: u32 = 0xA1;
    const SET_OPTIONS: u32 = 0x1A1;
    // Ignore offers, show who logs in, listen to chat
    const IGNORE: u32 = 0x4;
    const SHOW: u32 = 0x0800_0000;
    const HEAR: u32 = 0x4000_0000;

    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    let [a, b, c] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    let room = b.profile().await.room;
    for (options, enabled) in [(IGNORE | SHOW, true), (HEAR, false)] {
        server.wait(60);
        b.send(game_action(LOGIN_COMPLETE, &[])).await;
        // With the second set, and an empty spell tab before it
        let data = words(&[0x40, options, 0, 0]);
        b.send(game_action(SET_OPTIONS, &data)).await;
        for relogged in [false, true] {
            if relogged {
                b.log_off().await;
                let received = b.enter(ids[1]).await;
                let description = &events(&received, PLAYER_DESCRIPTION)[0];
                let at = description.len() - 4 * (2 + 2 + 8 + 1);
                assert_eq!(word(description, at), options);
            }
            a.log_off().await;
            a.enter(ids[0]).await;
            let notices = events(&b.pushed(), LOGIN_NOTICE);
            assert_eq!(notices.is_empty(), !enabled, "{notices:?}");
            a.say(room, "Hi").await;
            assert_eq!(heard(&b.pushed()).is_empty(), enabled);
        }
        let told = texts(&c.swear(ids[1]).await);
        assert_eq!(told.is_empty(), !enabled, "{told:?}");
        assert_eq!(requests(&b.pushed()).is_empty(), enabled);
    }
}

#[tokio::test]
async fn some_oaths_are_refused() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    let alt = server.add("a", "Alt").await;
    let _alt = server.enter("a", alt).await;
    quiet(&mut players);
    let mut refused = async |id| texts(&players[0].swear(id).await).join("");
    assert_eq!(
        refused(ids[0]).await,
        "You can't swear allegiance to yourself."
    );
    assert_eq!(
        refused(alt).await,
        "You can't swear allegiance to a character on your own account."
    );
    for id in [0, 99, u32::MAX] {
        assert_eq!(refused(id).await, "That player isn't available.");
    }
    let [a, b, c] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    let told = texts(&a.swear(ids[2]).await);
    assert_eq!(told, ["You've already sworn allegiance to someone."]);
    assert!(c.pushed().is_empty());
}

#[tokio::test]
async fn a_patron_can_only_have_so_many_vassals() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 13).await;
    let (patron, vassals) = players.split_first_mut().unwrap();
    // The last two are only pending when the patron has room for one more.
    for vassal in &mut vassals[..10] {
        sworn(vassal, patron, ids[0]).await;
    }
    assert_eq!(patron.profile().await.listed.len(), 11);
    assert_eq!(patron.profile().await.rank, 2);
    sworn(&mut vassals[10], patron, ids[0]).await;
    let told = texts(&vassals[11].swear(ids[0]).await);
    assert_eq!(told, ["Char a can't have any more vassals."]);
    assert!(requests(&patron.pushed()).is_empty());
    assert_eq!(oaths(&*server.store).await.len(), 11);
}

#[tokio::test]
async fn nobody_can_swear_to_their_own_followers() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    // a under b under c under d
    for index in 0..3 {
        let (left, right) = players.split_at_mut(index + 1);
        sworn(&mut left[index], &mut right[0], ids[index + 1]).await;
    }
    players[1].log_off().await; // The loop would go through someone offline.
    players[2].log_off().await;
    players[0].pushed();
    let told = texts(&players[3].swear(ids[0]).await);
    assert_eq!(told, ["Char a is one of your followers."]);
    assert!(requests(&players[0].pushed()).is_empty());
    assert_eq!(oaths(&*server.store).await.len(), 3);

    let profile = players[3].profile().await;
    assert_eq!((profile.members, profile.followers), (4, 3));
    assert_eq!(profile.names(), ["Char d", "Char c"]);
    let profile = players[0].profile().await;
    assert_eq!((profile.members, profile.followers), (4, 0));
    assert_eq!(profile.names(), ["Char d", "Char b", "Char a"]);
    let parents: Vec<u32> = profile.listed.iter().map(|m| m.parent).collect();
    assert_eq!(parents, [0, ids[3], ids[1]]);
}

#[tokio::test]
async fn oaths_that_race_cannot_make_a_loop() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    a.swear(ids[1]).await;
    let to_b = asked(b);
    b.swear(ids[0]).await;
    let to_a = asked(a);
    // Both accept while the store is still busy with the first oath.
    let first = store.start(b.answer(to_b, true));
    let second = a.answer(to_a, true);
    let (_, second) = tokio::join!(first, second);
    assert_eq!(oaths(&*store).await, [(ids[0], ids[1])]);
    let told = [second, b.pushed()].concat();
    assert!(
        texts(&told).contains(&"Char a is one of your followers.".to_string()),
        "{:?}",
        texts(&told)
    );
    assert_eq!(a.profile().await.names(), ["Char b", "Char a"]);
}

#[tokio::test]
async fn both_sides_can_break_an_oath() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    let [a, b, c, d] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(b, c, ids[2]).await;
    let old_room = update(&a.pushed()).room;
    b.pushed();

    // Nobody else can break it, not even the monarch or an outsider.
    for (player, target) in [(&mut *c, ids[0]), (&mut *d, ids[0]), (&mut *a, ids[2])] {
        let told = texts(&player.break_from(target).await);
        assert_eq!(told, ["That player isn't your patron or vassal."]);
    }
    assert_eq!(oaths(&*server.store).await.len(), 2);

    let to_b = b.break_from(ids[2]).await;
    let to_c = c.pushed();
    assert_eq!(texts(&to_b), ["You have broken your Allegiance to Char c!"]);
    assert_eq!(texts(&to_c), ["Char b has broken their Allegiance to you!"]);
    let left = [words(&[0x51C]), string_bytes("Allegiance")].concat();
    let joined = [words(&[0x51B]), string_bytes("Allegiance")].concat();
    assert_eq!(
        events(&to_c, ERROR_WITH_STRING),
        std::slice::from_ref(&left)
    );
    assert_eq!((update(&to_c).members, rooms(&to_c)), (0, vec![0]));
    // The others are an allegiance of their own now, in another room.
    for received in [to_b, a.pushed()] {
        assert_eq!(update(&received).members, 2);
        assert_ne!(update(&received).room, old_room);
        assert_eq!(rooms(&received), [update(&received).room]);
        let events = events(&received, ERROR_WITH_STRING);
        assert_eq!(events, [left.clone(), joined.clone()]);
    }

    // A patron can break it too, even if the vassal isn't there.
    a.log_off().await;
    b.pushed();
    let told = b.break_from(ids[0]).await;
    assert_eq!(update(&told).members, 0);
    assert!(oaths(&*server.store).await.is_empty());
    let received = a.enter(ids[0]).await;
    assert!(events(&received, UPDATE).is_empty());
}

#[tokio::test]
async fn only_members_hear_allegiance_chat() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 5).await;
    let [a, b, c, d, outsider] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(b, c, ids[2]).await;
    sworn(d, c, ids[2]).await;
    let room = a.profile().await.room;
    for player in [&mut *a, &mut *b, &mut *c, &mut *d, &mut *outsider] {
        player.pushed();
    }

    let line = |text: &str| [(room, "Char a".into(), text.into(), 1)];
    assert_eq!(heard(&a.say(room, "Hi all").await), line("Hi all"));
    for player in [&mut *b, &mut *c, &mut *d] {
        assert_eq!(heard(&player.pushed()), line("Hi all"));
    }
    assert!(outsider.pushed().is_empty());

    // An outsider can't talk in the room, or in someone else's.
    let refused = [
        outsider.say(room, "Psst").await,
        a.say(room + 1, "Psst").await,
        a.say(1, "Psst").await,
    ];
    for received in refused {
        assert_eq!(texts(&received), ["You can't talk in that channel."]);
    }
    assert!(b.pushed().is_empty());

    // Someone who squelched the speaker, or doesn't listen, hears nothing.
    b.squelch("Char a", 18).await;
    c.option(LISTEN, false).await;
    a.say(room, "Still there?").await;
    assert!(b.pushed().is_empty());
    assert!(c.pushed().is_empty());
    assert_eq!(heard(&d.pushed()), line("Still there?"));
    d.send(game_action(FILTER, &words(&[1, 18]))).await;
    a.say(room, "Anyone?").await;
    assert!(d.pushed().is_empty());

    // Whoever left doesn't hear it, and can't talk there.
    d.send(game_action(FILTER, &words(&[0, 18]))).await;
    d.break_from(ids[2]).await;
    a.pushed();
    a.say(room, "They're gone").await;
    assert!(d.pushed().is_empty());
    let told = texts(&d.say(room, "Hello?").await);
    assert_eq!(told, ["You can't talk in that channel."]);
    assert!(a.pushed().is_empty());

    assert!(heard(&a.say(room, "  ").await).is_empty());
}

#[tokio::test]
async fn relatives_can_talk_among_themselves() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 5).await;
    // a and b under c under d, and e outside
    let [a, b, c, d, _] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, c, ids[2]).await;
    sworn(b, c, ids[2]).await;
    sworn(c, d, ids[3]).await;
    quiet(&mut players);
    for (speaker, channel, listeners) in [
        (0, PATRON, &[2][..]),
        (0, MONARCH, &[3]),
        (0, CO_VASSALS, &[1, 2]),
        (2, VASSALS, &[0, 1]),
        (3, VASSALS, &[2]),
    ] {
        let echo = players[speaker].broadcast(channel, "Hi").await;
        assert_eq!(broadcasts(&echo), [(channel, "".into(), "Hi".into())]);
        let name = format!("Char {}", char::from(b'a' + speaker as u8));
        for (index, player) in players.iter_mut().enumerate() {
            let expected = match listeners.contains(&index) {
                true => vec![(channel, name.clone(), "Hi".into())],
                false => vec![],
            };
            let heard = broadcasts(&player.pushed());
            assert_eq!(heard, expected, "{index} on 0x{channel:x}");
        }
    }
    for (speaker, channel) in [(0, VASSALS), (3, PATRON), (3, CO_VASSALS), (4, MONARCH)] {
        let told = players[speaker].broadcast(channel, "Hi").await;
        assert_eq!(texts(&told), ["You can't talk in that channel."]);
        assert!(broadcasts(&told).is_empty());
    }
    players[2].squelch("Char a", 18).await;
    players[0].broadcast(PATRON, "Hi").await;
    assert!(players[2].pushed().is_empty());
    // This takes more than one packet.
    let text = string_bytes(&"x".repeat(1001));
    let action = [0xF7B1, 0, CHANNEL_BROADCAST, PATRON];
    let data = [words(&action), text].concat();
    let parts: Vec<&[u8]> = data.chunks(400).collect();
    let mut told = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let part = fragment(parts.len() as u16, index as u16, part);
        told.extend(players[0].send(packet(4, &part)).await);
    }
    assert_eq!(texts(&told), ["That message is too long."]);
    assert!(players[2].pushed().is_empty());
}

#[tokio::test]
async fn whether_to_listen_is_remembered() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    let room = a.profile().await.room;
    let received = a.option(LISTEN, false).await;
    let left = [words(&[0x51C]), string_bytes("Allegiance")].concat();
    assert_eq!(events(&received, ERROR_WITH_STRING), [left]);
    a.log_off().await;
    let received = a.enter(ids[0]).await;
    let joined = [words(&[0x51B]), string_bytes("Allegiance")].concat();
    assert!(!events(&received, ERROR_WITH_STRING).contains(&joined));
    b.pushed();
    b.say(room, "Hi").await;
    assert!(heard(&a.pushed()).is_empty());
    let received = a.option(LISTEN, true).await;
    assert_eq!(events(&received, ERROR_WITH_STRING), [joined]);
    assert_eq!(rooms(&received), [room]);
    b.say(room, "Hi").await;
    assert_eq!(heard(&a.pushed()).len(), 1);
}

#[tokio::test]
async fn nobody_talks_in_a_chat_that_they_left() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    let room = b.profile().await.room;
    a.option(LISTEN, false).await;
    let told = a.say(room, "Still here").await;
    assert_eq!(texts(&told), ["You can't talk in that channel."]);
    assert!(heard(&b.pushed()).is_empty());
    a.option(LISTEN, true).await;
    a.say(room, "Back").await;
    assert_eq!(heard(&b.pushed()).len(), 1);
}

#[tokio::test]
async fn members_who_want_to_are_told_who_logs_in() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    let [a, b, c, d] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(c, b, ids[1]).await;
    for player in [&mut *b, &mut *d] {
        player.option(SHOW_LOGONS, true).await;
    }
    for player in [&mut *a, &mut *b, &mut *c, &mut *d] {
        player.pushed();
    }
    a.log_off().await;
    assert_eq!(events(&b.pushed(), LOGIN_NOTICE), [words(&[ids[0], 0])]);
    a.enter(ids[0]).await;
    assert_eq!(events(&b.pushed(), LOGIN_NOTICE), [words(&[ids[0], 1])]);
    for player in [c, d] {
        assert!(events(&player.pushed(), LOGIN_NOTICE).is_empty());
    }
}

#[tokio::test]
async fn only_the_monarch_can_look_up_members() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 5).await;
    let [a, b, c, d, e] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(b, c, ids[2]).await;
    sworn(d, e, ids[4]).await;
    a.log_off().await;
    c.pushed();
    let info = events(&c.info("char A").await, INFO).remove(0);
    assert_eq!(word(&info, 0), ids[0]);
    let found = members_from(0, &info[4..]);
    assert_eq!(found.names(), ["Char c", "Char b", "Char a"]);
    assert_eq!((found.members, found.followers), (3, 0));

    // It says the same about someone else's member as about nobody.
    for name in ["Char d", "Nobody", ""] {
        let told = c.info(name).await;
        assert!(events(&told, INFO).is_empty());
        assert_eq!(texts(&told), ["That player isn't in your allegiance."]);
    }
    for player in [b, d] {
        let told = player.info("Char d").await;
        assert!(events(&told, INFO).is_empty());
        assert_eq!(texts(&told), ["Only your monarch can do that."]);
    }
}

#[tokio::test]
async fn asking_again_and_again_is_limited() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    let request = || game_action(UPDATE_REQUEST, &words(&[1]));
    let mut answers = 0;
    for _ in 0..100 {
        answers += events(&b.send(request()).await, UPDATE).len();
    }
    assert!((10..=30).contains(&answers), "{answers}");
    let told = texts(&b.info("Char a").await);
    assert_eq!(told, ["You can't do that so often. Try again later."]);
    server.wait(60);
    assert_eq!(b.profile().await.members, 2);
    let off = b.send(game_action(UPDATE_REQUEST, &words(&[0]))).await;
    assert!(off.is_empty());
}

#[tokio::test]
async fn a_failing_store_changes_nothing() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    a.swear(ids[1]).await;
    let context = asked(b);
    store.failing.store(true, Ordering::Relaxed);
    let told = texts(&b.answer(context, true).await);
    assert_eq!(told, ["Couldn't save that. Try again later."]);
    assert_eq!(texts(&a.pushed()), ["Couldn't save that. Try again later."]);
    store.failing.store(false, Ordering::Relaxed);
    assert_eq!(b.profile().await.members, 0);
    server.wait(60);
    sworn(a, b, ids[1]).await;
    b.pushed();

    store.failing.store(true, Ordering::Relaxed);
    let told = texts(&a.break_from(ids[1]).await);
    assert_eq!(told, ["Couldn't save that. Try again later."]);
    assert!(b.pushed().is_empty());
    store.failing.store(false, Ordering::Relaxed);
    assert_eq!(a.profile().await.members, 2);
    a.break_from(ids[1]).await;
    assert_eq!(a.profile().await.members, 0);
    assert!(oaths(&*store).await.is_empty());
}

#[tokio::test]
async fn a_store_that_fails_at_first_is_asked_again() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    drop(players);

    let server = Server::with_store(store.clone());
    store.failing_oaths.store(true, Ordering::Relaxed);
    let mut a = server.enter("a", ids[0]).await;
    let mut b = server.enter("b", ids[1]).await;
    a.pushed();
    // Without knowing the oaths, there can't be new ones.
    let told = texts(&b.swear(ids[0]).await);
    assert_eq!(told, ["Couldn't save that. Try again later."]);
    assert!(a.pushed().is_empty());
    store.failing_oaths.store(false, Ordering::Relaxed);
    assert_eq!(a.profile().await.names(), ["Char b", "Char a"]);
    assert_eq!(update(&b.pushed()).members, 2);
}

/// Two members, the monarch second, after the store failed to end their oath.
/// The world can't know anymore whether it did.
async fn after_a_failure(store: &Arc<FlakyStore>) -> (Server, Vec<Player>, Vec<u32>) {
    let server = Server::with_store(store.clone());
    let (mut players, ids) = crowd(&server, 2).await;
    let [a, b] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    store.failing.store(true, Ordering::Relaxed);
    b.break_from(ids[0]).await;
    store.failing.store(false, Ordering::Relaxed);
    quiet(&mut players);
    (server, players, ids)
}

#[tokio::test]
async fn looking_up_members_asks_the_store_after_a_failure() {
    let store = Arc::new(FlakyStore::default());
    let (_server, mut players, ids) = after_a_failure(&store).await;
    // As if the store had ended the oath in spite of the error
    assert!(store.inner.break_oath(ids[0], ids[1]).await.unwrap());
    let told = players[1].info("Char a").await;
    assert!(events(&told, INFO).is_empty());
}

#[tokio::test]
async fn clients_only_get_updates_that_are_certain() {
    let store = Arc::new(FlakyStore::default());
    let (server, mut players, ids) = after_a_failure(&store).await;
    players[1].option(SHOW_LOGONS, true).await;
    let gone = store.inner.break_oath(ids[0], ids[1]).await;
    assert!(gone.unwrap());
    store.failing_oaths.store(true, Ordering::Relaxed);
    let request = || game_action(UPDATE_REQUEST, &words(&[1]));
    let told = players[1].send(request()).await;
    assert!(events(&told, UPDATE).is_empty());
    assert_eq!(texts(&told), ["Couldn't look that up. Try again later."]);
    players[0].log_off().await;
    let told = players[0].enter(ids[0]).await;
    assert!(events(&told, UPDATE).is_empty());
    let told = players[1].pushed();
    assert!(events(&told, UPDATE).is_empty(), "about who came and went");
    assert!(events(&told, LOGIN_NOTICE).is_empty());

    store.failing_oaths.store(false, Ordering::Relaxed);
    server.wait(60);
    for player in &mut players {
        assert_eq!(player.profile().await.members, 0);
    }
}

#[tokio::test]
async fn nobody_is_told_about_members_that_may_not_be_ones() {
    let store = Arc::new(FlakyStore::default());
    let (server, mut players, ids) = after_a_failure(&store).await;
    players[0].log_off().await;
    players[1].pushed();
    let deleted = store.inner.delete_character("a", ids[0], server.now());
    assert!(deleted.await.unwrap());
    server.log_in("z").await;
    assert!(store.inner.list_characters("a").await.unwrap().is_empty());
    let told = players[1].pushed();
    assert!(events(&told, UPDATE).is_empty());
    assert_eq!(players[1].profile().await.members, 0);
}

#[tokio::test]
async fn an_allegiance_falls_apart_without_the_member_in_the_middle() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    for index in 0..3 {
        let (left, right) = players.split_at_mut(index + 1);
        sworn(&mut left[index], &mut right[0], ids[index + 1]).await;
    }
    quiet(&mut players);
    let old_room = players[0].profile().await.room;
    // The first to go is c, whose patron is d, and whose vassal is b.
    players[2].log_off().await;
    let delete = [string_bytes("c"), words(&[0])].concat();
    let received = players[2].send(message(0xF655, &delete)).await;
    assert!(opcodes(&received).contains(&0xF655));
    assert_eq!(players[3].profile().await.members, 4, "it can come back");
    quiet(&mut players);

    server.wait(3601);
    server.log_in("z").await; // Anything that looks at characters removes it.
    let gone = server.store.find_character(CharacterKey::Id(ids[2]));
    assert_eq!(gone.await.unwrap(), None);
    assert_eq!(oaths(&*server.store).await, [(ids[0], ids[1])]);
    assert_eq!(update(&players[3].pushed()).members, 0);
    let profile = update(&players[1].pushed());
    assert_eq!(profile.names(), ["Char b", "Char a"]);
    assert_ne!(profile.room, old_room);
    let told = players[0].pushed();
    assert_eq!(rooms(&told), [profile.room]);
    let told = texts(&players[0].say(old_room, "Hi").await);
    assert_eq!(told, ["You can't talk in that channel."]);
}

#[tokio::test]
async fn nonsense_changes_nothing() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    for opcode in [SWEAR, BREAK, UPDATE_REQUEST, INFO_REQUEST] {
        for data in [&[][..], &[1], &[1, 0], &[0xFF; 3]] {
            let received = players[0].send(game_action(opcode, data)).await;
            assert!(received.is_empty(), "0x{opcode:x} {data:?}");
        }
    }
    for data in [words(&[OATH]), words(&[OATH, 1]), words(&[PATRON])] {
        for opcode in [CONFIRMATION_RESPONSE, CHANNEL_BROADCAST] {
            players[0].send(game_action(opcode, &data)).await;
        }
    }
    // Neither does anything from someone who isn't in the world.
    let mut outsider = server.log_in("a").await;
    assert!(outsider.swear(ids[1]).await.is_empty());
    players[0].swear(ids[1]).await;
    let context = asked(&mut players[1]);
    let mut patron = server.log_in("b").await;
    assert!(patron.answer(context, true).await.is_empty());
    assert!(oaths(&*server.store).await.is_empty());
}
