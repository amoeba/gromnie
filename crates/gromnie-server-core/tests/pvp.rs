//! Integration tests for Player Killer Lite: who becomes one, how others know, and how
//! they fight each other.
//!
//! The messages and their order, the 15 seconds and the 5 meters are those of retail
//! captures from January 2017: 86 requests on eight servers.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use asheron_rs::enums::{
    AttackHeight, CharacterErrorType, CharacterOptions2, ChatFragmentType, CombatMode, Command,
    CurVitalId, EnchantmentTypeFlags, EquipMask, GameAction, GameEvent, ObjectDescriptionFlag,
    PropertyInt, S2CMessage, Sound, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleDefenderNotificationEvent, CombatHandleEvasionAttackerNotificationEvent,
    CombatHandleEvasionDefenderNotificationEvent, CombatHandleVictimNotificationEventOther,
    CombatHandleVictimNotificationEventSelf, CommunicationTransientString,
    CommunicationWeenieError, CommunicationWeenieErrorWithString, ItemSetAppraiseInfo,
    LoginPlayerDescription,
};
use asheron_rs::messages::s2c::{
    CombatHandlePlayerDeathEvent, CommunicationTextboxString, EffectsPlayScriptType,
    EffectsSoundEvent, ItemSetState, MovementSetObjectMovement,
    QualitiesPrivateUpdateAttribute2ndLevel, QualitiesPrivateUpdateInt, QualitiesUpdateInt,
};
use asheron_rs::types::MovementData;
use common::allegiance::{events, words};
use common::examining::{appraise, event};
use common::items::{BUCKLER, PYREAL, put, read, special, stand_at, wear};
use common::looks::object;
use common::*;
use gromnie_server_core::augmentations::Augmentation;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::items::{GiveItem, Move, Stack};
use gromnie_server_core::portals::{PortalRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Played, Store};

const TEXT: u32 = 0xF7E0;
const SOUND: u32 = 0xF750;
const STATUS: u32 = 0x02CE;
const OWN_INT: u32 = 0x02CD;
const INT64: u32 = 0x02CF;
const SCRIPT: u32 = 0xF755;
const DEATH: u32 = 0x019E;

// ACE's PlayerKillerStatus
const NOT_A_KILLER: i32 = 0x2;
const KILLER: i32 = 0x4;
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

/// Only what has to do with who's a killer. There are other sounds in a fight.
fn statuses(received: &[Received]) -> Vec<Told> {
    let kept = received
        .iter()
        .filter(|(opcode, _)| matches!(*opcode, STATUS | GAME_EVENT));
    told(&kept.cloned().collect::<Vec<_>>())
}

fn attack(target: u32) -> Vec<u8> {
    let data = words(&[target, AttackHeight::High as u32, 0.0f32.to_bits()]);
    game_action(GameAction::CombatTargetedMeleeAttack as u32, &data)
}

/// The events of this kind that a client gets.
fn all<T: asheron_rs::readers::ACDataType>(received: &[Received], kind: GameEvent) -> Vec<T> {
    let found = events(received, kind as u32);
    found.iter().map(|it| read(it)).collect()
}

fn deaths(received: &[Received]) -> Vec<CombatHandlePlayerDeathEvent> {
    let deaths = received.iter().filter(|(opcode, _)| *opcode == DEATH);
    deaths.map(|(_, payload)| read(payload)).collect()
}

/// Why a player can't attack someone, and whom.
fn refusals(received: &[Received]) -> Vec<(WeenieErrorWithString, String)> {
    let errors = all(received, GameEvent::CommunicationWeenieErrorWithString);
    let errors = errors.into_iter();
    errors
        .map(|it: CommunicationWeenieErrorWithString| (it.type_, it.text))
        .collect()
}

fn done(received: &[Received]) -> Vec<u32> {
    let done = all(received, GameEvent::CombatHandleAttackDoneEvent).into_iter();
    done.map(|it: CombatHandleAttackDoneEvent| it.number)
        .collect()
}

/// Let some time pass, as a host does. Returns what each of them is told.
fn pass(server: &Server, seconds: u64, players: [&mut Player; 2]) -> [Vec<Received>; 2] {
    let mut told = [Vec::new(), Vec::new()];
    for _ in 0..seconds {
        server.wait(1);
        server.world.expire(server.now());
        told[0].extend(players[0].pushed());
        told[1].extend(players[1].pushed());
    }
    told
}

/// Two Player Killers Lite next to each other, and their IDs.
async fn rivals(server: &Server) -> (Player, u32, Player, u32) {
    let (mut ari, ari_id) = enter(server, "Ari").await;
    let (mut bo, bo_id) = enter(server, "Bo").await;
    turn(&mut ari).await;
    turn(&mut bo).await;
    ari.pushed();
    bo.pushed();
    (ari, ari_id, bo, bo_id)
}

/// The first attacks the second until they fall. Returns what each of them was told.
async fn defeat(
    server: &Server,
    winner: &mut Player,
    loser: &mut Player,
    loser_id: u32,
) -> [Vec<Received>; 2] {
    winner.send(change_mode(CombatMode::MELEE)).await;
    let mut told = [winner.send(attack(loser_id)).await, Vec::new()];
    for _ in 0..2000 {
        let more = pass(server, 1, [&mut *winner, &mut *loser]);
        for (told, more) in told.iter_mut().zip(more) {
            told.extend(more);
        }
        if !deaths(&told[1]).is_empty() {
            return told;
        }
    }
    panic!("nobody died");
}

#[tokio::test]
async fn killers_fight_each_other() {
    let server = Server::new();
    let (mut ari, ari_id, mut bo, bo_id) = rivals(&server).await;
    let [by_ari, by_bo] = defeat(&server, &mut ari, &mut bo, bo_id).await;

    let hits: Vec<CombatHandleAttackerNotificationEvent> =
        all(&by_ari, GameEvent::CombatHandleAttackerNotificationEvent);
    let hurt: Vec<CombatHandleDefenderNotificationEvent> =
        all(&by_bo, GameEvent::CombatHandleDefenderNotificationEvent);
    assert!(hits.len() > 5, "{}", hits.len());
    assert_eq!(hits.len(), hurt.len());
    for (hit, hurt) in hits.iter().zip(&hurt) {
        assert_eq!((&*hit.defender_name, &*hurt.attacker_name), ("Bo", "Ari"));
        assert!(hit.damage > 0);
        assert_eq!(hit.damage, hurt.damage);
        // Everyone starts with 55 health here.
        assert_eq!(hit.damage_percent, f64::from(hit.damage) / 55.0);
        assert_eq!(hit.damage_percent, hurt.damage_percent);
        assert_eq!(
            (&hit.type_, hit.critical),
            (&hurt.type_, hurt.critical),
            "the same hit"
        );
    }
    let missed: Vec<CombatHandleEvasionAttackerNotificationEvent> = all(
        &by_ari,
        GameEvent::CombatHandleEvasionAttackerNotificationEvent,
    );
    let evaded: Vec<CombatHandleEvasionDefenderNotificationEvent> = all(
        &by_bo,
        GameEvent::CombatHandleEvasionDefenderNotificationEvent,
    );
    assert!(!missed.is_empty());
    assert_eq!(missed.len(), evaded.len());
    assert_eq!(missed[0].defender_name, "Bo");
    assert_eq!(evaded[0].attacker_name, "Ari");

    // In the captures, blood plays faster the less health is left, and both see it.
    for told in [&by_ari, &by_bo] {
        let scripts = told.iter().filter(|(opcode, _)| *opcode == SCRIPT);
        let scripts: Vec<EffectsPlayScriptType> = scripts.map(|it| read(&it.1)).collect();
        assert_eq!(scripts.len(), hits.len() + 1);
        for (script, hit) in scripts.iter().zip(&hits) {
            assert_eq!(script.object_id.0, bo_id);
            let range = 2.0 * hit.damage_percent..=(6.0 * hit.damage_percent).min(1.0);
            assert!(range.contains(&script.speed.into()), "{script:?} {hit:?}");
        }
    }

    // How it ended: both read about the same death.
    let killed: Vec<CombatHandleVictimNotificationEventOther> =
        all(&by_ari, GameEvent::CombatHandleVictimNotificationEventOther);
    let slain: Vec<CombatHandleVictimNotificationEventSelf> =
        all(&by_bo, GameEvent::CombatHandleVictimNotificationEventSelf);
    assert_eq!((killed.len(), slain.len()), (1, 1));
    assert!(killed[0].message.contains("Bo"), "{}", killed[0].message);
    assert!(slain[0].message.contains("Ari"), "{}", slain[0].message);
    for told in [&by_ari, &by_bo] {
        let deaths = deaths(told);
        assert_eq!(deaths.len(), 1);
        assert_eq!(deaths[0].killed_id.0, bo_id);
        assert_eq!(deaths[0].killer_id.0, ari_id);
    }
    // Nobody gets experience for it.
    server.wait(1);
    let after = ari.woken().await;
    let gains = by_ari.iter().chain(&after);
    assert_eq!(gains.filter(|(opcode, _)| *opcode == INT64).count(), 0);
}

/// Only for those who are ready to fight, as with monsters.
#[tokio::test]
async fn being_attacked_by_a_killer_costs_stamina() {
    for is_ready in [true, false] {
        let server = Server::new();
        let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
        if is_ready {
            bo.send(change_mode(CombatMode::MELEE)).await;
        }
        ari.send(change_mode(CombatMode::MELEE)).await;
        ari.send(attack(bo_id)).await;
        let [_, by_bo] = pass(&server, 20, [&mut ari, &mut bo]);
        let stamina = by_bo.iter().filter_map(|(opcode, payload)| {
            let is_vital = *opcode == S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
            let vital = is_vital
                .then(|| read::<QualitiesPrivateUpdateAttribute2ndLevel>(payload))
                .filter(|vital| vital.key == CurVitalId::CurrentStamina);
            vital.map(|vital| vital.value)
        });
        let stamina: Vec<u32> = stamina.collect();
        // It comes back too, so it only goes down if attacks take some.
        assert_eq!(!stamina.is_sorted(), is_ready, "{stamina:?}");
    }
}

#[tokio::test]
async fn armor_protects_from_killers_too() {
    /// The Pathwarden Helm and Plate Hauberk, which cover what high attacks hit.
    const ARMOR: [(u32, EquipMask); 2] = [
        (33607, EquipMask::HEAD),
        (
            33597,
            EquipMask::CHEST
                .union(EquipMask::ABDOMEN)
                .union(EquipMask::UPPER_ARMS)
                .union(EquipMask::LOWER_ARMS),
        ),
    ];
    // Up to 1.25, or 2.5 for a critical hit, and 0.36 times that with armor, rounded up
    for is_armored in [true, false] {
        let store = Arc::new(MemoryStore::new());
        let server = Server::with_store(store.clone());
        let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
        for (class, slots) in ARMOR.iter().filter(|_| is_armored) {
            let found = store.item_definitions(&[*class]).await.unwrap().remove(0);
            let given = store
                .give_item("Bo", Stack::new(found, 1).unwrap())
                .unwrap();
            let GiveItem::Given(item) = given else {
                panic!("couldn't give it: {given:?}");
            };
            bo.send(wear(item, *slots)).await;
        }
        let [by_ari, _] = defeat(&server, &mut ari, &mut bo, bo_id).await;
        let hits: Vec<CombatHandleAttackerNotificationEvent> =
            all(&by_ari, GameEvent::CombatHandleAttackerNotificationEvent);
        let always_1 = hits.iter().all(|hit| hit.damage == 1);
        assert_eq!(always_1, is_armored, "{hits:?}");
    }
}

/// As in ACE, unlike those that a monster kills.
#[tokio::test]
async fn killers_lose_nothing_to_each_other() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    let mut stats = store
        .get_stats(bo_id)
        .await
        .unwrap()
        .unwrap_or_else(CharacterStats::new);
    stats.level = 20;
    store.save_stats(bo_id, &stats).await.unwrap();
    let coins = store.item_definitions(&[PYREAL]).await.unwrap().remove(0);
    let coins = Stack::new(coins, 7).unwrap();
    store.give_item("Bo", coins).unwrap();
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    bo.conn.close().await;
    assert_eq!(store.list_items(bo_id).await.unwrap()[0].amount, 7);
    assert_eq!(store.corpses().await.unwrap(), []);
    // They aren't weaker either.
    let stats = store.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 0);
    assert_eq!(stats.deaths, Default::default());
}

/// What someone with Enduring Enchantment has after a player killed them: how many good and bad
/// spells, and which of the events and texts about that they got.
async fn left_after(
    store: &MemoryStore,
    server: &Server,
    [winner, loser]: [&mut Player; 2],
    loser_id: u32,
) -> ([usize; 2], Vec<&'static str>) {
    // Someone casts both on them.
    let mut stats = store.get_stats(loser_id).await.unwrap().unwrap();
    assert!(stats.augmentations.add(Augmentation::LastingSpells));
    let spell = |number: u16, kind: EnchantmentTypeFlags| {
        serde_json::json!({
            "spell": number, "category": number, "power": 1, "caster": 1, "duration": 9000,
            "until": 9000, "change": { "kind": kind.bits(), "key": 0, "points": 0.0 },
        })
    };
    let good = EnchantmentTypeFlags::BENEFICIAL;
    let all = [spell(18, good), spell(25, EnchantmentTypeFlags::empty())];
    let all = serde_json::json!({ "spells": all });
    stats.enchantments = serde_json::from_value(all).unwrap();
    store.save_stats(loser_id, &stats).await.unwrap();

    defeat(server, winner, loser, loser_id).await;
    let [_, mut told] = pass(server, 2, [&mut *winner, &mut *loser]);
    told.extend(loser.woken().await);
    let stats = store.get_stats(loser_id).await.unwrap().unwrap();
    let spells = serde_json::to_value(&stats.enchantments).unwrap();
    let spells = spells["spells"].as_array().unwrap().clone();
    let count = |number: u16| spells.iter().filter(|it| it["spell"] == number).count();
    let mut heard = Vec::new();
    for (event, name) in [
        (GameEvent::MagicPurgeEnchantments, "all"),
        (GameEvent::MagicPurgeBadEnchantments, "bad"),
    ] {
        heard.extend(events(&told, event as u32).iter().map(|_| name));
    }
    let texts = told.iter().filter(|(opcode, _)| *opcode == TEXT);
    let mut texts = texts.map(|(_, payload)| read::<CommunicationTextboxString>(payload).text);
    if texts.any(|it| it.starts_with("Your augmentation prevents the tides of death")) {
        heard.push("text");
    }
    ([count(18), count(25)], heard)
}

/// In the captures, all 30 whom Player Killers Lite killed kept them, and all 21 lost them whom a
/// Player Killer did. The gem says the same.
#[tokio::test]
async fn enduring_enchantment_only_works_against_killers_who_are_lite() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    let left = left_after(&store, &server, [&mut ari, &mut bo], bo_id).await;
    assert_eq!(left, ([1, 0], vec!["bad", "text"]));

    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    let left = left_after(&store, &server, [&mut ari, &mut bo], bo_id).await;
    assert_eq!(left, ([0, 0], vec!["all"]));
}

#[tokio::test]
async fn a_killer_who_loses_is_none_anymore() {
    let server = Server::new();
    let (mut ari, ari_id, mut bo, bo_id) = rivals(&server).await;
    let [by_ari, by_bo] = defeat(&server, &mut ari, &mut bo, bo_id).await;
    let status = |told: &[Received], id| -> Vec<Told> {
        let is_status = |it: &Told| matches!(it, Status(of, ..) if *of == id);
        statuses(told).into_iter().filter(is_status).collect()
    };
    assert_eq!(status(&by_ari, bo_id), []);
    assert_eq!(status(&by_bo, bo_id), []);

    // That's when they come back, as in the captures.
    let [by_ari, by_bo] = pass(&server, 2, [&mut ari, &mut bo]);
    assert_eq!(status(&by_ari, bo_id), [Status(bo_id, NOT_A_KILLER, 2)]);
    assert_eq!(status(&by_bo, bo_id), [Status(bo_id, NOT_A_KILLER, 2)]);
    let reasons = statuses(&by_bo).into_iter();
    let reasons = reasons.filter(|it| matches!(it, Refused(_)));
    let reasons: Vec<Told> = reasons.collect();
    assert_eq!(reasons, [Refused(WeenieError::YouAreNonPKAgain)]);
    assert_eq!(status_of(&mut ari, bo_id).await, Some(NOT_A_KILLER));
    assert_eq!(status_of(&mut bo, ari_id).await, Some(LITE));

    // Hosts wake the connection now, to store that death ended their spells. There were
    // none, so nobody is told.
    assert_eq!(bo.conn.wakes_in(), Some(Duration::ZERO));
    assert_eq!(bo.woken().await, []);

    // Nobody can attack them anymore, until they want to fight again.
    bo.send(loaded()).await;
    ari.pushed();
    let refused = ari.send(attack(bo_id)).await;
    let error = WeenieErrorWithString::YouFailToAffectTheyAreNotPK;
    assert_eq!(refusals(&refused), [(error, "Bo".into())]);
    turn(&mut bo).await;
    ari.pushed();
    assert_eq!(refusals(&ari.send(attack(bo_id)).await), []);

    // The lifestone still protects them, although they were ready for the next fight.
    let [by_ari, by_bo] = pass(&server, 10, [&mut ari, &mut bo]);
    let protected = Refused(WeenieError::LifestoneMagicProtectsYou);
    assert!(statuses(&by_bo).contains(&protected));
    for told in [&by_ari, &by_bo] {
        let scripts = told.iter().filter(|(opcode, _)| *opcode == SCRIPT);
        let scripts: Vec<EffectsPlayScriptType> = scripts.map(|it| read(&it.1)).collect();
        assert!(!scripts.is_empty());
        let shield = 0x33;
        assert!(scripts.iter().all(|it| it.script_type == shield));
    }
}

#[tokio::test]
async fn only_killers_can_attack_killers() {
    let server = Server::new();
    let (mut ari, ari_id) = enter(&server, "Ari").await;
    let (mut bo, bo_id) = enter(&server, "Bo").await;
    let cancelled = [WeenieError::ActionCancelled as u32];
    for player in [&mut ari, &mut bo] {
        player.send(change_mode(CombatMode::MELEE)).await;
    }
    use WeenieErrorWithString::{YouFailToAffectTheyAreNotPK, YouFailToAffectYouAreNotPK};
    // Neither of them is one. Whom it would have been about doesn't hear of it.
    let received = ari.send(attack(bo_id)).await;
    let you_are_not = |name: &str| [(YouFailToAffectYouAreNotPK, name.to_owned())];
    assert_eq!(refusals(&received), you_are_not("Bo"));
    assert_eq!(done(&received), cancelled);
    assert_eq!(refusals(&bo.pushed()), []);

    turn(&mut ari).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari.send(attack(bo_id)).await;
    let they_are_not = [(YouFailToAffectTheyAreNotPK, "Bo".to_owned())];
    assert_eq!(refusals(&received), they_are_not);
    assert_eq!(done(&received), cancelled);
    let received = bo.send(attack(ari_id)).await;
    assert_eq!(refusals(&received), you_are_not("Ari"));

    // Nor can they attack themselves.
    let received = ari.send(attack(ari_id)).await;
    assert_eq!(refusals(&received), []);
    assert_eq!(done(&received), cancelled);
    let [by_ari, by_bo] = pass(&server, 5, [&mut ari, &mut bo]);
    for told in [by_ari, by_bo] {
        assert!(told.iter().all(|(opcode, _)| *opcode != SCRIPT));
    }
}

/// Clients can send any ID.
#[tokio::test]
async fn attacking_tells_nothing_about_those_out_of_sight() {
    let server = Server::new();
    let (mut ari, _) = enter(&server, "Ari").await;
    let (mut bo, bo_id) = enter(&server, "Bo").await;
    common::running::run(&mut bo, &server, 0.0, 400.0).await;
    ari.pushed();
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari.send(attack(bo_id)).await;
    assert_eq!(refusals(&received), []);
    assert_eq!(done(&received), [WeenieError::ActionCancelled as u32]);
}

/// The first attacks the second until it hits once. Returns when that was.
async fn hit(server: &Server, by: &mut Player, target: &mut Player, target_id: u32) -> f64 {
    by.send(change_mode(CombatMode::MELEE)).await;
    by.send(attack(target_id)).await;
    for _ in 0..200 {
        let [_, told] = pass(server, 1, [&mut *by, &mut *target]);
        let hurt: Vec<CombatHandleDefenderNotificationEvent> =
            all(&told, GameEvent::CombatHandleDefenderNotificationEvent);
        if !hurt.is_empty() {
            by.send(game_action(GameAction::CombatCancelAttack as u32, &[]))
                .await;
            by.send(change_mode(CombatMode::NON_COMBAT)).await;
            return server.now();
        }
    }
    panic!("nobody was hit");
}

fn errors(received: &[Received]) -> Vec<WeenieError> {
    let errors = all(received, GameEvent::CommunicationWeenieError).into_iter();
    errors
        .map(|it: CommunicationWeenieError| it.type_)
        .collect()
}

const RECALLS: [GameAction; 3] = [
    GameAction::CharacterTeleToLifestone,
    GameAction::HouseTeleToHouse,
    GameAction::CharacterTeleToMarketplace,
];
const TELEPORT: u32 = 0xF751;
const TOO_RECENTLY: [WeenieError; 1] = [WeenieError::YouHaveBeenInPKBattleTooRecently];

/// A server with a portal 2 m from where players start.
fn with_portal() -> (Server, u32) {
    let [cave, ..] = temporary();
    let id = cave.id;
    let near = PortalRecord {
        cell: 0xA9B4_0019,
        x: 86.0,
        y: 7.1,
        z: 94.005,
        ..cave
    };
    let store = MemoryStore::new().with_portals(vec![near]);
    (Server::with_store(Arc::new(store)), id)
}

async fn go_through(player: &mut Player, portal: u32) -> Vec<Received> {
    let mut received = player
        .send(game_action(
            GameAction::InventoryUseEvent as u32,
            &words(&[portal]),
        ))
        .await;
    received.extend(player.wake().await);
    received
}

/// In the captures, portals refused players for up to 19.8 seconds after a hit. That
/// recalls do too is from ACE.
#[tokio::test]
async fn nobody_gets_away_for_20_seconds_after_a_hit() {
    let (server, portal) = with_portal();
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    let at = hit(&server, &mut ari, &mut bo, bo_id).await;
    for player in [&mut ari, &mut bo] {
        for recall in RECALLS {
            let received = player.send(game_action(recall as u32, &[])).await;
            assert_eq!(errors(&received), TOO_RECENTLY);
            assert!(!opcodes(&received).contains(&TELEPORT));
        }
        let received = go_through(player, portal).await;
        assert_eq!(errors(&received), TOO_RECENTLY);
        assert!(!opcodes(&received).contains(&TELEPORT));
    }
    // Not even just before it's over.
    server.wait((at + 19.0 - server.now()) as u64);
    let recall = || game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
    assert_eq!(errors(&ari.send(recall()).await), TOO_RECENTLY);

    server.wait(2);
    let received = ari.send(recall()).await;
    assert_eq!(errors(&received), []);
    let texts = common::allegiance::texts(&received);
    assert_eq!(texts, ["Ari is recalling to the lifestone."]);
    let received = go_through(&mut bo, portal).await;
    assert!(opcodes(&received).contains(&TELEPORT));
}

/// As in ACE, only the start of a recall counts.
#[tokio::test]
async fn a_hit_does_not_stop_a_recall() {
    let server = Server::new();
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    let mut hits = 0;
    // Each time, it can miss for 15 seconds.
    for _ in 0..20 {
        ari.send(change_mode(CombatMode::MELEE)).await;
        let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
        let started = bo.send(recall).await;
        assert_eq!(errors(&started), []);
        ari.send(attack(bo_id)).await;
        let [_, told] = pass(&server, 15, [&mut ari, &mut bo]);
        let hurt: Vec<CombatHandleDefenderNotificationEvent> =
            all(&told, GameEvent::CombatHandleDefenderNotificationEvent);
        hits = hurt.len();
        ari.send(change_mode(CombatMode::NON_COMBAT)).await;
        assert!(opcodes(&bo.woken().await).contains(&TELEPORT));
        bo.send(loaded()).await;
        if hits > 0 {
            break;
        }
        pass(&server, 20, [&mut ari, &mut bo]);
    }
    assert!(hits > 0);
}

const SET_STATE: u32 = 0xF74B;
const LOGGED_OFF: u32 = 0xF653;
const DELETED: u32 = 0xF747;

/// What a client is told about someone who logs off slowly.
#[derive(Debug, PartialEq)]
enum Slowly {
    Reads(String),
    /// Whether they're frozen now.
    Frozen(bool),
    Stands,
    LogsOut,
    Gone,
}

/// This leaves out what has nothing to do with it.
fn slowly(received: &[Received], id: u32) -> Vec<Slowly> {
    let one = |(opcode, payload): &Received| {
        Some(match *opcode {
            TEXT => {
                let text: CommunicationTextboxString = read(payload);
                assert_eq!(text.type_, ChatFragmentType::Default, "{text:?}");
                Slowly::Reads(text.text)
            }
            SET_STATE => {
                let state: ItemSetState = read(payload);
                assert_eq!(state.object_id.0, id);
                Slowly::Frozen(match state.new_state.bits() {
                    0x0140_0408 => true,
                    0x0040_0408 => false,
                    other => panic!("{other:x}"),
                })
            }
            MOTION => {
                let motion: MovementSetObjectMovement = read(payload);
                let MovementData::Type0(data) = &motion.movement_data else {
                    panic!("{motion:?}");
                };
                assert_eq!((motion.object_id.0, data.autonomous), (id, 0));
                match &data.state.commands[..] {
                    [] => Slowly::Stands,
                    [command] => {
                        assert_eq!(command.command_id, Command::LogOut);
                        Slowly::LogsOut
                    }
                    _ => panic!("{data:?}"),
                }
            }
            LOGGED_OFF | DELETED => Slowly::Gone,
            _ => return None,
        })
    };
    received.iter().filter_map(one).collect()
}

/// All of it is from the captures, where it took 25.0 to 25.1 seconds.
#[tokio::test]
async fn logging_off_after_a_hit_takes_20_seconds_longer() {
    let server = Server::new();
    let (mut ari, ari_id, mut bo, bo_id) = rivals(&server).await;
    let at = hit(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 1, [&mut ari, &mut bo]);
    server.wait((at + 119.0 - server.now()) as u64);
    ari.pushed();
    bo.pushed();

    let received = ari.start_log_off().await;
    let text = "Beginning delayed player killer logoff...".to_owned();
    use Slowly::*;
    assert_eq!(
        slowly(&received, ari_id),
        [Reads(text), Stands, Frozen(true)]
    );
    let mut seen = slowly(&bo.pushed(), ari_id);
    seen.sort_by_key(|it| *it != Stands); // Clients can take them in any order.
    assert_eq!(seen, [Stands, Frozen(true)]);

    // They can only talk, and asking again changes nothing.
    assert_eq!(ari.start_log_off().await, []);
    let recall = game_action(GameAction::CharacterTeleToMarketplace as u32, &[]);
    assert_eq!(ari.send(recall).await, []);
    let [own, others] = pass(&server, 19, [&mut ari, &mut bo]);
    assert_eq!(slowly(&own, ari_id), []);
    assert_eq!(slowly(&others, ari_id), []);

    let [own, others] = pass(&server, 1, [&mut ari, &mut bo]);
    assert_eq!(slowly(&own, ari_id), [Frozen(false), LogsOut]);
    assert_eq!(slowly(&others, ari_id), [Frozen(false), LogsOut]);
    let [own, others] = pass(&server, 4, [&mut ari, &mut bo]);
    assert_eq!(slowly(&own, ari_id), []);
    assert_eq!(slowly(&others, ari_id), []);
    let [own, others] = pass(&server, 1, [&mut ari, &mut bo]);
    assert_eq!(slowly(&own, ari_id), [Gone]);
    assert_eq!(slowly(&others, ari_id), [Gone]);

    // By now, the hit was more than 2 minutes ago.
    let received = bo.start_log_off().await;
    assert_eq!(slowly(&received, bo_id), [LogsOut]);
}

/// Make a character one that has something to lose: a Player Killer of level 20 with money.
async fn endanger(store: &MemoryStore, name: &str, id: u32) {
    let mut stats = CharacterStats::new();
    stats.level = 20;
    stats.is_player_killer = true;
    store.save_stats(id, &stats).await.unwrap();
    let coins = store.item_definitions(&[PYREAL]).await.unwrap().remove(0);
    store
        .give_item(name, Stack::new(coins, 7).unwrap())
        .unwrap();
}

/// Two Player Killers next to each other who have something to lose, and their IDs.
async fn enemies(store: &MemoryStore, server: &Server) -> (Player, u32, Player, u32) {
    let [ari_id, bo_id] = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
    endanger(store, "Ari", ari_id).await;
    endanger(store, "Bo", bo_id).await;
    let mut ari = server.enter("Ari", ari_id).await;
    let mut bo = server.enter("Bo", bo_id).await;
    ari.send(loaded()).await;
    bo.send(loaded()).await;
    (ari, ari_id, bo, bo_id)
}

/// Unlike Player Killers Lite, they lose what everyone loses who dies.
#[tokio::test]
async fn player_killers_lose_things_to_each_other() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, ari_id, mut bo, bo_id) = enemies(&store, &server).await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    let corpses = store.corpses().await.unwrap();
    assert_eq!(corpses.len(), 1);
    assert_eq!(corpses[0].looter, Some(ari_id));
    assert_eq!(store.list_items(bo_id).await.unwrap()[0].amount, 3);
    let stats = store.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 5);
    assert!(stats.is_player_killer);

    // Nobody gets experience for it, but Asheron's altar knows about it.
    let experience = |stats: Option<CharacterStats>| stats.unwrap().total_experience;
    let before = experience(store.get_stats(ari_id).await.unwrap());
    ari.woken().await;
    let stats = store.get_stats(ari_id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, before);
    assert!(stats.killed_at.is_some());
}

/// The lines about who defeated whom, which everyone gets.
fn defeats(received: &[Received]) -> Vec<String> {
    let texts = received.iter().filter(|(opcode, _)| *opcode == TEXT);
    let texts = texts.map(|(_, payload)| read::<CommunicationTextboxString>(payload));
    let defeats = texts.filter(|it| it.text.contains(" has defeated "));
    defeats
        .map(|it| {
            assert_eq!(it.type_, ChatFragmentType::Default);
            it.text
        })
        .collect()
}

/// The text is that of the captures from Darktide, where it came right before the news
/// for whoever died.
#[tokio::test]
async fn everyone_reads_who_defeated_a_player_killer() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut cid, _) = enter(&server, "Cid").await;
    cid.send(stand_at(1, [10.0, 10.0, 94.005])).await;
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    cid.pushed();
    let [by_ari, by_bo] = defeat(&server, &mut ari, &mut bo, bo_id).await;
    let line = "Ari has defeated Bo! The kill occurred at 42.1N, 33.6E\n[PKDe]";
    for told in [&by_ari, &by_bo, &cid.pushed()] {
        assert_eq!(defeats(told), [line]);
    }
    let line = by_bo
        .iter()
        .position(|it| it.0 == TEXT && !defeats(std::slice::from_ref(it)).is_empty());
    let own = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
    let fell = |it: &Received| !events(std::slice::from_ref(it), own).is_empty();
    assert!(line.unwrap() < by_bo.iter().position(fell).unwrap());
}

/// Clients leave out the lines unless this option is on. As in ACE, it is for new
/// characters, which had it in retail (`CharacterCreateSetDefaultCharacterOptions`).
#[tokio::test]
async fn players_can_choose_not_to_read_who_was_defeated() {
    let server = Server::new();
    let id = server.add("Ari", "Ari").await;
    let mut ari = server.log_in("Ari").await;
    let reads = |received: &[Received]| {
        let [description]: [LoginPlayerDescription; 1] =
            all(received, GameEvent::LoginPlayerDescription)
                .try_into()
                .unwrap();
        let options = description.player_module.option_flags.unwrap();
        CharacterOptions2::from_bits_retain(options).contains(CharacterOptions2::HEAR_PKDEATH)
    };
    assert!(reads(&ari.enter(id).await));
    let one = |on: bool| {
        // The number is from ACE's CharacterOption (`ListenToPKDeathMessages`).
        let data = words(&[0x34, on.into()]);
        game_action(GameAction::CharacterPlayerOptionChangedEvent as u32, &data)
    };
    let all_at_once = |options: CharacterOptions2| {
        // Flags for the second set, an empty first set, no spells, and the second set
        let data = words(&[0x40, 0, 0, options.bits()]);
        game_action(GameAction::CharacterCharacterOptionsEvent as u32, &data)
    };
    for (choice, expected) in [
        (one(false), false),
        (one(true), true),
        (all_at_once(CharacterOptions2::empty()), false),
        (all_at_once(CharacterOptions2::HEAR_PKDEATH), true),
    ] {
        ari.send(loaded()).await;
        assert_eq!(ari.send(choice).await, []);
        ari.log_off().await;
        assert_eq!(reads(&ari.enter(id).await), expected);
    }
}

#[tokio::test]
async fn nobody_else_reads_about_player_killers_lite() {
    let server = Server::new();
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    let [by_ari, by_bo] = defeat(&server, &mut ari, &mut bo, bo_id).await;
    assert_eq!(defeats(&by_ari), [""; 0]);
    assert_eq!(defeats(&by_bo), [""; 0]);
}

/// From when they're back, nobody can attack them for 5 minutes, as in the captures from
/// Darktide.
#[tokio::test]
async fn a_player_killer_who_dies_has_a_respite() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    let of_bo = |told: &[Received]| -> Vec<Told> {
        let is_other = |it: &Told| matches!(it, Status(of, ..) if *of != bo_id);
        let all = statuses(told).into_iter();
        all.filter(|it| !is_other(it)).collect()
    };
    let [by_ari, by_bo] = pass(&server, 2, [&mut ari, &mut bo]);
    let begins = Refused(WeenieError::YouAreTemporarilyNoLongerPK);
    let harmless = Status(bo_id, NOT_A_KILLER, 1);
    assert_eq!(of_bo(&by_bo), [begins, harmless.clone()]);
    assert!(of_bo(&by_ari).contains(&harmless));
    let started = server.now();
    bo.woken().await;
    bo.send(loaded()).await;

    // Nor can they become a Player Killer Lite meanwhile, as in ACE.
    let refused = told(&bo.send(pk_lite()).await);
    assert_eq!(refused, [Refused(WeenieError::OnlyNonPKsMayEnterPKLite)]);
    ari.pushed();
    let refused = ari.send(attack(bo_id)).await;
    let error = WeenieErrorWithString::YouFailToAffectTheyAreNotPK;
    assert_eq!(refusals(&refused), [(error, "Bo".into())]);

    for _ in 0..400 {
        bo.send(loaded()).await; // Clients never stay silent for long.
        let [by_ari, by_bo] = pass(&server, 1, [&mut ari, &mut bo]);
        let by_bo = of_bo(&by_bo);
        if !by_bo.is_empty() {
            let ends = Refused(WeenieError::YouArePKAgain);
            assert_eq!(by_bo, [ends, Status(bo_id, KILLER, 2)]);
            assert_eq!(of_bo(&by_ari), [Status(bo_id, KILLER, 2)]);
            let lasted = server.now() - started;
            assert!((297.0..=301.0).contains(&lasted), "{lasted}");
            return;
        }
    }
    panic!("it never ended");
}

/// The rest of the respite waits until they're back in the world.
#[tokio::test]
async fn logging_off_does_not_end_a_respite() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    bo.conn.close().await;
    for _ in 0..600 {
        server.wait(1);
        server.world.expire(server.now());
    }
    let mut bo = server.enter("Bo", bo_id).await;
    ari.pushed();
    assert_eq!(status_of(&mut ari, bo_id).await, Some(NOT_A_KILLER));
    let [_, by_bo] = pass(&server, 5, [&mut ari, &mut bo]);
    assert_eq!(statuses(&by_bo), []);
}

/// Nobody but the two of them can open the corpse, until one of them has closed it. The
/// text is that of the captures from Darktide.
#[tokio::test]
async fn only_the_killer_and_its_owner_can_loot_the_corpse() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    let (mut cid, _) = enter(&server, "Cid").await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    let corpse = store.corpses().await.unwrap()[0].id;
    let open = || game_action(GameAction::InventoryUseEvent as u32, &words(&[corpse]));
    let contents =
        |received: &[Received]| events(received, GameEvent::ItemOnViewContents as u32).len();

    cid.pushed();
    let refused = cid.send(open()).await;
    assert_eq!(contents(&refused), 0);
    let [status]: [CommunicationTransientString; 1] =
        all(&refused, GameEvent::CommunicationTransientString)
            .try_into()
            .unwrap();
    let text = "You may not loot the Corpse of Bo because the death was caused by a player killer.";
    assert_eq!(status.message, text);

    // Winners get closer first if they have to.
    ari.send(change_mode(CombatMode::NON_COMBAT)).await;
    assert_eq!(contents(&ari.send(open()).await), 1);
    ari.send(open()).await; // This closes it.
    assert_eq!(contents(&cid.send(open()).await), 1);
}

#[tokio::test]
async fn what_a_player_killer_loots_keeps_its_own_values() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let [ari_id, bo_id] = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
    endanger(&store, "Ari", ari_id).await;
    endanger(&store, "Bo", bo_id).await;
    let values = Values {
        value: Some(697),
        armor: Some(87),
        ..Values::default()
    };
    // They lose at least two items at this level, so this one for sure.
    let fill = Move::fill(
        store.list_items(bo_id).await.unwrap(),
        &[special(BUCKLER, values)],
    );
    let moved = store.move_items(bo_id, &fill).await.unwrap();
    let shield = moved.unwrap().new_ids[0];
    let mut ari = server.enter("Ari", ari_id).await;
    let mut bo = server.enter("Bo", bo_id).await;
    ari.send(loaded()).await;
    bo.send(loaded()).await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;

    let own = async |owner| {
        let items = store.list_items(owner).await.unwrap().into_iter();
        let item = items.map(|it| (it.id, it.own)).find(|it| it.0 == shield);
        item.map(|(_, own)| own.unwrap().to_string())
    };
    let expected = Some("value=697;armor=87".into());
    let corpse = store.corpses().await.unwrap()[0].id;
    assert_eq!(
        [own(bo_id).await, own(corpse).await],
        [None, expected.clone()]
    );
    ari.send(change_mode(CombatMode::NON_COMBAT)).await;
    let open = game_action(GameAction::InventoryUseEvent as u32, &words(&[corpse]));
    ari.send(open).await;
    ari.send(put(shield, ari_id, 0)).await;
    assert_eq!([own(corpse).await, own(ari_id).await], [None, expected]);
    let info = appraise(&mut ari, shield).await;
    let ints = info.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::ArmorLevel], 87);
}

/// Not even with a permission from before the death, or after it.
#[tokio::test]
async fn nobody_can_be_let_loot_the_corpse_of_someone_whom_a_player_killed() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    let (mut cid, _) = enter(&server, "Cid").await;
    // `AcceptCorpseLootingPermissions` in ACE's CharacterOption
    let accept = game_action(
        GameAction::CharacterPlayerOptionChangedEvent as u32,
        &words(&[0x10, 1]),
    );
    cid.send(accept).await;
    let permit = || {
        let permit = GameAction::CharacterAddPlayerPermission as u32;
        game_action(permit, &string_bytes("Cid"))
    };
    let is_text = |it: &&Received| it.0 == S2CMessage::CommunicationTextboxString as u32;
    bo.send(permit()).await;
    assert_eq!(cid.pushed().iter().filter(is_text).count(), 1);
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    let corpse = store.corpses().await.unwrap()[0].id;
    let open = || game_action(GameAction::InventoryUseEvent as u32, &words(&[corpse]));
    cid.pushed();
    for _ in 0..2 {
        let refused = cid.send(open()).await;
        assert!(events(&refused, GameEvent::ItemOnViewContents as u32).is_empty());
        assert_eq!(
            events(&refused, GameEvent::CommunicationTransientString as u32).len(),
            1
        );
        bo.send(permit()).await;
    }
}

/// Use `/die`, and wait until that's over. Returns what each of them is told.
async fn end_it(server: &Server, player: &mut Player, other: &mut Player) -> [Vec<Received>; 2] {
    player
        .send(game_action(GameAction::CharacterSuicide as u32, &[]))
        .await;
    let told = pass(server, 17, [&mut *player, &mut *other]);
    assert_eq!(deaths(&told[0]).len(), 1);
    player.woken().await;
    told
}

/// Whoever hurt a Player Killer most counts as the killer if they use `/die`. But nobody
/// reads who defeated them, and Asheron doesn't mind. All of that is as in ACE
/// (`HandleSuicide` and `Die` in `Player_Death.cs`).
#[tokio::test]
async fn player_killers_do_not_keep_their_things_by_dying_on_their_own() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, ari_id, mut bo, bo_id) = enemies(&store, &server).await;
    hit(&server, &mut ari, &mut bo, bo_id).await;
    let told = end_it(&server, &mut bo, &mut ari).await;
    for told in &told {
        assert_eq!(defeats(told), [""; 0]);
    }
    let corpses = store.corpses().await.unwrap();
    assert_eq!(corpses[0].looter, Some(ari_id));
    assert_eq!(corpses[0].killer, "Ari");
    ari.woken().await;
    let killer = store.get_stats(ari_id).await.unwrap().unwrap();
    assert_eq!(killer.killed_at, None);
    let stats = store.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 5);
    assert!(stats.respite_until.is_some());
}

#[tokio::test]
async fn player_killers_whom_nobody_hurt_have_no_respite_from_dying_on_their_own() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = enemies(&store, &server).await;
    end_it(&server, &mut bo, &mut ari).await;
    let corpses = store.corpses().await.unwrap();
    assert_eq!((corpses[0].looter, &*corpses[0].killer), (None, "Bo"));
    let stats = store.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.respite_until, None);
    assert!(stats.is_player_killer);
}

/// Also as in ACE.
#[tokio::test]
async fn player_killers_lite_who_were_hurt_lose_nothing_by_dying_on_their_own() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    hit(&server, &mut ari, &mut bo, bo_id).await;
    let [by_bo, _] = end_it(&server, &mut bo, &mut ari).await;
    let harmless = |it: &Told| matches!(it, Status(id, NOT_A_KILLER, _) if *id == bo_id);
    assert!(told(&by_bo).iter().any(harmless));
    assert_eq!(store.corpses().await.unwrap(), []);
    let stats = store.get_stats(bo_id).await.unwrap().unwrap_or_default();
    assert_eq!(stats.enchantments.vitae(), 0);
}

/// The second of these players hits the first, logs off and is killed while frozen.
/// They're Player Killers already, or become Lite ones. Instead of logging off, the
/// player can lose the connection.
async fn killed_while_frozen(
    store: &MemoryStore,
    server: &Server,
    [ari_id, bo_id]: [u32; 2],
    is_lite: bool,
    is_cut_off: bool,
) -> [Player; 2] {
    let nearly_dead = Played {
        vitals: Some([1, 100, 100]),
        ..Played::default()
    };
    // Every attack can miss.
    for _ in 0..50 {
        store.save_played(bo_id, nearly_dead).await.unwrap();
        let mut ari = server.enter("Ari", ari_id).await;
        let mut bo = server.enter("Bo", bo_id).await;
        for player in [&mut ari, &mut bo] {
            player.send(loaded()).await;
            if is_lite {
                turn(player).await;
            }
        }
        hit(server, &mut bo, &mut ari, ari_id).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        ari.pushed();
        if is_cut_off {
            bo.conn.close().await;
        } else {
            bo.start_log_off().await;
        }
        bo.pushed(); // This stores what they played.
        ari.send(attack(bo_id)).await;
        for _ in 0..17 {
            let [told, _] = pass(server, 1, [&mut ari, &mut bo]);
            if !deaths(&told).is_empty() {
                return [ari, bo];
            }
        }
        ari.conn.close().await;
        bo.conn.close().await;
        for _ in 0..200 {
            server.wait(1);
            server.world.expire(server.now());
        }
    }
    panic!("nobody died");
}

/// As in ACE (`Player_Death.cs`): the wait goes on, so they come back first and log off
/// from there.
#[tokio::test]
async fn someone_killed_while_frozen_comes_back_before_logging_off() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let ids = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
    let [mut ari, mut bo] = killed_while_frozen(&store, &server, ids, true, false).await;
    let bo_id = ids[1];
    let [own, _] = pass(&server, 2, [&mut bo, &mut ari]);
    assert!(opcodes(&own).contains(&TELEPORT));
    assert_eq!(
        slowly(&bo.send(loaded()).await, bo_id),
        [Slowly::Frozen(true)]
    );

    let mut told = Vec::new();
    for _ in 0..25 {
        let [own, _] = pass(&server, 1, [&mut bo, &mut ari]);
        told.extend(slowly(&own, bo_id));
    }
    use Slowly::*;
    assert_eq!(told, [Frozen(false), LogsOut, Gone]);
}

/// Like everyone else, they leave their corpse when they're back, not when they're gone.
#[tokio::test]
async fn someone_killed_while_frozen_leaves_a_corpse() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let ids = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
    endanger(&store, "Ari", ids[0]).await;
    endanger(&store, "Bo", ids[1]).await;
    let [mut ari, mut bo] = killed_while_frozen(&store, &server, ids, false, false).await;
    assert_eq!(store.corpses().await.unwrap(), []);
    pass(&server, 2, [&mut ari, &mut bo]);
    assert_eq!(bo.conn.wakes_in(), Some(Duration::ZERO));
    bo.woken().await;
    assert_eq!(store.corpses().await.unwrap().len(), 1);
    let stats = store.get_stats(ids[1]).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 5);
}

/// Nobody stored their death then, as their connection was gone.
#[tokio::test]
async fn someone_killed_after_losing_the_connection_has_a_respite_too() {
    let store = MemoryStore::new();
    let server = Server::with_store(Arc::new(store.clone()));
    let ids = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
    endanger(&store, "Ari", ids[0]).await;
    endanger(&store, "Bo", ids[1]).await;
    let [mut ari, _bo] = killed_while_frozen(&store, &server, ids, false, true).await;
    for _ in 0..60 {
        server.wait(1);
        server.world.expire(server.now());
    }
    let mut bo = server.enter("Bo", ids[1]).await;
    ari.pushed();
    assert_eq!(status_of(&mut bo, ids[1]).await, Some(NOT_A_KILLER));
    bo.woken().await;
    let stats = store.get_stats(ids[1]).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 5);
    assert!(stats.respite_until.is_some());
    let [_, by_bo] = pass(&server, 5, [&mut ari, &mut bo]);
    assert_eq!(statuses(&by_bo), []);
}

/// Their old connection still plays them until they're in the world.
#[tokio::test]
async fn someone_killed_while_they_log_in_again_has_a_respite_too() {
    let mut killed = 0;
    for uses in 0.. {
        let inner = MemoryStore::new();
        let mut store = FlakyStore::default();
        store.inner = inner.clone();
        let store = Arc::new(store);
        // Whoever comes next loads them, which takes a while.
        store.failing_portals.store(true, Ordering::Relaxed);
        let server = Server::with_store(store.clone());
        let ids = [server.add("Ari", "Ari").await, server.add("Bo", "Bo").await];
        endanger(&inner, "Ari", ids[0]).await;
        endanger(&inner, "Bo", ids[1]).await;
        let bo_id = ids[1];
        let nearly_dead = Played {
            vitals: Some([1, 100, 100]),
            ..Played::default()
        };
        inner.save_played(bo_id, nearly_dead).await.unwrap();
        let mut ari = server.enter("Ari", ids[0]).await;
        let mut old = server.enter("Bo", bo_id).await;
        ari.send(loaded()).await;
        old.send(loaded()).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        ari.pushed();
        ari.send(attack(bo_id)).await;

        store.failing_portals.store(false, Ordering::Relaxed);
        let mut bo = server.log_in("Bo").await;
        let Ok(entering) = store.pause_after(uses, bo.enter(bo_id)) else {
            break;
        };
        let mut is_dead = false;
        for _ in 0..600 {
            server.wait_millis(100);
            server.world.expire(server.now());
            is_dead = is_dead || !deaths(&ari.pushed()).is_empty();
            if is_dead {
                break;
            }
        }
        let is_in = entered(&entering.await);
        if !is_dead || !is_in {
            continue;
        }
        killed += 1;
        let status = status_of(&mut bo, bo_id).await;
        assert_eq!(status, Some(NOT_A_KILLER), "after {uses}");
    }
    assert!(killed > 0);
}

/// Closing the client is no way out, and neither is coming back at once.
#[tokio::test]
async fn losing_the_connection_after_a_hit_takes_as_long() {
    let server = Server::new();
    let in_world = CharacterErrorType::EnterGameCharacterInWorld as u32;
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    // The first connection may not know yet that it's lost.
    for is_known in [true, false] {
        hit(&server, &mut ari, &mut bo, bo_id).await;
        ari.pushed();
        if is_known {
            bo.conn.close().await;
        }
        let mut again = server.log_in("Bo").await;
        assert_eq!(error(&again.enter(bo_id).await), in_world);
        let seen = ari.pushed();
        if is_known {
            assert!(slowly(&seen, bo_id).contains(&Slowly::Frozen(true)));
        } else {
            // They look like someone else, as with anyone whom another connection plays.
            let state = &object(&seen, bo_id).unwrap().physics_description.state;
            assert_eq!(state.bits(), 0x0140_0408);
        }
        let [_, _] = pass(&server, 19, [&mut ari, &mut again]);
        assert_eq!(error(&again.enter(bo_id).await), in_world);
        pass(&server, 6, [&mut ari, &mut again]);
        assert!(entered(&again.enter(bo_id).await));
        again.send(loaded()).await;
        bo = again;
        assert_eq!(status_of(&mut bo, bo_id).await, Some(NOT_A_KILLER));
        turn(&mut bo).await;
    }
}

/// Whoever loses isn't a killer anymore. In the captures, they recalled 10 seconds later.
#[tokio::test]
async fn the_loser_does_not_have_to_wait() {
    let server = Server::new();
    let (mut ari, _, mut bo, bo_id) = rivals(&server).await;
    defeat(&server, &mut ari, &mut bo, bo_id).await;
    pass(&server, 2, [&mut ari, &mut bo]);
    bo.woken().await;
    bo.send(loaded()).await;
    let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
    assert_eq!(errors(&bo.send(recall.clone()).await), []);
    assert_eq!(errors(&ari.send(recall).await), TOO_RECENTLY);
    let received = bo.start_log_off().await;
    assert_eq!(slowly(&received, bo_id), [Slowly::LogsOut]);
}

#[test]
fn values_have_the_numbers_of_retail_captures() {
    assert_eq!(TOO_RECENTLY.map(|it| it as u32), [0x4CC]);
    assert_eq!(Command::LogOut as u16, 0x11E);
    assert_eq!(CharacterOptions2::HEAR_PKDEATH.bits(), 0x200_0000);
    assert_eq!(CharacterErrorType::EnterGameCharacterInWorld as u32, 0xD);
    assert_eq!(GameAction::CharacterEnterPKLite as u32, 0x28F);
    assert_eq!(Command::EnterPKLite as u16, 0x167);
    assert_eq!(WeenieError::YouAreNowPKLite as u32, 0x508);
    assert_eq!(WeenieError::YouAreNonPKAgain as u32, 0x504);
    let error = |error: WeenieErrorWithString| error as u32;
    assert_eq!(
        error(WeenieErrorWithString::YouFailToAffectYouAreNotPK),
        0x51
    );
    assert_eq!(
        error(WeenieErrorWithString::YouFailToAffectTheyAreNotPK),
        0x52
    );
    assert_eq!(
        error(WeenieErrorWithString::FailsToAffectYouTheyAreNotPK),
        0x4F6
    );
    assert_eq!(
        error(WeenieErrorWithString::FailsToAffectYouYouAreNotPK),
        0x4F7
    );
    assert_eq!(WeenieError::YoureTooBusy as u32, 0x1D);
    assert_eq!(WeenieError::YouHaveMovedTooFar as u32, 0x498);
    assert_eq!(ChatFragmentType::Recall as u32, 0x17);
    assert_eq!(Sound::Open as u32, 0x42);
    assert_eq!(PropertyInt::PlayerKillerStatus as u32, 134);
    assert_eq!(LITE_FLAG.bits(), 0x0200_0000);
    // This one is from ACE's WeenieError.cs.
    assert_eq!(WeenieError::OnlyNonPKsMayEnterPKLite as u32, 0x507);
}
