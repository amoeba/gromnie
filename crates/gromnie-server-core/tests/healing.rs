//! Integration tests for healing kits. The messages, their order and the times are those
//! of about 25,000 uses in retail captures from January 2017, unless a test says
//! something else.

#[path = "common/afflicted.rs"]
mod afflicted;
#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use afflicted::afflicted;
use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, CurVitalId, GameAction, GameEvent, PropertyInt, S2CMessage,
    SkillId, StanceMode, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{CombatHandleAttackDoneEvent, ItemUseDone};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, ItemCreateObject, MovementSetObjectMovement,
    QualitiesPrivateUpdateAttribute2ndLevel, QualitiesUpdateInt,
};
use asheron_rs::types::MovementData;
use common::allegiance::events;
use common::items::*;
use common::vendors::vendor;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Played, Store};

const KIT: u32 = 628;
const HEALING: u32 = SkillId::Healing as u32;

/// What a client is told while someone heals.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// This character makes a gesture in this stance, for the nth time, and whether
    /// that's its player's doing.
    Heals(u32, StanceMode, Command, u16),
    /// The player's attack is over, for this reason.
    AttackEnds(u32),
    Vital(CurVitalId, u32),
    /// How often an item can still be used, and the number of the change.
    Uses(u32, i32, u8),
    /// Some other motion.
    Stands(u32, StanceMode),
    Item(Told),
}
use Seen::*;

const PEACE: StanceMode = StanceMode::NonCombat;
const FISTS: StanceMode = StanceMode::HandCombat;
const CANCELLED: u32 = WeenieError::ActionCancelled as u32;

fn seen(received: &[Received]) -> Vec<Seen> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |other: S2CMessage| *opcode == other as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            let id = event.object_id.0;
            return match &data.state.commands[..] {
                [] => Stands(id, data.stance),
                [heal] => {
                    assert_eq!(heal.speed, 1.0);
                    let command = heal.command_id.clone();
                    Heals(id, data.stance, command, heal.packed_sequence)
                }
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel) {
            let update: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
            return Vital(update.key, update.value);
        }
        if is(S2CMessage::QualitiesUpdateInt) {
            let update: QualitiesUpdateInt = read(payload);
            assert_eq!(update.key, PropertyInt::Structure);
            return Uses(update.object_id.0, update.value, update.sequence);
        }
        let done = GameEvent::CombatHandleAttackDoneEvent as u32;
        if *opcode == GAME_EVENT && payload[8..12] == done.to_le_bytes() {
            return AttackEnds(read::<CombatHandleAttackDoneEvent>(&payload[12..]).number);
        }
        Item(match told(std::slice::from_ref(message)).remove(0) {
            // Whether it's an expert heal is up to chance.
            Told::Text(text) => Told::Text(text.replace("You expertly heal", "You heal")),
            other => other,
        })
    };
    without_practice(received).iter().map(one).collect()
}

fn text(text: &str) -> Seen {
    Item(Told::Text(text.into()))
}

fn done(reason: WeenieError) -> Seen {
    Item(Told::Used(reason))
}

fn health(value: u32) -> Seen {
    Vital(CurVitalId::CurrentHealth, value)
}

fn stamina(value: u32) -> Seen {
    Vital(CurVitalId::CurrentStamina, value)
}

fn use_on(item: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[item, target])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    action(GameAction::CombatChangeCombatMode, &[mode.bits()])
}

/// How someone heals.
#[derive(Clone, Copy, PartialEq)]
enum Skill {
    None,
    /// So well that it always works, and one heal is enough.
    Perfect,
    /// Too badly for someone who has lost thousands of points of health.
    Hopeless,
}

impl Player {
    /// How long it takes until something happens, in milliseconds.
    fn sleeps(&self) -> Option<u64> {
        let time = self.conn.wakes_in()?;
        Some((time.as_secs_f64() * 1000.0).round() as u64)
    }
}

/// Ari, who's this good at healing, has a kit.
async fn hospital(skill: Skill) -> (Test, u32) {
    hospital_with(MemoryStore::new().with_npcs(vec![vendor()]), skill).await
}

async fn hospital_with(store: MemoryStore, skill: Skill) -> (Test, u32) {
    let test = Test::with_store(store).await;
    let kit = test.give(KIT, 1).await;
    let mut stats = CharacterStats::new();
    if skill != Skill::None {
        let healing = skills::info(HEALING).unwrap();
        stats
            .train_skill(healing, healing.training_cost, 1)
            .unwrap();
    }
    if skill == Skill::Perfect {
        // Coordination and focus
        for attribute in &mut stats.attributes[3..5] {
            attribute.innate = 4000;
        }
    }
    if skill == Skill::Hopeless {
        // Endurance, which counts for health
        stats.attributes[1].innate = 8000;
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    test.hurt(test.ari, [55, 60, 60]).await;
    (test, kit)
}

impl Test {
    async fn hurt(&self, id: u32, vitals: [u32; 3]) {
        let played = Played {
            vitals: Some(vitals),
            ..Played::default()
        };
        self.store.inner.save_played(id, played).await.unwrap();
    }

    async fn vitals(&self, id: u32) -> [u32; 3] {
        let played = self.store.inner.save_played(id, Played::default()).await;
        played.unwrap().vitals.unwrap()
    }

    /// How often each of Ari's items can still be used, as it's stored.
    async fn uses(&self) -> Vec<(u32, Option<u16>)> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        items.iter().map(|item| (item.id, item.uses)).collect()
    }

    /// Use up Ari's only item until it has this many uses left.
    async fn wear_out(&self, kit: u32, left: u16) {
        let definitions = self.store.inner.item_definitions(&[KIT]).await.unwrap();
        let definitions = by_class(definitions);
        for _ in left..20 {
            let items = self.store.inner.list_items(self.ari).await.unwrap();
            let (inventory, _) = Inventory::new(items, &definitions);
            let deal = inventory.use_once(kit).unwrap().deal;
            let moved = self.store.inner.make_deal(self.ari, &deal).await.unwrap();
            assert!(moved.is_some());
        }
    }

    /// A player whose client has loaded the world.
    async fn arrive(&self, account: &str, id: u32) -> Player {
        let mut player = self.server.enter(account, id).await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        player.send(action(loaded, &[])).await;
        player.pushed();
        player
    }

    async fn lie_down(&self) -> Player {
        self.arrive("alice", self.ari).await
    }

    /// Bo, who has these vitals and stands next to Ari.
    async fn patient(&self, vitals: [u32; 3]) -> (u32, Player) {
        let bo = self.server.add("bob", "Bo").await;
        self.hurt(bo, vitals).await;
        (bo, self.arrive("bob", bo).await)
    }
}

#[tokio::test]
async fn a_kit_heals_for_stamina_and_one_of_its_uses() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 30, 60]).await;
    let me = test.ari;
    let mut ari = test.lie_down().await;

    let started = seen(&ari.send(use_on(kit, me)).await);
    let heals = Heals(me, PEACE, Command::SkillHealSelf, 1);
    assert_eq!(started, [heals, AttackEnds(CANCELLED)]);
    assert_eq!(ari.sleeps(), Some(1500));
    assert_eq!(test.vitals(me).await, [10, 30, 60]);
    assert_eq!(test.uses().await, [(kit, None)]);

    assert_eq!(
        seen(&ari.wake().await),
        [
            stamina(21),
            health(55),
            Uses(kit, 19, 1),
            text(
                "You heal yourself for 45 Health points. Your Handy Healing Kit has 19 uses left."
            ),
            done(WeenieError::None),
        ]
    );
    // All of it is stored at once.
    assert_eq!(test.vitals(me).await, [55, 21, 60]);
    assert_eq!(test.uses().await, [(kit, Some(19))]);
    assert_eq!(ari.sleeps(), None);
}

#[tokio::test]
async fn the_last_use_uses_up_the_kit() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.wear_out(kit, 2).await;
    test.hurt(test.ari, [54, 0, 60]).await;
    let me = test.ari;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, me)).await;
    // One point is free.
    assert_eq!(
        seen(&ari.wake().await),
        [
            health(55),
            Uses(kit, 1, 1),
            text("You heal yourself for 1 Health point. Your Handy Healing Kit has 1 use left."),
            done(WeenieError::None),
        ]
    );
    assert_eq!(test.uses().await, [(kit, Some(1))]);
    ari.log_off().await;

    test.hurt(me, [50, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, me)).await;
    assert_eq!(
        seen(&ari.wake().await),
        [
            Item(Told::Burden(0)),
            stamina(59),
            health(55),
            Item(Told::Gone(kit)),
            text("You heal yourself for 5 Health points. Your Handy Healing Kit is used up."),
            done(WeenieError::None),
        ]
    );
    assert_eq!(test.uses().await, []);
}

/// It costs no stamina.
#[tokio::test]
async fn failing_takes_a_use_too() {
    let (test, kit) = hospital(Skill::Hopeless).await;
    test.hurt(test.ari, [10, 30, 60]).await;
    let me = test.ari;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, me)).await;
    assert_eq!(
        seen(&ari.wake().await),
        [
            Uses(kit, 19, 1),
            text("You fail to heal yourself. Your Handy Healing Kit has 19 uses left."),
            done(WeenieError::None),
        ]
    );
    assert_eq!(test.uses().await, [(kit, Some(19))]);
    assert_eq!(test.vitals(me).await, [10, 30, 60]);
}

/// As in ACE. The captures have the same ratio.
#[tokio::test]
async fn someone_tired_heals_only_as_much_as_their_stamina_is_enough_for() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 4, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    let told = seen(&ari.wake().await);
    assert_eq!(told[..2], [stamina(0), health(30)]);
    assert_eq!(
        told[3],
        text("You heal yourself for 20 Health points. Your Handy Healing Kit has 19 uses left.")
    );
    assert_eq!(test.vitals(test.ari).await, [30, 0, 60]);
}

/// 19.9% of the heals in the captures were. Without stamina, nothing changes, so that one
/// character can go on.
#[tokio::test]
async fn some_heals_are_expert_ones() {
    let (test, _) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 0, 60]).await;
    for _ in 0..9 {
        test.give(KIT, 1).await;
    }
    let kits = test.uses().await;
    let mut ari = test.lie_down().await;
    let mut experts = 0;
    for (kit, _) in &kits {
        for _ in 0..20 {
            ari.send(use_on(*kit, test.ari)).await;
            let received = without_practice(&ari.wake().await);
            let text = received
                .iter()
                .find(|(opcode, _)| *opcode == S2CMessage::CommunicationTextboxString as u32);
            let text = read::<CommunicationTextboxString>(&text.unwrap().1).text;
            let is_expert = text.starts_with("You expertly heal yourself for 0 Health points.");
            assert!(is_expert || text.starts_with("You heal yourself for 0 Health points."));
            experts += u32::from(is_expert);
            if text.ends_with("used up.") {
                break;
            }
        }
    }
    // Anything else happens less than once in a billion times.
    assert!((8..85).contains(&experts), "{experts} of 200");
}

#[tokio::test]
async fn someone_ready_to_fight_heals_without_putting_their_hands_down() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let me = test.ari;
    let mut ari = test.lie_down().await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let started = seen(&ari.send(use_on(kit, me)).await);
    let heals = Heals(me, FISTS, Command::SkillHealSelf, 1);
    assert_eq!(started, [heals, AttackEnds(CANCELLED)]);
    assert_eq!(ari.sleeps(), Some(2360));

    // As in ACE, nobody attacks meanwhile.
    let data = [me + 1, AttackHeight::Medium as u32, 0];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &data);
    let busy = Item(Told::Mistake(WeenieError::YoureTooBusy));
    assert_eq!(seen(&ari.send(attack).await), [busy, AttackEnds(0)]);
    assert_eq!(seen(&ari.wake().await)[..2], [stamina(51), health(55)]);
}

#[tokio::test]
async fn a_player_heals_another_one() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let (bo, mut bob) = test.patient([10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    bob.pushed();
    let me = test.ari;
    let started = seen(&ari.send(use_on(kit, bo)).await);
    let heals = Heals(me, PEACE, Command::SkillHealOther, 1);
    assert_eq!(started, [heals.clone(), AttackEnds(CANCELLED)]);
    assert_eq!(seen(&bob.pushed()), [heals]);
    assert_eq!(ari.sleeps(), Some(2080));
    assert_eq!(
        seen(&ari.wake().await),
        [
            stamina(51),
            Uses(kit, 19, 1),
            text("You heal Bo for 45 Health points. Your Handy Healing Kit has 19 uses left."),
            done(WeenieError::None),
        ]
    );
    let expected = [health(55), text("Ari heals you for 45 Health points.")];
    assert_eq!(seen(&bob.pushed()), expected);
    assert_eq!(test.vitals(me).await[1], 51);
    bob.log_off().await;
    assert_eq!(test.vitals(bo).await, [55, 60, 60]);
}

/// The other player's text is ACE's, as no capture has it.
#[tokio::test]
async fn failing_to_heal_another_player_changes_nothing_for_them() {
    let (test, kit) = hospital(Skill::Hopeless).await;
    let mut stats = CharacterStats::new();
    stats.attributes[1].innate = 8000;
    let bo = test.server.add("bob", "Bo").await;
    test.store.inner.save_stats(bo, &stats).await.unwrap();
    test.hurt(bo, [10, 60, 60]).await;
    let mut bob = test.arrive("bob", bo).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, bo)).await;
    bob.pushed();
    assert_eq!(
        seen(&ari.wake().await),
        [
            Uses(kit, 19, 1),
            text("You fail to heal Bo. Your Handy Healing Kit has 19 uses left."),
            done(WeenieError::None),
        ]
    );
    assert_eq!(seen(&bob.pushed()), [text("Ari fails to heal you.")]);
}

/// The errors for someone healthy are from the captures, and the others ACE's.
#[tokio::test]
async fn some_things_cannot_be_healed() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let apple = test.give(APPLE, 1).await;
    let (bo, _bob) = test.patient([55, 60, 60]).await;
    let mut ari = test.lie_down().await;
    for (target, name) in [(test.ari, "Ari"), (bo, "Bo")] {
        let error = Told::Error(WeenieErrorWithString::IsAtFullHealth, name.into());
        let expected = [Item(error), done(WeenieError::None)];
        assert_eq!(seen(&ari.send(use_on(kit, target)).await), expected);
    }
    for target in [apple, kit, vendor().id, 0, bo + 100] {
        let expected = [done(WeenieError::YouCantHealThat)];
        assert_eq!(seen(&ari.send(use_on(kit, target)).await), expected);
    }
    assert_eq!(ari.sleeps(), None);
    assert_eq!(test.uses().await, [(kit, None), (apple, None)]);
}

/// As in ACE.
#[tokio::test]
async fn nobody_heals_in_the_air() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    // Straight up from where characters enter the world
    let place = [1.0, 0.0, 0.0, 5.0].into_iter().map(f32::to_le_bytes);
    let mut data = place.collect::<Vec<_>>().concat();
    data.extend(SPAWN_CELL.to_le_bytes());
    for value in SPAWN.into_iter().chain([1.0, 0.0, 0.0, 0.0]) {
        data.extend(value.to_le_bytes());
    }
    data.extend([1u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    ari.send(game_action(GameAction::MovementJump as u32, &data))
        .await;
    let expected = [done(WeenieError::YouCantDoThatWhileInTheAir)];
    assert_eq!(seen(&ari.send(use_on(kit, test.ari)).await), expected);
}

#[tokio::test]
async fn healing_takes_training() {
    let (test, kit) = hospital(Skill::None).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    let expected = [done(WeenieError::YouArentTrainedInHealing)];
    assert_eq!(seen(&ari.send(use_on(kit, test.ari)).await), expected);
    assert_eq!(ari.sleeps(), None);
}

/// What would be refused anyway is refused before the walk.
#[tokio::test]
async fn nobody_walks_to_someone_whom_they_cannot_heal() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let (bo, mut bob) = test.patient([60, 60, 60]).await;
    let mut ari = test.lie_down().await;
    let [x, y, z] = SPAWN;
    test.server.wait(10);
    bob.send(stand_at(1, [x - 8.0, y, z])).await;
    ari.pushed();
    let error = WeenieErrorWithString::IsAtFullHealth;
    let expected = [
        Item(Told::Error(error, "Bo".into())),
        done(WeenieError::None),
    ];
    assert_eq!(seen(&ari.send(use_on(kit, bo)).await), expected);
    assert_eq!(ari.sleeps(), None);
}

/// Those are in the captures.
#[tokio::test]
async fn nobody_heals_while_they_do_something_else() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let apple = test.give(APPLE, 1).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    let not_ready = [
        Item(Told::Status("You're not ready yet!".into())),
        done(WeenieError::None),
    ];
    assert_eq!(seen(&ari.send(use_on(kit, test.ari)).await), not_ready);
    let busy = [
        Item(Told::Mistake(WeenieError::YoureTooBusy)),
        done(WeenieError::None),
    ];
    let eat = action(GameAction::InventoryUseEvent, &[apple]);
    assert_eq!(seen(&ari.send(eat.clone()).await), busy);
    ari.wake().await;
    assert_eq!(test.uses().await, [(kit, Some(19)), (apple, None)]);

    ari.send(eat).await;
    assert_eq!(seen(&ari.send(use_on(kit, test.ari)).await), not_ready);
}

#[tokio::test]
async fn a_kit_that_is_gone_does_nothing() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    ari.send(drop_item(kit)).await;
    ari.pushed();
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
    assert_eq!(test.vitals(test.ari).await, [10, 60, 60]);
}

#[tokio::test]
async fn a_patient_who_left_is_not_healed() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let (bo, mut bob) = test.patient([10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, bo)).await;
    bob.log_off().await;
    ari.pushed();
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
    assert_eq!(test.uses().await, [(kit, None)]);
    assert_eq!(test.vitals(bo).await[0], 10);
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let failed = [done(WeenieError::ActionCancelled)];
    assert_eq!(seen(&ari.wake().await), failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.uses().await, [(kit, None)]);
    assert_eq!(test.vitals(test.ari).await, [10, 60, 60]);

    // The world didn't change either.
    ari.send(use_on(kit, test.ari)).await;
    let told = seen(&ari.wake().await);
    assert_eq!(told[..3], [stamina(51), health(55), Uses(kit, 19, 1)]);
}

#[tokio::test]
async fn leaving_ends_the_healing_and_keeps_the_kit() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    ari.log_off().await;
    assert_eq!(ari.sleeps(), None);
    assert_eq!(test.uses().await, [(kit, None)]);
    assert_eq!(test.vitals(test.ari).await[0], 10);
}

#[tokio::test]
async fn dying_ends_the_healing_and_keeps_the_kit() {
    let [mut drudge, ..] = monsters::temporary();
    drudge.idles.clear();
    let drudge = MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        // Ari is good at evading too.
        melee_attack: 1_000_000,
        ..drudge
    };
    let store = MemoryStore::new().with_monsters(vec![drudge]);
    let (test, kit) = hospital_with(store, Skill::Perfect).await;
    test.hurt(test.ari, [1, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(use_on(kit, test.ari)).await;
    let mut received = Vec::new();
    for _ in 0..10 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(ari.pushed());
    }
    let died = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
    assert_eq!(events(&received, died).len(), 1);
    let ended = events(&received, GameEvent::ItemUseDone as u32);
    let ended = ended.iter().map(|it| read::<ItemUseDone>(it).failure_type);
    let ended: Vec<WeenieError> = ended.collect();
    assert_eq!(ended, [WeenieError::ActionCancelled]);
    ari.wake().await;
    assert_eq!(test.uses().await, [(kit, None)]);
}

/// Otherwise the other player would get less than what they agreed to.
#[tokio::test]
async fn a_kit_that_is_offered_in_a_trade_cannot_be_used() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.hurt(test.ari, [10, 60, 60]).await;
    let (bo, mut bob) = test.patient([10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    let offer = action(GameAction::TradeAddToTrade, &[kit, 0]);
    let trade = action(GameAction::TradeOpenTradeNegotiations, &[test.ari]);
    bob.send(trade).await;
    ari.pushed();
    // Also if that's after it started
    ari.send(use_on(kit, test.ari)).await;
    ari.send(offer).await;
    let refused = [done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(seen(&ari.wake().await), refused);
    assert_eq!(seen(&ari.send(use_on(kit, test.ari)).await), refused);
    // Nor does the player walk to someone for it, which could end the trade.
    let [x, y, z] = SPAWN;
    test.server.wait(10);
    bob.send(stand_at(1, [x - 4.0, y, z])).await;
    ari.pushed();
    assert_eq!(seen(&ari.send(use_on(kit, bo)).await), refused);
    assert_eq!(ari.sleeps(), None);
    assert_eq!(test.uses().await, [(kit, None)]);
}

/// The rules are those of ACE. Two killers, or two others, can heal each other, and a
/// killer can heal someone who isn't one.
#[tokio::test]
async fn others_do_not_heal_player_killers() {
    let (test, kit) = hospital(Skill::Perfect).await;
    let (bo, mut bob) = test.patient([10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    let turn = action(GameAction::CharacterEnterPKLite, &[]);
    bob.send(turn.clone()).await;
    bob.wake().await;
    ari.pushed();
    let error = WeenieErrorWithString::YouFailToAffectNotSamePKType;
    let refused = [
        Item(Told::Error(error, "Bo".into())),
        done(WeenieError::None),
    ];
    assert_eq!(seen(&ari.send(use_on(kit, bo)).await), refused);

    ari.send(turn).await;
    ari.wake().await;
    ari.pushed();
    ari.send(use_on(kit, bo)).await;
    assert_eq!(ari.sleeps(), Some(2080));
    // As in ACE too: killers have to stay near where they started.
    let [x, y, z] = SPAWN;
    test.server.wait(1);
    ari.send(stand_at(1, [x + 6.0, y, z])).await;
    let told = seen(&ari.wake().await);
    let expected = [
        text("Your movement disrupted healing!"),
        done(WeenieError::None),
    ];
    assert_eq!(told, expected);
    assert_eq!(test.uses().await, [(kit, None)]);
}

/// Retail's header had both numbers, and a value that went down with the uses.
#[tokio::test]
async fn whoever_gets_a_used_kit_sees_how_often_they_can_use_it() {
    let (test, kit) = hospital(Skill::Perfect).await;
    test.wear_out(kit, 13).await;
    let (bo, mut bob) = test.patient([10, 60, 60]).await;
    let mut ari = test.lie_down().await;
    ari.send(drop_item(kit)).await;
    let shown = bob.pushed();
    let shown = shown
        .iter()
        .filter(|(opcode, _)| *opcode == S2CMessage::ItemCreateObject as u32);
    let mut shown = shown.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let item = shown.find(|it| it.object_id.0 == kit).unwrap();
    let about = item.weenie_description;
    assert_eq!((about.structure, about.max_structure), (Some(13), Some(20)));
    assert_eq!(about.value, Some(6));

    let seen = common::examining::examine(&mut bob, kit).await;
    let int = |key: PropertyInt| seen.ints.get(&(key as u32)).copied();
    assert_eq!(int(PropertyInt::Value), Some(6));
    assert_eq!(int(PropertyInt::BoostValue), Some(50));
    assert_eq!(int(PropertyInt::MaxStructure), Some(20));
    assert_eq!(int(PropertyInt::Structure), Some(13));
    assert_eq!(seen.floats, [(100, 1.0)].into());

    tell(&mut bob, put(kit, bo, 0)).await;
    let items = test.store.inner.list_items(bo).await.unwrap();
    assert_eq!(items[0].uses, Some(13));
}

/// Its rating of 5 leaves 45 / 1.05 points, for as much stamina as without it. As in ACE, that's
/// rounded to the nearest number, so someone who's only missing 1 point gets it.
#[tokio::test]
async fn a_festering_curse_makes_a_kit_heal_less() {
    for (missing, cost, gained, points) in
        [(45, 9, 43, "43 Health points"), (1, 0, 1, "1 Health point")]
    {
        let (test, kit) = hospital(Skill::Perfect).await;
        let store = &test.store.inner;
        let mut stats = store.get_stats(test.ari).await.unwrap().unwrap();
        stats = afflicted(stats, &[5371]);
        store.save_stats(test.ari, &stats).await.unwrap();
        test.hurt(test.ari, [55 - missing, 30, 60]).await;
        let mut ari = test.lie_down().await;
        ari.send(use_on(kit, test.ari)).await;
        let told = seen(&ari.wake().await);
        let expected =
            format!("You heal yourself for {points}. Your Handy Healing Kit has 19 uses left.");
        assert!(told.contains(&text(&expected)), "{told:?}");
        let health = 55 - missing + gained;
        assert_eq!(test.vitals(test.ari).await, [health, 30 - cost, 60]);
    }
}
