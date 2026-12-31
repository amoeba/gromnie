//! Integration tests for the golem that players summon with an essence. The messages, their order,
//! the texts and all numbers are from retail captures of January 2017, unless a test says otherwise.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, CombatMode, CreatureType, GameAction, GameEvent, HeritageGroup, PropertyInt,
    RadarBehavior, S2CMessage, SkillId, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{
    CombatQueryHealthResponse, CommunicationTransientString, CommunicationWeenieError,
    CommunicationWeenieErrorWithString, ItemUseDone, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, ItemCreateObject, ItemDeleteObject, QualitiesUpdateInt,
};
use common::examining::{appraise, examine};
use common::items::*;
use common::looks;
use common::running::{run, run_after};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::moderation::Role;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const ESSENCE: u32 = 48886;
/// The client's character is somewhere else now.
const TELEPORT: u32 = S2CMessage::EffectsPlayerTeleport as u32;
/// What clients call the cooldown: 0x8000, and the number that all essences share.
const COOLDOWN: u16 = 0x80D5;
/// The recall to the marketplace, which takes no time here and leads to where players arrive.
const RECALL: GameAction = GameAction::CharacterTeleToMarketplace;

#[derive(Clone, Debug, PartialEq)]
enum Heard {
    /// This many charges are left.
    Charges(u32, i32),
    /// A pet, and its owner
    Appears(u32, u32),
    Gone(u32),
    /// A cooldown, and how many seconds it lasts
    CoolsDown(u16, f64),
    Status(String),
    Says(String),
    Error(WeenieErrorWithString, String),
    Mistake(WeenieError),
    Done(WeenieError),
}
use Heard::*;

fn heard(received: &[Received]) -> Vec<Heard> {
    let one = |(opcode, payload): &Received| {
        let is = |it: S2CMessage| *opcode == it as u32;
        if is(S2CMessage::QualitiesUpdateInt) {
            let update: QualitiesUpdateInt = read(payload);
            let is_charge = update.key == PropertyInt::Structure;
            return is_charge.then_some(Charges(update.object_id.0, update.value));
        }
        if is(S2CMessage::ItemCreateObject) {
            let object: ItemCreateObject = read(payload);
            let owner = object.weenie_description.pet_owner_id?;
            return Some(Appears(object.object_id.0, owner.0));
        }
        if is(S2CMessage::ItemDeleteObject) {
            return Some(Gone(read::<ItemDeleteObject>(payload).object_id.0));
        }
        if is(S2CMessage::CommunicationTextboxString) {
            return Some(Says(read::<CommunicationTextboxString>(payload).text));
        }
        if *opcode != GAME_EVENT {
            return None;
        }
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let is = |it: GameEvent| event == it as u32;
        let payload = &payload[12..];
        if is(GameEvent::MagicUpdateEnchantment) {
            let it = read::<MagicUpdateEnchantment>(payload).enchantment;
            return Some(CoolsDown(it.id.id.0, it.duration));
        }
        if is(GameEvent::CommunicationTransientString) {
            return Some(Status(
                read::<CommunicationTransientString>(payload).message,
            ));
        }
        if is(GameEvent::CommunicationWeenieError) {
            return Some(Mistake(read::<CommunicationWeenieError>(payload).type_));
        }
        if is(GameEvent::CommunicationWeenieErrorWithString) {
            let error: CommunicationWeenieErrorWithString = read(payload);
            return Some(Error(error.type_, error.text));
        }
        is(GameEvent::ItemUseDone).then(|| Done(read::<ItemUseDone>(payload).failure_type))
    };
    received.iter().filter_map(one).collect()
}

/// Whoever this is summons with a skill of this much.
async fn learn(test: &Test, id: u32, level: u32) {
    let mut stats = CharacterStats::new();
    stats.welcome();
    stats.level = 10;
    let summoning = skills::info(SkillId::Summoning as u32).unwrap();
    stats
        .train_skill(summoning, summoning.training_cost, 1)
        .unwrap();
    // Endurance and Self, a third of which count.
    (stats.attributes[1].innate, stats.attributes[5].innate) = (0, 3 * level);
    assert_eq!(stats.skill_level(summoning), Some(level));
    test.store.inner.save_stats(id, &stats).await.unwrap();
}

/// Ari, who can summon, with this many essences.
async fn summoner(essences: usize) -> (Test, Vec<u32>) {
    summoner_in(MemoryStore::new(), essences).await
}

async fn summoner_in(store: MemoryStore, essences: usize) -> (Test, Vec<u32>) {
    summoner_only(store.with_monsters(monsters::pets()), essences).await
}

/// The same, with the monsters and pets of this store.
async fn summoner_only(store: MemoryStore, essences: usize) -> (Test, Vec<u32>) {
    let test = Test::with_store(store).await;
    learn(&test, test.ari, 50).await;
    let mut ids = Vec::new();
    for _ in 0..essences {
        ids.push(test.give(ESSENCE, 1).await);
    }
    (test, ids)
}

async fn loaded(player: &mut Player) {
    let loaded = action(GameAction::CharacterLoginCompleteNotification, &[]);
    player.send(loaded).await;
    player.pushed();
}

async fn bo(test: &Test) -> (Player, u32) {
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    loaded(&mut bo).await;
    (bo, id)
}

/// Ari with a golem, and Bo, who sees both.
struct Scene {
    test: Test,
    ari: Player,
    bo: Player,
    essence: u32,
    golem: u32,
}

impl Scene {
    /// This far from where recalls and lifestones take players.
    async fn at(meters: f32) -> Self {
        Self::in_store(MemoryStore::new(), meters).await
    }

    async fn in_store(store: MemoryStore, meters: f32) -> Self {
        let (test, essences) = summoner_in(store, 1).await;
        let (mut bo, _) = bo(&test).await;
        let mut ari = test.play().await;
        loaded(&mut ari).await;
        if meters > 0.0 {
            run(&mut bo, &test.server, 0.0, meters).await;
            run(&mut ari, &test.server, 0.0, meters).await;
        }
        bo.pushed();
        let golem = summon(&mut ari, essences[0]).await;
        let mut scene = Self {
            essence: essences[0],
            golem,
            test,
            ari,
            bo,
        };
        assert_eq!(scene.seen_by_bo(), [Appears(golem, scene.test.ari)]);
        scene
    }

    fn seen_by_bo(&mut self) -> Vec<Heard> {
        heard(&self.bo.pushed())
    }

    /// Time passes, as for a host.
    fn wait(&self, milliseconds: u64) {
        self.test.server.wait_millis(milliseconds);
        self.test.server.world.expire(self.test.server.now());
    }

    /// Both leave Bo's sight in the same moment, as 22 did in the captures whose owner left while
    /// others saw it.
    fn both_leave(&mut self) {
        let both = [Gone(self.test.ari), Gone(self.golem)];
        assert_eq!(self.seen_by_bo(), both);
        self.wait(50_000);
        assert_eq!(self.seen_by_bo(), []);
    }
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// The golem that someone gets by using this essence.
async fn summon(player: &mut Player, essence: u32) -> u32 {
    let told = heard(&player.send(use_it(essence)).await);
    let golems = told.iter().filter_map(|it| match it {
        Appears(id, _) => Some(*id),
        _ => None,
    });
    let [golem] = golems.collect::<Vec<_>>()[..] else {
        panic!("{told:?}");
    };
    golem
}

async fn charges(test: &Test, essence: u32) -> Option<u16> {
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let essence = items.iter().find(|it| it.id == essence).unwrap();
    essence.uses
}

/// The order is that of nearly all 5,722 captured uses of essences.
#[tokio::test]
async fn an_essence_summons_a_golem() {
    let (test, essences) = summoner(1).await;
    let essence = essences[0];
    let (mut bo, _) = bo(&test).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    bo.pushed();
    let told = heard(&ari.send(use_it(essence)).await);
    let Appears(golem, _) = told[1] else {
        panic!("{told:?}");
    };
    let expected = [
        Charges(essence, 49),
        Appears(golem, test.ari),
        CoolsDown(COOLDOWN, 45.0),
        Done(WeenieError::None),
    ];
    assert_eq!(told, expected);
    assert_eq!(charges(&test, essence).await, Some(49));
    assert_eq!(heard(&bo.pushed()), [Appears(golem, test.ari)]);
    // Neither has more to hear about it.
    test.server.wait(30);
    test.server.world.expire(test.server.now());
    assert_eq!(heard(&ari.pushed()), []);
    assert_eq!(heard(&bo.pushed()), []);
}

/// It was so in all 76 captured messages about such golems, apart from how it moved, which our
/// server leaves out for monsters too.
#[tokio::test]
async fn the_golem_looks_as_in_the_captures() {
    let mut scene = Scene::at(0.0).await;
    let cy = scene.test.server.add("cy", "Cy").await;
    let received = scene.test.server.log_in("cy").await.enter(cy).await;
    let created = received.iter().filter(|it| it.0 == CREATE_OBJECT);
    let objects = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let objects: Vec<_> = objects.collect();
    let find = |id| objects.iter().find(|it| it.object_id.0 == id).unwrap();
    let (golem, ari) = (find(scene.golem), find(scene.test.ari));
    assert_eq!(scene.seen_by_bo().len(), 0);

    let weenie = &golem.weenie_description;
    assert_eq!(weenie.name, "Ari's Golem");
    assert_eq!(weenie.weenie_class_id.0, 48887);
    assert_eq!(weenie.icon.0, 0x1224);
    assert_eq!(weenie.behavior.bits(), 0x0400_0014);
    assert_eq!((weenie.header, weenie.header2), (0x0080_0016, Some(8)));
    assert_eq!(weenie.pet_owner_id.as_ref().unwrap().0, scene.test.ari);
    assert_eq!(weenie.useability.as_ref().unwrap().bits(), 1);
    assert_eq!(weenie.radar_enum, Some(RadarBehavior::ShowNever));
    let capacity = (weenie.items_capacity, weenie.container_capacity);
    assert_eq!(capacity, (Some(255), Some(255)));

    let physics = &golem.physics_description;
    // Retail had 0x10000 too, for how it moves.
    assert_eq!((physics.flags, physics.state.bits()), (0x9883, 0x40C));
    assert_eq!(physics.setup_id.as_ref().unwrap().0, 0x0200_07CA);
    assert_eq!(physics.motion_id.as_ref().unwrap().0, 0x0900_0081);
    assert_eq!(physics.sound_id.as_ref().unwrap().0, 0x2000_0099);
    assert_eq!(physics.physics_script_id.as_ref().unwrap().0, 0x3400_005E);
    assert_eq!(physics.scale, Some(1.1));
    // Straight ahead of Ari, and looking the same way
    let place = physics.position.as_ref().unwrap();
    let there = &place.frame.origin;
    let of_ari = ari.physics_description.position.as_ref().unwrap();
    let (from, facing) = (&of_ari.frame.origin, &of_ari.frame.orientation);
    let ahead = [
        -2.0 * facing.w * facing.z,
        facing.w.powi(2) - facing.z.powi(2),
    ];
    assert_eq!(place.landcell.0, SPAWN_CELL);
    assert!((there.x - from.x - 3.0 * ahead[0]).abs() < 0.001);
    assert!((there.y - from.y - 3.0 * ahead[1]).abs() < 0.001);
    assert_eq!(there.z, from.z);
    let looks = &place.frame.orientation;
    assert_eq!((looks.w, looks.z), (facing.w, facing.z));

    let look = &golem.object_description;
    assert_eq!(look.palette.as_ref().unwrap().0, 0x0F46);
    let dyes = look.subpalettes.iter();
    let dyes: Vec<_> = dyes
        .map(|it| (it.palette.0, it.offset, it.num_colors))
        .collect();
    assert_eq!(dyes, [(0x0F46, 0, 0)]);
    let textures = look.tm_changes.iter();
    let textures = textures.map(|it| (it.part_index, it.old_tex_id.0, it.new_tex_id.0));
    let limbs = [1, 2, 4, 5, 7, 8, 9, 11, 12].map(|part| (part, 6332, 6329));
    let body = [(0, 6330, 6327), (0, 6331, 6328)].into_iter();
    assert_eq!(
        textures.collect::<Vec<_>>(),
        body.chain(limbs).collect::<Vec<_>>()
    );
    let parts = look
        .ap_changes
        .iter()
        .map(|it| (it.part_index, it.part_id.0));
    let expected = [
        (0, 6907),
        (1, 6885),
        (2, 6878),
        (4, 6888),
        (5, 6881),
        (7, 6875),
        (8, 6901),
        (9, 6895),
        (11, 6903),
        (12, 6898),
    ];
    assert_eq!(parts.collect::<Vec<_>>(), expected);
}

/// Of the 76 examinations in the captures, 14 only showed this. The others had its attributes, which
/// our server doesn't show for monsters either. ACE World says 55.
#[tokio::test]
async fn examining_the_golem_shows_its_level_and_health() {
    let mut scene = Scene::at(0.0).await;
    for player in [&mut scene.ari, &mut scene.bo] {
        let info = appraise(player, scene.golem).await;
        let ints = info.int_properties.unwrap().table;
        let expected = [
            (PropertyInt::CreatureType, CreatureType::Golem as i32),
            (PropertyInt::Level, 15),
        ];
        assert_eq!(ints, expected.into_iter().collect());
        let creature = info.creature_profile.unwrap();
        assert_eq!((creature.health, creature.health_max), (135, 135));

        let asked = action(GameAction::CombatQueryHealth, &[scene.golem]);
        let received = player.send(asked).await;
        let event = GameEvent::CombatQueryHealthResponse;
        let health: CombatQueryHealthResponse = read(common::examining::event(&received, event));
        assert_eq!((health.object_id.0, health.health), (scene.golem, 1.0));
    }
}

/// For now, nothing can hurt it. The captures don't show anyone who tried. Nobody can use it either.
#[tokio::test]
async fn nobody_can_attack_or_use_the_golem() {
    let mut scene = Scene::at(0.0).await;
    let golem = scene.golem;
    let mode = action(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    let numbers = [golem, AttackHeight::Medium as u32, 1.0_f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &numbers);
    for player in [&mut scene.ari, &mut scene.bo] {
        player.send(mode.clone()).await;
        player.send(attack.clone()).await;
        let received = player.send(use_it(golem)).await;
        assert_eq!(heard(&received), [Done(WeenieError::None)]);
    }
    for _ in 0..10 {
        scene.wait(1000);
        let begins = GameEvent::CombatHandleCommenceAttackEvent as u32;
        let received = scene.ari.pushed();
        let begun = common::allegiance::events(&received, begins);
        assert!(begun.is_empty());
    }
    let info = appraise(&mut scene.bo, golem).await;
    assert_eq!(info.creature_profile.unwrap().health, 135);
}

/// For now, monsters don't fight it, and it doesn't fight them.
#[tokio::test]
async fn a_golem_stands_untouched_beside_a_fight() {
    let [mut drudge, ..] = monsters::temporary();
    drudge.idles.clear();
    let id = drudge.id;
    let drudge = MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        z: SPAWN[2],
        ..drudge
    };
    let mut records = monsters::pets();
    records.push(drudge);
    let store = MemoryStore::new().with_monsters(records);
    let (test, essences) = summoner_only(store, 1).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let golem = summon(&mut ari, essences[0]).await;
    let hurt = GameEvent::CombatHandleDefenderNotificationEvent as u32;
    let evaded = GameEvent::CombatHandleEvasionDefenderNotificationEvent as u32;
    let [mut attacks, mut moves] = [0; 2];
    for _ in 0..100 {
        test.server.wait_millis(200);
        test.server.world.expire(test.server.now());
        for (opcode, payload) in ari.pushed() {
            let first = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
            if opcode == GAME_EVENT {
                attacks += u32::from([hurt, evaded].contains(&first(8)));
            } else if payload.len() >= 4 {
                moves += u32::from(first(0) == id);
            }
            // Nobody hears about it, not even as the target of something.
            let has_golem = payload.windows(4).any(|it| it == golem.to_le_bytes());
            assert!(!has_golem, "{opcode:04X}");
        }
    }
    assert!(attacks > 2 && moves > 2, "{attacks} {moves}");
    let info = appraise(&mut ari, golem).await;
    assert_eq!(info.creature_profile.unwrap().health, 135);
}

/// The 1% of the pets in the captures that lasted longest did so for 46.2 to 46.9 seconds, and the
/// shortest 1% for up to 40.1.
#[tokio::test]
async fn the_golem_is_gone_after_40_to_46_seconds() {
    let mut scene = Scene::at(0.0).await;
    scene.wait(39_999);
    assert_eq!(scene.seen_by_bo(), []);
    scene.wait(6_001);
    assert_eq!(scene.seen_by_bo(), [Gone(scene.golem)]);
    assert_eq!(heard(&scene.ari.pushed()), [Gone(scene.golem)]);
}

/// The server takes them away only a few times a second, and the essence may be used before that.
#[tokio::test]
async fn a_golem_whose_time_ran_out_is_replaced_at_once() {
    let mut scene = Scene::at(0.0).await;
    scene.test.server.wait(46);
    let golem = summon(&mut scene.ari, scene.essence).await;
    let new = Appears(golem, scene.test.ari);
    assert_eq!(scene.seen_by_bo(), [Gone(scene.golem), new]);
    assert_eq!(charges(&scene.test, scene.essence).await, Some(48));
}

/// Otherwise it would be there for as long as the clock was set back.
#[tokio::test]
async fn a_clock_that_is_set_back_keeps_no_golem() {
    let mut scene = Scene::at(0.0).await;
    scene.wait(30_000);
    scene.test.server.set_back(20);
    scene.wait(0);
    // It's still less than what it had left at first.
    assert_eq!(scene.seen_by_bo(), []);
    scene.test.server.set_back(3600);
    scene.wait(0);
    assert_eq!(scene.seen_by_bo(), [Gone(scene.golem)]);
}

/// Nobody saw it end, and nobody finds it later.
#[tokio::test]
async fn its_time_runs_out_when_nobody_is_near() {
    let mut scene = Scene::at(0.0).await;
    let server = &scene.test.server;
    let received = run(&mut scene.ari, server, 0.0, 300.0).await;
    assert!(heard(&received).contains(&Gone(scene.golem)));
    run(&mut scene.bo, server, 0.0, 300.0).await;
    scene.wait(46_000);
    let server = &scene.test.server;
    let received = run(&mut scene.ari, server, 300.0, 0.0).await;
    let is_golem = |it: &Heard| matches!(it, Appears(id, _) if *id == scene.golem);
    assert!(!heard(&received).iter().any(is_golem));
}

#[tokio::test]
async fn whoever_comes_back_in_time_sees_it_again() {
    let mut scene = Scene::at(0.0).await;
    let server = &scene.test.server;
    // At 10 m/s
    let mut received = run(&mut scene.bo, server, 0.0, 220.0).await;
    received.extend(run(&mut scene.bo, server, 220.0, 180.0).await);
    let told = heard(&received);
    let about = |it: &&Heard| matches!(it, Gone(id) | Appears(id, _) if *id == scene.golem);
    let told: Vec<_> = told.iter().filter(about).cloned().collect();
    assert_eq!(
        told,
        [Gone(scene.golem), Appears(scene.golem, scene.test.ari)]
    );
}

/// In the captures, 776 uses in the first 45 seconds got this text, and nothing else happened.
#[tokio::test]
async fn an_essence_has_to_cool_down() {
    let (test, essences) = summoner(2).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    summon(&mut ari, essences[0]).await;
    test.server.wait_millis(500);
    // Also another one
    for essence in &essences {
        let wait = "You cannot use that item again for 45 seconds!".into();
        let told = heard(&ari.send(use_it(*essence)).await);
        assert_eq!(told, [Status(wait), Done(WeenieError::None)]);
    }
    assert_eq!(charges(&test, essences[1]).await, None);
}

/// It was so all 7 times in the captures that someone used an essence with their pet still there and
/// the cooldown over. ACE refuses.
#[tokio::test]
async fn using_the_essence_again_dismisses_a_golem_that_is_still_there() {
    let (test, essences) = summoner(5).await;
    // The captures don't show an empty one doing it.
    let empty = essences[4];
    test.take_charges(empty, 50).await;
    let (mut bo, _) = bo(&test).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let mut dismissed = 0;
    // One in six lasts that long.
    for number in 0..200 {
        let essence = essences[number / 50];
        let golem = summon(&mut ari, essence).await;
        bo.pushed();
        ari.pushed();
        let left = charges(&test, essence).await;
        test.server.wait(45);
        test.server.world.expire(test.server.now());
        if heard(&bo.pushed()).contains(&Gone(golem)) {
            ari.pushed();
            continue;
        }
        let again = [essence, empty][dismissed];
        let told = heard(&ari.send(use_it(again)).await);
        let expected = [
            Gone(golem),
            CoolsDown(COOLDOWN, 45.0),
            Done(WeenieError::None),
        ];
        assert_eq!(told, expected);
        assert_eq!(heard(&bo.pushed()), [Gone(golem)]);
        assert_eq!(charges(&test, essence).await, left);
        dismissed += 1;
        test.server.wait(45);
        if dismissed == 2 {
            return;
        }
    }
    panic!("only {dismissed} were still there");
}

/// The text came 13 times in the captures. The essence stays, and shows no charges.
#[tokio::test]
async fn an_essence_without_charges_stays_but_does_nothing() {
    let (test, essences) = summoner(1).await;
    let essence = essences[0];
    test.take_charges(essence, 49).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let told = heard(&ari.send(use_it(essence)).await);
    assert_eq!(told[0], Charges(essence, 0));
    assert_eq!(charges(&test, essence).await, Some(0));
    let seen = examine(&mut ari, essence).await;
    assert_eq!(seen.ints[&(PropertyInt::Structure as u32)], 0);
    assert_eq!(seen.ints[&(PropertyInt::Value as u32)], 5);

    test.server.wait(46);
    test.server.world.expire(test.server.now());
    ari.pushed();
    let told = heard(&ari.send(use_it(essence)).await);
    let expected = [
        CoolsDown(COOLDOWN, 45.0),
        Says("Your summoning device does not have enough charges to function!".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(told, expected);

    // In all 56 captured messages about an empty one, there's nothing about its charges.
    drop(ari);
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    let object = common::looks::object(&received, essence).unwrap();
    let weenie = object.weenie_description;
    assert_eq!((weenie.structure, weenie.max_structure), (None, Some(50)));
    assert_eq!((weenie.header, weenie.value), (0x4028_4898, Some(5)));
}

/// The first is from 240 uses in the captures. They don't show anyone who hadn't trained it, so the
/// second is from ACE.
#[tokio::test]
async fn an_essence_needs_the_skill() {
    let (test, essences) = summoner(1).await;
    let error = WeenieErrorWithString::YourIsTooLowToUseItemMagic;
    assert_eq!(error.clone() as u32, 0x4C9);
    learn(&test, test.ari, 49).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let told = heard(&ari.send(use_it(essences[0])).await);
    let too_low = Error(error, "Summoning".into());
    assert_eq!(told, [too_low, Done(WeenieError::None)]);
    drop(ari);

    let mut stats = CharacterStats::new();
    stats.attributes[5].innate = 500;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let told = heard(&ari.send(use_it(essences[0])).await);
    let untrained = "You must have Summoning trained to use that item's magic";
    assert_eq!(told, [Status(untrained.into()), Done(WeenieError::None)]);
    assert_eq!(charges(&test, essences[0]).await, None);
}

/// Only a mistake of the operator can do that.
#[tokio::test]
async fn an_essence_that_needs_an_unknown_skill_does_nothing() {
    let (test, essences) = summoner(1).await;
    *test.store.use_skill.lock().unwrap() = Some(9999);
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let told = heard(&ari.send(use_it(essences[0])).await);
    assert_eq!(told, [Done(WeenieError::ActionCancelled)]);
    assert_eq!(charges(&test, essences[0]).await, None);
    let log = ari.log();
    assert!(log.contains("UNUSABLE_SKILL 9999 of item 48886"), "{log}");
}

/// The captures don't show that. It's as for gems.
#[tokio::test]
async fn olthoi_summon_nothing() {
    let (test, _) = summoner(0).await;
    test.store.inner.set_look_tables(looks::tables()).unwrap();
    let olthoi = looks::Choice {
        heritage: HeritageGroup::Olthoi as u32,
        ..looks::CHOICE
    };
    let me = looks::create(&test.server, "Novice", olthoi).await;
    learn(&test, me, 50).await;
    let essence = test.give_to("Novice", ESSENCE, 1).await;
    let before = test.store.inner.list_items(me).await.unwrap();
    let mut novice = test.server.enter("Novice", me).await;
    loaded(&mut novice).await;
    let told = heard(&novice.send(use_it(essence)).await);
    let refused = Status("Olthoi can't interact with that!".into());
    assert_eq!(told, [refused, Done(WeenieError::None)]);
    assert_eq!(test.store.inner.list_items(me).await.unwrap(), before);
}

/// In the captures, the error came first, and then the same end as always.
#[tokio::test]
async fn someone_busy_or_dead_summons_nothing() {
    let (test, essences) = summoner(1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let refused = |reason| [Mistake(reason), Done(WeenieError::None)];
    ari.send(use_it(apple)).await;
    let told = heard(&ari.send(use_it(essences[0])).await);
    assert_eq!(told, refused(WeenieError::YoureTooBusy));
    test.server.wait(10);
    ari.wake().await;

    ari.send(action(GameAction::CharacterSuicide, &[])).await;
    let mut reasons = Vec::new();
    for _ in 0..40 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        ari.pushed();
        if ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            ari.woken().await;
        }
        let told = heard(&ari.send(use_it(essences[0])).await);
        if told[..] == refused(WeenieError::Dead) {
            reasons.push(WeenieError::Dead);
            break;
        }
        assert_eq!(told, refused(WeenieError::YoureTooBusy));
    }
    assert_eq!(reasons, [WeenieError::Dead]);
    // The server only looks for the essence a few times in a row.
    let mut told = Vec::new();
    for _ in 0..5 {
        told = heard(&ari.send(use_it(essences[0])).await);
    }
    assert_eq!(told, [Done(WeenieError::YoureTooBusy)]);
    assert_eq!(charges(&test, essences[0]).await, None);
}

/// The captures don't show that. It's as for gems.
#[tokio::test]
async fn an_essence_in_a_trade_summons_nothing() {
    let (test, essences) = summoner(1).await;
    let (mut bo, id) = bo(&test).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let open = |with| action(GameAction::TradeOpenTradeNegotiations, &[with]);
    ari.send(open(id)).await;
    bo.send(open(test.ari)).await;
    let offer = action(GameAction::TradeAddToTrade, &[essences[0], 0]);
    ari.send(offer).await;
    let told = heard(&ari.send(use_it(essences[0])).await);
    assert_eq!(told, [Done(WeenieError::TradeItemBeingTraded)]);
}

/// If the charge can't be stored, there's no golem and no cooldown.
#[tokio::test]
async fn a_golem_costs_a_charge() {
    let (test, essences) = summoner(1).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    test.store.failing_hand_ins.store(true, Ordering::Relaxed);
    let told = heard(&ari.send(use_it(essences[0])).await);
    assert_eq!(told, [Done(WeenieError::ActionCancelled)]);
    test.store.failing_hand_ins.store(false, Ordering::Relaxed);
    summon(&mut ari, essences[0]).await;
}

/// No monster of that class is in the world.
#[tokio::test]
async fn an_essence_without_a_pet_costs_nothing() {
    let test = Test::with_store(MemoryStore::new()).await;
    learn(&test, test.ari, 50).await;
    let essence = test.give(ESSENCE, 1).await;
    let mut ari = test.play().await;
    loaded(&mut ari).await;
    let told = heard(&ari.send(use_it(essence)).await);
    assert_eq!(told, [Done(WeenieError::ActionCancelled)]);
    assert_eq!(charges(&test, essence).await, None);
    assert!(ari.log().contains("UNUSABLE_PET 48887"), "{}", ari.log());
}

#[tokio::test]
async fn everyone_has_their_own_golem() {
    let mut scene = Scene::at(0.0).await;
    let test = &scene.test;
    let id = test.server.add("cy", "Cy").await;
    learn(test, id, 50).await;
    let essence = test.give_to("Cy", ESSENCE, 1).await;
    let mut cy = test.server.enter("cy", id).await;
    loaded(&mut cy).await;
    let other = summon(&mut cy, essence).await;
    assert_ne!(other, scene.golem);
    let told = scene.seen_by_bo();
    assert_eq!(told, [Appears(other, id)]);
    drop(cy);
    let told = scene.seen_by_bo();
    assert!(told.contains(&Gone(other)), "{told:?}");
    assert!(!told.contains(&Gone(scene.golem)), "{told:?}");
}

// Every way of leaving

/// Others go on seeing the golem until its owner's effect is over. That took 1.4 to 5.5 seconds in
/// the captures.
#[tokio::test]
async fn it_leaves_with_an_owner_who_teleports() {
    let mut scene = Scene::at(250.0).await;
    scene.ari.send(action(RECALL, &[])).await;
    assert_eq!(scene.seen_by_bo(), []);
    scene.wait(4_900);
    assert_eq!(scene.seen_by_bo(), []);
    // The owner's own client has nothing more to do with it.
    let told = heard(&scene.ari.pushed());
    assert!(
        !told.contains(&Appears(scene.golem, scene.test.ari)),
        "{told:?}"
    );
    scene.wait(100);
    scene.both_leave();
}

/// The effect starts when they look, so the golem has to be there until it's over for them too.
#[tokio::test]
async fn whoever_looks_late_sees_both_vanish_together() {
    for late in [6_000, 11_000] {
        let mut scene = Scene::at(250.0).await;
        scene.ari.send(action(RECALL, &[])).await;
        scene.wait(late);
        assert_eq!(scene.seen_by_bo(), [], "{late}");
        scene.wait(4_900);
        assert_eq!(scene.seen_by_bo(), [], "{late}");
        scene.wait(100);
        scene.both_leave();
    }
}

/// Whether someone who ran back saw Bo appear.
fn is_back(received: &[Received]) -> bool {
    opcodes(received).contains(&CREATE_OBJECT)
}

/// Nobody sees the old golem again, though it's still in memory, as nothing takes it away here.
#[tokio::test]
async fn an_owner_who_comes_back_does_not_have_the_old_golem() {
    for looks_before in [true, false] {
        let mut scene = Scene::at(250.0).await;
        // Only the cooldown is over.
        scene.test.server.wait(45);
        scene.ari.send(action(RECALL, &[])).await;
        if looks_before {
            assert_eq!(scene.seen_by_bo(), []);
        }
        loaded(&mut scene.ari).await;
        summon(&mut scene.ari, scene.essence).await;
        let old = scene.golem;
        let is_old = |it: &Heard| matches!(it, Appears(id, _) if *id == old);
        let received = run_after(&mut scene.ari, &scene.test.server, 1, 0.0, 250.0).await;
        assert!(is_back(&received));
        assert!(!heard(&received).iter().any(is_old));
        let told = scene.seen_by_bo();
        assert!(told.contains(&Gone(old)), "{told:?}");
        assert!(!told.iter().any(is_old), "{told:?}");
        // The new one is far away, and leaves too.
        scene.ari.send(action(RECALL, &[])).await;
        let mut told = scene.seen_by_bo();
        scene.wait(5000);
        told.extend(scene.seen_by_bo());
        assert_eq!(told, [Gone(scene.test.ari)]);
    }
}

/// They see neither of the two leave twice.
#[tokio::test]
async fn an_owner_can_come_back_and_teleport_again_before_others_look() {
    let mut scene = Scene::at(250.0).await;
    scene.ari.send(action(RECALL, &[])).await;
    loaded(&mut scene.ari).await;
    let received = run_after(&mut scene.ari, &scene.test.server, 1, 0.0, 250.0).await;
    assert!(is_back(&received));
    scene.ari.send(action(RECALL, &[])).await;
    assert_eq!(scene.seen_by_bo(), []);
    scene.wait(5000);
    scene.both_leave();
}

/// In the captures, 9 pets were gone 1.7 to 4.3 seconds before the effect of their owner was over,
/// after 42 to 45 seconds.
#[tokio::test]
async fn its_time_can_run_out_while_its_owner_vanishes() {
    // Two in three last for more than 42 seconds.
    for _ in 0..100 {
        let mut scene = Scene::at(250.0).await;
        scene.wait(42_000);
        if scene.seen_by_bo() == [Gone(scene.golem)] {
            continue;
        }
        scene.ari.send(action(RECALL, &[])).await;
        assert_eq!(scene.seen_by_bo(), []);
        // None lasts for more than 46.
        scene.wait(4000);
        assert_eq!(scene.seen_by_bo(), [Gone(scene.golem)]);
        scene.wait(1000);
        assert_eq!(scene.seen_by_bo(), [Gone(scene.test.ari)]);
        return;
    }
    panic!("none lasted for 42 seconds");
}

/// The recall to the lifestone, where people arrive later.
#[tokio::test]
async fn it_leaves_with_an_owner_who_recalls_to_their_lifestone() {
    let mut scene = Scene::at(250.0).await;
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let mut received = scene.ari.send(recall).await;
    for _ in 0..20 {
        if opcodes(&received).contains(&TELEPORT) {
            break;
        }
        // Only what recalling is like
        assert!(!scene.seen_by_bo().contains(&Gone(scene.golem)));
        scene.wait(1000);
        received = scene.ari.pushed();
        if scene.ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(scene.ari.woken().await);
        }
    }
    assert!(opcodes(&received).contains(&TELEPORT));
    scene.bo.pushed();
    scene.wait(5000);
    scene.both_leave();
}

#[tokio::test]
async fn it_leaves_with_an_owner_who_goes_through_a_portal() {
    let [cave, ..] = portals::temporary();
    // 260 m east of where players start
    let portal = PortalRecord {
        cell: 0xAAB4_0031,
        x: SPAWN[0] + 260.0 - 192.0,
        y: SPAWN[1],
        z: SPAWN[2],
        min_level: 0,
        max_level: 0,
        ..cave
    };
    let store = MemoryStore::new().with_portals(vec![portal]);
    let mut scene = Scene::in_store(store, 250.0).await;
    let received = run(&mut scene.ari, &scene.test.server, 250.0, 260.0).await;
    assert!(opcodes(&received).contains(&TELEPORT));
    scene.bo.pushed();
    scene.wait(5000);
    scene.both_leave();
}

/// The captures don't show that. Nobody sees an effect then, so there's nothing to wait for.
#[tokio::test]
async fn it_leaves_an_owner_who_teleports_nearby() {
    let mut scene = Scene::at(0.0).await;
    let received = scene.ari.send(action(RECALL, &[])).await;
    assert!(heard(&received).contains(&Gone(scene.golem)));
    assert_eq!(scene.seen_by_bo(), [Gone(scene.golem)]);
}

/// Whoever comes while the effect lasts sees neither.
#[tokio::test]
async fn nobody_gets_to_know_a_golem_that_leaves() {
    let mut scene = Scene::at(220.0).await;
    let server = &scene.test.server;
    let cy = server.add("cy", "Cy").await;
    let mut cy = server.enter("cy", cy).await;
    loaded(&mut cy).await;
    // Still too far away
    run(&mut cy, server, 0.0, 20.0).await;
    scene.ari.send(action(RECALL, &[])).await;
    scene.seen_by_bo();
    let received = run(&mut cy, &scene.test.server, 20.0, 50.0).await;
    let told = heard(&received);
    let appears = Appears(scene.golem, scene.test.ari);
    assert!(!told.contains(&appears), "{told:?}");
}

#[tokio::test]
async fn a_new_golem_can_come_while_the_old_one_leaves() {
    let mut scene = Scene::at(250.0).await;
    // The clock says that the cooldown is over, but not yet that it is for the golem.
    scene.test.server.wait(45);
    scene.ari.send(action(RECALL, &[])).await;
    loaded(&mut scene.ari).await;
    let golem = summon(&mut scene.ari, scene.essence).await;
    assert_ne!(golem, scene.golem);
    // The new one is out of Bo's sight, who goes on seeing the old one.
    assert_eq!(scene.seen_by_bo(), []);
}

#[tokio::test]
async fn it_leaves_with_an_owner_who_dies_once_they_are_back() {
    let mut scene = Scene::at(250.0).await;
    scene
        .ari
        .send(action(GameAction::CharacterSuicide, &[]))
        .await;
    let mut died = None;
    for second in 0..40 {
        scene.wait(1000);
        let mut received = scene.ari.pushed();
        if scene.ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(scene.ari.woken().await);
        }
        if received.iter().any(|it| it.0 == TELEPORT) {
            died = Some(second);
            break;
        }
        assert_eq!(scene.seen_by_bo(), [], "{second}");
    }
    assert!(died.is_some());
    scene.bo.pushed();
    scene.wait(5000);
    let told = scene.seen_by_bo();
    assert_eq!(told, [Gone(scene.test.ari), Gone(scene.golem)]);
}

#[tokio::test]
async fn it_leaves_with_an_owner_who_logs_off() {
    let mut scene = Scene::at(0.0).await;
    scene.ari.start_log_off().await;
    scene.wait(4_900);
    assert_eq!(scene.seen_by_bo(), []);
    scene.wait(100);
    scene.both_leave();
}

#[tokio::test]
async fn it_leaves_with_an_owner_whose_connection_is_lost() {
    let mut scene = Scene::at(0.0).await;
    let (server, _) = (&scene.test.server, ());
    let other = server.connect("nobody");
    drop(std::mem::replace(&mut scene.ari, other));
    scene.both_leave();
}

/// The owner is a new object then.
#[tokio::test]
async fn it_leaves_an_owner_who_logs_in_again() {
    let mut scene = Scene::at(0.0).await;
    let mut again = scene.test.play().await;
    loaded(&mut again).await;
    let told = scene.seen_by_bo();
    assert!(told.contains(&Gone(scene.golem)), "{told:?}");
    let told = heard(&again.pushed());
    assert!(!told.contains(&Appears(scene.golem, scene.test.ari)));
    scene.wait(50_000);
    assert_eq!(scene.seen_by_bo(), []);
}

#[tokio::test]
async fn it_leaves_with_an_owner_who_is_kicked_or_banned() {
    for order in ["@boot Ari", "@ban Ari, 1d"] {
        let mut scene = Scene::at(0.0).await;
        let test = &scene.test;
        let mo = test.server.add("mo", "Mo").await;
        test.store.inner.set_role("mo", Role::Moderator).unwrap();
        let mut mo = test.server.enter("mo", mo).await;
        mo.send(talk(order)).await;
        scene.ari.pushed();
        assert!(scene.ari.conn.is_over());
        let told = scene.seen_by_bo();
        assert_eq!(told, [Gone(scene.test.ari), Gone(scene.golem)], "{order}");
    }
}

/// The definition alone puts no golem anywhere.
#[test]
fn pets_have_no_place_of_their_own() {
    let [golem] = &monsters::pets()[..] else {
        panic!("there are others");
    };
    assert_eq!((golem.id, golem.class), (0, 48887));
    let has_place = |it: &MonsterRecord| it.id != 0 && it.class != golem.class;
    assert!(monsters::all().iter().all(has_place));
}
