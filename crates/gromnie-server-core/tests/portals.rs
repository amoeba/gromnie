//! Integration tests for portals: what players see of them, and where they lead.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, PropertyInt, PropertyString, WeenieError};
use asheron_rs::gameevents::{CommunicationWeenieError, ItemSetAppraiseInfo, ItemUseDone};
use asheron_rs::messages::s2c::{
    EffectsPlayerTeleport, MovementPositionEvent, MovementSetObjectMovement,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::MovementData;
use common::allegiance::{events, words};
use common::*;
use gromnie_server_core::appearance::{CharacterSetup, setup_id_for};
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters;
use gromnie_server_core::npcs;
use gromnie_server_core::portals::{PortalRecord, temporary};
use gromnie_server_core::store::{AddCharacter, MemoryStore};

const USE: u32 = GameAction::InventoryUseEvent as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const ERROR: u32 = GameEvent::CommunicationWeenieError as u32;
const AUTONOMOUS_POSITION: u32 = GameAction::MovementAutonomousPosition as u32;
const JUMP: u32 = GameAction::MovementJump as u32;
/// This one takes no time.
const RECALL: u32 = GameAction::CharacterTeleToMarketplace as u32;
const LOADED: u32 = GameAction::CharacterLoginCompleteNotification as u32;
const EVENT: u32 = 0xF7B0;
const TELEPORT: u32 = 0xF751;
const POSITION: u32 = 0xF748;

const HOLTBURG: u32 = 0xA9B4_0019;
/// Where new characters arrive.
const START: [f32; 3] = [84.0, 7.1, 94.005];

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

/// The way into the Cave of Alabree, but this far east of where players start.
fn portal(east: f32) -> PortalRecord {
    let [cave, ..] = temporary();
    PortalRecord {
        cell: HOLTBURG,
        x: START[0] + east,
        y: START[1],
        z: START[2],
        ..cave
    }
}

fn server(portals: &[PortalRecord]) -> Server {
    let store = MemoryStore::new().with_portals(portals.to_vec());
    Server::with_store(Arc::new(store))
}

/// A player, and what's new for their client's numbers.
struct Traveler<'a> {
    server: &'a Server,
    player: Player,
    id: u32,
    sequence: u32,
    teleport: u16,
    cell: u32,
    origin: [f32; 3],
}

impl<'a> Traveler<'a> {
    async fn enter(server: &'a Server, name: &str, level: u32) -> (Self, Vec<Received>) {
        let id = server.add(name, name).await;
        Self::enter_as(server, name, id, level).await
    }

    async fn enter_as(
        server: &'a Server,
        account: &str,
        id: u32,
        level: u32,
    ) -> (Self, Vec<Received>) {
        let stats = CharacterStats {
            level,
            total_experience: 1, // Not a new one, who gets a level
            ..CharacterStats::new()
        };
        server.store.save_stats(id, &stats).await.unwrap();
        let mut player = server.log_in(account).await;
        let received = player.enter(id).await;
        let traveler = Self {
            server,
            player,
            id,
            sequence: 0,
            teleport: 0,
            cell: HOLTBURG,
            origin: START,
        };
        (traveler, received)
    }

    async fn act(&mut self, opcode: u32, data: &[u8]) -> Vec<Received> {
        self.sequence += 1;
        let head = words(&[self.sequence, opcode]);
        let received = self.player.send(message(0xF7B1, &[&head, data].concat()));
        let received = received.await;
        self.follow(&received);
        received
    }

    /// Its client is where the server put it.
    fn follow(&mut self, received: &[Received]) {
        if let Some((_, payload)) = received.iter().find(|(opcode, _)| *opcode == TELEPORT) {
            self.teleport = read::<EffectsPlayerTeleport>(payload).object_teleport_sequence;
            (self.cell, self.origin) = place(received);
        }
    }

    fn position(&self, airborne: bool) -> Vec<u8> {
        let mut data = words(&[self.cell]);
        let [x, y, z] = self.origin;
        let frame = [x, y, z, 1.0, 0.0, 0.0, 0.0];
        data.extend(frame.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1, 0, self.teleport, 0, u16::from(!airborne), 0];
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        data
    }

    /// Say that it's here, in meters from where players start, after so many
    /// seconds.
    async fn go(&mut self, seconds: u64, [x, y, z]: [f32; 3]) -> Vec<Received> {
        self.server.wait(seconds);
        self.origin = [START[0] + x, START[1] + y, START[2] + z];
        let data = self.position(false);
        self.act(AUTONOMOUS_POSITION, &data).await
    }

    /// Use the portal without walking there, from less than 5 m away.
    async fn use_portal(&mut self) -> Vec<Received> {
        let [cave, ..] = temporary();
        let received = self.act(USE, &words(&[cave.id])).await;
        if self.player.conn.wakes_in().is_none() {
            return received;
        }
        let received = self.player.wake().await;
        self.follow(&received);
        received
    }
}

/// Where the client is told that its character is.
fn place(received: &[Received]) -> (u32, [f32; 3]) {
    let last = received.iter().rfind(|(opcode, _)| *opcode == POSITION);
    let event: MovementPositionEvent = read(&last.unwrap().1);
    let frame = event.position.origin;
    let at = frame.location;
    (frame.landcell.0, [at.x, at.y, at.z])
}

fn teleports(received: &[Received]) -> usize {
    let opcodes = opcodes(received);
    opcodes.iter().filter(|opcode| **opcode == TELEPORT).count()
}

fn errors(received: &[Received]) -> Vec<WeenieError> {
    let errors = events(received, ERROR);
    let errors = errors.iter().map(|error| read(error));
    errors
        .map(|error: CommunicationWeenieError| error.type_)
        .collect()
}

fn is_done(received: &[Received]) -> bool {
    let done = events(received, USED);
    let done: Vec<ItemUseDone> = done.iter().map(|done| read(done)).collect();
    done.len() == 1 && done[0].failure_type == WeenieError::None
}

/// Where the Cave of Alabree's portal led in retail.
const CAVE: (u32, [f32; 3]) = (0x0162_01D1, [60.0, -10.0, 12.0]);

/// These are from the captures, up to the numbers of the messages that the object
/// already had, which are 18 bytes after its setup.
#[tokio::test]
async fn players_see_both_portals_as_retail_showed_them() {
    let retail = [
        "07307B7A11000000038001000C0C00000800000000003D0000000000000000000001B3A7E325EB42ECF1064360E5C54126EA2CBF0000000000000000C2C63C3F03000009D205000200000100000000000000010000000000AC1A0000300080000F0043617665206F6620416C616272656500000049136B10000001001400040020000000CDCCCCBD04000000",
        "1D20167011000000038001000C0C00000800000000003D000000000000000000EC016201AFB48C42A549B9BFF4FD3E41F30435BF0000000000000000F30435BF03000009B30100020000010000000000000001000000000050010000300080000700537572666163650000004A136B10000001001400040020000000CDCCCCBD04000000",
    ];
    let [cave, surface, ..] = temporary();
    let server = server(&[cave.clone(), surface.clone()]);
    let (mut ari, received) = Traveler::enter(&server, "Ari", 5).await;
    let objects = |received: &[Received]| -> Vec<Vec<u8>> {
        let ids = [cave.id, surface.id].map(u32::to_le_bytes);
        let objects = received.iter().filter(|(o, _)| *o == CREATE_OBJECT);
        let objects = objects.map(|(_, payload)| payload.clone());
        objects
            .filter(|o| ids.iter().any(|id| o.starts_with(id)))
            .collect()
    };
    assert_eq!(objects(&received).len(), 0, "both are far away");

    // Two landblocks to the west and one to the south, then to the portal.
    let mut received = Vec::new();
    for (block, x, y, z) in [
        (0xA9B4, 20.0, 7.0, 90.0),
        (0xA9B3, 20.0, 170.0, 80.0),
        (0xA8B3, 150.0, 170.0, 70.0),
        (0xA8B3, 90.0, 150.0, 60.0),
        (0xA8B3, 30.0, 150.0, 50.0),
        (0xA7B3, 170.0, 140.0, 30.0),
    ] {
        ari.server.wait(10);
        (ari.cell, ari.origin) = (block << 16 | 1, [x, y, z]);
        received.extend(ari.act(AUTONOMOUS_POSITION, &ari.position(false)).await);
    }
    let seen_cave = objects(&received);
    ari.cell = cave.cell;
    ari.origin = [120.0, 135.0, 24.8];
    ari.server.wait(10);
    ari.act(AUTONOMOUS_POSITION, &ari.position(false)).await;
    let received = ari.use_portal().await;
    let seen_surface = objects(&received);
    for (seen, retail) in [seen_cave, seen_surface].iter().zip(retail) {
        let retail = bytes(retail);
        let setup = retail.windows(4).position(|w| w[1..] == [0, 0, 9]).unwrap();
        let numbers = setup + 8..setup + 8 + 18;
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].len(), retail.len());
        assert_eq!(seen[0][..numbers.start], retail[..numbers.start]);
        assert_eq!(seen[0][numbers.end..], retail[numbers.end..]);
    }
}

#[tokio::test]
async fn examining_a_portal_shows_where_it_leads_and_for_whom() {
    let [cave, surface, ..] = temporary();
    let out = PortalRecord {
        id: surface.id,
        class: surface.class,
        description: surface.description.clone(),
        leads_to: surface.leads_to.clone(),
        min_level: surface.min_level,
        max_level: surface.max_level,
        ..portal(9.0)
    };
    let server = server(&[portal(8.0), out]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let bitmask = (PropertyInt::PortalBitmask, 1);
    let levels = [(PropertyInt::MinLevel, 1), (PropertyInt::MaxLevel, 20)];
    let about = "This is a good adventure for someone who is newly arrived in Dereth.";
    for (id, ints, strings) in [
        (
            cave.id,
            [&levels[..], std::slice::from_ref(&bitmask)].concat(),
            vec![
                (PropertyString::LongDesc, about),
                (
                    PropertyString::AppraisalPortalDestination,
                    "Cave of Alabree",
                ),
            ],
        ),
        (
            surface.id,
            vec![bitmask],
            vec![(
                PropertyString::AppraisalPortalDestination,
                "Surface (41.8N, 32.0E).",
            )],
        ),
    ] {
        let received = ari.act(EXAMINE, &words(&[id])).await;
        let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
        assert_eq!((info.object_id.0, info.flags, info.success), (id, 9, true));
        assert_eq!(
            info.int_properties.unwrap().table,
            ints.into_iter().collect()
        );
        let strings = strings.into_iter().map(|(key, text)| (key, text.into()));
        assert_eq!(info.string_properties.unwrap().table, strings.collect());
    }
}

#[tokio::test]
async fn using_a_portal_takes_the_player_to_its_destination() {
    let server = server(&[portal(4.0)]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let (mut bo, _) = Traveler::enter(&server, "Bo", 5).await;
    ari.act(LOADED, &[]).await;
    bo.act(LOADED, &[]).await;
    ari.player.pushed();
    let received = ari.use_portal().await;
    assert_eq!(teleports(&received), 1);
    assert_eq!(place(&received), CAVE);
    assert_eq!(errors(&received), [WeenieError::ITeleported]);
    assert!(is_done(&received));
    // Whoever stays sees them go.
    bo.player.pushed();
    server.wait(5);
    server.world.expire(server.now());
    let id = ari.id;
    let gone = bo.player.pushed();
    assert!(
        gone.iter()
            .any(|(o, p)| *o == DELETE_OBJECT && p.starts_with(&id.to_le_bytes()))
    );
    // They can walk around in there.
    server.wait(5);
    ari.origin[0] += 3.0;
    let received = ari.act(AUTONOMOUS_POSITION, &ari.position(false)).await;
    assert_eq!(place(&received), (CAVE.0, ari.origin));
}

/// In the captures, that's how it mostly was for those who stayed in sight.
#[tokio::test]
async fn others_hear_where_a_portal_leads_before_someone_is_hidden() {
    let near = [START[0], START[1] + 10.0, START[2]];
    let server = server(&[PortalRecord {
        to_cell: HOLTBURG,
        to_x: near[0],
        to_y: near[1],
        to_z: near[2],
        ..portal(4.0)
    }]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let (mut bo, _) = Traveler::enter(&server, "Bo", 5).await;
    ari.act(LOADED, &[]).await;
    bo.act(LOADED, &[]).await;
    bo.player.pushed();
    ari.use_portal().await;
    let seen = whereabouts(&bo.player.pushed(), ari.id);
    // Ari walked up to the portal first.
    let begins = Whereabouts::At(HOLTBURG, START, 0);
    let arrives = Whereabouts::At(HOLTBURG, near, 1);
    assert_eq!(seen, [begins, arrives, Whereabouts::Hidden(true)]);
    ari.act(LOADED, &[]).await;
    let seen = whereabouts(&bo.player.pushed(), ari.id);
    assert_eq!(seen, [Whereabouts::Hidden(false)]);
}

#[tokio::test]
async fn walking_into_a_portal_takes_the_player_there_without_a_message() {
    let server = server(&[portal(10.0)]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    // The spheres of both touch at 1.84 m.
    let received = ari.go(1, [8.1, 0.0, 0.0]).await;
    assert_eq!(teleports(&received), 0);
    let received = ari.go(1, [8.3, 0.0, 0.0]).await;
    assert_eq!(teleports(&received), 1);
    assert_eq!(place(&received), CAVE);
    assert_eq!(errors(&received), []);
    assert_eq!(events(&received, USED).len(), 0);
}

/// The client learns that it was teleported before it hears of what's there.
#[tokio::test]
async fn a_portal_on_the_way_to_an_npc_ends_the_walk() {
    let [greeter, ..] = npcs::temporary();
    let [_, back, ..] = temporary();
    let npc = npcs::NpcRecord {
        x: START[0] + 20.0,
        y: START[1],
        ..greeter
    };
    let store = MemoryStore::new()
        .with_portals(vec![portal(6.0), back])
        .with_npcs(vec![npc.clone()]);
    let server = Server::with_store(Arc::new(store));
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let received = ari.act(USE, &words(&[npc.id])).await;
    assert_eq!(opcodes(&received), [MOTION]);
    let received = ari.go(1, [6.0, 0.0, 0.0]).await;
    let first = |wanted: u32| opcodes(&received).iter().position(|it| *it == wanted);
    let teleport = first(TELEPORT).unwrap();
    assert!(first(CREATE_OBJECT).unwrap() > teleport, "the way back");
    assert!(is_done(&received));
    assert_eq!(ari.player.conn.wakes_in(), None);
}

/// The player stays, so the walk goes on.
#[tokio::test]
async fn a_portal_that_refuses_someone_does_not_end_their_walk() {
    let [greeter, ..] = npcs::temporary();
    let npc = npcs::NpcRecord {
        x: START[0] + 12.0,
        y: START[1],
        shop: None,
        emotes: Vec::new(),
        ..greeter
    };
    let strict = PortalRecord {
        min_level: 6,
        ..portal(6.0)
    };
    let store = MemoryStore::new()
        .with_portals(vec![strict])
        .with_npcs(vec![npc.clone()]);
    let server = Server::with_store(Arc::new(store));
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    ari.act(USE, &words(&[npc.id])).await;
    let received = ari.go(1, [6.0, 0.0, 0.0]).await;
    let refusal = [WeenieError::YouAreNotPowerfulEnoughToUsePortal];
    assert_eq!(errors(&received), refusal);
    assert!(!is_done(&received));
    assert!(!opcodes(&received).contains(&MOTION), "they go on");
    assert!(is_done(&ari.go(1, [9.0, 0.0, 0.0]).await));
}

/// The body of an Olthoi is wider than a human's.
#[tokio::test]
async fn a_portal_takes_those_whose_own_body_touches_it() {
    let server = server(&[portal(10.0)]);
    for (name, heritage_group, gets_in) in [("Ari", 1, false), ("Olt", 12, true)] {
        register(&*server.store, name).await;
        let setup = CharacterSetup {
            setup_id: setup_id_for(heritage_group, 1),
            heritage_group,
            gender: 1,
        };
        let added = server.store.add_character(name, name, setup, server.now());
        let Ok(AddCharacter::Added(id)) = added.await else {
            panic!("couldn't add {name}");
        };
        let mut traveler = Traveler::enter_as(&server, name, id, 5).await.0;
        // Their spheres touch at 1.84 and 1.94 m.
        let received = traveler.go(1, [8.12, 0.0, 0.0]).await;
        assert_eq!(teleports(&received), usize::from(gets_in), "{name}");
    }
}

/// With lag, there can be a long way between two reports.
#[tokio::test]
async fn running_through_a_portal_counts_even_if_no_report_is_from_inside() {
    let server = server(&[portal(10.0)]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    assert_eq!(teleports(&ari.go(2, [0.0, 5.0, 0.0]).await), 0);
    assert_eq!(teleports(&ari.go(2, [20.0, 5.0, 0.0]).await), 0, "past it");
    assert_eq!(teleports(&ari.go(2, [20.0, 0.0, 0.0]).await), 0);
    assert_eq!(teleports(&ari.go(2, [0.0, 0.0, 0.0]).await), 1);
}

#[tokio::test]
async fn jumping_over_a_portal_does_not_count_but_jumping_into_one_does() {
    for (up, through) in [(12.0f32, false), (3.0, true)] {
        let server = server(&[portal(10.0)]);
        let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
        // North is ahead, so it has to be sideways. The highest point is after
        // `up / 9.8` seconds, and should be above the portal.
        let east = 10.0 * 9.8 / up;
        let jump = [1.0f32, east.min(20.0), 0.0, up];
        let mut data: Vec<u8> = jump.into_iter().flat_map(f32::to_le_bytes).collect();
        let position = ari.position(false);
        data.extend(&position[..position.len() - 4]);
        assert_eq!(teleports(&ari.act(JUMP, &data).await), 0);
        let received = ari.go(3, [20.0, 0.0, 0.0]).await;
        assert_eq!(teleports(&received), usize::from(through), "{up} m/s up");
    }
}

#[tokio::test]
async fn a_portal_refuses_those_with_the_wrong_level() {
    for (level, reason) in [
        (1, None),
        (4, Some(WeenieError::YouAreNotPowerfulEnoughToUsePortal)),
        (5, None),
        (20, None),
        (21, Some(WeenieError::YouAreTooPowerfulToUsePortal)),
    ] {
        let strict = PortalRecord {
            min_level: if level == 1 { 0 } else { 5 },
            ..portal(4.0)
        };
        let server = server(&[strict]);
        let (mut ari, _) = Traveler::enter(&server, "Ari", level).await;
        let received = ari.use_portal().await;
        assert!(is_done(&received));
        assert_eq!(teleports(&received), usize::from(reason.is_none()));
        let Some(reason) = reason else { continue };
        let refusal = std::slice::from_ref(&reason);
        assert_eq!(errors(&received), refusal, "level {level}");
        // Walking in is no way around it. It's only said once.
        let received = ari.go(1, [4.0, 0.0, 0.0]).await;
        assert_eq!(teleports(&received), 0);
        assert_eq!(errors(&received), refusal);
        let received = ari.go(1, [4.5, 0.0, 0.0]).await;
        assert_eq!((teleports(&received), errors(&received)), (0, vec![]));
        // Until they come back.
        assert_eq!(errors(&ari.go(1, [0.0, 0.0, 0.0]).await), []);
        assert_eq!(errors(&ari.go(1, [4.0, 0.0, 0.0]).await), refusal);
    }
}

#[tokio::test]
async fn a_portal_without_a_maximum_takes_everyone() {
    let open = PortalRecord {
        min_level: 0,
        max_level: 0,
        ..portal(4.0)
    };
    let server = server(&[open]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 275).await;
    assert_eq!(teleports(&ari.use_portal().await), 1);
}

/// The numbers are those of all walks to a portal in the captures.
#[tokio::test]
async fn a_player_walks_into_a_portal_that_is_too_far_away() {
    let cave = portal(12.0);
    let server = server(std::slice::from_ref(&cave));
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let received = ari.act(USE, &words(&[cave.id])).await;
    assert_eq!(opcodes(&received), [MOTION]);
    let motion: MovementSetObjectMovement = read(&received[0].1);
    let MovementData::Type6(walk) = motion.movement_data else {
        panic!("{motion:?}");
    };
    assert_eq!(walk.target.0, cave.id);
    let how = walk.move_to_params;
    assert_eq!((how.bitmember, how.distance_to_object), (0x0041_EA4F, -0.1));
    assert_eq!((how.fail_distance, how.animation_speed), (f32::MAX, 1.0));

    let received = ari.go(1, [9.0, 0.0, 0.0]).await;
    assert!(!is_done(&received), "still on the way");
    let received = ari.go(1, [11.0, 0.0, 0.0]).await;
    assert_eq!(teleports(&received), 1);
    assert_eq!(errors(&received), [WeenieError::ITeleported]);
    assert!(is_done(&received));
    assert_eq!(ari.player.conn.wakes_in(), None);
}

/// They hear why once, though they touch it before they're as near as they should be.
#[tokio::test]
async fn a_portal_refuses_those_who_were_walked_there_once() {
    let strict = PortalRecord {
        min_level: 6,
        ..portal(12.0)
    };
    let server = server(&[strict]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    ari.act(USE, &words(&[portal(0.0).id])).await;
    let mut received = ari.go(1, [10.5, 0.0, 0.0]).await;
    received.extend(ari.go(1, [11.9, 0.0, 0.0]).await);
    let refusal = [
        WeenieError::YouAreNotPowerfulEnoughToUsePortal,
        WeenieError::ActionCancelled,
    ];
    assert_eq!(errors(&received), refusal);
    assert_eq!(events(&received, USED).len(), 1);
    assert_eq!(teleports(&received), 0);
}

/// The client never gets as near to a portal as it's told to go. So it circles around one
/// that refuses the character, until the server stops it.
#[tokio::test]
async fn a_portal_that_refuses_someone_stops_their_walk_to_it() {
    let strict = PortalRecord {
        min_level: 6,
        ..portal(12.0)
    };
    let server = server(&[strict]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let refusal = [
        WeenieError::YouAreNotPowerfulEnoughToUsePortal,
        WeenieError::ActionCancelled,
    ];
    // The second time, they're already touching it when they set out.
    for (from, to) in [(0.0, 10.5), (10.4, 11.9)] {
        ari.go(1, [from, 0.0, 0.0]).await;
        let received = ari.act(USE, &words(&[portal(0.0).id])).await;
        assert_eq!(opcodes(&received), [MOTION], "from {from}");
        let received = ari.go(1, [to, 0.0, 0.0]).await;
        assert_eq!(errors(&received), refusal, "from {from}");
        assert!(is_done(&received));
        // In retail, the reason came first, and then the character stopped.
        let mut received = received;
        received.retain(|(opcode, _)| [EVENT, MOTION].contains(opcode));
        assert_eq!(opcodes(&received), [EVENT, MOTION, EVENT, EVENT]);
        let motion: MovementSetObjectMovement = read(&received[1].1);
        let MovementData::Type0(motion) = motion.movement_data else {
            panic!("{motion:?}");
        };
        assert_eq!(motion.state.forward_command, None);
        assert_eq!(ari.player.conn.wakes_in(), None);
    }
}

#[tokio::test]
async fn a_portal_that_is_out_of_sight_does_nothing() {
    let [_, surface, ..] = temporary();
    let server = server(std::slice::from_ref(&surface));
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let received = ari.act(USE, &words(&[surface.id])).await;
    assert_eq!(received.len(), 1, "as if it didn't exist");
    assert!(is_done(&received));
}

#[tokio::test]
async fn giving_something_to_a_portal_or_dealing_with_it_does_not_use_it() {
    let id = portal(4.0).id;
    let item = 0x8000_0100;
    let give = words(&[id, item, 1]);
    for (action, data) in [
        (GameAction::InventoryGiveObjectRequest, give),
        (GameAction::VendorBuy, words(&[id, 1, 1, item, 0])),
        (GameAction::VendorSell, words(&[id, 1, 1, item])),
    ] {
        let server = server(&[portal(4.0)]);
        let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
        let received = ari.act(action as u32, &data).await;
        assert_eq!(teleports(&received), 0);
        // They're still there, and it doesn't make them wait.
        assert_eq!(teleports(&ari.use_portal().await), 1);
    }
}

/// Two portals that lead into each other, as a mistake or on purpose. In the
/// captures, portals refused players for about 10 seconds after the last one.
#[tokio::test]
async fn nobody_goes_back_and_forth_between_two_portals() {
    let there = PortalRecord {
        to_cell: HOLTBURG,
        to_x: START[0] + 60.0,
        to_y: START[1],
        to_z: START[2],
        ..portal(4.0)
    };
    let back = PortalRecord {
        id: there.id + 1,
        x: there.to_x,
        to_x: there.x,
        ..there.clone()
    };
    let server = server(&[there.clone(), back.clone()]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    assert_eq!(teleports(&ari.go(1, [4.0, 0.0, 0.0]).await), 1);
    assert_eq!(ari.origin[0], back.x, "inside of the other");
    // Standing or moving inside of it isn't entering it.
    let received = ari.go(1, [60.5, 0.0, 0.0]).await;
    assert_eq!((teleports(&received), errors(&received)), (0, vec![]));

    let too_soon = WeenieError::YouHaveBeenTeleportedTooRecently;
    let use_back = words(&[back.id]);
    server.wait(8);
    let received = ari.act(USE, &use_back).await;
    assert_eq!(teleports(&received), 0);
    assert_eq!(errors(&received), std::slice::from_ref(&too_soon));
    assert!(is_done(&received));
    server.wait(1);
    assert_eq!(teleports(&ari.act(USE, &use_back).await), 1);

    ari.go(1, [0.0, 0.0, 0.0]).await;
    let received = ari.go(1, [4.0, 0.0, 0.0]).await;
    assert_eq!(
        (teleports(&received), errors(&received)),
        (0, vec![too_soon])
    );
}

#[tokio::test]
async fn a_player_can_leave_the_cave_by_recall_but_not_by_logging_in_again() {
    let server = server(&[portal(4.0)]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    ari.use_portal().await;
    let received = ari.act(RECALL, &[]).await;
    assert_eq!(place(&received), (HOLTBURG, START));

    server.wait(10);
    assert_eq!(teleports(&ari.use_portal().await), 1);
    // The connection is lost in there, and another one takes over.
    let id = ari.id;
    let mut again = server.log_in("Ari").await;
    let received = again.enter(id).await;
    assert_eq!(place(&received), CAVE);
    assert!(entered(&received));
}

#[tokio::test]
async fn going_through_a_portal_ends_a_trade() {
    let server = server(&[portal(4.0)]);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let (mut bo, _) = Traveler::enter(&server, "Bo", 5).await;
    ari.player.pushed();
    let open = GameAction::TradeOpenTradeNegotiations as u32;
    let received = ari.act(open, &words(&[bo.id])).await;
    let opened = GameEvent::TradeRegisterTrade as u32;
    assert_eq!(events(&received, opened).len(), 1);
    bo.player.pushed();

    assert_eq!(teleports(&ari.use_portal().await), 1);
    server.world.expire(server.now());
    let closed = GameEvent::TradeCloseTrade as u32;
    assert_eq!(events(&ari.player.pushed(), closed).len(), 1);
    assert_eq!(events(&bo.player.pushed(), closed).len(), 1);
}

#[tokio::test]
async fn portals_that_make_no_sense_are_left_out() {
    let [npc, ..] = npcs::temporary();
    let [mut monster, ..] = monsters::temporary();
    monster.idles.clear();
    let bad = PortalRecord {
        id: portal(4.0).id + 1,
        to_cell: 0,
        ..portal(4.0)
    };
    // One that stands nowhere
    let unplaced = PortalRecord {
        id: 0,
        class: 77,
        ..bad.clone()
    };
    let taken = [npc.id, monster.id].map(|id| PortalRecord { id, ..portal(4.0) });
    let portals = [&[portal(4.0), bad.clone(), unplaced], &taken[..]].concat();
    let store = MemoryStore::new()
        .with_npcs(vec![npc])
        .with_monsters(vec![monster])
        .with_portals(portals);
    let server = Server::with_store(Arc::new(store));
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    for id in [bad.id, taken[0].id, taken[1].id] {
        let line = format!("UNUSABLE_PORTAL 0x{id:08X}");
        assert_eq!(ari.player.log().matches(&line).count(), 1, "{line}");
    }
    let line = "UNUSABLE_PORTAL of class 77";
    assert_eq!(ari.player.log().matches(line).count(), 1);
    assert_eq!(teleports(&ari.use_portal().await), 1);
}

/// They wait until it's clear which IDs are free.
#[tokio::test]
async fn players_can_enter_while_the_portals_cannot_be_loaded() {
    for failing in 0..3 {
        let mut store = FlakyStore::default();
        store.inner = MemoryStore::new().with_portals(vec![portal(4.0)]);
        let store = Arc::new(store);
        let failing = [
            &store.failing_npcs,
            &store.failing_monsters,
            &store.failing_portals,
        ][failing];
        let server = Server::with_store(store.clone());
        failing.store(true, Ordering::Relaxed);
        let (mut ari, received) = Traveler::enter(&server, "Ari", 5).await;
        assert!(entered(&received));
        assert_eq!(teleports(&ari.use_portal().await), 0);
        assert!(ari.player.log().contains("STORE_ERROR"));

        failing.store(false, Ordering::Relaxed);
        Traveler::enter(&server, "Bo", 5).await;
        let news = ari.player.pushed();
        assert!(
            news.iter()
                .any(|(o, p)| *o == CREATE_OBJECT && p.starts_with(&portal(4.0).id.to_le_bytes()))
        );
        assert_eq!(teleports(&ari.use_portal().await), 1);
    }
}

/// The first four numbers are ACE-World's, the others from the captures. 0x10 is for those that
/// can't be summoned, and 0x20 for those that nobody can tie or recall to. The client shows both.
#[tokio::test]
async fn examining_a_portal_shows_what_spells_cannot_do_with_it() {
    let near = |i: usize, portal: PortalRecord| PortalRecord {
        cell: HOLTBURG,
        x: START[0] + 8.0 + i as f32,
        y: START[1],
        z: START[2],
        ..portal
    };
    let portals = temporary().into_iter().enumerate();
    let portals: Vec<_> = portals.map(|(i, portal)| near(i, portal)).collect();
    let server = server(&portals);
    let (mut ari, _) = Traveler::enter(&server, "Ari", 5).await;
    let mut seen = Vec::new();
    for portal in &portals {
        let received = ari.act(EXAMINE, &words(&[portal.id])).await;
        let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
        seen.push(info.int_properties.unwrap().table[&PropertyInt::PortalBitmask]);
    }
    assert_eq!(seen, [1, 1, 17, 49, 1, 1, 49, 1]);
}
