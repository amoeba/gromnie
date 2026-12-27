//! Integration tests for Player Killer Lite: who becomes one, and how others know.
//!
//! The messages and their order, the 15 seconds and the 5 meters are those of retail
//! captures from January 2017: 86 requests on eight servers.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    ChatFragmentType, CombatMode, Command, GameAction, GameEvent, ObjectDescriptionFlag,
    PropertyInt, Sound, WeenieError,
};
use asheron_rs::gameevents::{
    CommunicationWeenieError, ItemSetAppraiseInfo, LoginPlayerDescription,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsSoundEvent, MovementSetObjectMovement,
    QualitiesPrivateUpdateInt, QualitiesUpdateInt,
};
use asheron_rs::types::MovementData;
use common::allegiance::{events, words};
use common::examining::event;
use common::items::{read, stand_at};
use common::looks::object;
use common::*;

const TEXT: u32 = 0xF7E0;
const SOUND: u32 = 0xF750;
const STATUS: u32 = 0x02CE;
const OWN_INT: u32 = 0x02CD;

// ACE's PlayerKillerStatus
const NOT_A_KILLER: i32 = 0x2;
const LITE: i32 = 0x40;

const LITE_FLAG: ObjectDescriptionFlag = ObjectDescriptionFlag::PK_LITE_STATUS;

/// What a client is told about someone who becomes a killer, or doesn't.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    /// Someone starts the motion for it, for the nth time that they move by
    /// themselves, and whether that's their own doing.
    Starts(u32, u16, bool),
    Text(String),
    Refused(WeenieError),
    Sound(u32),
    /// Someone's status, and the number of the change.
    Status(u32, i32, u8),
    Mode(CombatMode),
}
use Told::*;

fn told(received: &[Received]) -> Vec<Told> {
    let one = |(opcode, payload): &Received| {
        Some(match *opcode {
            MOTION => {
                let motion: MovementSetObjectMovement = read(payload);
                let MovementData::Type0(data) = motion.movement_data else {
                    panic!("{motion:?}");
                };
                let commands = data.state.commands.iter();
                let mut commands = commands.filter(|it| it.command_id == Command::EnterPKLite);
                let start = commands.next()?;
                assert_eq!(start.speed, 1.0);
                let is_own = data.autonomous != 0;
                Starts(motion.object_id.0, start.packed_sequence, is_own)
            }
            TEXT => {
                let text: CommunicationTextboxString = read(payload);
                assert_eq!(text.type_, ChatFragmentType::Recall, "{text:?}");
                Text(text.text)
            }
            SOUND => {
                let sound: EffectsSoundEvent = read(payload);
                assert_eq!((&sound.sound_type, sound.volume), (&Sound::Open, 1.0));
                Sound(sound.object_id.0)
            }
            STATUS => {
                let status: QualitiesUpdateInt = read(payload);
                assert_eq!(status.key, PropertyInt::PlayerKillerStatus);
                Status(status.object_id.0, status.value, status.sequence)
            }
            OWN_INT => {
                let int: QualitiesPrivateUpdateInt = read(payload);
                assert_eq!(int.key, PropertyInt::CombatMode);
                Mode(CombatMode::from_bits_retain(int.value as u32))
            }
            GAME_EVENT => {
                let error = events(
                    &[(*opcode, payload.clone())],
                    GameEvent::CommunicationWeenieError as u32,
                );
                Refused(read::<CommunicationWeenieError>(error.first()?).type_)
            }
            _ => return None,
        })
    };
    received.iter().filter_map(one).collect()
}

fn looking(name: &str) -> Told {
    Text(format!("{name} is looking for a fight!"))
}

fn pk_lite() -> Vec<u8> {
    game_action(GameAction::CharacterEnterPKLite as u32, &[])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    let kind = GameAction::CombatChangeCombatMode as u32;
    game_action(kind, &words(&[mode.bits()]))
}

fn loaded() -> Vec<u8> {
    let kind = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(kind, &[])
}

async fn enter(server: &Server, name: &str) -> (Player, u32) {
    let id = server.add(name, name).await;
    let mut player = server.enter(name, id).await;
    player.send(loaded()).await;
    (player, id)
}

/// Two players who stand next to each other, and the ID of the first.
async fn two(server: &Server) -> (Player, u32, Player) {
    let (mut ari, id) = enter(server, "Ari").await;
    let (bo, _) = enter(server, "Bo").await;
    ari.pushed();
    (ari, id, bo)
}

/// Become a Player Killer Lite.
async fn turn(player: &mut Player) {
    player.send(pk_lite()).await;
    let answer = told(&player.wake().await);
    assert_eq!(answer[0], Refused(WeenieError::YouAreNowPKLite));
}

/// The status that `player` sees when they examine `target`.
async fn status_of(player: &mut Player, target: u32) -> Option<i32> {
    let ask = game_action(GameAction::ItemAppraise as u32, &words(&[target]));
    let received = player.send(ask).await;
    let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
    let ints = info.int_properties.unwrap().table;
    ints.get(&PropertyInt::PlayerKillerStatus).copied()
}

#[tokio::test]
async fn a_player_becomes_a_killer_after_15_seconds() {
    let server = Server::new();
    let (mut ari, id, mut bo) = two(&server).await;

    let received = ari.send(pk_lite()).await;
    assert_eq!(told(&received), [Starts(id, 1, false), looking("Ari")]);
    let mut seen = told(&bo.pushed());
    seen.sort_by_key(|it| matches!(it, Text(_))); // They can come in any order.
    assert_eq!(seen, [Starts(id, 1, false), looking("Ari")]);
    assert_eq!(status_of(&mut bo, id).await, Some(NOT_A_KILLER));

    server.wait(14);
    assert_eq!(told(&ari.woken().await), []);
    server.wait(1);
    assert_eq!(
        told(&ari.woken().await),
        [
            Refused(WeenieError::YouAreNowPKLite),
            Sound(id),
            Status(id, LITE, 1)
        ]
    );
    assert_eq!(told(&bo.pushed()), [Sound(id), Status(id, LITE, 1)]);
    assert_eq!(status_of(&mut bo, id).await, Some(LITE));
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(told(&ari.pushed()), []);
}

#[tokio::test]
async fn those_who_come_later_see_a_killer() {
    let server = Server::new();
    let (mut ari, id, _bo) = two(&server).await;
    turn(&mut ari).await;

    let cy = server.add("Cy", "Cy").await;
    let received = server.log_in("Cy").await.enter(cy).await;
    let flags = |id| object(&received, id).unwrap().weenie_description.behavior;
    assert!(flags(id).contains(LITE_FLAG));
    assert!(!flags(cy).contains(LITE_FLAG));
}

#[tokio::test]
async fn it_ends_when_the_player_logs_off() {
    let server = Server::new();
    let (mut ari, id, mut bo) = two(&server).await;
    turn(&mut ari).await;
    bo.pushed();
    ari.log_off().await;
    bo.pushed();

    let received = ari.enter(id).await;
    let object = object(&received, id).unwrap();
    assert!(!object.weenie_description.behavior.contains(LITE_FLAG));
    // Retail said nothing about it, unlike ACE.
    assert_eq!(told(&bo.pushed()), []);
    assert_eq!(status_of(&mut bo, id).await, Some(NOT_A_KILLER));
}

#[tokio::test]
async fn the_client_knows_its_own_status() {
    let server = Server::new();
    let id = server.add("Ari", "Ari").await;
    let received = server.log_in("Ari").await.enter(id).await;
    let description = GameEvent::LoginPlayerDescription as u32;
    let [description] = &events(&received, description)[..] else {
        panic!("not one description");
    };
    let description: LoginPlayerDescription = read(description);
    let ints = description.base_qualities.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::PlayerKillerStatus], NOT_A_KILLER);
}

#[tokio::test]
async fn a_killer_cannot_become_one_again() {
    let server = Server::new();
    let (mut ari, _, mut bo) = two(&server).await;
    turn(&mut ari).await;
    bo.pushed();
    let refused = [Refused(WeenieError::OnlyNonPKsMayEnterPKLite)];
    assert_eq!(told(&ari.send(pk_lite()).await), refused);
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(told(&bo.pushed()), []);
}

#[tokio::test]
async fn someone_who_is_turning_is_too_busy_for_other_things() {
    let server = Server::new();
    let (mut ari, id, mut bo) = two(&server).await;
    ari.send(pk_lite()).await;
    bo.pushed();
    server.wait(5);
    let busy = [Refused(WeenieError::YoureTooBusy)];
    assert_eq!(told(&ari.send(pk_lite()).await), busy);
    let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
    assert_eq!(told(&ari.send(recall).await), busy);
    // The client believes that it's ready otherwise.
    let fight = ari.send(change_mode(CombatMode::MELEE)).await;
    assert_eq!(
        told(&fight),
        [
            Mode(CombatMode::NON_COMBAT),
            Refused(WeenieError::YoureTooBusy)
        ]
    );
    assert_eq!(told(&bo.pushed()), []);

    // None of that takes longer.
    server.wait(10);
    let done = told(&ari.woken().await);
    assert_eq!(done[2], Status(id, LITE, 1));
}

#[tokio::test]
async fn fighters_calm_down_first() {
    let server = Server::new();
    let (mut ari, id, _bo) = two(&server).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    assert_eq!(
        told(&ari.send(pk_lite()).await),
        [
            Mode(CombatMode::NON_COMBAT),
            Starts(id, 1, false),
            looking("Ari")
        ]
    );
}

#[tokio::test]
async fn only_the_end_of_a_walk_counts() {
    let server = Server::new();
    let (mut ari, id, mut bo) = two(&server).await;
    let [x, y, z] = common::items::SPAWN;
    // In the captures, 3.68 m was near enough and 5.67 m wasn't.
    for (far, near, works) in [(0.0, 5.67, false), (12.0, 3.68, true)] {
        ari.send(pk_lite()).await;
        bo.pushed();
        for (second, distance) in [(7, far), (8, near)] {
            server.wait(second);
            let number = server.now() as u32;
            ari.send(stand_at(number, [x + distance, y, z])).await;
        }
        let done = told(&ari.woken().await);
        let seen = told(&bo.pushed());
        if works {
            assert_eq!(done[0], Refused(WeenieError::YouAreNowPKLite));
            assert_eq!(seen, [Sound(id), Status(id, LITE, 1)]);
        } else {
            assert_eq!(done, [Refused(WeenieError::YouHaveMovedTooFar)]);
            assert_eq!(seen, []);
            server.wait(1);
            let number = server.now() as u32;
            ari.send(stand_at(number, [x, y, z])).await;
        }
    }
}

#[tokio::test]
async fn logging_off_ends_the_wait() {
    let server = Server::new();
    let (mut ari, _, mut bo) = two(&server).await;
    ari.send(pk_lite()).await;
    bo.pushed();
    ari.start_log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
    server.wait(15);
    assert_eq!(told(&ari.woken().await), []);
    assert_eq!(told(&bo.pushed()), []);
}

#[tokio::test]
async fn a_replaced_connection_changes_nothing() {
    let server = Server::new();
    let (mut old, id, mut bo) = two(&server).await;
    old.send(pk_lite()).await;
    let _new = server.enter("Ari", id).await;
    bo.pushed();
    server.wait(15);
    assert_eq!(told(&old.woken().await), []);
    assert_eq!(told(&bo.pushed()), []);
}

#[tokio::test]
async fn only_those_who_are_near_know() {
    let server = Server::new();
    let (mut ari, id, mut bo) = two(&server).await;
    common::running::run(&mut bo, &server, 0.0, 120.0).await;
    ari.pushed();
    bo.pushed();
    ari.send(pk_lite()).await;
    // They see it, but they don't hear it.
    assert_eq!(told(&bo.pushed()), [Starts(id, 1, false)]);
}

#[test]
fn values_have_the_numbers_of_retail_captures() {
    assert_eq!(GameAction::CharacterEnterPKLite as u32, 0x28F);
    assert_eq!(Command::EnterPKLite as u16, 0x167);
    assert_eq!(WeenieError::YouAreNowPKLite as u32, 0x508);
    assert_eq!(WeenieError::YoureTooBusy as u32, 0x1D);
    assert_eq!(WeenieError::YouHaveMovedTooFar as u32, 0x498);
    assert_eq!(ChatFragmentType::Recall as u32, 0x17);
    assert_eq!(Sound::Open as u32, 0x42);
    assert_eq!(PropertyInt::PlayerKillerStatus as u32, 134);
    assert_eq!(LITE_FLAG.bits(), 0x0200_0000);
    // This one is from ACE's WeenieError.cs.
    assert_eq!(WeenieError::OnlyNonPKsMayEnterPKLite as u32, 0x507);
}
