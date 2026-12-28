//! Integration tests for the monsters and the door in the Cave of Alabree, where the
//! server knows a piece of open floor around each monster's home. Where they live and what
//! they're worth is from retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, CombatMode, Command, GameAction, S2CMessage};
use asheron_rs::messages::s2c::{
    ItemCreateObject, MovementPositionEvent, MovementSetObjectMovement,
};
use asheron_rs::types::MovementData;
use common::allegiance::words;
use common::items::{action, read};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures;
use gromnie_server_core::items::Position;
use gromnie_server_core::monsters::{MonsterRecord, all};
use gromnie_server_core::rooms::Rooms;
use gromnie_server_core::store::{MemoryStore, Played};

const CAVE: u16 = 0x0162;

const BLOOD_SHRETH: u32 = 4110;
const HUNTER_SHRETH: u32 = 4111;

/// The two rooms in the hall on the middle floor where a Blood Shreth goes to the east.
const WEST: u16 = 0x125;
const EAST: u16 = 0x12B;

/// The monsters of the cave, which stand still while they're calm. They hit weakly, so that
/// nobody dies by chance.
fn shreths() -> Vec<MonsterRecord> {
    let mut monsters = all();
    monsters.retain(|monster| monster.cell >> 16 == u32::from(CAVE));
    for monster in &mut monsters {
        monster.idles.clear();
        for attack in &mut monster.attacks {
            attack.damage = 1.0;
        }
    }
    monsters
}

/// The one that lives nearest to this place.
fn nearest(place: [f32; 3]) -> MonsterRecord {
    let far = |it: &MonsterRecord| {
        let [x, y, z] = place;
        (it.x - x).hypot(it.y - y).hypot(it.z - z)
    };
    let monsters = shreths().into_iter();
    let nearest = monsters.min_by(|one, other| far(one).total_cmp(&far(other)));
    nearest.expect("there are monsters in the cave")
}

struct Cave {
    server: Server,
}

impl Cave {
    fn with(monsters: Vec<MonsterRecord>) -> Self {
        Self::in_rooms(monsters, None)
    }

    fn in_rooms(monsters: Vec<MonsterRecord>, rooms: Option<Rooms>) -> Self {
        let store = MemoryStore::new()
            .with_monsters(monsters)
            .with_fixtures(fixtures::temporary());
        if let Some(rooms) = rooms {
            store.set_rooms([(CAVE, rooms)].into()).unwrap();
        }
        let server = Server::with_store(Arc::new(store));
        Self { server }
    }

    /// Enter the world in this room, with a client that has loaded it.
    async fn enter(&self, name: &str, room: u16, [x, y, z]: [f32; 3]) -> (Visitor<'_>, u32) {
        let id = self.server.add(name, name).await;
        let stats = CharacterStats {
            total_experience: 1, // Not a new one, who gets a level
            ..CharacterStats::new()
        };
        self.server.store.save_stats(id, &stats).await.unwrap();
        let place = format!("{} {x} {y} {z} 1 0", cell(room));
        let played = Played {
            place: Some(Position::from_text(&place).unwrap()),
            ..Played::for_seconds(0)
        };
        self.server.store.save_played(id, played).await.unwrap();
        let mut player = self.server.log_in(name).await;
        let mut received = player.enter(id).await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        received.extend(player.send(action(loaded, &[])).await);
        let visitor = Visitor {
            server: &self.server,
            player,
            sequence: 0,
            received,
        };
        (visitor, id)
    }
}

fn cell(room: u16) -> u32 {
    u32::from(CAVE) << 16 | u32::from(room)
}

struct Visitor<'a> {
    server: &'a Server,
    player: Player,
    sequence: u32,
    /// All that the client heard since it entered.
    received: Vec<Received>,
}

impl Visitor<'_> {
    async fn go(&mut self, room: u16, place: [f32; 3]) {
        self.sequence += 1;
        let position = GameAction::MovementAutonomousPosition as u32;
        let mut data = words(&[self.sequence, position, cell(room)]);
        let frame = place.into_iter().chain([1.0, 0.0, 0.0, 0.0]);
        data.extend(frame.flat_map(f32::to_le_bytes));
        data.extend([1, 0, 0, 0, 1, 0].into_iter().flat_map(u16::to_le_bytes));
        let received = self.player.send(message(0xF7B1, &data)).await;
        self.received.extend(received);
    }

    /// Let time pass, as a host does, which looks 5 times a second.
    fn pass(&mut self, seconds: u64) {
        for _ in 0..5 * seconds {
            self.server.wait_millis(200);
            self.server.world.expire(self.server.now());
            self.listen();
        }
    }

    fn listen(&mut self) {
        self.received.extend(self.player.pushed());
    }

    fn all<T: asheron_rs::readers::ACDataType>(&self, opcode: S2CMessage) -> Vec<T> {
        let opcode = opcode as u32;
        let messages = self.received.iter().filter(|(it, _)| *it == opcode);
        messages.map(|(_, payload)| read(payload)).collect()
    }

    /// The rooms and the places where the client was told that this monster is.
    fn places(&self, monster: u32) -> Vec<(u16, [f32; 3])> {
        let mut places: Vec<MovementPositionEvent> = self.all(S2CMessage::MovementPositionEvent);
        places.retain(|it| it.object_id.0 == monster);
        let place = |it: MovementPositionEvent| {
            let origin = it.position.origin;
            assert_eq!(origin.landcell.0 >> 16, u32::from(CAVE));
            let at = origin.location;
            (origin.landcell.0 as u16, [at.x, at.y, at.z])
        };
        places.into_iter().map(place).collect()
    }

    fn swings(&self, monster: u32) -> usize {
        let motions: Vec<MovementSetObjectMovement> =
            self.all(S2CMessage::MovementSetObjectMovement);
        let swings = motions.iter().filter(|it| {
            let has_command = matches!(&it.movement_data, MovementData::Type0(motion) if !motion.state.commands.is_empty());
            it.object_id.0 == monster && has_command
        });
        swings.count()
    }

    fn appeared(&self) -> Vec<ItemCreateObject> {
        self.all(S2CMessage::ItemCreateObject)
    }
}

#[test]
fn the_shreths_live_where_retail_had_them() {
    let count = |class| shreths().iter().filter(|it| it.class == class).count();
    assert_eq!([BLOOD_SHRETH, HUNTER_SHRETH].map(count), [17, 1]);
    let homes: BTreeSet<u32> = shreths().iter().map(|it| it.cell & 0xFFFF).collect();
    let rooms = [
        0x103, 0x105, 0x125, 0x133, 0x15C, 0x15F, 0x164, 0x17E, 0x18C, // the lower floors
        0x19C, 0x1BE, 0x1DB, 0x1E5, 0x1E9, 0x1F3,
    ];
    assert_eq!(homes, rooms.into());
}

/// It crosses from one room into the next one, which clients have to hear about.
#[tokio::test]
async fn a_shreth_runs_after_a_player_through_the_hall() {
    let shreth = nearest([8.0, -92.4, 6.0]);
    assert_eq!(shreth.cell, cell(WEST));
    let cave = Cave::with(vec![shreth.clone()]);
    let (mut ari, _) = cave.enter("ari", WEST, [14.0, -93.0, 6.0]).await;
    ari.pass(8);
    assert!(ari.swings(shreth.id) > 0);
    ari.go(EAST, [19.4, -93.0, 6.0]).await;
    ari.pass(8);
    let places = ari.places(shreth.id);
    for (room, [x, y, z]) in &places {
        let expected = if *x < 15.0 { WEST } else { EAST };
        assert_eq!(*room, expected, "{x} {y}");
        assert_eq!(*z, shreth.z);
    }
    let (room, _) = places.last().unwrap();
    assert_eq!(*room, EAST);
}

/// Whoever only sees the next room sees it come in, and hears it from then on.
#[tokio::test]
async fn players_in_the_next_room_see_a_shreth_once_it_comes_in() {
    let shreth = nearest([8.0, -92.4, 6.0]);
    let rooms = Rooms::new([(WEST, false, vec![EAST]), (EAST, false, vec![])]);
    let cave = Cave::in_rooms(vec![shreth.clone()], Some(rooms));
    let (mut bo, _) = cave.enter("bo", EAST, [19.9, -90.5, 6.0]).await;
    let (mut ari, _) = cave.enter("ari", WEST, [14.0, -93.0, 6.0]).await;
    let sees = |visitor: &Visitor| {
        let appeared = visitor.appeared();
        appeared.iter().any(|it| it.object_id.0 == shreth.id)
    };
    for _ in 0..8 {
        ari.pass(1);
        bo.listen();
    }
    assert!(ari.swings(shreth.id) > 0);
    assert!(!sees(&bo));
    assert_eq!(bo.swings(shreth.id), 0);

    ari.go(EAST, [19.4, -93.0, 6.0]).await;
    for _ in 0..8 {
        ari.pass(1);
        bo.listen();
    }
    assert!(sees(&bo));
    assert!(bo.swings(shreth.id) > 0);
}

/// All of them are closer than it notices players in the open, and the first one is close
/// enough to be hit.
#[tokio::test]
async fn a_shreth_leaves_those_alone_whom_walls_or_floors_keep_away() {
    for (home, room, place) in [
        // Behind the wall of its corridor
        ([29.2, -127.5, 6.0], 0x13D, [32.9, -127.5, 6.0]),
        // Around the corner
        ([64.9, -140.8, 6.0], 0x15D, [61.0, -135.3, 6.0]),
        // On the floor above
        ([90.0, -100.0, 6.0], 0x1F9, [91.0, -100.0, 12.0]),
    ] {
        let shreth = nearest(home);
        let cave = Cave::with(vec![shreth.clone()]);
        let (mut ari, _) = cave.enter("ari", room, place).await;
        ari.pass(10);
        assert_eq!(ari.places(shreth.id), [], "{home:?}");
        assert_eq!(ari.swings(shreth.id), 0, "{home:?}");
    }
}

/// In five captures, players opened it by using it, without a key.
#[tokio::test]
async fn a_player_opens_the_armory_door_and_meets_the_shreth_behind_it() {
    const DOOR: u32 = 0x7016_2012;
    let shreth = nearest([90.0, -160.0, 6.0]);
    let cave = Cave::with(vec![shreth.clone()]);
    let (mut ari, _) = cave.enter("ari", 0x18A, [90.0, -153.6, 6.0]).await;
    let mut names = ari.appeared().into_iter();
    let door = names.find(|it| it.object_id.0 == DOOR).unwrap();
    assert_eq!(door.weenie_description.name, "Armory Door");
    // It's closer than it notices players.
    ari.pass(10);
    assert_eq!(ari.swings(shreth.id), 0);

    let received = ari
        .player
        .send(action(GameAction::InventoryUseEvent, &[DOOR]));
    let received = received.await;
    ari.received.extend(received);
    let moves: Vec<MovementSetObjectMovement> = ari.all(S2CMessage::MovementSetObjectMovement);
    let moves = moves.iter().filter(|it| it.object_id.0 == DOOR);
    let poses: Vec<Option<Command>> = moves
        .map(|it| match &it.movement_data {
            MovementData::Type0(motion) => motion.state.forward_command.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(poses, [Some(Command::On)]);
    ari.go(0x18C, [90.0, -157.0, 6.0]).await;
    ari.pass(8);
    assert!(ari.swings(shreth.id) > 0);
}

/// They gave as much in the captures.
#[tokio::test]
async fn a_dead_shreth_gives_experience_and_comes_back() {
    for (class, experience) in [(BLOOD_SHRETH, 1000), (HUNTER_SHRETH, 2000)] {
        let mut shreth = shreths().into_iter().find(|it| it.class == class).unwrap();
        shreth.health = 1;
        shreth.melee_defense = 0;
        shreth.attacks.clear();
        let name = format!("Corpse of {}", shreth.name);
        let place = [shreth.x, shreth.y - 1.5, 0.0];
        let cave = Cave::with(vec![shreth.clone()]);
        let (mut ari, id) = cave.enter("ari", 0x105, place).await;
        let fight = [CombatMode::MELEE.bits()];
        let fight = action(GameAction::CombatChangeCombatMode, &fight);
        ari.player.send(fight).await;
        let attack = [shreth.id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
        let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
        ari.player.send(attack).await;
        let corpses = |ari: &Visitor| {
            let mut corpses = ari.appeared();
            corpses.retain(|it| it.weenie_description.name == name);
            corpses
        };
        for _ in 0..60 {
            ari.pass(1);
            if !corpses(&ari).is_empty() {
                break;
            }
        }
        let corpses = corpses(&ari);
        assert_eq!(corpses.len(), 1);
        let place = corpses[0].physics_description.position.as_ref().unwrap();
        assert_eq!(place.landcell.0, shreth.cell);
        ari.player.woken().await;
        let stats = cave.server.store.get_stats(id).await.unwrap().unwrap();
        assert_eq!(stats.total_experience, 1 + experience);

        // Most came back after one and a half to two and a half minutes.
        let returns = |ari: &Visitor| {
            let appeared = ari.appeared();
            appeared.iter().any(|it| it.object_id.0 == shreth.id)
        };
        ari.received.clear();
        ari.pass(90);
        assert!(!returns(&ari));
        ari.pass(60);
        assert!(returns(&ari));
    }
}
