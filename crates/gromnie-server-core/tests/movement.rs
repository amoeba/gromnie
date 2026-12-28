//! Integration tests for movement and for how far players see and hear:
//! several `Connection`s, driven with datagrams, that share one world.

use std::collections::HashMap;
use std::future::Future;
use std::io::Cursor;
use std::pin::pin;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

use asheron_rs::enums::{Command, MovementOption};
use asheron_rs::messages::s2c::MovementSetObjectMovement;
use asheron_rs::readers::{ACDataType, read_f32, read_string, read_u16, read_u32};
use asheron_rs::types::MovementData;
use gromnie_server_core::Connection;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_core::world::World;

const TALK: u32 = 0x15;
const EMOTE: u32 = 0x1DF;
const SOUL_EMOTE: u32 = 0x1E1;
const TELL_BY_ID: u32 = 0x32;
const TRAIN_ATTRIBUTE: u32 = 0x45;
const RAISE_SKILL: u32 = 0x46;
const LOGIN_COMPLETE: u32 = 0xA1;
const RECALL: u32 = 0x28D; // To the marketplace, which takes no time
const JUMP: u32 = 0xF61B;
const MOVE_TO_STATE: u32 = 0xF61C;
const AUTONOMOUS_POSITION: u32 = 0xF753;

const SPAWN_CELL: u32 = 0xA9B4_0019;
const SPAWN: [f32; 3] = [84.0, 7.1, 94.005];
const SPAWN_ROTATION: [f32; 4] = [0.9969, 0.0, 0.0, -0.0785];

// What the client sends for each key.
const WALK_FORWARD: u32 = 0x4500_0005;
const WALK_BACKWARDS: u32 = 0x4500_0006;
const TURN_RIGHT: u32 = 0x6500_000D;
const TURN_LEFT: u32 = 0x6500_000E;
const SIDESTEP_RIGHT: u32 = 0x6500_000F;
const SIDESTEP_LEFT: u32 = 0x6500_0010;
const NON_COMBAT: u32 = 0x8000_003D;

/// How fast new characters run, as a factor. They have 15 points in Run.
const NEW_RATE: f32 = 1.1919;

// ---------- datagram constructors ----------

fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = (s.len() as i16).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = 2u32.to_le_bytes().to_vec(); // sequence
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&[0; 8]); // checksum, id, time
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

fn login_request(account: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    for value in [100u32, 2, 0, 0] {
        body.extend_from_slice(&value.to_le_bytes()); // length, auth type, flags, sequence
    }
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&0u32.to_le_bytes()); // account to log in as
    body.extend_from_slice(&3u32.to_le_bytes());
    body.extend_from_slice(b"\x02pw\0"); // packed length + password + padding
    packet(0x0001_0000, &body)
}

fn message(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = 1u32.to_le_bytes().to_vec(); // fragment sequence
    body.extend_from_slice(&0u32.to_le_bytes()); // id
    body.extend_from_slice(&1u16.to_le_bytes()); // count
    body.extend_from_slice(&((20 + payload.len()) as u16).to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes()); // index
    body.extend_from_slice(&0xAu16.to_le_bytes()); // group
    body.extend_from_slice(&opcode.to_le_bytes());
    body.extend_from_slice(payload);
    packet(4, &body)
}

/// The keys that a player holds.
#[derive(Clone, Copy, Default)]
struct Keys {
    run: bool,
    forward: Option<u32>,
    sidestep: Option<u32>,
    turn: Option<u32>,
    turn_speed: Option<f32>,
}

const RUNNING: Keys = Keys {
    run: true,
    forward: Some(WALK_FORWARD),
    sidestep: None,
    turn: None,
    turn_speed: None,
};

/// The motion in a MoveToState, as the retail client sends it.
fn raw_motion(keys: Keys) -> Vec<u8> {
    let mut flags = 0x1 | 0x2;
    let mut fields = vec![1 + u32::from(keys.run), NON_COMBAT];
    for (flag, field) in [
        (0x4, keys.forward),
        (0x20, keys.sidestep),
        (0x100, keys.turn),
        (0x400, keys.turn_speed.map(f32::to_bits)),
    ] {
        if let Some(field) = field {
            flags |= flag;
            fields.push(field);
        }
    }
    fields.insert(0, flags);
    fields.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn position_bytes(cell: u32, origin: [f32; 3], rotation: [f32; 4]) -> Vec<u8> {
    let mut data = cell.to_le_bytes().to_vec();
    data.extend(
        origin
            .into_iter()
            .chain(rotation)
            .flat_map(f32::to_le_bytes),
    );
    data
}

// ---------- harness ----------

/// What a client is told about others and itself.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Appeared(u32, Place),
    Gone(u32),
    At(u32, Place),
    Moves(u32, Moves),
    Jumps(u32, [f32; 3]),
    /// The client has to wait for a new position.
    Teleport(u16),
    /// Something that someone said or did.
    Heard(u32, String),
    /// A tell from someone.
    Told(u32, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    cell: u32,
    origin: [f32; 3],
    rotation: [f32; 4],
    teleport: u16,
    force: u16,
}

/// How someone moves: commands and speeds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Moves {
    /// Each with its number.
    gestures: Vec<(Command, u16)>,
    forward: Option<(Command, f32)>,
    sidestep: Option<(Command, f32)>,
    turn: Option<(Command, f32)>,
    /// Whether they crouch for a jump.
    charging: bool,
}

/// Without rounding errors.
fn rounded(value: f32) -> f32 {
    (value * 1e4).round() / 1e4
}

/// The latest sequence numbers that a client has for each character:
/// position, movement and vector. It ignores messages that aren't newer.
#[derive(Default)]
struct Known(HashMap<u32, [u16; 3]>);

impl Known {
    fn update(&mut self, id: u32, which: usize, sequence: u16) {
        let known = &mut self.0.get_mut(&id).expect("a known character")[which];
        let ahead = sequence.wrapping_sub(*known);
        assert!((1..0x8000).contains(&ahead), "{sequence} after {known}");
        *known = sequence;
    }
}

fn read_messages(known: &mut Known, datagrams: Vec<Vec<u8>>) -> Vec<Seen> {
    let mut partial: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut seen = Vec::new();
    for datagram in datagrams {
        let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
        let mut rest = if flags & 4 == 0 { &[] } else { &datagram[20..] };
        while !rest.is_empty() {
            let u16_at = |at: usize| u16::from_le_bytes([rest[at], rest[at + 1]]);
            let sequence = u32::from_le_bytes(rest[..4].try_into().unwrap());
            let (count, size, index) = (u16_at(8), u16_at(10) as usize, u16_at(12));
            let data = partial.entry(sequence).or_default();
            data.extend_from_slice(&rest[16..size]);
            if index + 1 == count {
                seen.extend(read_message(known, &partial.remove(&sequence).unwrap()));
            }
            rest = &rest[size..];
        }
    }
    seen
}

fn read_message(known: &mut Known, message: &[u8]) -> Option<Seen> {
    let mut reader = Cursor::new(message);
    let opcode = read_u32(&mut reader).unwrap();
    let reader = &mut reader;
    let place = |reader: &mut Cursor<&[u8]>| Place {
        cell: read_u32(reader).unwrap(),
        origin: std::array::from_fn(|_| read_f32(reader).unwrap()),
        rotation: std::array::from_fn(|_| rounded(read_f32(reader).unwrap())),
        teleport: 0,
        force: 0,
    };
    let seen = match opcode {
        0xF745 => {
            let id = read_u32(reader).unwrap();
            reader.set_position(4 + 4 + 4 + 8); // Up to the position
            let mut place = place(reader);
            reader.set_position(reader.position() + 16); // Tables and setup
            let sequences: [u16; 9] = std::array::from_fn(|_| read_u16(reader).unwrap());
            (place.teleport, place.force) = (sequences[4], sequences[6]);
            known
                .0
                .insert(id, [sequences[0], sequences[1], sequences[3]]);
            return Some(Seen::Appeared(id, place));
        }
        0xF747 => {
            let id = read_u32(reader).unwrap();
            read_u32(reader).unwrap(); // instance
            known.0.remove(&id);
            Seen::Gone(id)
        }
        0xF748 => {
            let id = read_u32(reader).unwrap();
            assert_eq!(
                read_u32(reader).unwrap(),
                4,
                "grounded, with a whole rotation"
            );
            let mut place = place(reader);
            let sequences: [u16; 4] = std::array::from_fn(|_| read_u16(reader).unwrap());
            assert_eq!(sequences[0], 1, "instance");
            (place.teleport, place.force) = (sequences[2], sequences[3]);
            if sequences != [1, 0, 0, 0] {
                known.update(id, 0, sequences[1]); // Everything but the login
            }
            Seen::At(id, place)
        }
        0xF74C => {
            let event = MovementSetObjectMovement::read(reader).unwrap();
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not an interpreted motion");
            };
            assert_eq!(data.autonomous, 1);
            known.update(event.object_id.0, 1, data.object_movement_sequence);
            assert_eq!(data.stance as u16, 0x3D, "stance");
            let state = data.state;
            let gestures = state.commands.into_iter().map(|gesture| {
                assert_eq!(gesture.speed, 1.0);
                assert_eq!(gesture.packed_sequence >> 15, 1, "the player's doing");
                (gesture.command_id, gesture.packed_sequence & 0x7FFF)
            });
            let gestures = gestures.collect();
            assert_eq!(state.current_style, None);
            let motion = |command: Option<Command>, speed: Option<f32>| {
                command.map(|command| (command, rounded(speed.unwrap_or(1.0))))
            };
            Seen::Moves(
                event.object_id.0,
                Moves {
                    gestures,
                    forward: motion(state.forward_command, state.forward_speed),
                    sidestep: motion(state.sidestep_command, state.sidestep_speed),
                    turn: motion(state.turn_command, state.turn_speed),
                    charging: data.option_flags == MovementOption::StandingLongJump,
                },
            )
        }
        0xF74E => {
            let id = read_u32(reader).unwrap();
            let velocity = std::array::from_fn(|_| read_f32(reader).unwrap());
            let omega: [f32; 3] = std::array::from_fn(|_| read_f32(reader).unwrap());
            assert_eq!(omega, [0.0; 3]);
            assert_eq!(read_u16(reader).unwrap(), 1, "instance");
            known.update(id, 2, read_u16(reader).unwrap());
            Seen::Jumps(id, velocity)
        }
        0xF751 => {
            let teleport = read_u32(reader).unwrap();
            Seen::Teleport(teleport as u16)
        }
        0x2BB => {
            let text = read_string(reader).unwrap();
            read_string(reader).unwrap();
            return Some(Seen::Heard(read_u32(reader).unwrap(), text));
        }
        0xF7B0 => {
            let [_, _, event] = std::array::from_fn(|_| read_u32(reader).unwrap());
            if event != 0x2BD {
                return None;
            }
            let text = read_string(reader).unwrap();
            read_string(reader).unwrap();
            return Some(Seen::Told(read_u32(reader).unwrap(), text));
        }
        0x1E0 | 0x1E2 => {
            let id = read_u32(reader).unwrap();
            read_string(reader).unwrap();
            Seen::Heard(id, read_string(reader).unwrap())
        }
        _ => return None,
    };
    assert_eq!(reader.position(), message.len() as u64, "{seen:?}");
    Some(seen)
}

struct Server {
    store: Arc<dyn Store>,
    milliseconds: Arc<AtomicU64>,
    world: Arc<World>,
}

impl Server {
    fn new() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
            milliseconds: Arc::new(AtomicU64::new(1_700_000_000_000)),
            world: Arc::new(World::new()),
        }
    }

    fn now(&self) -> f64 {
        self.milliseconds.load(Ordering::Relaxed) as f64 / 1000.0
    }

    fn wait(&self, seconds: f64) {
        let milliseconds = (seconds * 1000.0) as u64;
        self.milliseconds.fetch_add(milliseconds, Ordering::Relaxed);
    }

    /// Enter the world as the account's only character. Returns what the
    /// client is told, too.
    async fn enter(&self, account: &str) -> (Player, Vec<Seen>) {
        let now = self.milliseconds.clone();
        let conn = Connection::new(
            move || now.load(Ordering::Relaxed) as f64 / 1000.0,
            |_| {},
            self.store.clone(),
        )
        .with_world(self.world.clone());
        let mut player = Player {
            conn,
            sealer: PacketSealer::default(),
            known: Known::default(),
            id: 0,
            sequence: 0,
            teleport: 0,
            force: 0,
            origin: SPAWN,
            rotation: SPAWN_ROTATION,
            confirmed: 0,
        };
        player.send(login_request(account)).await;
        let characters = self.store.list_characters(account).await.unwrap();
        player.id = match characters.first() {
            Some(character) => character.id,
            None => {
                let setup = CharacterSetup::default();
                match self.store.add_character(account, account, setup, 0.0).await {
                    Ok(AddCharacter::Added(id)) => id,
                    other => panic!("{other:?}"),
                }
            }
        };
        player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
        player.send(message(0xF7E6, &[])).await;
        player.send(message(0xF7C8, &[])).await;
        let data = [&player.id.to_le_bytes()[..], &string_bytes(account)].concat();
        let seen = player.send(message(0xF657, &data)).await;
        (player, seen)
    }

    /// Two players who stand next to each other.
    async fn two(&self) -> [Player; 2] {
        let mut first = self.enter("first").await.0;
        first.act(LOGIN_COMPLETE, &[]).await;
        let mut second = self.enter("second").await.0;
        second.act(LOGIN_COMPLETE, &[]).await;
        first.pushed();
        [first, second]
    }
}

struct Player {
    conn: Connection,
    sealer: PacketSealer,
    known: Known,
    id: u32,
    /// The number of the last game action.
    sequence: u32,
    /// The sequence numbers that the client was told last.
    teleport: u16,
    force: u16,
    /// From the corner of the landblock that players spawn in. It can be
    /// outside of it.
    origin: [f32; 3],
    rotation: [f32; 4],
    /// How many times the server said that the player is where the client
    /// says, without moving it.
    confirmed: usize,
}

impl Player {
    async fn send(&mut self, datagram: Vec<u8>) -> Vec<Seen> {
        let datagram = self.sealer.seal(&datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        read_messages(&mut self.known, replies)
    }

    /// Returns what the client is told, except for confirmations.
    async fn act(&mut self, opcode: u32, data: &[u8]) -> Vec<Seen> {
        self.sequence += 1;
        let mut payload = [self.sequence, opcode].map(u32::to_le_bytes).concat();
        payload.extend_from_slice(data);
        let mut seen = self.send(message(0xF7B1, &payload)).await;
        let before = seen.len();
        seen.retain(|seen| !self.is_confirmation(seen));
        self.confirmed += before - seen.len();
        seen
    }

    fn is_confirmation(&self, seen: &Seen) -> bool {
        let mut place = self.place();
        place.rotation = place.rotation.map(rounded);
        *seen == Seen::At(self.id, place)
    }

    fn pushed(&mut self) -> Vec<Seen> {
        // Otherwise tokio makes tests that never wait do that at some point.
        let next = tokio::task::unconstrained(self.conn.next_push());
        let next = pin!(next);
        match next.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(datagrams) => read_messages(&mut self.known, datagrams),
            Poll::Pending => Vec::new(),
        }
    }

    /// Where the client says that it is.
    fn position(&self) -> Vec<u8> {
        let [x, y, z] = self.origin;
        let block = |v: f32| (v / 192.0).floor();
        let (x_block, y_block) = (block(x), block(y));
        let (x, y) = (x - x_block * 192.0, y - y_block * 192.0);
        let cell = (((0xA9 as f32 + x_block) as u32) << 24)
            | (((0xB4 as f32 + y_block) as u32) << 16)
            | ((x / 24.0) as u32 * 8 + (y / 24.0) as u32 + 1);
        position_bytes(cell, [x, y, z], self.rotation)
    }

    fn stamps(&self, contact: Option<u8>) -> Vec<u8> {
        let stamps = [1, 0, self.teleport, self.force].map(u16::to_le_bytes);
        let mut data = stamps.concat();
        if let Some(contact) = contact {
            data.extend_from_slice(&[contact, 0, 0, 0]);
        }
        data
    }

    fn move_to_state(&self, keys: Keys) -> Vec<u8> {
        [raw_motion(keys), self.position(), self.stamps(Some(1))].concat()
    }

    async fn press(&mut self, keys: Keys) -> Vec<Seen> {
        let data = self.move_to_state(keys);
        self.act(MOVE_TO_STATE, &data).await
    }

    /// Say where the player is.
    async fn report(&mut self) -> Vec<Seen> {
        let data = [self.position(), self.stamps(Some(1))].concat();
        self.act(AUTONOMOUS_POSITION, &data).await
    }

    async fn jump(&mut self, extent: f32, velocity: [f32; 3]) -> Vec<Seen> {
        let mut data = extent.to_le_bytes().to_vec();
        data.extend(velocity.into_iter().flat_map(f32::to_le_bytes));
        data.extend(self.position());
        data.extend(self.stamps(None));
        self.act(JUMP, &data).await
    }

    /// Run this far east, as fast as players can in retail.
    async fn run(&mut self, server: &Server, meters: f32) {
        let mut left = meters;
        while left != 0.0 {
            let step = left.clamp(-12.5, 12.5);
            self.origin[0] += step;
            left -= step;
            server.wait(1.0);
            let seen = self.report().await;
            assert!(!seen.iter().any(|seen| self.is_me(seen)), "{seen:?}");
        }
    }

    fn is_me(&self, seen: &Seen) -> bool {
        matches!(seen, Seen::At(id, _) if *id == self.id)
    }

    async fn say(&mut self, text: &str) -> Vec<Seen> {
        self.act(TALK, &string_bytes(text)).await
    }

    /// Whether this player hears `speaker` talk.
    async fn hears(&mut self, speaker: &mut Player) -> bool {
        self.pushed();
        speaker.say("Hi").await;
        self.pushed() == [Seen::Heard(speaker.id, "Hi".into())]
    }

    /// The place that the server has to put this player in.
    fn place(&self) -> Place {
        let data = self.position();
        Place {
            cell: u32::from_le_bytes(data[..4].try_into().unwrap()),
            origin: std::array::from_fn(|i| {
                f32::from_le_bytes(data[4 + i * 4..][..4].try_into().unwrap())
            }),
            rotation: self.rotation,
            teleport: self.teleport,
            force: self.force,
        }
    }
}

// ---------- tests ----------

#[tokio::test]
async fn others_see_a_player_run_and_stop() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;

    assert_eq!(
        runner.press(RUNNING).await,
        [],
        "nothing new for the runner"
    );
    let forward = Some((Command::RunForward, NEW_RATE));
    let runs = Moves {
        forward,
        ..Moves::default()
    };
    let start = Seen::At(runner.id, runner.place());
    assert_eq!(watcher.pushed(), [start, Seen::Moves(runner.id, runs)]);

    server.wait(1.0);
    runner.origin = [88.0, 8.1, 95.5];
    runner.report().await;
    assert_eq!(watcher.pushed(), [Seen::At(runner.id, runner.place())]);

    runner.press(Keys::default()).await;
    let stops = Seen::Moves(runner.id, Moves::default());
    assert_eq!(watcher.pushed(), [stops]);
}

/// The retail client slows its character down from 10 m after the last position
/// that the server sent, and stops it after 50 m.
#[tokio::test]
async fn a_client_is_told_that_its_character_got_where_it_says() {
    let server = Server::new();
    let [mut runner, _other] = server.two().await;
    for step in 1..=40 {
        runner.run(&server, 12.5).await;
        assert_eq!(runner.confirmed, step);
    }
    // A client that keeps changing direction doesn't send other reports.
    for step in 41..=80 {
        server.wait(0.9);
        runner.origin[1] += 10.0;
        assert_eq!(runner.press(RUNNING).await, []);
        assert_eq!(runner.confirmed, step);
    }
    // Running into a wall counts as distance too.
    server.wait(10.0);
    runner.press(Keys::default()).await;
    assert_eq!(runner.confirmed, 81);
}

#[tokio::test]
async fn a_client_that_was_pulled_back_can_go_on() {
    let server = Server::new();
    let [mut runner, _other] = server.two().await;
    runner.origin[0] += 1000.0;
    runner.report().await;
    assert_eq!(runner.confirmed, 0, "it isn't there");
    // It answers from where it was put.
    runner.force = 1;
    runner.origin = SPAWN;
    assert_eq!(runner.report().await, []);
    assert_eq!(runner.confirmed, 1);
}

#[tokio::test]
async fn a_flood_of_reports_gets_few_answers() {
    let server = Server::new();
    let [mut spammer, _other] = server.two().await;
    for _ in 0..500 {
        spammer.press(RUNNING).await;
        spammer.report().await;
    }
    assert!((1..=10).contains(&spammer.confirmed));

    // A second is enough to get answers again.
    server.wait(1.0);
    spammer.confirmed = 0;
    spammer.report().await;
    assert_eq!(spammer.confirmed, 1);

    // This client accepts every correction before it gets it.
    server.wait(10.0);
    spammer.origin[0] += 1000.0;
    let mut answers = 0;
    for _ in 0..1000 {
        answers += spammer.report().await.len();
        spammer.force += 1;
    }
    assert!((1..=10).contains(&answers), "{answers}");
}

#[tokio::test]
async fn others_see_which_way_a_player_moves() {
    let server = Server::new();
    let [mut mover, mut watcher] = server.two().await;
    for (keys, expected) in [
        (
            Keys {
                forward: Some(WALK_FORWARD),
                turn: Some(TURN_RIGHT),
                ..Keys::default()
            },
            Moves {
                forward: Some((Command::WalkForward, 1.0)),
                turn: Some((Command::TurnRight, 1.0)),
                ..Moves::default()
            },
        ),
        (
            Keys {
                forward: Some(WALK_BACKWARDS),
                turn: Some(TURN_LEFT),
                run: true,
                ..Keys::default()
            },
            Moves {
                forward: Some((Command::WalkForward, -0.7747)),
                turn: Some((Command::TurnRight, -1.5)),
                ..Moves::default()
            },
        ),
        (
            Keys {
                forward: Some(WALK_BACKWARDS),
                ..Keys::default()
            },
            Moves {
                forward: Some((Command::WalkForward, -0.65)),
                ..Moves::default()
            },
        ),
        (
            Keys {
                sidestep: Some(SIDESTEP_LEFT),
                run: true,
                ..Keys::default()
            },
            Moves {
                sidestep: Some((Command::SideStepRight, -1.4874)),
                ..Moves::default()
            },
        ),
        (
            Keys {
                sidestep: Some(SIDESTEP_RIGHT),
                ..Keys::default()
            },
            Moves {
                sidestep: Some((Command::SideStepRight, 1.248)),
                ..Moves::default()
            },
        ),
        (
            Keys {
                sidestep: Some(SIDESTEP_LEFT),
                ..Keys::default()
            },
            Moves {
                sidestep: Some((Command::SideStepRight, -1.248)),
                ..Moves::default()
            },
        ),
    ] {
        watcher.pushed();
        mover.press(keys).await;
        let seen = watcher.pushed();
        assert_eq!(seen.last(), Some(&Seen::Moves(mover.id, expected)));
    }
}

/// How `runner` runs, sidesteps and walks backwards, as `watcher` sees it.
async fn speeds(runner: &mut Player, watcher: &mut Player) -> [f32; 3] {
    let run = Keys {
        run: true,
        ..Keys::default()
    };
    let mut speeds = [0.0; 3];
    for (speed, keys) in speeds.iter_mut().zip([
        RUNNING,
        Keys {
            sidestep: Some(SIDESTEP_RIGHT),
            ..run
        },
        Keys {
            forward: Some(WALK_BACKWARDS),
            ..run
        },
    ]) {
        runner.press(keys).await;
        let seen = watcher.pushed();
        let Some(Seen::Moves(_, moves)) = seen.last().cloned() else {
            panic!("{seen:?}");
        };
        *speed = moves.forward.or(moves.sidestep).unwrap().1;
    }
    speeds
}

#[tokio::test]
async fn better_runners_are_seen_to_run_faster() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;
    assert_eq!(
        speeds(&mut runner, &mut watcher).await,
        [NEW_RATE, 1.4874, -0.7747]
    );
    drop(runner);
    let characters = server.store.list_characters("first").await.unwrap();
    let id = characters[0].id;
    let mut stats = server.store.get_stats(id).await.unwrap().unwrap();
    stats.attributes[2].innate = 925; // Quickness
    server.store.save_stats(id, &stats).await.unwrap();

    let (mut runner, _) = server.enter("first").await;
    watcher.pushed();
    // Sidesteps have a limit.
    assert_eq!(
        speeds(&mut runner, &mut watcher).await,
        [3.2633, 3.0, -2.1211]
    );
}

#[tokio::test]
async fn training_makes_the_next_run_faster() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;
    let runs = |id, speed| {
        let forward = Some((Command::RunForward, speed));
        Seen::Moves(
            id,
            Moves {
                forward,
                ..Moves::default()
            },
        )
    };
    let words = |values: [u32; 2]| values.map(u32::to_le_bytes).concat();
    runner.press(RUNNING).await;
    watcher.pushed();

    // One point of Quickness, while running
    runner.act(TRAIN_ATTRIBUTE, &words([3, 110])).await;
    assert_eq!(watcher.pushed(), [], "a run goes on as it was");
    let (mut third, seen) = server.enter("third").await;
    let old = runs(runner.id, NEW_RATE);
    assert!(seen.contains(&old), "the same for newcomers: {seen:?}");
    watcher.pushed();
    runner.press(RUNNING).await;
    let new = runs(runner.id, 1.2037);
    assert_eq!(watcher.pushed(), slice::from_ref(&new));
    assert_eq!(third.pushed(), [new]);

    // One rank of Run
    runner.act(RAISE_SKILL, &words([24, 178])).await;
    runner.press(RUNNING).await;
    assert_eq!(watcher.pushed(), [runs(runner.id, 1.2154)]);
}

#[tokio::test]
async fn new_arrivals_see_players_where_they_are() {
    let server = Server::new();
    let [mut runner, _other] = server.two().await;
    runner.run(&server, 25.0).await;
    runner.press(RUNNING).await;

    let (_, seen) = server.enter("third").await;
    let appeared = Seen::Appeared(runner.id, runner.place());
    let at = seen.iter().position(|seen| *seen == appeared);
    let at = at.unwrap_or_else(|| panic!("{seen:?}"));
    let forward = Some((Command::RunForward, NEW_RATE));
    let runs = Moves {
        forward,
        ..Moves::default()
    };
    assert_eq!(seen[at + 1], Seen::Moves(runner.id, runs));
}

#[tokio::test]
async fn others_see_a_player_who_comes_back_where_they_were() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;
    runner.run(&server, 25.0).await;
    let there = runner.origin;
    drop(runner);
    watcher.pushed();
    let (runner, _) = server.enter("first").await;
    let seen = watcher.pushed();
    let [Seen::Appeared(id, place)] = seen[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(
        (id, place.cell, place.origin),
        (runner.id, SPAWN_CELL + 8, there)
    );
}

#[tokio::test]
async fn distant_players_are_out_of_sight() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;
    runner.run(&server, 250.0).await;
    assert_eq!(watcher.pushed(), [Seen::Gone(runner.id)]);

    runner.run(&server, 12.5).await;
    runner.press(RUNNING).await;
    runner.jump(1.0, [0.0, 0.0, 10.0]).await;
    assert_eq!(watcher.pushed(), [], "nothing about someone far away");
    let (_, seen) = server.enter("third").await;
    let about_runner = |seen: &Seen| matches!(seen, Seen::Appeared(id, _) if *id == runner.id);
    assert!(!seen.iter().any(about_runner), "{seen:?}");
    let _ = watcher.pushed();

    runner.press(Keys::default()).await;
    runner.run(&server, -100.0).await;
    assert_eq!(
        watcher.pushed(),
        [Seen::Appeared(runner.id, runner.place())]
    );
}

#[tokio::test]
async fn a_runner_loses_and_finds_others() {
    let server = Server::new();
    let [mut runner, other] = server.two().await;
    let mut seen = Vec::new();
    for step in [70.0, 70.0, 70.0, 70.0, -70.0, -70.0] {
        server.wait(5.0);
        runner.origin[0] += step;
        seen.extend(runner.report().await);
    }
    assert!(
        matches!(seen[..], [Seen::Gone(gone), Seen::Appeared(back, _)] if [gone, back] == [other.id; 2]),
        "{seen:?}"
    );
}

#[tokio::test]
async fn local_chat_reaches_96_meters() {
    let server = Server::new();
    let [mut speaker, mut listener] = server.two().await;
    speaker.run(&server, 95.0).await;
    assert!(listener.hears(&mut speaker).await);
    assert!(speaker.hears(&mut listener).await);

    speaker.run(&server, 2.0).await;
    assert!(!listener.hears(&mut speaker).await);
    assert!(!speaker.hears(&mut listener).await);
    for action in [EMOTE, SOUL_EMOTE] {
        let heard = speaker.act(action, &string_bytes("waves")).await;
        assert_eq!(heard, [Seen::Heard(speaker.id, "waves".into())]);
        assert_eq!(listener.pushed(), []);
    }
}

#[tokio::test]
async fn tells_by_id_reach_any_distance() {
    let server = Server::new();
    let [mut speaker, mut listener] = server.two().await;
    speaker.run(&server, 250.0).await;
    listener.pushed();
    let tell = [&string_bytes("Hi")[..], &listener.id.to_le_bytes()].concat();
    speaker.act(TELL_BY_ID, &tell).await;
    assert_eq!(listener.pushed(), [Seen::Told(speaker.id, "Hi".into())]);
}

#[tokio::test]
async fn jumps_are_seen_with_a_plausible_speed() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    let half = std::f32::consts::FRAC_1_SQRT_2;
    jumper.rotation = [half, 0.0, 0.0, half]; // A quarter turn to the left
    let jumps = |seen: Vec<Seen>| {
        let jumps = seen.into_iter().filter_map(|seen| match seen {
            Seen::Jumps(_, velocity) => Some(velocity.map(|v| (v * 100.0).round() / 100.0)),
            _ => None,
        });
        jumps.collect::<Vec<[f32; 3]>>()
    };
    jumper.jump(0.5, [0.0, 11.0, 5.0]).await;
    assert_eq!(jumps(watcher.pushed()), [[-11.0, 0.0, 5.0]]);

    server.wait(5.0);
    jumper.jump(1.0, [0.0, 1e9, 1e9]).await;
    assert_eq!(jumps(watcher.pushed()), [[-20.0, 0.0, 21.0]]);

    for (extent, velocity) in [
        (f32::NAN, [0.0, 0.0, 5.0]),
        (2.0, [0.0, 0.0, 5.0]),
        (-1.0, [0.0, 0.0, 5.0]),
        (1.0, [f32::NAN, 0.0, 5.0]),
        (1.0, [0.0, f32::INFINITY, 5.0]),
        (1.0, [0.0, 0.0, f32::NEG_INFINITY]),
        (1.0, [0.0, 0.0, -50.0]),
    ] {
        server.wait(5.0);
        jumper.jump(extent, velocity).await;
        assert_eq!(
            jumps(watcher.pushed()),
            [[0.0; 3]; 0],
            "{extent} {velocity:?}"
        );
    }

    server.wait(5.0);
    let mut seen = 0;
    for _ in 0..50 {
        jumper.jump(1.0, [0.0, 0.0, 5.0]).await;
        seen += jumps(watcher.pushed()).len();
    }
    assert!((1..=5).contains(&seen), "{seen} jumps at once");
}

#[tokio::test]
async fn landing_puts_a_jumper_back_on_the_ground_and_on_their_way() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.press(RUNNING).await;
    server.wait(5.0);
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    watcher.pushed();

    // The client reports keys that were pressed in the air.
    jumper.origin[2] += 5.0;
    server.wait(0.5);
    let position = [jumper.position(), jumper.stamps(Some(0))].concat();
    let data = [raw_motion(RUNNING), position].concat();
    jumper.act(MOVE_TO_STATE, &data).await;
    let at = |seen: &Seen| matches!(seen, Seen::At(..));
    assert!(!watcher.pushed().iter().any(at));
    let (mut newcomer, seen) = server.enter("third").await;
    assert!(seen.contains(&Seen::Appeared(jumper.id, jumper.place())));

    // Landing in the same place
    jumper.origin = SPAWN;
    server.wait(0.5);
    jumper.report().await;
    let landed = Seen::At(jumper.id, jumper.place());
    let runs = Moves {
        forward: Some((Command::RunForward, NEW_RATE)),
        ..Moves::default()
    };
    let runs = Seen::Moves(jumper.id, runs);
    assert_eq!(newcomer.pushed(), [landed.clone(), runs.clone()]);
    assert_eq!(watcher.pushed()[..2], [landed, runs]);
}

#[tokio::test]
async fn others_see_a_player_charge_a_jump() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    let charge = async |jumper: &mut Player| {
        let position = [jumper.position(), jumper.stamps(Some(3))].concat();
        let data = [raw_motion(Keys::default()), position].concat();
        jumper.act(MOVE_TO_STATE, &data).await;
    };
    let charging = Moves {
        charging: true,
        ..Moves::default()
    };
    let charges = Seen::Moves(jumper.id, charging);
    let stops = Seen::Moves(jumper.id, Moves::default());
    let velocity = [0.0, 0.0, 10.0];
    // As many jumps as are allowed at once, and one that's refused
    for _ in 0..4 {
        charge(&mut jumper).await;
        assert!(watcher.pushed().contains(&charges));
        jumper.jump(1.0, velocity).await;
        let jumps = Seen::Jumps(jumper.id, velocity);
        assert_eq!(watcher.pushed(), [stops.clone(), jumps]);
    }
    charge(&mut jumper).await;
    assert!(watcher.pushed().contains(&charges));
    jumper.jump(1.0, velocity).await;
    assert_eq!(watcher.pushed(), [stops]);
}

#[tokio::test]
async fn new_arrivals_see_a_jump_that_just_started() {
    let server = Server::new();
    let [mut jumper, _other] = server.two().await;
    jumper.press(RUNNING).await;
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    let stops = Seen::Moves(jumper.id, Moves::default());
    let jumps = Seen::Jumps(jumper.id, [0.0, 0.0, 10.0]);
    let appeared = Seen::Appeared(jumper.id, jumper.place());
    let from_jumper = |seen: Vec<Seen>| {
        let start = seen.iter().position(|seen| *seen == appeared).unwrap();
        seen[start + 1..].to_vec()
    };
    let (_, seen) = server.enter("third").await;
    assert_eq!(from_jumper(seen)[..2], [stops.clone(), jumps.clone()]);

    // Pressing another key before the character has moved
    server.wait(0.3);
    let turning = Keys {
        turn: Some(TURN_RIGHT),
        ..Keys::default()
    };
    let position = [jumper.position(), jumper.stamps(Some(0))].concat();
    let data = [raw_motion(turning), position].concat();
    jumper.act(MOVE_TO_STATE, &data).await;
    let (_, seen) = server.enter("fourth").await;
    let turns = Moves {
        turn: Some((Command::TurnRight, 1.0)),
        ..Moves::default()
    };
    assert_eq!(
        from_jumper(seen)[..3],
        [stops, jumps, Seen::Moves(jumper.id, turns)]
    );
}

#[tokio::test]
async fn keys_pressed_right_after_a_jump_are_told_once_it_left_the_ground() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    watcher.pushed();
    server.wait(0.1);
    let position = [jumper.position(), jumper.stamps(Some(0))].concat();
    let data = [raw_motion(RUNNING), position].concat();
    jumper.act(MOVE_TO_STATE, &data).await;
    assert_eq!(watcher.pushed(), [], "it would spoil the jump");
    server.wait(0.1);
    server.world.expire(server.now());
    let runs = Moves {
        forward: Some((Command::RunForward, NEW_RATE)),
        ..Moves::default()
    };
    assert_eq!(watcher.pushed(), [Seen::Moves(jumper.id, runs)]);

    // Letting go of them again is news, but not for someone who only hears
    // about the jump now.
    let position = [jumper.position(), jumper.stamps(Some(0))].concat();
    let data = [raw_motion(Keys::default()), position].concat();
    jumper.act(MOVE_TO_STATE, &data).await;
    let stops = Seen::Moves(jumper.id, Moves::default());
    assert_eq!(watcher.pushed(), slice::from_ref(&stops));
    let (mut newcomer, seen) = server.enter("third").await;
    let times = seen.iter().filter(|seen| **seen == stops).count();
    assert_eq!(times, 1, "{seen:?}");
    server.enter("fourth").await;
    assert!(!newcomer.pushed().contains(&stops), "it's not new");
}

#[tokio::test]
async fn running_on_is_not_told_together_with_the_jump() {
    let server = Server::new();
    let [mut jumper, mut behind] = server.two().await;
    jumper.press(RUNNING).await;
    behind.pushed();
    jumper.jump(1.0, [0.0, 5.0, 10.0]).await;
    server.wait(0.3);
    server.world.expire(server.now());

    let about_jumper = |seen: Vec<Seen>| {
        let about = |seen: &Seen| match seen {
            Seen::Moves(id, moves) if *id == jumper.id => Some(moves.forward.is_some()),
            Seen::Jumps(id, _) if *id == jumper.id => Some(false),
            _ => None,
        };
        seen.iter().filter_map(about).collect::<Vec<bool>>()
    };
    let (mut newcomer, seen) = server.enter("third").await;
    assert_eq!(about_jumper(seen), [false, false], "stops and jumps");
    assert_eq!(about_jumper(behind.pushed()), [false, false]);

    // It comes with the next news.
    server.enter("fourth").await;
    assert_eq!(about_jumper(newcomer.pushed()), [true]);
    assert_eq!(about_jumper(behind.pushed()), [true]);
}

#[tokio::test]
async fn new_arrivals_see_a_jump_of_someone_who_turned_since() {
    let server = Server::new();
    let [mut jumper, _other] = server.two().await;
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    jumper.rotation = [1.0, 0.0, 0.0, 0.0];
    let data = [jumper.position(), jumper.stamps(Some(0))].concat();
    jumper.act(AUTONOMOUS_POSITION, &data).await;
    let (_, seen) = server.enter("third").await;
    assert!(seen.contains(&Seen::Appeared(jumper.id, jumper.place())));
    let jumps = Seen::Jumps(jumper.id, [0.0, 0.0, 10.0]);
    assert!(seen.contains(&jumps), "{seen:?}");
}

#[tokio::test]
async fn a_running_jump_goes_on_from_where_others_see_the_runner() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.press(RUNNING).await;
    watcher.pushed();
    server.wait(0.5);
    jumper.origin[0] += 2.0;
    jumper.jump(1.0, [0.0, 5.0, 10.0]).await;
    // Clients would go back to the takeoff after landing.
    let stops = Seen::Moves(jumper.id, Moves::default());
    let seen = watcher.pushed();
    assert!(
        matches!(&seen[..], [first, Seen::Jumps(..)] if *first == stops),
        "{seen:?}"
    );

    // The client doesn't say that it still runs, or that it landed, for up to
    // a second.
    server.world.expire(server.now());
    assert_eq!(watcher.pushed(), [], "it would spoil the jump");
    server.wait(0.2);
    server.world.expire(server.now());
    let forward = Some((Command::RunForward, NEW_RATE));
    let runs = Moves {
        forward,
        ..Moves::default()
    };
    let runs = Seen::Moves(jumper.id, runs);
    assert_eq!(watcher.pushed(), slice::from_ref(&runs));
    server.wait(0.2);
    server.world.expire(server.now());
    assert_eq!(watcher.pushed(), [], "only once");

    server.wait(2.0);
    jumper.origin[0] += 10.0;
    jumper.report().await;
    let landed = Seen::At(jumper.id, jumper.place());
    assert_eq!(watcher.pushed(), [landed, runs]);
}

#[tokio::test]
async fn a_watcher_who_is_behind_sees_a_jump_and_not_what_was_before() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.origin[0] += 2.0;
    jumper.report().await;
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    server.wait(0.2);
    jumper.origin[0] += 3.0;
    let data = [jumper.position(), jumper.stamps(Some(0))].concat();
    jumper.act(AUTONOMOUS_POSITION, &data).await;
    let stops = Seen::Moves(jumper.id, Moves::default());
    let jumps = Seen::Jumps(jumper.id, [0.0, 0.0, 10.0]);
    assert_eq!(watcher.pushed(), [stops, jumps]);

    jumper.report().await;
    let landed = Seen::At(jumper.id, jumper.place());
    assert_eq!(watcher.pushed()[0], landed);
}

#[tokio::test]
async fn others_see_a_jump_right_after_a_recall_from_the_new_place() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.run(&server, 50.0).await;
    watcher.pushed();
    jumper.act(RECALL, &[]).await;
    jumper.teleport = 1;
    jumper.origin = SPAWN;
    jumper.jump(1.0, [0.0, 0.0, 10.0]).await;
    let arrived = Seen::At(jumper.id, jumper.place());
    let stops = Seen::Moves(jumper.id, Moves::default());
    let jumps = Seen::Jumps(jumper.id, [0.0, 0.0, 10.0]);
    assert_eq!(watcher.pushed(), [arrived, stops, jumps]);
}

#[tokio::test]
async fn someone_who_only_jumps_is_not_hidden_for_long() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    let mut told = Vec::new();
    for second in 0..10 {
        jumper.origin[0] += 5.0;
        jumper.jump(1.0, [0.0, 5.0, 5.0]).await;
        let takeoff = Seen::At(jumper.id, jumper.place());
        let seen = watcher.pushed();
        if seen.contains(&takeoff) {
            told.push(second);
        }
        server.wait(1.0);
    }
    assert_eq!(told, [5]);
}

#[tokio::test]
async fn someone_who_lands_and_jumps_again_at_once_is_not_hidden() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    let mut told = Vec::new();
    for second in 0..4 {
        jumper.origin[0] += 5.0;
        // Others can only look after both.
        jumper.report().await;
        jumper.jump(1.0, [0.0, 5.0, 5.0]).await;
        let landing = Seen::At(jumper.id, jumper.place());
        if watcher.pushed().contains(&landing) {
            told.push(second);
        }
        server.wait(1.0);
    }
    assert_eq!(told, [1, 2, 3], "every landing");
}

#[tokio::test]
async fn the_highest_jump_is_not_interrupted() {
    let server = Server::new();
    let [mut jumper, mut watcher] = server.two().await;
    jumper.jump(1.0, [0.0, 0.0, 21.0]).await;
    watcher.pushed();
    for height in [15.0, 21.0, 17.0, 4.0] {
        server.wait(1.0);
        jumper.origin[2] = SPAWN[2] + height;
        let data = [jumper.position(), jumper.stamps(Some(0))].concat();
        jumper.act(AUTONOMOUS_POSITION, &data).await;
        assert_eq!(watcher.pushed(), [], "{height}");
    }
    server.wait(0.3);
    jumper.origin = SPAWN;
    jumper.report().await;
    assert!(
        watcher
            .pushed()
            .contains(&Seen::At(jumper.id, jumper.place()))
    );
}

#[tokio::test]
async fn a_recall_moves_the_player_to_the_spawn_point() {
    let server = Server::new();
    let [mut runner, mut watcher] = server.two().await;
    for teleport in 1..=2 {
        runner.origin = [SPAWN[0] + 50.0, SPAWN[1], SPAWN[2]];
        server.wait(10.0);
        runner.report().await;
        watcher.pushed();

        let seen = runner.act(RECALL, &[]).await;
        let [Seen::Teleport(announced), Seen::At(id, place)] = seen[..] else {
            panic!("{seen:?}");
        };
        assert_eq!(
            (announced, place.teleport, id),
            (teleport, teleport, runner.id)
        );
        assert_eq!((place.cell, place.origin), (SPAWN_CELL, SPAWN));
        assert_eq!(watcher.pushed()[0], Seen::At(runner.id, place));

        // This left the client before it knew of the recall.
        runner.report().await;
        assert_eq!(watcher.pushed(), []);

        runner.teleport = teleport;
        runner.origin = [SPAWN[0] + 1.0, SPAWN[1], SPAWN[2]];
        runner.report().await;
        assert_eq!(watcher.pushed(), [Seen::At(runner.id, runner.place())]);
    }
}

#[tokio::test]
async fn a_client_that_missed_a_recall_is_told_again() {
    let server = Server::new();
    let [mut runner, _other] = server.two().await;
    runner.act(RECALL, &[]).await;
    assert_eq!(runner.report().await, [], "it may still be on its way");
    server.wait(3.0);
    let seen = runner.report().await;
    assert!(
        matches!(
            seen[..],
            [Seen::Teleport(1), Seen::At(_, Place { teleport: 1, .. })]
        ),
        "{seen:?}"
    );
    assert_eq!(runner.report().await, [], "not every time");
}

#[tokio::test]
async fn teleporting_gets_a_player_pulled_back() {
    let server = Server::new();
    let [mut cheat, mut watcher] = server.two().await;
    let mut start = cheat.place();
    cheat.origin[0] += 1000.0;
    start.force = 1;
    let pulled_back = Seen::At(cheat.id, start);
    assert_eq!(cheat.report().await, slice::from_ref(&pulled_back));
    // Others don't see the player go anywhere, and nobody far away does.
    let seen = watcher.pushed();
    assert!(seen.contains(&pulled_back), "{seen:?}");
    assert!(watcher.hears(&mut cheat).await);

    // What the client sent before it knew has no effect.
    assert_eq!(cheat.report().await, []);
    cheat.press(RUNNING).await;
    assert_eq!(watcher.pushed(), []);

    // Accepting it and trying again doesn't help.
    cheat.force = 1;
    let seen = cheat.report().await;
    assert!(cheat.is_me(&seen[0]), "{seen:?}");
    assert!(watcher.hears(&mut cheat).await);

    cheat.force = 2;
    cheat.origin = [SPAWN[0] + 2.0, SPAWN[1], SPAWN[2]];
    watcher.pushed();
    assert_eq!(cheat.report().await, []);
    assert_eq!(watcher.pushed(), [Seen::At(cheat.id, cheat.place())]);
}

#[tokio::test]
async fn running_too_fast_gets_a_player_pulled_back() {
    let server = Server::new();
    let [mut cheat, _other] = server.two().await;
    let mut pulled_back = None;
    for second in 0..20 {
        server.wait(1.0);
        cheat.origin[1] += 30.0;
        if !cheat.report().await.iter().all(|seen| !cheat.is_me(seen)) {
            pulled_back = Some(second);
            break;
        }
    }
    assert!(matches!(pulled_back, Some(3..=12)), "{pulled_back:?}");
}

#[tokio::test]
async fn flying_up_is_limited_but_falling_is_not() {
    let server = Server::new();
    let [mut player, _other] = server.two().await;
    player.origin[2] = 200.0;
    server.wait(1.0);
    let seen = player.report().await;
    assert!(player.is_me(&seen[0]), "{seen:?}");

    player.force = 1;
    player.origin = SPAWN;
    for (steps, speed) in [(20, 10.0), (4, -50.0)] {
        for _ in 0..steps {
            player.origin[2] += speed;
            server.wait(1.0);
            assert_eq!(player.report().await, []);
        }
    }
}

#[tokio::test]
async fn lag_is_not_cheating() {
    let server = Server::new();
    let [mut runner, _other] = server.two().await;
    runner.run(&server, 100.0).await;
    // Nothing arrives for five seconds, and then all of it at once.
    server.wait(5.0);
    for _ in 0..5 {
        runner.origin[0] += 12.5;
        let seen = runner.report().await;
        assert!(!seen.iter().any(|seen| runner.is_me(seen)), "{seen:?}");
    }
}

#[tokio::test]
async fn impossible_positions_move_nobody() {
    let facing = [1.0, 0.0, 0.0, 0.0];
    let nan = f32::NAN;
    let near = [85.0, 8.0, 94.0];
    for (cell, origin, rotation) in [
        (SPAWN_CELL, [nan, 8.0, 94.0], facing),
        (SPAWN_CELL, [84.0, f32::INFINITY, 94.0], facing),
        (SPAWN_CELL, [84.0, 8.0, f32::NEG_INFINITY], facing),
        (SPAWN_CELL, [f32::MAX, f32::MIN, 0.0], facing),
        (SPAWN_CELL, [84.0, 8.0, 1e6], facing),
        (SPAWN_CELL, [193.0, 8.0, 94.0], facing),
        (SPAWN_CELL, [-1.0, 8.0, 94.0], facing),
        (SPAWN_CELL, near, [nan, 0.0, 0.0, 0.0]),
        (SPAWN_CELL, near, [0.0; 4]),
        (SPAWN_CELL, near, [1e30; 4]),
        (SPAWN_CELL, near, [0.0, 1.0, 0.0, 0.0]),
        (0, near, facing),
        (0xA9B4_0000, near, facing),
        (0xA9B4_0041, near, facing), // Between outdoor and indoor cells
        (0xA9B4_00FF, near, facing),
        (0xA9B4_FFFE, near, facing),
        (0xA9B4_FFFF, near, facing),
        (0xFFB4_0019, near, facing), // Off the map
        (0xA9FF_0019, near, facing),
        (0xA9B4_0100, [1e5, 0.0, 0.0], facing),
        (0x0102_0100, near, facing), // A dungeon elsewhere
    ] {
        let server = Server::new();
        let [mut cheat, mut watcher] = server.two().await;
        let position = position_bytes(cell, origin, rotation);
        let data = [position.clone(), cheat.stamps(Some(1))].concat();
        cheat.act(AUTONOMOUS_POSITION, &data).await;
        cheat.force = 1;
        let data = [raw_motion(RUNNING), position, cheat.stamps(Some(1))].concat();
        cheat.act(MOVE_TO_STATE, &data).await;
        for seen in watcher.pushed() {
            match seen {
                Seen::At(_, place) => {
                    assert_eq!((place.cell, place.origin), (SPAWN_CELL, SPAWN));
                    assert_eq!(place.rotation, SPAWN_ROTATION);
                }
                Seen::Moves(_, moves) => assert_eq!(moves, Moves::default()),
                other => panic!("{other:?} for {cell:08x} {origin:?} {rotation:?}"),
            }
        }
    }
}

#[tokio::test]
async fn the_server_works_out_the_cell() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    let position = position_bytes(0xA9B4_0001, [100.0, 30.0, 94.0], [1.0, 0.0, 0.0, 0.0]);
    let data = [position, player.stamps(Some(1))].concat();
    player.act(AUTONOMOUS_POSITION, &data).await;
    let seen = watcher.pushed();
    let [Seen::At(_, place)] = seen[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(place.cell, 0xA9B4_0022);
}

#[tokio::test]
async fn replayed_and_foreign_messages_are_ignored() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    player.origin[0] += 5.0;
    player.report().await;
    let old = player.sequence;
    let old_origin = player.origin;
    player.origin[0] += 5.0;
    player.report().await;
    watcher.pushed();
    assert_eq!(player.confirmed, 2);

    let latest = (player.sequence, player.origin);
    for sequence in [old, latest.0] {
        player.sequence = sequence - 1;
        player.origin = old_origin;
        assert_eq!(player.report().await, []);
        assert_eq!(watcher.pushed(), [], "a replay of {sequence}");
    }

    (player.sequence, player.origin) = latest;
    player.origin[0] += 1.0;
    let mut stamps = player.stamps(Some(1));
    stamps[0] = 9; // Another instance of the character
    let data = [player.position(), stamps].concat();
    player.act(AUTONOMOUS_POSITION, &data).await;
    assert_eq!(watcher.pushed(), []);
    assert_eq!(player.confirmed, 2, "nothing about ignored messages");

    player.report().await;
    assert_eq!(watcher.pushed(), [Seen::At(player.id, player.place())]);
}

#[tokio::test]
async fn a_flood_is_not_passed_on() {
    let server = Server::new();
    let [mut spammer, mut watcher] = server.two().await;
    let mut told = 0;
    for _ in 0..1000 {
        spammer.press(RUNNING).await;
        told += watcher.pushed().len();
    }
    assert!(told <= 100, "{told} messages");

    // Others still end up with the latest state.
    spammer.press(Keys::default()).await;
    server.wait(1.0);
    server.world.expire(server.now());
    let stopped = Seen::Moves(spammer.id, Moves::default());
    assert_eq!(watcher.pushed().last(), Some(&stopped));
}

#[tokio::test]
async fn a_flood_of_recalls_is_not_passed_on() {
    let server = Server::new();
    let [mut spammer, mut watcher] = server.two().await;
    let mut told = 0;
    for _ in 0..1000 {
        spammer.act(RECALL, &[]).await;
        told += watcher.pushed().len();
    }
    assert!(told <= 100, "{told} messages");
}

#[tokio::test]
async fn a_recall_after_a_flood_still_shows_who_is_there() {
    let server = Server::new();
    let [mut runner, mut other] = server.two().await;
    runner.run(&server, 250.0).await;
    assert_eq!(other.pushed(), [Seen::Gone(runner.id)]);
    for _ in 0..100 {
        runner.press(RUNNING).await;
    }
    runner.pushed();
    let mut seen = runner.act(RECALL, &[]).await;
    seen.extend(runner.pushed());
    let appeared = Seen::Appeared(other.id, other.place());
    assert!(seen.contains(&appeared), "{seen:?}");
}

/// Poses and gestures, as the full motion IDs that clients send.
const SIT: u32 = 0x4300_013D;
const DANCE: u32 = 0x4300_0144;
const ATOYOT: u32 = 0x4200_00F9;
const WAVE: u16 = 0x87;
const CHEER: u16 = 0x4C;

fn posing(pose: u32) -> Keys {
    Keys {
        forward: Some(pose),
        ..Keys::default()
    }
}

fn poses(command: Command) -> Moves {
    Moves {
        forward: Some((command, 1.0)),
        ..Moves::default()
    }
}

fn gestures(gestures: &[(Command, u16)]) -> Moves {
    Moves {
        gestures: gestures.to_vec(),
        ..Moves::default()
    }
}

fn moves_in(seen: Vec<Seen>) -> Vec<Moves> {
    let moves = seen.into_iter().filter_map(|seen| match seen {
        Seen::Moves(_, moves) => Some(moves),
        _ => None,
    });
    moves.collect()
}

impl Player {
    /// How someone moves, without where they are.
    fn sees_moves(&mut self) -> Vec<Moves> {
        moves_in(self.pushed())
    }

    /// Make gestures while standing still, each with the client's number for
    /// it.
    async fn gesture(&mut self, gestures: &[(u16, u16)]) -> Vec<Seen> {
        self.gesture_at(1.0, 1, gestures).await
    }

    async fn gesture_at(&mut self, speed: f32, contact: u8, gestures: &[(u16, u16)]) -> Vec<Seen> {
        let mut data = ((gestures.len() as u32) << 11).to_le_bytes().to_vec();
        for (command, number) in gestures {
            data.extend(command.to_le_bytes());
            data.extend((number | 0x8000).to_le_bytes());
            data.extend(speed.to_le_bytes());
        }
        data.extend(self.position());
        data.extend(self.stamps(Some(contact)));
        self.act(MOVE_TO_STATE, &data).await
    }
}

#[tokio::test]
async fn others_see_a_player_pose_until_they_walk() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    for (pose, command) in [
        (SIT, Command::SitState),
        (DANCE, Command::DrudgeDanceState),
        (0x4100_0012, Command::Crouch),
        (0x4100_0013, Command::Sitting),
        (0x4100_0014, Command::Sleeping),
        (ATOYOT, Command::ATOYOT),
    ] {
        assert_eq!(player.press(posing(pose)).await, []);
        let sees = poses(command);
        assert_eq!(watcher.sees_moves(), [sees]);
    }

    // The pose is still there for those who come later.
    let (_, seen) = server.enter("third").await;
    let sees = poses(Command::ATOYOT);
    assert!(moves_in(seen.clone()).contains(&sees), "{seen:?}");

    player.press(RUNNING).await;
    let runs = Moves {
        forward: Some((Command::RunForward, NEW_RATE)),
        ..Moves::default()
    };
    assert_eq!(watcher.sees_moves(), [runs]);
}

#[tokio::test]
async fn others_see_each_gesture_once() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    assert_eq!(player.gesture(&[(WAVE, 1)]).await, []);
    let waves = gestures(&[(Command::Wave, 1)]);
    assert_eq!(watcher.sees_moves(), [waves]);

    // The client repeats a gesture until it's over.
    player.gesture(&[(WAVE, 1), (CHEER, 2)]).await;
    let cheers = gestures(&[(Command::Cheer, 2)]);
    assert_eq!(watcher.sees_moves(), [cheers]);
    player.gesture(&[(CHEER, 2)]).await;
    let still = Moves::default();
    assert_eq!(watcher.sees_moves(), slice::from_ref(&still));

    // Those who come later don't see it.
    let (_, seen) = server.enter("third").await;
    assert_eq!(moves_in(seen), []);
}

#[tokio::test]
async fn a_watcher_who_is_behind_sees_the_gestures_it_missed() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    player.gesture(&[(WAVE, 1)]).await;
    player.gesture(&[(WAVE, 1), (CHEER, 2)]).await;
    let both = gestures(&[(Command::Wave, 1), (Command::Cheer, 2)]);
    assert_eq!(watcher.sees_moves(), [both]);
}

#[tokio::test]
async fn a_jump_does_not_hide_the_gesture_before_it() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    player.gesture(&[(WAVE, 1)]).await;
    player.jump(1.0, [0.0, 0.0, 5.0]).await;
    let waves = gestures(&[(Command::Wave, 1)]);
    assert_eq!(watcher.sees_moves(), [waves]);

    // One that's made in the air comes after the jump, and only once.
    player.jump(1.0, [0.0, 0.0, 5.0]).await;
    player.gesture_at(1.0, 0, &[(CHEER, 2)]).await;
    let cheers = gestures(&[(Command::Cheer, 2)]);
    assert_eq!(watcher.sees_moves(), [Moves::default()]);
    server.wait(0.2);
    server.world.expire(server.now());
    assert_eq!(watcher.sees_moves(), [cheers]);

    // On both sides of a jump
    server.wait(10.0);
    player.gesture(&[(WAVE, 3)]).await;
    player.jump(1.0, [0.0, 0.0, 5.0]).await;
    player.gesture_at(1.0, 0, &[(CHEER, 4)]).await;
    server.wait(0.2);
    server.world.expire(server.now());
    let waves = gestures(&[(Command::Wave, 3)]);
    let cheers = gestures(&[(Command::Cheer, 4)]);
    assert_eq!(watcher.sees_moves(), [waves, cheers]);
}

#[tokio::test]
async fn a_gesture_in_a_running_jump_waits_with_the_motion() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    player.press(RUNNING).await;
    watcher.pushed();
    player.jump(1.0, [0.0, 5.0, 10.0]).await;
    // Gestures and motions are in the same message, and this one keeps running.
    let mut data = raw_motion(RUNNING);
    let flags = u32::from_le_bytes(data[..4].try_into().unwrap()) | 1 << 11;
    data[..4].copy_from_slice(&flags.to_le_bytes());
    data.extend(WAVE.to_le_bytes());
    data.extend(0x8001u16.to_le_bytes());
    data.extend(1.0f32.to_le_bytes());
    data.extend(player.position());
    data.extend(player.stamps(Some(0)));
    player.act(MOVE_TO_STATE, &data).await;
    server.wait(0.2);
    server.world.expire(server.now());
    let waves = Moves {
        forward: Some((Command::RunForward, NEW_RATE)),
        ..gestures(&[(Command::Wave, 1)])
    };
    // This watcher only looks now, so it's told about the jump first.
    assert_eq!(watcher.sees_moves(), [Moves::default()]);
    let (mut newcomer, _) = server.enter("third").await;
    assert_eq!(watcher.sees_moves(), slice::from_ref(&waves));
    server.enter("fourth").await;
    assert_eq!(watcher.sees_moves(), [], "only once");
    let runs = Moves {
        gestures: Vec::new(),
        ..waves
    };
    assert_eq!(newcomer.sees_moves(), [runs], "it came later");
}

#[tokio::test]
async fn a_player_can_gesture_while_posing_or_running() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    for (number, forward, expected) in [
        (1, WALK_FORWARD, (Command::RunForward, NEW_RATE)),
        (2, SIT, (Command::SitState, 1.0)),
    ] {
        let wave = u32::from(WAVE) | (number | 0x8000) << 16;
        let fields = [0x5 | 1 << 11, 2, forward, wave, 1.0f32.to_bits()];
        let motion = fields.map(u32::to_le_bytes).concat();
        let data = [motion, player.position(), player.stamps(Some(1))].concat();
        player.act(MOVE_TO_STATE, &data).await;
        let moves = Moves {
            gestures: vec![(Command::Wave, number as u16)],
            forward: Some(expected),
            ..Moves::default()
        };
        assert_eq!(watcher.sees_moves(), [moves]);
    }
}

#[tokio::test]
async fn a_flood_of_gestures_is_limited() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    let mut seen = 0;
    for number in 1..=200 {
        player.gesture(&[(WAVE, number)]).await;
        for moves in watcher.sees_moves() {
            seen += moves.gestures.len();
        }
    }
    assert!((1..=10).contains(&seen), "{seen} gestures");
}

#[tokio::test]
async fn only_gestures_at_their_own_speed_are_passed_on() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    let still = Moves::default();
    for (number, speed) in [1e30, 0.0, -1.0, f32::NAN].into_iter().enumerate() {
        player
            .gesture_at(speed, 1, &[(WAVE, number as u16 + 1)])
            .await;
        assert_eq!(watcher.sees_moves(), slice::from_ref(&still), "{speed}");
    }
    // Logging out, a sitting pose and a key
    for (number, command) in [0x11E, 0x13D, 0x05].into_iter().enumerate() {
        player.gesture(&[(command, number as u16 + 10)]).await;
        assert_eq!(
            watcher.sees_moves(),
            slice::from_ref(&still),
            "{command:#x}"
        );
    }
}

#[tokio::test]
async fn other_motions_are_not_passed_on() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    let u32s = |values: &[u32]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    };
    // Lying dead, logging out, and waving, which isn't a pose
    let (dead, logging_out, waving) = (0x4000_0011, 0x1000_011E, 0x1300_0087);
    let run = Some((Command::RunForward, NEW_RATE));
    for (motion, forward) in [
        // In place of a direction
        (u32s(&[0x7, 2, NON_COMBAT, dead]), None),
        (u32s(&[0x7, 2, NON_COMBAT, logging_out]), None),
        (u32s(&[0x7, 2, NON_COMBAT, waving]), None),
        // The number of a pose, but not its ID
        (u32s(&[0x7, 2, NON_COMBAT, SIT & 0xFFFF]), None),
        (u32s(&[0x120, waving, SIT]), None),
        // In a combat stance
        (u32s(&[0x7, 2, 0x8000_003C, WALK_FORWARD]), run.clone()),
        // Two gestures without a number or speed besides running
        (
            u32s(&[
                0x7 | 2 << 11,
                2,
                NON_COMBAT,
                WALK_FORWARD,
                waving,
                0,
                waving,
                0,
            ]),
            run.clone(),
        ),
        // Speeds are up to the server.
        (u32s(&[0x15, 2, WALK_FORWARD, 1e30f32.to_bits()]), run),
    ] {
        watcher.pushed();
        let data = [motion, player.position(), player.stamps(Some(1))].concat();
        player.act(MOVE_TO_STATE, &data).await;
        let moves = Moves {
            forward,
            ..Moves::default()
        };
        let seen = watcher.pushed();
        assert_eq!(seen.last(), Some(&Seen::Moves(player.id, moves)));
    }
    for (speed, expected) in [
        (0.5, 0.5),
        (1e30, 1.5),
        (-1e30, -1.5),
        (f32::NAN, 1.0),
        (f32::INFINITY, 1.0),
    ] {
        let turn_speed = Some(speed);
        let turn = Some(TURN_RIGHT);
        let keys = Keys {
            turn,
            turn_speed,
            ..Keys::default()
        };
        player.press(keys).await;
        let turn = Some((Command::TurnRight, expected));
        let moves = Moves {
            turn,
            ..Moves::default()
        };
        assert_eq!(watcher.pushed(), [Seen::Moves(player.id, moves)]);
    }
}

#[tokio::test]
async fn truncated_messages_are_ignored() {
    let server = Server::new();
    let [mut player, mut watcher] = server.two().await;
    player.origin[0] += 3.0;
    let state = player.move_to_state(RUNNING);
    let position = [player.position(), player.stamps(Some(1))].concat();
    let jump = [
        [1.0f32, 0.0, 0.0, 5.0].map(f32::to_le_bytes).concat(),
        player.position(),
        player.stamps(None),
    ]
    .concat();
    for (opcode, data, needed) in [
        (MOVE_TO_STATE, state, 57),
        (AUTONOMOUS_POSITION, position, 41),
        (JUMP, jump, 56),
    ] {
        for length in 0..needed {
            assert_eq!(player.act(opcode, &data[..length]).await, []);
        }
    }
    // A list that's longer than the message
    let motion = [0xFFFF_F800u32.to_le_bytes().to_vec(), player.position()].concat();
    let data = [motion, player.stamps(Some(1))].concat();
    assert_eq!(player.act(MOVE_TO_STATE, &data).await, []);
    assert_eq!(watcher.pushed(), []);
    assert_eq!(player.confirmed, 0);
}

#[tokio::test]
async fn a_replaced_session_cannot_move() {
    let server = Server::new();
    let [mut old, mut watcher] = server.two().await;
    let _new = server.enter("first").await;
    watcher.pushed();
    old.origin[0] += 5.0;
    old.press(RUNNING).await;
    old.jump(1.0, [0.0, 0.0, 5.0]).await;
    old.act(RECALL, &[]).await;
    assert_eq!(watcher.pushed(), []);
}
