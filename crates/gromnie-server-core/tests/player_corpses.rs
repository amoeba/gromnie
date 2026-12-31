//! Integration tests for what players lose when they die, and for their corpses. The
//! texts and messages are those that retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    EquipMask, GameAction, GameEvent, PropertyInt, PropertyString, S2CMessage, Sound, WeenieError,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsSoundEvent, ItemCreateObject, QualitiesPrivateUpdateInt,
};
use asheron_rs::types::PackedDWORD;
use common::examining::{appraise, examine};
use common::items::{
    APPLE, BUCKLER, CAP, DAGGER, HAND, PYREAL, SPAWN, TRINKET, TRINKET_SLOT, Test, Told, action,
    put, read, special, stand_at, told, wear,
};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::items::{ItemRecord, NewItem, Position};
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Played, Store};

const DONE: Told = Told::Used(WeenieError::None);
/// Where Ari dies, next to where characters enter the world.
const DEATHBED: [f32; 3] = [SPAWN[0] - 1.0, SPAWN[1], SPAWN[2]];

/// A drudge that stands 1 m north of where characters enter the world, always hits and
/// kills whoever it hits.
fn killer() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        melee_attack: 1_000_000,
        ..drudge
    }
}

/// Ari, at this level.
async fn ari(level: u32) -> (Test, Player) {
    let store = MemoryStore::new().with_monsters(vec![killer()]);
    let test = Test::with_store(store).await;
    let mut stats = CharacterStats::new();
    stats.level = level;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut player = test.play().await;
    player.send(loaded()).await;
    player.send(stand_at(1, DEATHBED)).await;
    (test, player)
}

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

fn use_object(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// Let some time pass, as a host does.
async fn pass(server: &Server, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        server.wait(1);
        server.world.expire(server.now());
        server
            .world
            .clear_ground(&*server.store, server.now())
            .await
            .unwrap();
        received.extend(player.pushed());
        if player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.woken().await);
        }
    }
    received
}

/// Wait for the drudge to kill Ari, and until they're back. Returns what the client was
/// told.
async fn die(test: &Test, player: &mut Player) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..100 {
        received.extend(pass(&test.server, player, 1).await);
        let is_back = |it: &Received| it.0 == S2CMessage::EffectsPlayerTeleport as u32;
        if received.iter().any(is_back) {
            player.send(loaded()).await;
            received.extend(pass(&test.server, player, 1).await);
            return received;
        }
    }
    panic!("nobody died");
}

/// As in the captures, at the moment when the corpse appears. The character itself is far
/// away by then, and may have vanished for others already.
#[tokio::test]
async fn others_hear_when_someone_loses_what_they_wore() {
    for sees_them_vanish in [false, true] {
        let store = MemoryStore::new().with_monsters(vec![killer()]);
        let test = Test::with_store(store).await;
        let mut stats = CharacterStats::new();
        stats.level = 40;
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let [x, y, z] = SPAWN;
        // Another landblock, a long way off
        let far = Position::from_text(&format!("{} {x} {y} {z} 1 0", 0x7D64_0019));
        let played = Played {
            lifestone: Some(far.unwrap()),
            ..Played::default()
        };
        test.store.save_played(test.ari, played).await.unwrap();
        let dagger = test.give(DAGGER, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        let bo = test.server.add("bo", "Bo").await;
        let mut bo = test.server.enter("bo", bo).await;
        bo.send(loaded()).await;
        // Too far away for the drudge
        bo.send(stand_at(1, [x - 15.0, y, z])).await;
        ari.send(wear(dagger, HAND)).await;
        ari.send(stand_at(1, DEATHBED)).await;
        bo.pushed();

        let (mut own, mut heard) = (Vec::new(), Vec::new());
        for _ in 0..100 {
            if sees_them_vanish {
                heard.extend(pass(&test.server, &mut bo, 1).await);
                // Only then does the server hear from Ari's connection.
                if !opcodes(&heard).contains(&(S2CMessage::ItemSetState as u32)) {
                    continue;
                }
            }
            own.extend(pass(&test.server, &mut ari, 1).await);
            if test.store.inner.corpses().await.unwrap().len() == 1 {
                break;
            }
        }
        heard.extend(bo.pushed());
        let expected = [(test.ari, Sound::UnwieldObject)];
        assert_eq!(taken_off(&own), expected);
        assert_eq!(taken_off(&heard), expected, "{sees_them_vanish}");
    }
}

/// Who makes the sound of taking something off.
fn taken_off(received: &[Received]) -> Vec<(u32, Sound)> {
    let sounds = received.iter();
    let sounds = sounds.filter(|it| it.0 == S2CMessage::EffectsSoundEvent as u32);
    let sounds = sounds.map(|it| read::<EffectsSoundEvent>(&it.1));
    let sounds = sounds.map(|it| (it.object_id.0, it.sound_type));
    sounds.filter(|it| it.1 == Sound::UnwieldObject).collect()
}

/// What the client is told about items and containers, and in text.
fn news(received: &[Received]) -> Vec<Told> {
    let relevant = [
        S2CMessage::ItemDeleteObject,
        S2CMessage::ItemUpdateStackSize,
        S2CMessage::ItemServerSaysRemove,
        S2CMessage::CommunicationTextboxString,
    ]
    .map(|message| message as u32);
    let events = [
        GameEvent::ItemOnViewContents,
        GameEvent::ItemStopViewingObjectContents,
        GameEvent::ItemServerSaysContainId,
        GameEvent::ItemUseDone,
        GameEvent::CommunicationTransientString,
    ]
    .map(|event| event as u32);
    let is_relevant = |(opcode, payload): &&Received| match *opcode {
        GAME_EVENT => {
            let event = payload[8..12].try_into().unwrap();
            events.contains(&u32::from_le_bytes(event))
        }
        opcode if opcode == S2CMessage::QualitiesPrivateUpdateInt as u32 => {
            read::<QualitiesPrivateUpdateInt>(payload).key == PropertyInt::CoinValue
        }
        opcode => relevant.contains(&opcode),
    };
    let received: Vec<_> = received.iter().filter(is_relevant).cloned().collect();
    told(&received)
}

fn corpses(received: &[Received]) -> Vec<ItemCreateObject> {
    let created = received.iter();
    let created = created.filter(|it| it.0 == S2CMessage::ItemCreateObject as u32);
    let created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    created
        .filter(|it| it.weenie_description.name.starts_with("Corpse of "))
        .collect()
}

/// The ID of the only corpse.
fn corpse(received: &[Received]) -> u32 {
    let corpses = corpses(received);
    let [corpse] = &corpses[..] else {
        panic!("{corpses:?}");
    };
    assert_eq!(corpse.weenie_description.name, "Corpse of Ari");
    corpse.object_id.0
}

/// The burden with which the only corpse appears.
fn burden_of(received: &[Received]) -> i32 {
    let appeared = &corpses(received)[0].weenie_description;
    appeared.burden.unwrap().into()
}

const PLACE: &str = "Your corpse is located at (42.1N, 33.6E).";

#[tokio::test]
async fn players_leave_some_of_their_items_in_their_corpse() {
    let (test, mut ari) = ari(20).await;
    // They always lose half of the coins, but only sometimes something else.
    let coins = test.give(PYREAL, 7).await;
    let received = die(&test, &mut ari).await;
    let id = corpse(&received);
    let expected = [
        Told::Coins(3),
        Told::Size(coins, 3, 3),
        Told::Text("You've lost 4 Pyreals!".into()),
        Told::Text(PLACE.into()),
    ];
    assert_eq!(news(&received), expected);
    let corpses = corpses(&received);
    let place = corpses[0].physics_description.position.as_ref().unwrap();
    let place = &place.frame.origin;
    assert_eq!([place.x, place.y, place.z], DEATHBED);
    let examined = examine(&mut ari, id).await;
    let text = examined.strings.get(&(PropertyString::LongDesc as u32));
    assert_eq!(text.unwrap(), "Killed by Drudge Skulker.");

    // Others can't open it.
    let bo = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", bo).await;
    bo.send(loaded()).await;
    let refusal = "You do not yet have the right to loot the Corpse of Ari.";
    let refused = news(&bo.send(use_object(id)).await);
    assert_eq!(refused, [Told::Status(refusal.into()), DONE]);

    let opened = news(&ari.send(use_object(id)).await);
    let [Told::Holds(_, inside), DONE] = &opened[..] else {
        panic!("{opened:?}");
    };
    let lost = inside[0];
    ari.send(put(lost, test.ari, 0)).await;
    let amounts = test.has().await.iter().map(|it| it.1).sum::<u32>();
    assert_eq!(amounts, 7);
    ari.send(use_object(id)).await;
    let gone = news(&pass(&test.server, &mut ari, 8).await);
    assert!(gone.contains(&Told::Vanishes(id)), "{gone:?}");
    assert_eq!(test.store.inner.corpses().await.unwrap(), []);
}

/// It's the same item in the corpse, and for whoever takes it out.
#[tokio::test]
async fn a_lost_item_keeps_its_own_values() {
    let (test, mut ari) = ari(40).await;
    let values = Values {
        value: Some(5000),
        burden: Some(77),
        damage: Some(30),
        ..Values::default()
    };
    let dagger = test.fill(&[special(DAGGER, values)]).await[0];
    ari.send(wear(dagger, HAND)).await;
    let received = die(&test, &mut ari).await;
    let id = corpse(&received);
    assert_eq!(burden_of(&received), 6000 + 77);
    let own = async |owner| {
        let items = test.store.inner.list_items(owner).await.unwrap();
        let items = items.into_iter().map(|it| (it.id, it.own));
        items.collect::<Vec<_>>()
    };
    let expected = [(dagger, Some("value=5000;burden=77;damage=30".into()))];
    assert_eq!(own(test.ari).await, []);
    assert_eq!(own(id).await, expected);

    let opened = ari.send(use_object(id)).await;
    let created = opened.iter();
    let created = created.filter(|it| it.0 == S2CMessage::ItemCreateObject as u32);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let shown = created.find(|it| it.object_id.0 == dagger).unwrap();
    assert_eq!(shown.weenie_description.value, Some(5000));
    ari.send(put(dagger, test.ari, 0)).await;
    assert_eq!(own(test.ari).await, expected);
    let info = appraise(&mut ari, dagger).await;
    assert_eq!(info.weapon_profile.unwrap().damage, 30);
}

#[tokio::test]
async fn a_lost_girth_keeps_the_look_of_another() {
    let (test, mut ari) = ari(40).await;
    let values = Values {
        value: Some(5000),
        name: Some("Studded Leather Girth".into()),
        icon: Some(0x2003),
        setup: Some(0x0200_00D7),
        clothing: Some(0x1000_0048),
        palette: Some(88),
        shade: Some(0.5),
        ..Values::default()
    };
    let girth = test.fill(&[special(415, values)]).await[0];
    let before = test.store.inner.list_items(test.ari).await.unwrap();
    ari.send(wear(girth, EquipMask::ABDOMEN)).await;
    let received = die(&test, &mut ari).await;
    assert_eq!(test.has().await, []);

    let opened = ari.send(use_object(corpse(&received))).await;
    let created = opened.iter();
    let created = created.filter(|it| it.0 == S2CMessage::ItemCreateObject as u32);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let shown = created.find(|it| it.object_id.0 == girth).unwrap();
    let about = shown.weenie_description;
    assert_eq!(about.name, "Studded Leather Girth");
    assert_eq!(about.icon, PackedDWORD(0x2003));
    ari.send(put(girth, test.ari, 0)).await;
    let after = test.store.inner.list_items(test.ari).await.unwrap();
    assert_eq!(after[0].own, before[0].own);
}

/// At this level, it's only one. By its class, a dagger is worth less than a buckler.
#[tokio::test]
async fn the_own_value_of_an_item_decides_whether_it_is_lost() {
    for (value, is_lost) in [(Some(5000), true), (None, false)] {
        let (test, mut ari) = ari(15).await;
        let values = Values {
            value,
            damage: Some(30),
            ..Values::default()
        };
        let items = [special(DAGGER, values), NewItem::new(BUCKLER, 1)];
        let [dagger, shield] = test.fill(&items).await[..] else {
            panic!("they weren't made");
        };
        die(&test, &mut ari).await;
        let kept = if is_lost { shield } else { dagger };
        let has = test.has().await;
        assert_eq!(has, [(kept, 1, 0)], "{value:?}");
    }
}

#[tokio::test]
async fn what_someone_wears_or_holds_can_be_lost_too() {
    let (test, mut ari) = ari(40).await;
    let [apples, dagger, cap] = [
        test.give(APPLE, 5).await,
        test.give(DAGGER, 1).await,
        test.give(CAP, 1).await,
    ];
    ari.send(wear(dagger, HAND)).await;
    ari.send(wear(cap, EquipMask::HEAD)).await;
    let received = die(&test, &mut ari).await;
    let id = corpse(&received);
    let told = news(&received);
    let text = told.iter().find_map(|it| match it {
        Told::Text(text) if text.starts_with("You've lost") => Some(text),
        _ => None,
    });
    let text = text.unwrap();
    assert!(
        text.ends_with('!') && text.contains(", and your "),
        "{text}"
    );
    let left = test.store.inner.list_items(test.ari).await.unwrap();
    let lost = test.store.inner.list_items(id).await.unwrap();
    assert!((2..=4).contains(&lost.len()));
    for item in [dagger, cap] {
        let is_lost = lost.iter().any(|it| it.id == item);
        assert_ne!(is_lost, left.iter().any(|it| it.id == item));
        assert_eq!(is_lost, told.contains(&Told::Contains(item, id, 0)));
    }
    let count = |items: &[ItemRecord]| -> u32 { items.iter().map(|item| item.amount).sum() };
    assert_eq!(count(&left) + count(&lost), 7);
    let classes: Vec<u32> = lost.iter().map(|it| it.class).collect();
    let definitions = test.store.item_definitions(&classes).await.unwrap();
    let burden = |it: &ItemRecord| {
        let found = definitions.iter().find(|kind| kind.class == it.class);
        found.unwrap().burden * it.amount
    };
    let weighs = 6000 + lost.iter().map(burden).sum::<u32>() as i32;
    let examined = examine(&mut ari, id).await;
    assert_eq!(examined.ints[&(PropertyInt::EncumbranceVal as u32)], weighs);
    assert!(weighs > 6000);
    assert_eq!(burden_of(&received), weighs);
    // Of a stack, it's only one.
    let apples = left.iter().find(|it| it.id == apples).unwrap();
    assert!(apples.amount >= 4);
}

#[tokio::test]
async fn beginners_lose_nothing_and_leave_no_corpse() {
    let (test, mut ari) = ari(5).await;
    test.give(PYREAL, 7).await;
    let before = test.has().await;
    let received = die(&test, &mut ari).await;
    assert!(corpses(&received).is_empty());
    assert!(!news(&received).iter().any(|it| matches!(it, Told::Text(_))));
    assert_eq!(test.has().await, before);
}

/// In the captures, the line for everyone never had a name after a tick, and the corpse always did.
/// Here, Ari was away since the curse, and is alone.
#[tokio::test]
async fn a_corpse_names_whose_curse_it_was_even_if_they_are_gone() {
    for name in [Some("Bo"), None] {
        let test = Test::with_store(MemoryStore::new()).await;
        let spells = gromnie_server_core::spells::temporary();
        let spell = spells.iter().find(|it| it.id == 5339).unwrap();
        let mut curse = serde_json::json!({
            "spell": spell.id, "category": spell.category, "power": spell.power,
            "caster": test.server.add("bo", "Bo").await, "duration": 30, "until": 30,
            "change": { "kind": spell.stat, "key": spell.stat_key, "points": 1000.0 },
        });
        if let Some(name) = name {
            curse["caster_name"] = name.into();
        }
        let mut stats = CharacterStats::new();
        stats.level = 20;
        stats.is_player_killer = true;
        let enchantments = serde_json::json!({ "vitae": 0, "spells": [curse] });
        stats.enchantments = serde_json::from_value(enchantments).unwrap();
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        test.give(PYREAL, 7).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;

        let received = die(&test, &mut ari).await;
        let texts = received.iter();
        let texts = texts.filter(|it| it.0 == S2CMessage::CommunicationTextboxString as u32);
        let texts = texts.map(|(_, payload)| read::<CommunicationTextboxString>(payload).text);
        let defeats: Vec<String> = texts.filter(|it| it.contains("defeated")).collect();
        assert_eq!(defeats.len(), 1);
        assert!(defeats[0].starts_with(" has defeated Ari!"), "{defeats:?}");
        ari.send(stand_at(1, DEATHBED)).await;
        let examined = examine(&mut ari, corpse(&received)).await;
        let text = examined.strings.get(&(PropertyString::LongDesc as u32));
        let expected = name.map(|name| format!("Killed by {name}."));
        assert_eq!(text, expected.as_ref());
    }
}

/// Otherwise players would lose what's in it.
#[tokio::test]
async fn a_corpse_is_still_there_after_a_restart() {
    let (test, mut ari) = ari(20).await;
    test.give(DAGGER, 1).await;
    let died = die(&test, &mut ari).await;
    let id = corpse(&died);
    assert!(burden_of(&died) > 6000);
    drop(ari);
    // Without waiting for anything else
    let server = Server::with_store(test.store.clone());
    server.wait((test.server.now() - server.now()) as u64 + 1);
    let mut ari = server.enter("alice", test.ari).await;
    ari.send(loaded()).await;
    let seen = pass(&server, &mut ari, 1).await;
    assert_eq!(corpse(&seen), id);
    assert_eq!(burden_of(&seen), burden_of(&died));
    let opened = news(&ari.send(use_object(id)).await);
    assert!(matches!(&opened[0], Told::Holds(_, inside) if inside.len() == 1));
    ari.send(use_object(id)).await;

    // After 5 minutes for each level, it's gone, and so is what was in it.
    server.wait(6000);
    pass(&server, &mut ari, 1).await;
    pass(&server, &mut ari, 1).await;
    assert_eq!(test.store.inner.corpses().await.unwrap(), []);
    assert_eq!(test.store.inner.list_items(id).await.unwrap(), []);
}

#[tokio::test]
async fn whoever_leaves_while_they_fall_loses_items_too() {
    let (test, mut ari) = ari(20).await;
    test.give(PYREAL, 7).await;
    for _ in 0..10 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        let slain = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
        if !common::allegiance::events(&ari.pushed(), slain).is_empty() {
            break;
        }
    }
    ari.conn.close().await;
    let [corpse] = &test.store.inner.corpses().await.unwrap()[..] else {
        panic!("there's no corpse");
    };
    let lost = test.store.inner.list_items(corpse.id).await.unwrap();
    assert_eq!(lost[0].amount, 4);
    assert_eq!(test.has().await[0].1, 3);
}

/// Monsters still see them for 5 seconds, when their connection has stored everything.
#[tokio::test]
async fn whoever_is_killed_while_logging_off_loses_items_too() {
    let (test, mut ari) = ari(20).await;
    test.give(PYREAL, 7).await;
    ari.conn.close().await;
    drop(ari);
    for _ in 0..10 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        let store = &*test.server.store;
        let cleared = test.server.world.clear_ground(store, test.server.now());
        cleared.await.unwrap();
        if !test.store.inner.corpses().await.unwrap().is_empty() {
            break;
        }
    }
    let [corpse] = &test.store.inner.corpses().await.unwrap()[..] else {
        panic!("there's no corpse");
    };
    let lost = test.store.inner.list_items(corpse.id).await.unwrap();
    assert_eq!(lost[0].amount, 4);
    assert_eq!(test.has().await[0].1, 3);
}

/// Its owner isn't in the world anymore when the corpse gets it.
#[tokio::test]
async fn an_item_that_is_lost_late_has_used_its_mana() {
    let (test, ari) = ari(40).await;
    drop(ari);
    let mut stats = CharacterStats::new();
    stats.level = 40;
    stats.attributes[4].innate = 100; // Focus, for Arcane Lore
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let trinket = test.fill(&[NewItem::new(TRINKET, 1)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    test.server.wait(100);
    ari.send(loaded()).await;
    ari.send(stand_at(1, DEATHBED)).await;
    ari.conn.close().await;
    drop(ari);
    for _ in 0..10 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
    }
    let store = &*test.server.store;
    let cleared = test.server.world.clear_ground(store, test.server.now());
    cleared.await.unwrap();
    let [corpse] = &test.store.inner.corpses().await.unwrap()[..] else {
        panic!("there's no corpse");
    };
    let lost = test.store.inner.list_items(corpse.id).await.unwrap();
    assert_eq!(lost[0].id, trinket);
    // One when it was put on, and one every 25 seconds
    assert_eq!(lost[0].own, Some("mana=5995".into()));
}

#[tokio::test]
async fn nobody_loses_anything_while_the_store_fails() {
    // Before the items were moved, or after that
    for is_lost in [false, true] {
        let (test, mut ari) = ari(20).await;
        test.give(PYREAL, 7).await;
        let store = &test.store;
        let fails = if is_lost {
            &store.lost_moves
        } else {
            &store.failing_moves
        };
        fails.store(true, Ordering::Relaxed);
        die(&test, &mut ari).await;
        fails.store(false, Ordering::Relaxed);
        let mut left = test.has().await.iter().map(|it| it.1).sum::<u32>();
        for corpse in store.inner.corpses().await.unwrap() {
            let inside = store.inner.list_items(corpse.id).await.unwrap();
            left += inside.iter().map(|it| it.amount).sum::<u32>();
        }
        assert_eq!(left, 7);
    }
}

/// The world after a restart, without the drudge, which would kill others too. Ari is
/// there, and Bo and Cid, who can loot the corpses of those who let them.
async fn looters(test: &Test) -> (Server, [Player; 3]) {
    let store = test.store.inner.clone().with_monsters(Vec::new());
    let server = Server::with_store(Arc::new(store));
    server.wait((test.server.now() - server.now()) as u64 + 1);
    let mut players = vec![server.enter("alice", test.ari).await];
    for (account, name) in [("bo", "Bo"), ("cid", "Cid")] {
        let id = server.add(account, name).await;
        players.push(server.enter(account, id).await);
    }
    for player in &mut players {
        player.send(loaded()).await;
        // `AcceptCorpseLootingPermissions` in ACE's CharacterOption
        let option = GameAction::CharacterPlayerOptionChangedEvent;
        player.send(action(option, &[0x10, 1])).await;
        pass(&server, player, 1).await;
    }
    (server, players.try_into().ok().unwrap())
}

fn permit(name: &str) -> Vec<u8> {
    let permit = GameAction::CharacterAddPlayerPermission as u32;
    game_action(permit, &string_bytes(name))
}

/// Whether the player opens this corpse. If not, they read why.
async fn opens(server: &Server, player: &mut Player, corpse: u32) -> bool {
    // Nobody can use things all the time.
    server.wait(1);
    player.pushed();
    let told = news(&player.send(use_object(corpse)).await);
    let refusal = "You do not yet have the right to loot the Corpse of Ari.";
    let is_open = matches!(told[..], [Told::Holds(..), DONE]);
    let is_refused = told == [Told::Status(refusal.into()), DONE];
    assert!(is_open || is_refused, "{told:?}");
    is_open
}

#[tokio::test]
async fn others_can_loot_one_corpse_if_its_owner_lets_them() {
    let (test, mut ari) = ari(20).await;
    test.give(PYREAL, 20).await;
    let first = corpse(&die(&test, &mut ari).await);
    let second = corpse(&die(&test, &mut ari).await);
    drop(ari);
    let (server, [mut ari, mut bo, mut cid]) = looters(&test).await;
    assert!(!opens(&server, &mut bo, first).await);
    ari.send(permit("Bo")).await;
    assert!(!opens(&server, &mut cid, first).await);
    assert!(opens(&server, &mut bo, first).await);
    bo.send(use_object(first)).await; // This closes it.

    // As in ACE, it's only free for everyone once its owner has closed it, and Bo can open
    // it again.
    assert!(!opens(&server, &mut cid, first).await);
    assert!(opens(&server, &mut bo, first).await);
    let store = &test.store;
    let lost = store.inner.list_items(first).await.unwrap()[0].id;
    let bo_id = store.find("Bo").await;
    bo.send(put(lost, bo_id, 0)).await;
    let taken = store.inner.list_items(bo_id).await.unwrap();
    assert!(taken.iter().any(|item| item.id == lost));
    bo.send(use_object(first)).await;

    // The permission is used up.
    assert!(!opens(&server, &mut bo, second).await);
}

/// Bo is refused again at the corpse, and both read why.
#[tokio::test]
async fn a_permission_can_be_taken_back_before_it_is_used() {
    let (test, mut ari) = ari(20).await;
    test.give(PYREAL, 7).await;
    let id = corpse(&die(&test, &mut ari).await);
    drop(ari);
    let (server, [mut ari, mut bo, _cid]) = looters(&test).await;
    ari.send(permit("Bo")).await;
    bo.pushed();

    // The number is the one that the retail client sent for `/permit remove` in Wine, as
    // the captures of January 2017 have none.
    let revoke = game_action(0x021A, &[2, 0, b'B', b'o']);
    let told_ari = told(&ari.send(revoke).await);
    let text = "Bo's permission to loot your corpse has been revoked.";
    assert_eq!(told_ari, [Told::Text(text.into())]);
    let text = "Ari has revoked permission to loot one of his or her corpses.";
    assert_eq!(told(&bo.pushed()), [Told::Text(text.into())]);
    assert!(!opens(&server, &mut bo, id).await);

    // Ari can give another one.
    ari.send(permit("Bo")).await;
    assert!(opens(&server, &mut bo, id).await);
}

#[tokio::test]
async fn a_permission_to_loot_a_corpse_lasts_an_hour() {
    let (test, mut ari) = ari(20).await;
    test.give(PYREAL, 7).await;
    let id = corpse(&die(&test, &mut ari).await);
    drop(ari);
    let (server, [mut ari, mut bo, _cid]) = looters(&test).await;
    ari.send(permit("Bo")).await;
    server.wait(3600);
    assert!(!opens(&server, &mut bo, id).await);
    ari.send(permit("Bo")).await;
    server.wait(3500);
    assert!(opens(&server, &mut bo, id).await);
}
