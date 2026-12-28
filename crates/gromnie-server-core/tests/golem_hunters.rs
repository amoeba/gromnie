//! Integration tests for the contract that counts Mud Golem Sludge Lords, and for Aun
//! Akuarea, who rewards those who hunt them. What players read for each kill, the stages of
//! the contract and his request are what retail servers sent in January 2017. The rest of
//! what he says is from ACE's world data.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    AttackHeight, CombatMode, ContractId, CreatureType, GameAction, GameEvent, PropertyInt,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::ItemCreateObject;
use common::allegiance::events;
use common::contracts::*;
use common::items::*;
use common::scripts::*;
use common::*;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{MemoryStore, Store};

const HUNT: u32 = ContractId::Contract279GolemHuntersMudGolemSludgeLord as u32;
const HUNT_ITEM: u32 = 51222;
const TOTAL: &str = "TotalGolemMudSludgeLordDead";
const COUNTER: &str = "GolemMudSludgeLordSlayerQuest";
const TASK: &str = "OnGolemMudSludgeLordSlayerQuest";
const TOKEN: u32 = 27273;
const PUDDING: u32 = 27260;
/// Mudslinger
const TITLE: u32 = 97;
const KILLED: u32 = GameEvent::CombatHandleVictimNotificationEventOther as u32;

/// A Sludge Lord that stands 1 m north of where characters enter the world. It dies of a
/// single hit, doesn't fight back, and comes back at once.
fn lord() -> MonsterRecord {
    let mut all = monsters::all().into_iter();
    let lord = all.find(|it| it.name == "Mud Golem Sludge Lord").unwrap();
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        z: SPAWN[2],
        health: 1,
        melee_defense: 0,
        attacks: Vec::new(),
        spells: Vec::new(),
        experience: 0,
        respawn: 1,
        home_radius: 0.0,
        ..lord
    }
}

async fn world() -> (Test, NpcRecord, Player) {
    world_with(vec![lord()]).await
}

async fn world_with(lords: Vec<MonsterRecord>) -> (Test, NpcRecord, Player) {
    let aun = near("Aun Akuarea");
    let store = MemoryStore::new()
        .with_npcs(vec![aun.clone()])
        .with_monsters(lords);
    let test = Test::with_store(store).await;
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    (test, aun, ari)
}

/// Kill the Sludge Lord once. Returns what the player hears about contracts and reads about
/// how many that were, in this order.
async fn slay(test: &Test, player: &mut Player) -> Vec<Told> {
    slay_one(test, player, lord().id).await
}

async fn slay_one(test: &Test, player: &mut Player, id: u32) -> Vec<Told> {
    let mode = [CombatMode::MELEE.bits()];
    player
        .send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    let attack = [id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    let mut received = player.send(attack).await;
    let mut left = 60;
    // It falls, comes back, and the player can attack again.
    while left > 0 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(player.pushed());
        while player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.wake().await);
        }
        left -= 1;
        if left > 5 && !events(&received, KILLED).is_empty() {
            left = 5;
        }
    }
    assert_eq!(events(&received, KILLED).len(), 1);
    let about = received.iter().filter(|(opcode, payload)| {
        let contract = GameEvent::SocialSendClientContractTracker as u32;
        let is_contract = payload.get(8..12) == Some(&contract.to_le_bytes());
        *opcode == 0xF7E0 || (*opcode == GAME_EVENT && is_contract)
    });
    let mut told = told(&about.cloned().collect::<Vec<_>>());
    told.retain(|told| match told {
        Told::Text(text) => text.starts_with("You have killed"),
        Told::Contract(..) => true,
        _ => false,
    });
    told
}

fn so_far(kills: u32) -> Told {
    let rest = match kills {
        5 => "Your task is complete!",
        _ => "You must kill 5 to complete your task.",
    };
    text(&format!(
        "You have killed {kills} Mud Golem Sludge Lords! {rest}"
    ))
}

async fn times(test: &Test, quest: &str) -> Option<u32> {
    let stamp = test.store.inner.stamp(test.ari, quest).await.unwrap();
    stamp.map(|stamp| stamp.times)
}

fn says(aun: &NpcRecord, line: &str) -> Told {
    Told::Says(aun.id, line.into())
}

/// The operator can have two monsters count for one quest, of which only one begins it.
#[tokio::test]
async fn a_kill_that_begins_a_quest_makes_others_count_right_away() {
    let mut silent = lord();
    silent.quests.retain(|it| it.quest == TOTAL);
    let mut other = silent.clone();
    other.id += 1;
    other.quests[0].silent = 0;
    let id = other.id;
    let (test, _, mut ari) = world_with(vec![silent, other]).await;
    assert_eq!(slay_one(&test, &mut ari, id).await, []);
    assert_eq!(times(&test, TOTAL).await, None);
    assert_eq!(slay(&test, &mut ari).await, []);
    let read = "You have killed 2 Mud Golem Sludge Lords! You must kill 10 to complete your task.";
    assert_eq!(slay_one(&test, &mut ari, id).await, [text(read)]);
}

/// Nobody has to ask for it: retail counted from the first kill on, without a word. The
/// contract shows it, whenever the player gets it.
#[tokio::test]
async fn a_contract_shows_how_many_the_player_killed() {
    let (test, _, mut ari) = world().await;
    assert_eq!(slay(&test, &mut ari).await, []);
    assert_eq!(times(&test, TOTAL).await, Some(1));
    ari.log_off().await;

    let item = test.give(HUNT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    let used = tell(&mut ari, action(GameAction::InventoryUseEvent, &[item])).await;
    assert!(
        used.contains(&Told::ContractChanges(HUNT, 5, true)),
        "{used:?}"
    );
    for kills in 2..=10 {
        let expected = [Told::Contract(HUNT, 4 + kills)];
        assert_eq!(slay(&test, &mut ari).await, expected);
    }
    // It never gets higher than 10.
    assert_eq!(slay(&test, &mut ari).await, [Told::Contract(HUNT, 14)]);
    ari.log_off().await;

    let mut ari = test.server.log_in("alice").await;
    let has = Some(vec![(HUNT, 14)]);
    assert_eq!(contracts(&ari.enter(test.ari).await), has);
}

#[tokio::test]
async fn aun_akuarea_rewards_whoever_killed_five_and_ten() {
    let (test, aun, mut ari) = world().await;
    let request = [
        (
            0.0,
            says(
                &aun,
                "Greetings. I am Aun Akuarea. I am the youngest of the seven who have left Palenqual to hunt! As I am the youngest, I have chosen the Mud Golem Sludge Lord as my prey. They are slow, but powerful for one such as I.",
            ),
        ),
        (
            1.0,
            says(
                &aun,
                "Would you like to hunt them as well? Very well, scour this region and others like it and I am sure you will find the golem. Kill five of these golems, return to me and I will see that your battles are rewarded!",
            ),
        ),
    ];
    test.hears(&mut ari, &aun, &request).await;
    let good_luck = says(
        &aun,
        "Good luck to you, hunter! Return to me to see your progress in your efforts against the Mud Golem Sludge Lords. The spirits will speak and tell me of your victories!",
    );
    test.hears(&mut ari, &aun, &[(0.0, good_luck)]).await;
    for (kills, name) in [(1, "one"), (2, "two"), (3, "three"), (4, "four")] {
        assert_eq!(slay(&test, &mut ari).await, [so_far(kills)]);
        let line = format!(
            "The spirits tell me you have defeated {name} of the Sludge Lords! Good! You are well on your way as a warrior!"
        );
        test.hears(&mut ari, &aun, &[(0.0, says(&aun, &line))])
            .await;
    }
    assert_eq!(slay(&test, &mut ari).await, [so_far(5)]);

    let heard = everything(&mut ari, &aun).await;
    assert!(heard.contains(&says(&aun, "Excellent! Your keh burns brightly with victory! As I promised, a reward for you! It isn't much, simply some fixings I brought with me from Timaru! Here, feast with me as we celebrate your achievement!")));
    assert_eq!(test.count(PUDDING).await, 6);
    assert_eq!(times(&test, COUNTER).await, None);
    assert_eq!(times(&test, TASK).await, None);
    assert_eq!(times(&test, TOTAL).await, Some(5));

    for _ in 6..=10 {
        assert_eq!(slay(&test, &mut ari).await, []);
    }
    let before = test.experience().await;
    let heard = everything(&mut ari, &aun).await;
    assert!(heard.contains(&says(&aun, "Excellent! Your keh burns brightly with victory! Here is something to recognize your efforts in hunting the Mud Golem Sludge Lords!")));
    assert!(heard.contains(&text("You've earned 100,000 experience.")));
    assert!(heard.contains(&says(
        &aun,
        "Return the token to me and I will bestow an appropriate title upon you, buhdi!"
    )));
    assert_eq!(test.experience().await - before, 100_000);
    assert_eq!(test.count(TOKEN).await, 1);
    assert_eq!(times(&test, TOTAL).await, None);
    // Both can be done again at once.
    test.hears(&mut ari, &aun, &request).await;

    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let token = items.iter().find(|item| item.class == TOKEN).unwrap().id;
    let gives = action(GameAction::InventoryGiveObjectRequest, &[aun.id, token, 1]);
    let mut heard = tell(&mut ari, gives).await;
    while ari.conn.wakes_in().is_some() {
        heard.extend(next(&mut ari).await.1);
    }
    assert!(heard.contains(&says(
        &aun,
        "Welcome back, Buhdi! Have you come to get your title? Excellent!"
    )));
    assert!(heard.contains(&Told::Title(TITLE, false)), "{heard:?}");
    assert_eq!(test.count(TOKEN).await, 0);
}

/// Otherwise the client would show that there's none until the next kill.
#[tokio::test]
async fn a_kill_while_he_talks_counts_for_the_next_reward() {
    let (test, aun, mut ari) = world().await;
    for _ in 0..10 {
        slay(&test, &mut ari).await;
    }
    ari.log_off().await;
    let item = test.give(HUNT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    tell(&mut ari, action(GameAction::InventoryUseEvent, &[item])).await;
    // His last line ends the count, 3 seconds after the first one. It's stored before.
    tell(&mut ari, use_npc(&aun)).await;
    let heard = slay(&test, &mut ari).await;
    assert_eq!(heard.last(), Some(&Told::Contract(HUNT, 5)));
    assert_eq!(times(&test, TOTAL).await, Some(1));
}

/// He's a Tumerok, which no character can be with this body.
#[tokio::test]
async fn he_looks_as_in_the_captures() {
    let (test, aun, mut ari) = world().await;
    let received = ari.send(action(GameAction::ItemAppraise, &[aun.id])).await;
    let appraised = events(&received, GameEvent::ItemSetAppraiseInfo as u32);
    let info: ItemSetAppraiseInfo = read(&appraised[0]);
    let ints = info.int_properties.unwrap().table;
    assert_eq!(
        ints.get(&PropertyInt::CreatureType),
        Some(&(CreatureType::AunTumerok as i32))
    );
    assert_eq!(ints.get(&PropertyInt::Level), Some(&11));
    assert_eq!(ints.get(&PropertyInt::HeritageGroup), None);
    ari.log_off().await;

    let received = test.server.log_in("alice").await.enter(test.ari).await;
    let objects = received.iter().filter(|(it, _)| *it == CREATE_OBJECT);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let object = objects.find(|it| it.object_id.0 == aun.id).unwrap();
    let body = object.physics_description;
    assert_eq!(body.setup_id.map(|it| it.0), Some(0x0200_0A7D));
    assert_eq!(body.motion_id.map(|it| it.0), Some(0x0900_0001));
    assert_eq!(body.sound_id.map(|it| it.0), Some(0x2000_0013));
    assert_eq!(body.scale, Some(0.9));
    assert_eq!(object.weenie_description.icon.0, 0x210C);
    let looks = object.object_description;
    assert_eq!(looks.palette.map(|it| it.0), Some(0x1140));
    assert_eq!(looks.subpalettes[0].palette.0, 0x1196);
}

/// All that the player hears after using him.
async fn everything(player: &mut Player, npc: &NpcRecord) -> Vec<Told> {
    let mut heard = tell(player, use_npc(npc)).await;
    while player.conn.wakes_in().is_some() {
        heard.extend(next(player).await.1);
    }
    heard
}

impl Test {
    /// How many of this the player has.
    async fn count(&self, class: u32) -> u32 {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        let items = items.iter().filter(|item| item.class == class);
        items.map(|item| item.amount).sum()
    }

    async fn experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }
}
