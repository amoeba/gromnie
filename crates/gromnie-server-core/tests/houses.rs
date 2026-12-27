//! Integration tests for houses that nobody owns: what players see of Evensong
//! Settlement, its doors, and what its houses cost.
//!
//! What the messages are compared with is from retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, PropertyBool, PropertyInt, PropertyString};
use asheron_rs::gameevents::{HouseHouseStatus, ItemSetAppraiseInfo};
use asheron_rs::messages::s2c::MovementSetObjectMovement;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::MovementData;
use common::allegiance::{events, texts, word, words};
use common::houses::without_hooks as temporary;
use common::*;
use gromnie_server_core::fixtures::FixtureRecord;
use gromnie_server_core::items::Position;
use gromnie_server_core::portals;
use gromnie_server_core::store::{MemoryStore, Played};

const USE: u32 = GameAction::InventoryUseEvent as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const QUERY_HOUSE: u32 = GameAction::HouseQueryHouse as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const PROFILE: u32 = GameEvent::HouseHouseProfile as u32;
const STATUS: u32 = GameEvent::HouseHouseStatus as u32;

/// The cottage in the north of the settlement: its house object, crystal and door.
const HOUSE: u32 = 0x7B2B_309D;
const CRYSTAL: u32 = 0x7B2B_30A5;
const DOOR: u32 = 0x7B2B_3028;
const SIGN: u32 = 0x7B2B_30AB;

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64, "bytes are left");
    value
}

fn bytes(hex: &str) -> Vec<u8> {
    let digits = (0..hex.len()).step_by(2);
    digits
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn store() -> MemoryStore {
    MemoryStore::new().with_fixtures(temporary())
}

/// Without the lifestone in Holtburg.
fn settlement() -> Vec<FixtureRecord> {
    let is_there = |it: &FixtureRecord| it.cell >> 16 == 0xB2B3;
    temporary().into_iter().filter(is_there).collect()
}

/// The cell of this place in the settlement.
fn cell_at(x: f32, y: f32) -> u32 {
    0xB2B3_0001 + ((x / 24.0) as u32 * 8 + (y / 24.0) as u32)
}

struct Visitor {
    player: Player,
    sequence: u32,
}

impl Visitor {
    /// Enter the world in Evensong, at this place in its landblock.
    async fn enter(server: &Server, name: &str, [x, y, z]: [f32; 3]) -> (Self, Vec<Received>) {
        let id = server.add(name, name).await;
        let cell = cell_at(x, y);
        let place = Position::from_text(&format!("{cell} {x} {y} {z} 1 0")).unwrap();
        let progress = Played {
            place: Some(place),
            ..Played::default()
        };
        let saved = server.store.save_played(id, progress);
        saved.await.unwrap();
        let mut player = server.log_in(name).await;
        let received = player.enter(id).await;
        let sequence = 0;
        (Self { player, sequence }, received)
    }

    async fn act(&mut self, opcode: u32, data: &[u32]) -> Vec<Received> {
        self.sequence += 1;
        let data = words(&[&[self.sequence, opcode], data].concat());
        self.player.send(message(0xF7B1, &data)).await
    }

    /// Say that the character went there.
    async fn go(&mut self, [x, y, z]: [f32; 3]) -> Vec<Received> {
        let place = [x, y, z, 1.0, 0.0, 0.0, 0.0].map(f32::to_bits);
        // The instance, how often the server moved it, and that it's on the ground
        let data = [&[cell_at(x, y)], &place[..], &[1, 0, 1]].concat();
        let action = GameAction::MovementAutonomousPosition as u32;
        self.act(action, &data).await
    }
}

/// In front of the northern cottage's door.
const FRONT: [f32; 3] = [86.0, 150.0, 116.0];

/// The message that shows this object.
fn shown(received: &[Received], id: u32) -> Option<Vec<u8>> {
    let mut objects = received.iter().filter(|(opcode, payload)| {
        *opcode == CREATE_OBJECT && payload.starts_with(&id.to_le_bytes())
    });
    let shown = objects.next().map(|(_, payload)| payload.clone());
    assert!(objects.next().is_none(), "0x{id:08X} was shown twice");
    shown
}

/// How often this object was told to move, and what it did last: the command.
fn moves(received: &[Received], id: u32) -> Vec<u8> {
    let moves = received
        .iter()
        .filter(|(opcode, payload)| *opcode == MOTION && payload.starts_with(&id.to_le_bytes()));
    moves.map(|(_, payload)| payload[20]).collect()
}

const OPENS: u8 = 0x0B;
const CLOSES: u8 = 0x0C;

/// Each is a whole message of retail's, where the object's place is in it, and where
/// the numbers of the messages that the object already had are: 18 bytes, which are different every time.
#[tokio::test]
async fn players_see_the_settlement_as_retail_showed_it() {
    let retail = [
        (
            "AB302B7B1100000001800000180400001D00B3B254F49342DE93C3420000E8425E9F693F0000000000000000B858D1BED70B0002010000000000000000000000000000008F0700001800200013004576656E736F6E6720536574746C656D656E740000003931D31280000000140000007D0000000100000028230000",
            16,
            52,
        ),
        (
            "99302B7B1100000003980100080001000C00000000003D00020000000C000000000000000D00B3B2575B14428155E042FC29E842BE5E31BF0000000000000000B19838BF02020009230000202B000034FF190002010002000000000000000200000000008F070000300000000400446F6F7200009C01171380000000141000002000000000000040",
            36,
            84,
        ),
        (
            "9A302B7B110000008180020034000000650000003201B3B2F9711C4280776642BFFFEF42DC5FB5BE00000000000000001D666FBF420A0002CDCCCC3D00000000000000000000000000000000775300001000200C0700436F74746167650000005B26812180000000940000000100000098000A0002000010000000000000000000000003",
            20,
            60,
        ),
        (
            "A4302B7B1100000083800100140400000C00000000003D00020000000C000000000000000F00B3B2FC182E4283601A434821E84209356F3F00000000000000003562B63EB8000009AF0A00029A99993F0000020000000000000002000000000008550000300000000700436F7474616765000000BF2D8C2100000000140000002000000000004040",
            36,
            80,
        ),
    ];
    let server = Server::with_store(Arc::new(store()));
    let (_ari, received) = Visitor::enter(&server, "Ari", [84.0, 110.0, 116.0]).await;
    for (retail, place, numbers) in retail {
        let retail = bytes(retail);
        let id = word(&retail, 0);
        let seen = shown(&received, id).unwrap_or_else(|| panic!("0x{id:08X} is missing"));
        assert_eq!(seen.len(), retail.len(), "0x{id:08X}");
        // The server rounds which way something faces, so that can be a little off.
        let facing = [place + 16, place + 28];
        for at in facing {
            let [seen, retail] = [&seen, &retail].map(|it| f32::from_bits(word(it, at)));
            assert!((seen - retail).abs() < 1e-6, "0x{id:08X}: {seen}, {retail}");
        }
        for at in (0..numbers).filter(|at| !facing.iter().any(|it| (*it..it + 4).contains(at))) {
            assert_eq!(seen[at], retail[at], "0x{id:08X}, byte {at}");
        }
        let rest = numbers + 18;
        assert_eq!(seen[rest..], retail[rest..], "0x{id:08X}");
    }
    let all = settlement();
    assert_eq!(
        all.len(),
        33,
        "8 houses with a crystal, a door and a chest, and a sign"
    );
    for fixture in all {
        assert!(shown(&received, fixture.id).is_some(), "{fixture:?}");
    }
}

#[tokio::test]
async fn using_a_crystal_shows_what_the_house_costs() {
    // Retail's was for house 250, whose crystal is of the same kind.
    let retail = "A240797CFA000000000000000100000014000000FFFFFFFFFFFFFFFFFFFFFFFF00000000010000000000000003000000E09304000000000011010000060050797265616C000000000100000000000000BE2D00000E0057726974206F66205265667567650F005772697473206F66205265667567650000000100000000000000580E00000A0049726F6E2048656172740000000001000000307500000000000011010000060050797265616C00000000";
    let mut retail = bytes(retail);
    retail[..8].copy_from_slice(&words(&[CRYSTAL, 130]));
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", FRONT).await;
    let received = ari.act(USE, &[CRYSTAL]).await;
    assert_eq!(events(&received, PROFILE), [retail]);
    assert_eq!(events(&received, USED), [words(&[0])]);
}

#[tokio::test]
async fn the_client_is_told_that_it_has_no_house() {
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", FRONT).await;
    let received = ari.act(QUERY_HOUSE, &[]).await;
    let status = events(&received, STATUS);
    assert_eq!(status.len(), 1);
    assert_eq!(read::<HouseHouseStatus>(&status[0]).notice_type, 2);
}

#[tokio::test]
async fn everything_can_be_examined() {
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", [84.0, 130.0, 116.0]).await;
    let long = PropertyString::LongDesc;
    let nothing = || (vec![], vec![], vec![]);
    for (id, flags, (ints, bools, strings)) in [
        (
            HOUSE,
            1,
            (
                vec![(PropertyInt::Value, 0), (PropertyInt::EncumbranceVal, 10)],
                nothing().1,
                nothing().2,
            ),
        ),
        (
            CRYSTAL,
            9,
            (
                vec![(PropertyInt::MinLevel, 20)],
                nothing().1,
                vec![(long.clone(), "This house is available for purchase.\n")],
            ),
        ),
        (
            SIGN,
            9,
            (
                vec![
                    (PropertyInt::Value, 125),
                    (PropertyInt::EncumbranceVal, 9000),
                ],
                nothing().1,
                vec![(long, "Welcome to Evensong Settlement")],
            ),
        ),
        // Retail also said how hard a lock is to pick, even if it was open.
        (
            DOOR,
            10,
            (
                nothing().0,
                vec![(PropertyBool::Open, false), (PropertyBool::Locked, false)],
                vec![(PropertyString::Use, "Use this item to open it.")],
            ),
        ),
    ] {
        let received = ari.act(EXAMINE, &[id]).await;
        let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
        assert_eq!((info.object_id.0, info.flags), (id, flags));
        assert!(info.success);
        let found = info.int_properties.map(|it| it.table).unwrap_or_default();
        assert_eq!(found, ints.into_iter().collect());
        let found = info.bool_properties.map(|it| it.table).unwrap_or_default();
        assert_eq!(found, bools.into_iter().collect());
        let found = info
            .string_properties
            .map(|it| it.table)
            .unwrap_or_default();
        let strings = strings.into_iter().map(|(key, text)| (key, text.into()));
        assert_eq!(found, strings.collect());
    }
}

#[tokio::test]
async fn a_door_opens_and_closes_for_everyone_near() {
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", FRONT).await;
    let (mut bo, _) = Visitor::enter(&server, "Bo", [84.0, 110.0, 116.0]).await;
    ari.player.pushed();
    let received = ari.act(USE, &[DOOR]).await;
    // Up to the object's ID, and apart from the numbers, this is retail's.
    let motion = &received.iter().find(|(o, _)| *o == MOTION).unwrap().1;
    assert_eq!(motion[10..], bytes("000000003D00020000000B000000"));
    assert_eq!(moves(&received, DOOR), [OPENS]);
    assert_eq!(events(&received, USED), [words(&[0])]);
    assert_eq!(moves(&bo.player.pushed(), DOOR), [OPENS]);

    // Someone who comes later sees it open: they can walk through it.
    let (_cy, received) = Visitor::enter(&server, "Cy", FRONT).await;
    let seen = shown(&received, DOOR).unwrap();
    assert_eq!(word(&seen, 12), 0x1_000C);
    assert_eq!(seen[28], OPENS);
    assert_eq!(moves(&received, DOOR), []);
    let received = bo.act(EXAMINE, &[DOOR]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    assert!(info.bool_properties.unwrap().table[&PropertyBool::Open]);
    let text = &info.string_properties.unwrap().table[&PropertyString::Use];
    assert_eq!(text, "Use this item to close it.");

    server.wait(5);
    let received = ari.act(USE, &[DOOR]).await;
    assert_eq!(moves(&received, DOOR), [CLOSES]);
    assert_eq!(moves(&bo.player.pushed(), DOOR), [CLOSES]);
}

/// In the captures, 212 of 226 doors that closed did so 300 seconds after they
/// opened. The others are mostly those that somebody closed.
#[tokio::test]
async fn an_open_door_closes_after_five_minutes() {
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", FRONT).await;
    ari.act(USE, &[DOOR]).await;
    server.wait(299);
    server.world.expire(server.now());
    assert_eq!(moves(&ari.player.pushed(), DOOR), []);
    server.wait(1);
    server.world.expire(server.now());
    assert_eq!(moves(&ari.player.pushed(), DOOR), [CLOSES]);

    // The time starts again with each opening.
    ari.act(USE, &[DOOR]).await;
    server.wait(200);
    ari.act(USE, &[DOOR]).await;
    server.wait(10);
    ari.act(USE, &[DOOR]).await;
    server.wait(200);
    server.world.expire(server.now());
    assert_eq!(moves(&ari.player.pushed(), DOOR), []);
}

/// Those who come back see the door as it is by then.
#[tokio::test]
async fn a_door_that_moved_out_of_sight_is_shown_as_it_is() {
    let server = Server::with_store(Arc::new(store()));
    let (mut ari, _) = Visitor::enter(&server, "Ari", FRONT).await;
    ari.act(USE, &[DOOR]).await;
    ari.player.log_off().await;
    let id = server.store.list_characters("Ari").await.unwrap()[0].id;
    server.wait(400);
    server.world.expire(server.now());
    let received = ari.player.enter(id).await;
    assert_eq!(shown(&received, DOOR).unwrap()[28], CLOSES);
}

/// The distances are those that retail said in their descriptions, and in all walks to
/// such things in the captures.
#[tokio::test]
async fn players_walk_up_to_doors_and_crystals_that_are_too_far_away() {
    for (id, radius) in [(DOOR, 2.0), (CRYSTAL, 3.0)] {
        let server = Server::with_store(Arc::new(store()));
        let (mut ari, _) = Visitor::enter(&server, "Ari", [84.0, 130.0, 116.0]).await;
        let received = ari.act(USE, &[id]).await;
        assert_eq!(opcodes(&received), [MOTION], "nothing else happens yet");
        let motion: MovementSetObjectMovement = read(&received[0].1);
        let MovementData::Type6(walk) = motion.movement_data else {
            panic!("{motion:?}");
        };
        assert_eq!(walk.target.0, id);
        let how = walk.move_to_params;
        let expected = (0x0041_EE4F, radius);
        assert_eq!((how.bitmember, how.distance_to_object), expected);

        let at = walk.origin.location;
        server.wait(5);
        let received = ari.go([at.x, at.y - radius - 1.0, 116.0]).await;
        let opens: &[u8] = if id == DOOR { &[OPENS] } else { &[] };
        assert_eq!(moves(&received, id), opens);
        assert_eq!(events(&received, PROFILE).len(), usize::from(id == CRYSTAL));
        assert_eq!(events(&received, USED), [words(&[0])]);
    }
}

/// Whether they're near or far away.
#[tokio::test]
async fn nobody_walks_to_what_does_not_do_anything() {
    let server = Server::with_store(Arc::new(store()));
    for (name, id, place) in [
        ("Bo", HOUSE, [86.0, 154.0, 116.0]),
        ("Cy", SIGN, [74.0, 96.0, 116.0]),
        ("Di", SIGN, [84.0, 110.0, 116.0]),
    ] {
        let (mut bo, _) = Visitor::enter(&server, name, place).await;
        let received = bo.act(USE, &[id]).await;
        assert_eq!(events(&received, USED), [words(&[0])]);
        assert_eq!(texts(&received), [""; 0]);
        assert_eq!(bo.player.conn.wakes_in(), None);
    }
}

#[tokio::test]
async fn fixtures_that_make_no_sense_are_left_out() {
    let mut records: Vec<FixtureRecord> = temporary();
    let of = |records: &[FixtureRecord], id| records.iter().position(|it| it.id == id).unwrap();
    let (house, crystal, door) = (
        of(&records, HOUSE),
        of(&records, CRYSTAL),
        of(&records, DOOR),
    );
    records[house].id = portals::temporary()[0].id;
    records[crystal].house.as_mut().unwrap().costs[1].item = 999_999; // No such item
    records[door].kind = 11; // No such kind
    let store = MemoryStore::new()
        .with_portals(portals::temporary().to_vec())
        .with_fixtures(records);
    let server = Server::with_store(Arc::new(store));
    let (ari, received) = Visitor::enter(&server, "Ari", FRONT).await;
    for id in [portals::temporary()[0].id, CRYSTAL, DOOR] {
        assert!(shown(&received, id).is_none());
        let line = format!("UNUSABLE_FIXTURE 0x{id:08X}");
        assert!(ari.player.log().contains(&line), "{line}");
    }
    assert!(shown(&received, SIGN).is_some());
}

#[tokio::test]
async fn players_can_enter_while_the_fixtures_cannot_be_loaded() {
    let mut store = FlakyStore::default();
    store.inner = self::store();
    let store = Arc::new(store);
    store.failing_fixtures.store(true, Ordering::Relaxed);
    let server = Server::with_store(store.clone());
    let (mut ari, received) = Visitor::enter(&server, "Ari", FRONT).await;
    assert!(entered(&received));
    assert!(shown(&received, SIGN).is_none());
    // The next one to enter tries again, and then everyone sees them.
    store.failing_fixtures.store(false, Ordering::Relaxed);
    let (_bo, received) = Visitor::enter(&server, "Bo", FRONT).await;
    assert!(shown(&received, SIGN).is_some());
    assert!(shown(&ari.player.pushed(), SIGN).is_some());
}
