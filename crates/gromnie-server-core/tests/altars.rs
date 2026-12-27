//! Integration tests for the altars that make players Player Killers, or bring them back
//! under Asheron's protection.
//!
//! The texts, the order and how long it takes are those of retail captures from January
//! 2017: five uses of Bael'Zharon's altars, and one of Asheron's.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, CombatMode, Command, GameAction, GameEvent,
    ObjectDescriptionFlag, PropertyInt, PropertyString, S2CMessage, Sound, WeenieError,
    WeenieErrorWithString,
};
use asheron_rs::gameevents::{
    CommunicationWeenieError, CommunicationWeenieErrorWithString, ItemSetAppraiseInfo, ItemUseDone,
    LoginPlayerDescription,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsSoundEvent, MovementSetObjectMovement, QualitiesUpdateInt,
};
use asheron_rs::types::MovementData;
use common::allegiance::{events, words};
use common::examining::event;
use common::items::{read, stand_at};
use common::looks::object;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};

const BAEL_ZHARON: u32 = 0x7018_A10B;
const ASHERON: u32 = 0x7018_A10C;

// ACE's PlayerKillerStatus
const NOT_A_KILLER: i32 = 0x2;
const KILLER: i32 = 0x4;
const LITE: i32 = 0x40;

const JOINED: &str = "You hear distant laughter of delight and welcome, as you join the ranks of those freed from Asheron's protective shackles by Bael'Zharon.  You have become one of his Chosen, a Player Killer.";
const JOINED_BEFORE: &str = "You hear Bael'Zharon's distant, familiar laughter, reminding you that you are already one of his Chosen, a Player Killer. ";
const RETURNED: &str = "You are enveloped in a feeling of warmth and welcome as you are brought back into Asheron's favor and protection.";
const FAVORED_BEFORE: &str = "A calm, patient silence reminds you that you are already one of Asheron's Favored, protected by his magic.";
const SILENT: &str = "The altar simply remains silent.";

/// What a client is told, in short.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    /// This altar moves, for the nth time.
    Moves(u32, u16),
    /// The same, but it doesn't help.
    Refuses(u32, u16),
    Reads(String),
    Done(WeenieError),
    Sound(u32),
    /// Someone's status, and the number of the change.
    Status(u32, i32, u8),
    Mistake(WeenieError),
    About(WeenieErrorWithString, String),
}
use Told::*;

fn told(received: &[Received]) -> Vec<Told> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let id = event.object_id.0;
            let MovementData::Type0(data) = event.movement_data else {
                return None;
            };
            if ![BAEL_ZHARON, ASHERON].contains(&id) {
                return None;
            }
            let [command] = &data.state.commands[..] else {
                panic!("{data:?}");
            };
            let moves = data.object_movement_sequence;
            assert_eq!(data.object_server_control_sequence, moves);
            assert_eq!((data.autonomous, data.state.flags), (0, 0x80));
            assert_eq!((command.packed_sequence, command.speed), (moves, 1.0));
            return Some(match command.command_id {
                Command::Twitch1 => Moves(id, moves),
                Command::Twitch2 => Refuses(id, moves),
                _ => panic!("{command:?}"),
            });
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let sound: EffectsSoundEvent = read(payload);
            assert_eq!((&sound.sound_type, sound.volume), (&Sound::Open, 1.0));
            return Some(Sound(sound.object_id.0));
        }
        if is(S2CMessage::QualitiesUpdateInt) {
            let status: QualitiesUpdateInt = read(payload);
            assert_eq!(status.key, PropertyInt::PlayerKillerStatus);
            return Some(Status(status.object_id.0, status.value, status.sequence));
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            if text.type_ == ChatFragmentType::Recall {
                return None; // Someone looks for a fight
            }
            assert_eq!(text.type_, ChatFragmentType::Default, "{text:?}");
            return Some(Reads(text.text));
        }
        let one = std::slice::from_ref(message);
        if let [done] = &events(one, GameEvent::ItemUseDone as u32)[..] {
            return Some(Done(read::<ItemUseDone>(done).failure_type));
        }
        if let [error] = &events(one, GameEvent::CommunicationWeenieError as u32)[..] {
            return Some(Mistake(read::<CommunicationWeenieError>(error).type_));
        }
        let kind = GameEvent::CommunicationWeenieErrorWithString as u32;
        if let [error] = &events(one, kind)[..] {
            let error: CommunicationWeenieErrorWithString = read(error);
            return Some(About(error.type_, error.text));
        }
        None
    };
    received.iter().filter_map(one).collect()
}

fn action(kind: GameAction, data: &[u32]) -> Vec<u8> {
    game_action(kind as u32, &words(data))
}

/// Both altars, but next to where players start.
fn near() -> Vec<FixtureRecord> {
    let altars = temporary().into_iter();
    let altars = altars.filter(|it| [BAEL_ZHARON, ASHERON].contains(&it.id));
    let altars = altars.map(|it| FixtureRecord {
        cell: 0xA9B4_0019,
        x: 85.0,
        y: 7.1,
        z: 94.005,
        ..it
    });
    altars.collect()
}

struct Place {
    server: Server,
    store: Arc<FlakyStore>,
}

impl Place {
    fn new() -> Self {
        let mut store = FlakyStore::default();
        store.inner = MemoryStore::new().with_fixtures(near());
        let store = Arc::new(store);
        let server = Server::with_store(store.clone());
        Self { server, store }
    }

    async fn come(&self, name: &str) -> (Player, u32) {
        let id = self.server.add(name, name).await;
        (self.come_back(name, id).await.0, id)
    }

    async fn come_back(&self, name: &str, id: u32) -> (Player, Vec<Received>) {
        let mut player = self.server.log_in(name).await;
        let received = player.enter(id).await;
        player
            .send(action(GameAction::CharacterLoginCompleteNotification, &[]))
            .await;
        (player, received)
    }
}

async fn pray(player: &mut Player, altar: u32) -> Vec<Told> {
    let received = player
        .send(action(GameAction::InventoryUseEvent, &[altar]))
        .await;
    told(&received)
}

/// Use an altar, and wait for what comes of it.
async fn turn(player: &mut Player, altar: u32) -> Vec<Told> {
    pray(player, altar).await;
    told(&player.wake().await)
}

/// The status that `player` sees when they examine `target`.
async fn status_of(player: &mut Player, target: u32) -> Option<i32> {
    let received = player
        .send(action(GameAction::ItemAppraise, &[target]))
        .await;
    let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
    let ints = info.int_properties.unwrap().table;
    ints.get(&PropertyInt::PlayerKillerStatus).copied()
}

#[tokio::test]
async fn the_altar_of_bael_zharon_makes_a_player_killer() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    let (mut bo, _) = place.come("Bo").await;
    ari.pushed();
    assert_eq!(pray(&mut ari, BAEL_ZHARON).await, [Moves(BAEL_ZHARON, 1)]);
    assert_eq!(told(&bo.pushed()), [Moves(BAEL_ZHARON, 1)]);
    let wait = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((wait - 10.0).abs() < 0.01, "{wait}");
    assert_eq!(status_of(&mut ari, ari_id).await, Some(NOT_A_KILLER));

    let received = ari.wake().await;
    let status = Status(ari_id, KILLER, 1);
    assert_eq!(
        told(&received),
        [
            Reads(JOINED.into()),
            Done(WeenieError::None),
            Sound(ari_id),
            status.clone(),
        ]
    );
    assert_eq!(told(&bo.pushed()), [Sound(ari_id), status]);
    assert_eq!(status_of(&mut bo, ari_id).await, Some(KILLER));
}

#[tokio::test]
async fn it_lasts_after_logging_off() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    turn(&mut ari, BAEL_ZHARON).await;
    ari.conn.close().await;
    place.server.wait(10);
    place.server.world.expire(place.server.now());
    let (mut ari, received) = place.come_back("Ari", ari_id).await;
    let own = events(&received, GameEvent::LoginPlayerDescription as u32);
    let own: LoginPlayerDescription = read(&own[0]);
    let ints = own.base_qualities.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::PlayerKillerStatus], KILLER);
    let (_bo, received) = {
        let id = place.server.add("Bo", "Bo").await;
        place.come_back("Bo", id).await
    };
    for received in [&received, &ari.pushed()] {
        let Some(seen) = object(received, ari_id) else {
            continue;
        };
        let behavior = seen.weenie_description.behavior;
        assert!(behavior.contains(ObjectDescriptionFlag::PLAYER_KILLER));
    }
    assert!(object(&received, ari_id).is_some());

    // Someone who is one can't become a Player Killer Lite.
    let refused = ari
        .send(action(GameAction::CharacterEnterPKLite, &[]))
        .await;
    assert_eq!(
        told(&refused),
        [Mistake(WeenieError::OnlyNonPKsMayEnterPKLite)]
    );
}

#[tokio::test]
async fn the_altar_of_asheron_brings_them_back() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    turn(&mut ari, BAEL_ZHARON).await;
    assert_eq!(pray(&mut ari, ASHERON).await, [Moves(ASHERON, 1)]);
    let wait = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((wait - 5.6).abs() < 0.01, "{wait}");
    assert_eq!(
        told(&ari.wake().await),
        [
            Reads(RETURNED.into()),
            Done(WeenieError::None),
            Sound(ari_id),
            Status(ari_id, NOT_A_KILLER, 2),
        ]
    );
    ari.conn.close().await;
    place.server.wait(10);
    place.server.world.expire(place.server.now());
    let (mut ari, _) = place.come_back("Ari", ari_id).await;
    assert_eq!(status_of(&mut ari, ari_id).await, Some(NOT_A_KILLER));
}

/// In the captures, that took as long too.
#[tokio::test]
async fn whoever_is_that_already_is_only_told_so() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    for (altar, text) in [(ASHERON, FAVORED_BEFORE), (BAEL_ZHARON, JOINED_BEFORE)] {
        assert_eq!(pray(&mut ari, altar).await.len(), 1);
        let answer = [Reads(text.into()), Done(WeenieError::None), Sound(ari_id)];
        assert_eq!(told(&ari.wake().await), answer);
        turn(&mut ari, BAEL_ZHARON).await;
    }
}

/// A Player Killer who killed another one this many seconds ago.
async fn come_after_killing(place: &Place, seconds: u64) -> (Player, u32) {
    let id = place.server.add("Ari", "Ari").await;
    let mut stats = CharacterStats::new();
    stats.is_player_killer = true;
    stats.killed_at = Some(place.server.now() as u64 - seconds);
    stats.respite_until = Some(0);
    place.store.inner.save_stats(id, &stats).await.unwrap();
    (place.come_back("Ari", id).await.0, id)
}

/// As in ACE, with the motion, the time and the text of the altar's record in ACE-World.
#[tokio::test]
async fn asheron_does_not_take_killers_back_for_15_minutes() {
    let place = Place::new();
    let (mut ari, ari_id) = come_after_killing(&place, 880).await;
    let (mut bo, _) = place.come("Bo").await;
    ari.pushed();
    assert_eq!(pray(&mut ari, ASHERON).await, [Refuses(ASHERON, 1)]);
    assert_eq!(told(&bo.pushed()), [Refuses(ASHERON, 1)]);
    let wait = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((wait - 4.33).abs() < 0.01, "{wait}");
    let refused = [
        Mistake(WeenieError::YouFeelAHarshDissonance),
        Done(WeenieError::None),
    ];
    assert_eq!(told(&ari.wake().await), refused);
    assert_eq!(told(&bo.pushed()), []);
    assert_eq!(status_of(&mut ari, ari_id).await, Some(KILLER));

    // Bael'Zharon doesn't mind.
    let welcome = turn(&mut ari, BAEL_ZHARON).await;
    assert_eq!(welcome[0], Reads(JOINED_BEFORE.into()));
    place.server.wait(20);
    assert_eq!(pray(&mut ari, ASHERON).await, [Moves(ASHERON, 2)]);
    let answer = told(&ari.wake().await);
    assert_eq!(answer.last(), Some(&Status(ari_id, NOT_A_KILLER, 1)));
    // Nothing is left of an old respite, for if they become a Player Killer again.
    let stats = place.store.inner.get_stats(ari_id).await.unwrap().unwrap();
    assert_eq!(stats.respite_until, None);
}

/// The error is in ACE and in the client, but in no captures.
#[tokio::test]
async fn altars_change_nobody_during_their_respite() {
    let place = Place::new();
    let id = place.server.add("Ari", "Ari").await;
    let mut stats = CharacterStats::new();
    stats.is_player_killer = true;
    stats.respite_until = Some(100);
    place.store.inner.save_stats(id, &stats).await.unwrap();
    let (mut ari, _) = place.come_back("Ari", id).await;
    for altar in [BAEL_ZHARON, ASHERON] {
        let refused = [
            Mistake(WeenieError::CannotChangePKStatusWhileRecovering),
            Done(WeenieError::None),
        ];
        assert_eq!(pray(&mut ari, altar).await, refused);
    }
}

/// This far west of the altars
fn stand_away(number: u32, meters: f32) -> Vec<u8> {
    stand_at(number, [85.0 - meters, 7.1, 94.005])
}

/// How far from the center of each altar the client stops walking, in meters: 5 m, the
/// character's radius of 0.68 m and the altar's own, which are in `client_portal.dat`.
const STOPS: [(u32, f32); 2] = [(BAEL_ZHARON, 8.19), (ASHERON, 7.11)];

#[tokio::test]
async fn altars_work_from_where_players_stop_walking() {
    for (altar, meters) in STOPS {
        let place = Place::new();
        let (mut ari, _) = place.come("Ari").await;
        ari.send(stand_away(1, meters)).await;
        assert_eq!(pray(&mut ari, altar).await, [Moves(altar, 1)]);
    }
}

#[tokio::test]
async fn players_walk_up_to_an_altar_that_is_too_far_away() {
    for (altar, meters) in STOPS {
        let place = Place::new();
        let (mut ari, _) = place.come("Ari").await;
        ari.send(stand_away(1, 15.0)).await;
        assert_eq!(pray(&mut ari, altar).await, []);
        assert_eq!(told(&ari.send(stand_away(2, meters + 1.5)).await), []);
        let arrived = told(&ari.send(stand_away(3, meters)).await);
        assert_eq!(arrived, [Moves(altar, 1)]);
    }
}

/// As in ACE.
#[tokio::test]
async fn altars_do_not_answer_a_player_killer_lite() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    ari.send(action(GameAction::CharacterEnterPKLite, &[]))
        .await;
    ari.wake().await;
    for altar in [BAEL_ZHARON, ASHERON] {
        let answer = pray(&mut ari, altar).await;
        assert_eq!(answer, [Reads(SILENT.into()), Done(WeenieError::None)]);
    }
    assert_eq!(status_of(&mut ari, ari_id).await, Some(LITE));
}

/// This is from ACE too.
#[tokio::test]
async fn only_one_player_at_a_time_uses_an_altar() {
    let place = Place::new();
    let (mut ari, _) = place.come("Ari").await;
    let (mut bo, _) = place.come("Bo").await;
    ari.pushed();
    pray(&mut ari, BAEL_ZHARON).await;
    bo.pushed();
    let busy = About(
        WeenieErrorWithString::TheIsCurrentlyInUse,
        "Altar of Bael'Zharon".into(),
    );
    let refused = pray(&mut bo, BAEL_ZHARON).await;
    assert_eq!(refused, [busy, Done(WeenieError::None)]);
    // The other one is free.
    assert_eq!(pray(&mut bo, ASHERON).await, [Moves(ASHERON, 1)]);
    // Nobody does two things at once.
    let refused = pray(&mut bo, ASHERON).await;
    assert_eq!(refused, [Done(WeenieError::YoureTooBusy)]);
    let fight = action(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    assert_eq!(
        told(&bo.send(fight).await),
        [Mistake(WeenieError::YoureTooBusy)]
    );

    ari.wake().await; // 10 seconds later
    ari.pushed();
    assert_eq!(pray(&mut ari, BAEL_ZHARON).await, [Moves(BAEL_ZHARON, 2)]);
}

/// As in ACE, they stay ready to fight, and finish the swing that they began.
#[tokio::test]
async fn nobody_attacks_meanwhile() {
    let place = Place::new();
    let (mut ari, _) = place.come("Ari").await;
    let (mut bo, bo_id) = place.come("Bo").await;
    turn(&mut ari, BAEL_ZHARON).await;
    turn(&mut bo, BAEL_ZHARON).await;
    let mode = [CombatMode::MELEE.bits()];
    ari.send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    let attack = [bo_id, AttackHeight::High as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    let count = |received: &[Received], kind: GameEvent| events(received, kind as u32).len();
    let blows = |received: &[Received]| {
        count(received, GameEvent::CombatHandleAttackerNotificationEvent)
            + count(
                received,
                GameEvent::CombatHandleEvasionAttackerNotificationEvent,
            )
    };
    ari.send(attack.clone()).await;
    let pass = |player: &mut Player| {
        let mut received = Vec::new();
        for _ in 0..5 {
            place.server.wait(1);
            place.server.world.expire(place.server.now());
            received.extend(player.pushed());
        }
        received
    };
    assert!(blows(&pass(&mut ari)) > 1, "it goes on");

    pray(&mut ari, ASHERON).await;
    let refused = ari.send(attack).await;
    assert_eq!(told(&refused), [Mistake(WeenieError::YoureTooBusy)]);
    assert_eq!(count(&refused, GameEvent::CombatHandleAttackDoneEvent), 1);
    assert!(blows(&pass(&mut ari)) <= 1);
    let answer = told(&ari.wake().await);
    assert!(answer.contains(&Reads(RETURNED.into())), "{answer:?}");
}

#[tokio::test]
async fn nothing_changes_if_it_cannot_be_stored() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    pray(&mut ari, BAEL_ZHARON).await;
    place.store.failing_saves.store(true, Ordering::Relaxed);
    let answer = told(&ari.wake().await);
    assert_eq!(answer, [Done(WeenieError::ActionCancelled)]);
    place.store.failing_saves.store(false, Ordering::Relaxed);
    assert_eq!(status_of(&mut ari, ari_id).await, Some(NOT_A_KILLER));
}

#[tokio::test]
async fn whoever_logs_off_meanwhile_stays_what_they_are() {
    let place = Place::new();
    let (mut ari, ari_id) = place.come("Ari").await;
    pray(&mut ari, BAEL_ZHARON).await;
    ari.conn.close().await;
    place.server.wait(20);
    place.server.world.expire(place.server.now());
    let (mut ari, _) = place.come_back("Ari", ari_id).await;
    assert_eq!(status_of(&mut ari, ari_id).await, Some(NOT_A_KILLER));
}

#[tokio::test]
async fn examining_an_altar_says_what_it_does() {
    let place = Place::new();
    let (mut ari, _) = place.come("Ari").await;
    for (altar, burden, start) in [
        (BAEL_ZHARON, 50, "Using this altar will convert you into"),
        (ASHERON, 100, "Using this altar will let you become"),
    ] {
        let received = ari.send(action(GameAction::ItemAppraise, &[altar])).await;
        let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
        assert_eq!(info.flags, 0x9);
        let ints = info.int_properties.unwrap().table;
        assert_eq!(ints.len(), 2);
        assert_eq!(ints[&PropertyInt::Value], 0);
        assert_eq!(ints[&PropertyInt::EncumbranceVal], burden);
        let strings = info.string_properties.unwrap().table;
        assert_eq!(strings.len(), 1);
        assert!(strings[&PropertyString::ShortDesc].starts_with(start));
    }
}

#[test]
fn values_have_the_numbers_of_retail_captures() {
    assert_eq!(Command::Twitch1 as u16, 0x51);
    // These are from ACE-World and ACE.
    assert_eq!(Command::Twitch2 as u16, 0x52);
    assert_eq!(
        WeenieError::CannotChangePKStatusWhileRecovering as u32,
        0x4EC
    );
    assert_eq!(WeenieError::YouFeelAHarshDissonance as u32, 0x4F0);
    assert_eq!(Sound::Open as u32, 0x42);
    assert_eq!(ChatFragmentType::Default as u32, 0);
    assert_eq!(PropertyString::ShortDesc as u32, 15);
    // This one is ACE's.
    assert_eq!(WeenieErrorWithString::TheIsCurrentlyInUse as u32, 0x54D);
}
