//! Integration tests for what newcomers get in Holtburg: a token, which Pathwarden Thorolf
//! takes for a key, and the chest with armor that it opens. The messages, their order and
//! the pauses are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    Command, GameAction, GameEvent, PropertyBool, PropertyInt, PropertyString, S2CMessage, SkillId,
    Sound, WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use common::allegiance::events;
use common::contracts::*;
use common::examining::{appraise, event};
use common::items::*;
use common::scripts::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const ALCOTT: &str = "Alcott";
const BUCKMINSTER: &str = "Buckminster";
const THOROLF: &str = "Pathwarden Thorolf";
const TOKEN: u32 = 33613;
const KEY: u32 = 33608;
const CHEST: u32 = 0x7A9B_4072;
/// What's in the chest, in retail's order: a hauberk, leggings, sollerets, gauntlets, a
/// helm, a mana charge, a robe and a trinket.
const CONTENTS: [u32; 8] = [33597, 33601, 33605, 33606, 33607, 4616, 40439, 41513];

const WELCOME: &str = "Welcome to Dereth!  I can see by this token that you are newly arrived from our home on Ispar.  We, the Pathwardens, are dedicated to helping all new arrivals with their starting equipment. Take this key. It can be used to open this chest you see behind me. The chest contains a full suit of armor that should help you until you can outfit yourself with quest equipment or treasure. Be warned, however, the chest will only open for you once, and it will re-lock upon closing, so make sure you take everything you want from the chest at once.  You should have at least seven empty spaces in your inventory when you use the key.";
const OUTGROWN: &str = "Once you have outgrown a piece of Pathwarden armor, you can bring it back to me to receive some other useful items.";

const HELM: u32 = 33607;
/// What Thorolf takes back, what it's called, what he says then, and what he gives. The line for
/// the sollerets is from ACE World, and the others are captured.
const TRADES: [(u32, &str, &str, u32, &str); 3] = [
    (
        HELM,
        "Pathwarden Helm",
        "Found a better helmet already, have you?  Well done.  I'll take that back from you.  In exchange, I'll give you a bag of high quality Granite, which ought to be useful to you when you start tinkering your weapons.",
        33620,
        "Granite Salvage",
    ),
    (
        33606,
        "Pathwarden Gauntlets",
        "Found better gloves already, have you?  Well done.  I'll take that back from you.  In exchange, I'll give you a bag of high quality Steel, which ought to be useful to you when you start tinkering your armor.",
        33621,
        "Steel Salvage",
    ),
    (
        33605,
        "Pathwarden Sollerets",
        "Found better footwear already, have you?  Well done.  I'll take that back from you.  In exchange, I'll give you a bag of high quality Steel, which ought to be useful to you when you start tinkering your armor.",
        33621,
        "Steel Salvage",
    ),
];

fn says(npc: &NpcRecord, text: &str) -> Told {
    Told::Says(npc.id, text.into())
}

impl Test {
    async fn experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }

    async fn times(&self, quest: &str) -> u32 {
        let stamp = self.store.inner.stamp(self.ari, quest).await.unwrap();
        stamp.map_or(0, |stamp| stamp.times)
    }

    /// The classes of everything that Ari has.
    async fn classes(&self) -> Vec<u32> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        items.iter().map(|item| item.class).collect()
    }
}

/// What the client is told when Thorolf takes the token, before he says anything.
fn taken(thorolf: &NpcRecord, token: u32) -> Vec<Told> {
    vec![
        Told::Burden(0),
        Told::Contains(token, thorolf.id, 0),
        text("You give Pathwarden Thorolf Pathwarden Token."),
        Told::Gone(token),
    ]
}

/// He gives the key, and what's in `more` comes right after that.
fn key_given(thorolf: &NpcRecord, owner: u32, key: u32, more: Vec<Told>) -> Vec<Told> {
    let mut told = vec![
        says(thorolf, WELCOME),
        Told::Burden(10),
        text("Pathwarden Thorolf gives you Pathwarden Supply Key."),
        Told::Hears(owner, Sound::ReceiveItem),
        Told::New(key, owner, 1),
    ];
    told.extend(more);
    told
}

/// Many players gave him the token before they had talked to anyone. That counts for the
/// quest and its contract too.
#[tokio::test]
async fn thorolf_takes_the_token_of_someone_whom_nobody_sent() {
    let npcs = [ALCOTT, BUCKMINSTER, THOROLF].map(near);
    let [alcott, buckminster, thorolf] = &npcs;
    let test = Test::with_npcs(npcs.to_vec()).await;
    let token = test.give(TOKEN, 1).await;
    let mut ari = test.play().await;

    let mut told = tell(&mut ari, give(thorolf.id, token, 1)).await;
    told.retain(|told| {
        use Told::*;
        !matches!(
            told,
            Experience(_) | Unspent(_) | Level(_) | Credits(_) | Advanced(_)
        )
    });
    let more = vec![
        says(thorolf, OUTGROWN),
        text("You've earned 12,500 experience."),
        Told::PopUp("Don't forget to talk with your fellow adventurers. Simply type /cg before your message in chat to talk with the whole server.".into()),
        says(
            thorolf,
            "Don't forget to visit Buckminster in the tavern at 42.2N 33.7E.",
        ),
    ];
    let mut expected = taken(thorolf, token);
    expected.extend(key_given(thorolf, test.ari, token + 1, more));
    assert_eq!(told, expected);
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(test.classes().await, [KEY]);
    assert_eq!(test.experience().await, 13_500);
    assert_eq!(test.times("PathwardenFound1111").await, 1);
    assert_eq!(test.times("PathwardenComplete").await, 1);

    let hope = "I hope that armor treats you well, Dereth can be a dangerous place.";
    test.hears(&mut ari, thorolf, &[(0.0, says(thorolf, hope))])
        .await;
    // Buckminster and Alcott still have something to say. After that, they know too.
    for npc in [alcott, buckminster] {
        tell(&mut ari, use_npc(npc)).await;
        while ari.conn.wakes_in().is_some() {
            next(&mut ari).await;
        }
    }
    let luck = "I wish you the best of luck in the world of Dereth. May the light shine on you.";
    test.hears(&mut ari, alcott, &[(0.0, says(alcott, luck))])
        .await;
    let armor = "That Pathwarden Armor is pretty tough stuff, I hope it keeps you safe out there. Best of luck friend.";
    test.hears(&mut ari, buckminster, &[(0.0, says(buckminster, armor))])
        .await;
}

/// Whoever has the contract sees that it's finished, right after the key. If they talked
/// to Thorolf before, there's nothing else to get.
#[tokio::test]
async fn thorolf_takes_the_token_of_those_who_were_sent_to_him() {
    for talks_first in [false, true] {
        let npcs = [ALCOTT, BUCKMINSTER, THOROLF].map(near);
        let [_, buckminster, thorolf] = &npcs;
        let test = Test::with_npcs(npcs.to_vec()).await;
        let token = test.give(TOKEN, 1).await;
        let mut ari = test.play().await;
        for npc in [Some(buckminster), talks_first.then_some(thorolf)] {
            let Some(npc) = npc else { continue };
            tell(&mut ari, use_npc(npc)).await;
            while ari.conn.wakes_in().is_some() {
                next(&mut ari).await;
            }
        }
        let before = test.experience().await;
        let told = tell(&mut ari, give(thorolf.id, token, 1)).await;
        let finished = Told::Contract(PATHWARDEN, FINISHED);
        let place = |wanted: &Told| told.iter().position(|told| told == wanted);
        let (key, outgrown) = (
            place(&text("Pathwarden Thorolf gives you Pathwarden Supply Key.")).unwrap(),
            place(&says(thorolf, OUTGROWN)).unwrap(),
        );
        if talks_first {
            assert_eq!(place(&finished), None);
            assert_eq!(told.last(), Some(&says(thorolf, OUTGROWN)));
            assert_eq!(test.experience().await, before);
        } else {
            let finished = place(&finished).unwrap();
            assert!(key < finished && finished < outgrown, "{told:?}");
            assert_eq!(test.experience().await, before + 12_500);
            // Nobody has to be told about Buckminster again.
            assert!(matches!(told.last(), Some(Told::PopUp(_))), "{told:?}");
        }
        assert_eq!(test.times("PathwardenFound1111").await, 1);
        assert_eq!(test.times("PathwardenComplete").await, 1);
    }
}

/// The messages and their order are those of two captured helms.
#[tokio::test]
async fn thorolf_takes_back_armor_for_full_bags_of_salvage() {
    let thorolf = near(THOROLF);
    let test = Test::with_npcs(vec![thorolf.clone()]).await;
    for (class, name, line, bag_class, bag_name) in TRADES {
        let item = test.fill(&[NewItem::new(class, 1)]).await[0];
        let mut ari = test.play().await;
        let bag = item + 1;
        assert_eq!(
            tell(&mut ari, give(thorolf.id, item, 1)).await,
            [
                Told::Burden(0),
                Told::Contains(item, thorolf.id, 0),
                text(&format!("You give Pathwarden Thorolf {name}.")),
                Told::Gone(item),
                says(&thorolf, line),
                Told::Burden(100),
                text(&format!("Pathwarden Thorolf gives you {bag_name}.")),
                Told::Hears(test.ari, Sound::ReceiveItem),
                Told::New(bag, test.ari, 1),
            ]
        );
        assert_eq!(test.classes().await, [bag_class]);
        let bag = appraise(&mut ari, bag).await.int_properties.unwrap().table;
        assert_eq!(bag[&PropertyInt::ItemWorkmanship], 50);
        assert_eq!(bag[&PropertyInt::NumItemsInMaterial], 10);
        ari.log_off().await;
    }
}

/// He does that every time, as in ACE World.
#[tokio::test]
async fn granite_from_thorolf_improves_a_weapon() {
    let thorolf = near(THOROLF);
    let test = Test::with_npcs(vec![thorolf.clone()]).await;
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = 1000;
    }
    let skill = skills::info(SkillId::WeaponTinkering as u32).unwrap();
    stats.train_skill(skill, skill.training_cost, 1).unwrap();
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let axe = Values {
        workmanship: Some(5),
        ..Values::default()
    };
    let helm = NewItem::new(HELM, 1);
    let items = [special(31769, axe), helm.clone(), helm];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    for (helm, variance) in [(ids[1], 0.744), (ids[2], 0.5952)] {
        let told = tell(&mut ari, give(thorolf.id, helm, 1)).await;
        let Some(Told::New(bag, ..)) = told.last() else {
            panic!("{told:?}");
        };
        ari.send(use_key(*bag, ids[0])).await;
        ari.wake().await;
        let weapon = appraise(&mut ari, ids[0]).await.weapon_profile.unwrap();
        assert!((weapon.variance - variance).abs() < 1e-6, "{weapon:?}");
    }
    assert_eq!(test.classes().await, [31769]);
}

/// Those that he gave the key to another chest for in retail. That's left out.
#[tokio::test]
async fn thorolf_does_not_take_the_other_armor_or_the_robe() {
    let thorolf = near(THOROLF);
    let test = Test::with_npcs(vec![thorolf.clone()]).await;
    let classes = [33597, 33601, 40439];
    let ids = test.fill(&classes.map(|it| NewItem::new(it, 1))).await;
    let mut ari = test.play().await;
    for id in ids {
        let told = tell(&mut ari, give(thorolf.id, id, 1)).await;
        let refused = Told::Refused(id, WeenieError::TradeAiDoesntWant);
        assert!(told.contains(&refused), "{told:?}");
    }
    assert_eq!(test.classes().await, classes);
}

/// Players can't sell or give their place at the chest to others.
#[tokio::test]
async fn token_and_key_stay_with_their_player() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let items = [test.give(TOKEN, 1).await, test.give(KEY, 1).await];
    let mut ari = test.play().await;
    let _bob = test.server.enter("bob", bo).await;
    for item in items {
        let told = tell(&mut ari, give(bo, item, 1)).await;
        assert!(
            told.iter().any(|told| matches!(told, Told::Refused(id, reason) if *id == item && *reason != WeenieError::None)),
            "{told:?}"
        );
    }
    assert_eq!(test.classes().await, [TOKEN, KEY]);
}

/// The chest, this many meters north of where characters enter the world.
async fn with_chest(distance: f32) -> Test {
    let chest = temporary().into_iter().find(|it| it.id == CHEST).unwrap();
    let [x, y, z] = SPAWN;
    let chest = FixtureRecord {
        cell: SPAWN_CELL,
        x,
        y: y + distance,
        z,
        ..chest
    };
    Test::with_store(MemoryStore::new().with_fixtures(vec![chest])).await
}

const DONE: Told = Told::Used(WeenieError::None);

fn use_key(key: u32, on: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[key, on])
}

fn use_chest() -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[CHEST])
}

fn unlocked(key: u32) -> Vec<Told> {
    vec![
        Told::Burden(0),
        text("The Aluvian Pathwarden Chest has been unlocked.\nYour key is used up."),
        DONE,
        Told::Gone(key),
        Told::Locked(CHEST, false),
        Told::Hears(CHEST, Sound::LockSuccess),
    ]
}

fn locked() -> [Told; 3] {
    [
        Told::Status("The Aluvian Pathwarden Chest is locked!".into()),
        Told::Hears(CHEST, Sound::OpenFailDueToLock),
        DONE,
    ]
}

fn in_use() -> [Told; 2] {
    let text = "The Aluvian Pathwarden Chest is already in use by someone else!";
    [Told::Status(text.into()), DONE]
}

const CLOSED: [Told; 4] = [
    Told::Closes(CHEST),
    Told::Locked(CHEST, true),
    Told::Moves(CHEST, Command::Off),
    DONE,
];

/// Open the chest, which isn't locked. Returns what's in it.
async fn open(player: &mut Player) -> Vec<u32> {
    let told = tell(player, use_chest()).await;
    let Told::Holds(CHEST, items) = &told[0] else {
        panic!("{told:?}");
    };
    let mut expected = vec![
        Told::Holds(CHEST, items.clone()),
        Told::Moves(CHEST, Command::On),
    ];
    expected.extend(items.iter().map(|item| Told::New(*item, CHEST, 1)));
    expected.push(DONE);
    assert_eq!(told, expected);
    items.clone()
}

impl Test {
    async fn in_chest(&self) -> Vec<u32> {
        let items = self.store.inner.list_items(CHEST).await.unwrap();
        items.iter().map(|item| item.class).collect()
    }

    /// Bo, who comes into the world next to Ari.
    async fn bo(&self) -> (Player, u32) {
        let bo = self.server.add("bob", "Bo").await;
        (self.server.enter("bob", bo).await, bo)
    }
}

/// Every key opens it once, and it has everything again after that.
#[tokio::test]
async fn a_key_opens_the_chest_once() {
    let test = with_chest(0.5).await;
    let keys = [test.give(KEY, 1).await, test.give(KEY, 1).await];
    let mut ari = test.play().await;
    assert_eq!(tell(&mut ari, use_chest()).await, locked());

    let mut expected = unlocked(keys[0]);
    expected[0] = Told::Burden(10);
    assert_eq!(tell(&mut ari, use_key(keys[0], CHEST)).await, expected);
    let items = open(&mut ari).await;
    assert_eq!(test.in_chest().await, CONTENTS);
    let helm = items[4];
    let told = tell(&mut ari, put(helm, test.ari, 0)).await;
    assert!(
        told.contains(&Told::Contains(helm, test.ari, 0)),
        "{told:?}"
    );
    assert_eq!(test.in_chest().await.len(), 7);
    assert_eq!(tell(&mut ari, use_chest()).await, CLOSED);
    assert_eq!(tell(&mut ari, use_chest()).await, locked());
    // What's still in there can't be taken without another key.
    let told = tell(&mut ari, put(items[0], test.ari, 0)).await;
    let refused = Told::Refused(items[0], WeenieError::IllegalInventoryTransaction);
    assert_eq!(told, [refused]);

    let mut expected = unlocked(keys[1]);
    expected[0] = Told::Burden(600);
    assert_eq!(tell(&mut ari, use_key(keys[1], CHEST)).await, expected);
    open(&mut ari).await;
    assert_eq!(test.in_chest().await, CONTENTS);
}

/// Others see and hear all of it. Whoever unlocked the chest has a moment to open it
/// before anyone else can.
#[tokio::test]
async fn the_chest_is_for_whoever_unlocked_it() {
    let test = with_chest(0.5).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let (mut bo, bo_id) = test.bo().await;
    ari.pushed();
    let objects = |received: &[Received]| {
        let about_chest = [
            S2CMessage::QualitiesUpdateBool,
            S2CMessage::MovementSetObjectMovement,
            S2CMessage::EffectsSoundEvent,
        ];
        let received = received.iter().filter(|(opcode, payload)| {
            about_chest.iter().any(|it| it.clone() as u32 == *opcode)
                && payload.windows(4).any(|it| it == CHEST.to_le_bytes())
        });
        told(&received.cloned().collect::<Vec<_>>())
    };
    tell(&mut ari, use_key(key, CHEST)).await;
    let seen = [
        Told::Locked(CHEST, false),
        Told::Hears(CHEST, Sound::LockSuccess),
    ];
    assert_eq!(objects(&bo.pushed()), seen);
    assert_eq!(tell(&mut bo, use_chest()).await, in_use());
    let items = open(&mut ari).await;
    let seen = [Told::Moves(CHEST, Command::On)];
    assert_eq!(objects(&bo.pushed()), seen);
    test.server.wait(11);
    assert_eq!(tell(&mut bo, use_chest()).await, in_use());
    let told = tell(&mut bo, put(items[0], bo_id, 0)).await;
    let refused = Told::Refused(items[0], WeenieError::IllegalInventoryTransaction);
    assert_eq!(told, [refused]);
    // Clients say this when the player walks away.
    let leave = action(GameAction::InventoryNoLongerViewingContents, &[CHEST]);
    ari.send(leave).await;
    let seen = [Told::Locked(CHEST, true), Told::Moves(CHEST, Command::Off)];
    assert_eq!(objects(&bo.pushed()), seen);
    assert_eq!(tell(&mut bo, use_chest()).await, locked());

    // If the first one doesn't open it, someone else can.
    let key = test.give(KEY, 1).await;
    tell(&mut ari, use_key(key, CHEST)).await;
    bo.pushed();
    test.server.wait(9);
    assert_eq!(tell(&mut bo, use_chest()).await, in_use());
    test.server.wait(1);
    assert_eq!(open(&mut bo).await.len(), 8);
}

#[tokio::test]
async fn whoever_leaves_the_world_closes_the_chest() {
    let test = with_chest(0.5).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let (mut bo, _) = test.bo().await;
    tell(&mut ari, use_key(key, CHEST)).await;
    open(&mut ari).await;
    ari.log_off().await;
    test.server.wait(1);
    test.server.world.expire(test.server.now());
    bo.pushed();
    assert_eq!(tell(&mut bo, use_chest()).await, locked());
}

/// In the captures, clients closed a container with another use once its player was too far
/// away, and retail closed it at once. Nobody walks back to it. If the client doesn't say so,
/// it stays open for as long as the player sees it.
#[tokio::test]
async fn whoever_walked_away_can_still_close_the_chest() {
    let test = with_chest(0.5).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let (mut bo, _) = test.bo().await;
    tell(&mut ari, use_key(key, CHEST)).await;
    let items = open(&mut ari).await;
    let [x, y, z] = SPAWN;
    test.server.wait(3);
    ari.send(stand_at(1, [x, y + 8.5, z])).await;
    let told = tell(&mut ari, put(items[0], test.ari, 0)).await;
    let refused = Told::Refused(items[0], WeenieError::YouHaveMovedTooFar);
    assert_eq!(told, [refused]);
    test.server.wait(100);
    test.server.world.expire(test.server.now());
    assert_eq!(tell(&mut bo, use_chest()).await, in_use());
    ari.pushed();
    assert_eq!(tell(&mut ari, use_chest()).await, CLOSED);
    bo.pushed();
    assert_eq!(tell(&mut bo, use_chest()).await, locked());
}

/// ACE says these. None of them is in the captures.
#[tokio::test]
async fn keys_are_only_for_the_right_lock() {
    let test = with_chest(0.5).await;
    let keys = [test.give(KEY, 1).await, test.give(KEY, 1).await];
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    let not_a_lock = [Told::Used(WeenieError::YouCannotLockOrUnlockThat)];
    for target in [apple, keys[0], test.ari, 0x7A9B_4073] {
        let told = tell(&mut ari, use_key(keys[0], target)).await;
        assert_eq!(told, not_a_lock, "0x{target:08X}");
    }
    // Other things don't unlock it, and neither does a key that someone else has.
    for item in [apple, 0x8000_1234] {
        let told = tell(&mut ari, use_key(item, CHEST)).await;
        assert!(!told.contains(&Told::Locked(CHEST, false)), "{told:?}");
    }
    let (mut bo, _) = test.bo().await;
    let told = tell(&mut bo, use_key(keys[0], CHEST)).await;
    assert!(!told.contains(&Told::Locked(CHEST, false)), "{told:?}");

    tell(&mut ari, use_key(keys[0], CHEST)).await;
    let told = tell(&mut ari, use_key(keys[1], CHEST)).await;
    assert_eq!(told, [Told::Used(WeenieError::LockAlreadyUnlocked)]);
    open(&mut ari).await;
    let told = tell(&mut ari, use_key(keys[1], CHEST)).await;
    assert_eq!(told, [Told::Used(WeenieError::YouCannotLockWhatIsOpen)]);
    assert_eq!(test.classes().await, [KEY, APPLE]);
}

#[tokio::test]
async fn a_key_for_something_else_does_not_fit() {
    let mut chest = temporary().into_iter().find(|it| it.id == CHEST).unwrap();
    let [x, y, z] = SPAWN;
    (chest.cell, chest.x, chest.y, chest.z) = (SPAWN_CELL, x, y, z);
    chest.chest.as_mut().unwrap().lock = "another".into();
    let test = Test::with_store(MemoryStore::new().with_fixtures(vec![chest])).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let told = tell(&mut ari, use_key(key, CHEST)).await;
    assert_eq!(told, [Told::Used(WeenieError::KeyDoesntFitThisLock)]);
    assert_eq!(test.classes().await, [KEY]);
}

#[tokio::test]
async fn nothing_is_lost_if_the_store_fails() {
    let test = with_chest(0.5).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let failed = [Told::Used(WeenieError::ActionCancelled)];
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_key(key, CHEST)).await, failed);
    assert_eq!(test.classes().await, [KEY]);
    assert_eq!(tell(&mut ari, use_chest()).await, locked());
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_key(key, CHEST)).await, unlocked(key));
    // It stays unlocked if the player couldn't look into it.
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_chest()).await, failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(open(&mut ari).await.len(), 8);
}

#[tokio::test]
async fn players_walk_up_to_the_chest_with_their_key() {
    let test = with_chest(5.0).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let is_text = |received: &[Received]| {
        let opcode = S2CMessage::CommunicationTextboxString as u32;
        received.iter().any(|it| it.0 == opcode)
    };
    let received = ari.send(use_key(key, CHEST)).await;
    assert!(!is_text(&received));
    assert_eq!(test.classes().await, [KEY]);
    let [x, y, z] = SPAWN;
    let received = ari.send(stand_at(1, [x, y + 4.2, z])).await;
    assert!(is_text(&received));
    assert_eq!(test.classes().await, [0; 0]);
}

/// Clients close a container when there's more between it and the player than its use
/// radius, which is 1 m. A human and the chest reach 0.679 m and 0.45 m from their centers.
#[tokio::test]
async fn the_chest_only_opens_where_the_client_keeps_it_open() {
    let test = with_chest(2.3).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let [x, y, z] = SPAWN;
    let walks = |received: &[Received]| opcodes(received).contains(&MOTION);
    // With the key first, and then to open it
    let received = ari.send(use_key(key, CHEST)).await;
    assert!(walks(&received));
    assert_eq!(test.classes().await, [KEY]);
    ari.send(stand_at(1, [x, y + 0.2, z])).await;
    assert_eq!(test.classes().await, [0; 0]);
    ari.send(stand_at(2, [x, y, z])).await;
    let received = ari.send(use_chest()).await;
    assert!(walks(&received));
    let contents = GameEvent::ItemOnViewContents as u32;
    assert!(events(&received, contents).is_empty());
    let received = ari.send(stand_at(3, [x, y + 0.2, z])).await;
    assert_eq!(events(&received, contents).len(), 1);
}

/// In the captures, whoever didn't get to a chest or a corpse read that, and it stayed closed.
/// Here, the client would close it, which costs the key.
#[tokio::test]
async fn whoever_cannot_get_to_the_chest_keeps_the_key() {
    let test = with_chest(4.0).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    let stuck = [Told::Mistake(WeenieError::CantGetThere), DONE];
    let [x, y, z] = SPAWN;
    // A wall is in the way: the key and the chest are both out of reach.
    for (step, message) in [(1, use_key(key, CHEST)), (3, use_chest())] {
        ari.send(message).await;
        ari.send(stand_at(step, [x, y + 1.0, z])).await;
        assert_eq!(ari.conn.wakes_in().unwrap().as_secs(), 2);
        let mut received = ari.wake().await;
        assert!(opcodes(&received).contains(&MOTION), "it stops walking");
        received.retain(|(opcode, _)| *opcode != MOTION);
        assert_eq!(told(&received), stuck);
        assert_eq!(ari.conn.wakes_in(), None);
        assert_eq!(test.classes().await, [KEY]);
        ari.send(stand_at(step + 1, [x, y, z])).await;
    }
}

#[tokio::test]
async fn nobody_walks_to_a_chest_that_is_near() {
    let test = with_chest(2.1).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    assert_eq!(tell(&mut ari, use_key(key, CHEST)).await, unlocked(key));
    open(&mut ari).await;
}

#[tokio::test]
async fn players_can_examine_the_chest() {
    let test = with_chest(0.5).await;
    let key = test.give(KEY, 1).await;
    let mut ari = test.play().await;
    for (is_open, is_locked) in [(false, true), (false, false), (true, false)] {
        let received = ari.send(action(GameAction::ItemAppraise, &[CHEST])).await;
        let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
        assert_eq!((info.flags, info.success), (0x0B, true));
        let ints = info.int_properties.unwrap();
        assert_eq!(ints.max_size, 16);
        let expected = [
            (PropertyInt::Value, 2500),
            (PropertyInt::EncumbranceVal, 15_900),
            (PropertyInt::ResistLockpick, 9999),
            (PropertyInt::AppraisalLockpickSuccessPercent, 0),
        ];
        assert_eq!(ints.table, expected.into_iter().collect());
        let expected = [
            (PropertyBool::Open, is_open),
            (PropertyBool::Locked, is_locked),
        ];
        let bools = info.bool_properties.unwrap().table;
        assert_eq!(bools, expected.into_iter().collect());
        let usage = "Use this item to open it and see its contents.";
        let strings = info.string_properties.unwrap().table;
        let expected = [(PropertyString::Use, usage.to_string())];
        assert_eq!(strings, expected.into_iter().collect());
        if is_locked {
            tell(&mut ari, use_key(key, CHEST)).await;
        } else if !is_open {
            open(&mut ari).await;
        }
    }
}
