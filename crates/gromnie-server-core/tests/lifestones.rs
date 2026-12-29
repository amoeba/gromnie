//! Integration tests for lifestones: what players see of Holtburg's, and coming back to
//! it.
//!
//! The messages, their order and how long it takes are those of 204 uses in retail
//! captures from January 2017, on nine servers.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, CombatMode, Command, CurVitalId, GameAction, GameEvent, PropertyString,
    S2CMessage, Sound, StanceMode, WeenieError,
};
use asheron_rs::gameevents::{CommunicationWeenieError, ItemSetAppraiseInfo, ItemUseDone};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsSoundEvent, MovementPositionEvent,
    MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::types::MovementData;
use common::allegiance::{events, word, words};
use common::items::read;
use common::*;
use gromnie_server_core::fixtures::temporary;
use gromnie_server_core::items::Position;
use gromnie_server_core::store::{MemoryStore, Played};

const LIFESTONE: u32 = 0x7A9B_404F;
const RECALL: GameAction = GameAction::CharacterTeleToLifestone;
const USE: GameAction = GameAction::InventoryUseEvent;

const HOLTBURG: u32 = 0xA9B4_0019;
/// Where new characters arrive, 5.4 m from the lifestone.
const START: [f32; 3] = [84.0, 7.1, 94.005];
const NEAR: [f32; 3] = [83.5, 10.5, 94.005];

/// What a client is told, in short.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    /// This character attunes itself.
    Attunes(u32),
    /// This character starts to recall.
    Recalls(u32),
    Walks(u32, f32),
    Sound(u32, Sound),
    Stamina(u32),
    Mana(u32),
    Says(ChatFragmentType, String),
    Mistake(WeenieError),
    Done(WeenieError),
    /// The client's character is here now.
    At(u32, [f32; 3]),
}
use Told::*;

fn told(received: &[Received]) -> Vec<Told> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let id = event.object_id.0;
            return match event.movement_data {
                MovementData::Type6(walk) => {
                    Some(Walks(walk.target.0, walk.move_to_params.distance_to_object))
                }
                MovementData::Type0(data) => {
                    let [command] = &data.state.commands[..] else {
                        return None;
                    };
                    assert_eq!((data.autonomous, &data.stance), (0, &StanceMode::NonCombat));
                    assert_eq!(command.speed, 1.0);
                    // It isn't the player's doing.
                    assert_eq!(command.packed_sequence & 0x8000, 0);
                    match &command.command_id {
                        Command::Sanctuary => Some(Attunes(id)),
                        Command::LifestoneRecall => Some(Recalls(id)),
                        other => panic!("{other:?}"),
                    }
                }
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let sound: EffectsSoundEvent = read(payload);
            assert_eq!(sound.volume, 1.0);
            return Some(Sound(sound.object_id.0, sound.sound_type));
        }
        if is(S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel) {
            let vital: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
            return match vital.key {
                CurVitalId::CurrentStamina => Some(Stamina(vital.value)),
                CurVitalId::CurrentMana => Some(Mana(vital.value)),
                _ => None,
            };
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            return Some(Says(text.type_, text.text));
        }
        if is(S2CMessage::MovementPositionEvent) {
            let event: MovementPositionEvent = read(payload);
            let frame = event.position.origin;
            let at = frame.location;
            return Some(At(frame.landcell.0, [at.x, at.y, at.z]));
        }
        let one = std::slice::from_ref(message);
        if let [done] = &events(one, GameEvent::ItemUseDone as u32)[..] {
            return Some(Done(read::<ItemUseDone>(done).failure_type));
        }
        if let [error] = &events(one, GameEvent::CommunicationWeenieError as u32)[..] {
            return Some(Mistake(read::<CommunicationWeenieError>(error).type_));
        }
        None
    };
    received.iter().filter_map(one).collect()
}

fn attuned() -> Told {
    let text =
        "You have attuned your spirit to this Lifestone. You will resurrect here after you die.";
    Says(ChatFragmentType::Magic, text.into())
}

struct Visitor {
    player: Player,
    id: u32,
    sequence: u32,
}

impl Visitor {
    async fn act(&mut self, action: GameAction, data: &[u32]) -> Vec<Received> {
        self.sequence += 1;
        let data = words(&[&[self.sequence, action as u32], data].concat());
        self.player.send(message(0xF7B1, &data)).await
    }

    /// Say that the character went there.
    async fn go(&mut self, [x, y, z]: [f32; 3]) -> Vec<Received> {
        let place = [x, y, z, 1.0, 0.0, 0.0, 0.0].map(f32::to_bits);
        // The instance, how often the server moved it, and that it's on the ground
        let data = [&[HOLTBURG], &place[..], &[1, 0, 1]].concat();
        self.act(GameAction::MovementAutonomousPosition, &data)
            .await
    }

    async fn attune(&mut self) -> Vec<Told> {
        self.act(USE, &[LIFESTONE]).await;
        told(&self.player.wake().await)
    }

    /// Where `/lifestone` leads.
    async fn recall(&mut self) -> Vec<Told> {
        self.act(RECALL, &[]).await;
        told(&self.player.wake().await)
    }
}

struct Town {
    server: Server,
    store: Arc<FlakyStore>,
}

impl Town {
    fn new() -> Self {
        let mut store = FlakyStore::default();
        store.inner = MemoryStore::new().with_fixtures(temporary());
        let store = Arc::new(store);
        let server = Server::with_store(store.clone());
        Self { server, store }
    }

    /// A new character with this much stamina, whose client has loaded the world.
    async fn visit(&self, name: &str, place: [f32; 3], stamina: u32) -> (Visitor, Vec<Received>) {
        let id = self.server.add(name, name).await;
        let [x, y, z] = place;
        let place = Position::from_text(&format!("{HOLTBURG} {x} {y} {z} 1 0")).unwrap();
        let progress = Played {
            place: Some(place),
            vitals: Some([5, stamina, 5]),
            ..Played::default()
        };
        self.server.store.save_played(id, progress).await.unwrap();
        self.come(name, id).await
    }

    async fn come(&self, name: &str, id: u32) -> (Visitor, Vec<Received>) {
        let mut player = self.server.log_in(name).await;
        let received = player.enter(id).await;
        let mut visitor = Visitor {
            player,
            id,
            sequence: 0,
        };
        let loaded = GameAction::CharacterLoginCompleteNotification;
        visitor.act(loaded, &[]).await;
        (visitor, received)
    }
}

/// The whole message is retail's, apart from the 18 bytes with the numbers of the messages
/// that the stone already had, which are different every time.
#[tokio::test]
async fn players_see_the_lifestone_as_retail_showed_it() {
    let retail = "4F409B7A1100000003880100100400000800000000003D0000000000000000001900B4A92AA9A24227C23C410000BC42ABCE563F0000000000000000FF420BBF2600000914000020EE02000201000100000000000000010000000000FD010000300090000A004C6966652053746F6E65FD0155130000001014400000200000000000004001040000";
    let retail: Vec<u8> = (0..retail.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&retail[i..i + 2], 16).unwrap())
        .collect();
    let town = Town::new();
    let (_ari, received) = town.visit("Ari", START, 10).await;
    let seen = received.iter().find(|(opcode, payload)| {
        *opcode == CREATE_OBJECT && payload.starts_with(&LIFESTONE.to_le_bytes())
    });
    let seen = &seen.expect("there's no lifestone").1;
    assert_eq!(seen.len(), retail.len());
    // The server rounds which way something faces, so that can be a little off.
    let facing = [48, 60];
    for at in facing {
        let [seen, retail] = [seen, &retail].map(|it| f32::from_bits(word(it, at)));
        assert!((seen - retail).abs() < 1e-6, "{seen}, {retail}");
    }
    let numbers = 76..94;
    for at in (0..retail.len()).filter(|at| !numbers.contains(at)) {
        if !facing.iter().any(|it| (*it..it + 4).contains(&at)) {
            assert_eq!(seen[at], retail[at], "byte {at}");
        }
    }
}

#[tokio::test]
async fn examining_it_says_what_it_does() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", START, 10).await;
    let received = ari.act(GameAction::ItemAppraise, &[LIFESTONE]).await;
    let info = &events(&received, GameEvent::ItemSetAppraiseInfo as u32)[0];
    let info: ItemSetAppraiseInfo = read(info);
    assert_eq!(
        (info.object_id.0, info.flags, info.success),
        (LIFESTONE, 8, true)
    );
    let strings = info.string_properties.unwrap().table;
    let usage = "Use this item to set your resurrection point.".to_string();
    assert_eq!(
        strings,
        [(PropertyString::Use, usage)].into_iter().collect()
    );
}

#[tokio::test]
async fn whoever_used_it_comes_back_to_where_they_stood() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    let (mut bo, _) = town.visit("Bo", START, 10).await;
    ari.player.pushed();
    let begins = [Attunes(ari.id), Sound(LIFESTONE, Sound::LifestoneOn)];
    assert_eq!(told(&ari.act(USE, &[LIFESTONE]).await), begins);
    let mut seen = told(&bo.player.pushed());
    seen.sort_by_key(|it| !matches!(it, Attunes(_)));
    assert_eq!(seen, begins, "others see and hear it");

    let time = ari.player.conn.wakes_in().unwrap().as_secs_f64();
    assert!((time - 5.7).abs() < 0.001, "{time}");
    // Half of the stamina is left, rounded down.
    let done = [Stamina(4), Done(WeenieError::None), attuned()];
    assert_eq!(told(&ari.player.wake().await), done);
    assert_eq!(told(&bo.player.pushed()), []);

    ari.go(START).await;
    assert_eq!(ari.recall().await, [At(HOLTBURG, NEAR)]);
    // Bo never used it.
    bo.player.pushed();
    assert_eq!(bo.recall().await, [At(HOLTBURG, START)]);
}

/// Even if the server crashes right after that.
#[tokio::test]
async fn the_place_is_saved_at_once() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    ari.attune().await;
    let restarted = Town {
        server: Server::with_store(town.store.clone()),
        store: town.store.clone(),
    };
    let (mut ari, _) = restarted.come("Ari", ari.id).await;
    ari.go(START).await;
    assert_eq!(ari.recall().await, [At(HOLTBURG, NEAR)]);
}

#[tokio::test]
async fn a_place_that_could_not_be_saved_is_not_forgotten() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    town.store.failing.store(true, Ordering::Relaxed);
    assert!(ari.attune().await.contains(&attuned()));
    ari.player.log_off().await;
    town.store.failing.store(false, Ordering::Relaxed);
    let (mut ari, _) = town.come("Ari", ari.id).await;
    ari.go(START).await;
    assert_eq!(ari.recall().await, [At(HOLTBURG, NEAR)]);
}

/// The distance is the one in retail's description of it.
#[tokio::test]
async fn players_walk_up_to_it_first() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", START, 10).await;
    let walks = [Walks(LIFESTONE, 2.0)];
    assert_eq!(told(&ari.act(USE, &[LIFESTONE]).await), walks);
    town.server.wait(1);
    let arrives = told(&ari.go(NEAR).await);
    assert!(arrives.contains(&Attunes(ari.id)), "{arrives:?}");
}

#[tokio::test]
async fn as_far_away_as_in_the_captures_is_near_enough() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    ari.act(USE, &[LIFESTONE]).await;
    town.server.wait(1);
    // 5.06 m to the east of it
    ari.go([86.39, 11.7974, 94.005]).await;
    assert!(told(&ari.player.wake().await).contains(&attuned()));
}

/// ACE has the same error.
#[tokio::test]
async fn whoever_goes_away_meanwhile_is_not_attuned() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    ari.act(USE, &[LIFESTONE]).await;
    town.server.wait(1);
    ari.go([86.0, 7.0, 94.005]).await;
    let failed = [
        Mistake(WeenieError::YouHaveMovedTooFar),
        Done(WeenieError::None),
    ];
    assert_eq!(told(&ari.player.wake().await), failed);
    assert_eq!(ari.recall().await, [At(HOLTBURG, START)]);
}

/// Nor do they do anything else that takes a while, as in ACE.
#[tokio::test]
async fn nobody_recalls_or_gets_ready_to_fight_meanwhile() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    ari.act(USE, &[LIFESTONE]).await;
    let busy = WeenieError::YoureTooBusy;
    assert_eq!(told(&ari.act(RECALL, &[]).await), [Mistake(busy.clone())]);
    let again = told(&ari.act(USE, &[LIFESTONE]).await);
    assert_eq!(again, [Done(busy.clone())]);
    let mode = [CombatMode::MELEE.bits()];
    let fight = told(&ari.act(GameAction::CombatChangeCombatMode, &mode).await);
    assert!(fight.contains(&Mistake(busy)), "{fight:?}");
    assert!(told(&ari.player.wake().await).contains(&attuned()));
}

#[tokio::test]
async fn whoever_uses_it_stops_fighting() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    let mode = [CombatMode::MELEE.bits()];
    ari.act(GameAction::CombatChangeCombatMode, &mode).await;
    // `told` checks that the character isn't ready to fight anymore.
    let begins = told(&ari.act(USE, &[LIFESTONE]).await);
    assert!(begins.contains(&Attunes(ari.id)), "{begins:?}");
}

/// Retail had other places for these. The server doesn't, so they lead to the start.
#[tokio::test]
async fn other_recalls_do_not_lead_to_it() {
    for recall in [
        GameAction::CharacterTeleToMarketplace,
        GameAction::CharacterTeleToPKArena,
        GameAction::CharacterTeleToPKLArena,
        GameAction::HouseTeleToMansion,
    ] {
        let town = Town::new();
        let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
        ari.attune().await;
        let led = told(&ari.act(recall, &[]).await);
        assert_eq!(led, [At(HOLTBURG, START)]);
    }
}

fn recalling(name: &str) -> Told {
    let text = format!("{name} is recalling to the lifestone.");
    Says(ChatFragmentType::Recall, text)
}

/// In the captures, too. The time is the median of 319 recalls, and the mana is rounded
/// down in all of them.
#[tokio::test]
async fn recalling_takes_15_seconds_and_half_of_the_mana() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    let (mut bo, _) = town.visit("Bo", START, 10).await;
    ari.player.pushed();
    let begins = told(&ari.act(RECALL, &[]).await);
    // It was 5.
    assert_eq!(begins, [Mana(2), Recalls(ari.id), recalling("Ari")]);
    let mut seen = told(&bo.player.pushed());
    seen.sort_by_key(|it| !matches!(it, Recalls(_)));
    assert_eq!(seen, [Recalls(ari.id), recalling("Ari")]);

    let time = ari.player.conn.wakes_in().unwrap().as_secs_f64();
    assert!((time - 15.0).abs() < 0.001, "{time}");
    assert_eq!(told(&ari.player.wake().await), [At(HOLTBURG, START)]);
    assert_eq!(ari.player.conn.wakes_in(), None);
}

#[tokio::test]
async fn nobody_does_anything_else_while_recalling() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
    ari.act(RECALL, &[]).await;
    let busy = WeenieError::YoureTooBusy;
    let again = [Mistake(busy.clone())];
    assert_eq!(told(&ari.act(RECALL, &[]).await), again);
    let other = GameAction::CharacterTeleToMarketplace;
    assert_eq!(told(&ari.act(other, &[]).await), again);
    assert_eq!(told(&ari.act(USE, &[LIFESTONE]).await), [Done(busy)]);
    let melee = CombatMode::MELEE.bits();
    let fight = GameAction::CombatChangeCombatMode;
    assert_eq!(told(&ari.act(fight, &[melee]).await), again);
    assert_eq!(told(&ari.player.wake().await), [At(HOLTBURG, START)]);
}

/// In the captures, someone went 5.86 m away, came back, and still got there.
#[tokio::test]
async fn whoever_is_somewhere_else_by_the_end_does_not_recall() {
    let away = [NEAR[0] + 6.0, NEAR[1], NEAR[2]];
    for comes_back in [true, false] {
        let town = Town::new();
        let (mut ari, _) = town.visit("Ari", NEAR, 9).await;
        ari.act(RECALL, &[]).await;
        town.server.wait(5);
        ari.go(away).await;
        town.server.wait(5);
        if comes_back {
            ari.go(NEAR).await;
        }
        let end = match comes_back {
            true => At(HOLTBURG, START),
            false => Mistake(WeenieError::YouHaveMovedTooFar),
        };
        assert_eq!(told(&ari.player.wake().await), [end]);
    }
}

/// In the captures of players who stayed in sight, others mostly got the new place no later
/// than that they're hidden. Nothing removed them.
#[tokio::test]
async fn others_hear_where_someone_recalls_to_before_they_are_hidden() {
    let town = Town::new();
    let (mut ari, _) = town.visit("Ari", [84.0, 57.0, 94.005], 9).await;
    let (mut bo, _) = town.visit("Bo", [90.0, 60.0, 94.005], 10).await;
    ari.player.pushed();
    bo.player.pushed();
    ari.act(RECALL, &[]).await;
    assert_eq!(whereabouts(&bo.player.pushed(), ari.id), []);
    ari.player.wake().await;
    let arrives = Whereabouts::At(HOLTBURG, START, 1);
    let seen = whereabouts(&bo.player.pushed(), ari.id);
    assert_eq!(seen, [arrives, Whereabouts::Hidden(true)]);
    // They don't have to move to show there.
    town.server.wait(8);
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.act(loaded, &[]).await;
    let seen = whereabouts(&bo.player.pushed(), ari.id);
    assert_eq!(seen, [Whereabouts::Hidden(false)]);
    town.server.wait(20);
    town.server.world.expire(town.server.now());
    assert_eq!(whereabouts(&bo.player.pushed(), ari.id), []);
}
