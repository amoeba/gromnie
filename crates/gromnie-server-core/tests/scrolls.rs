//! Integration tests for learning spells from scrolls. What the client is told, and the
//! order, are those of retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, CombatMode, Command, CreatureType, GameAction, GameEvent, ItemType,
    PropertyBool, PropertyInt, PropertyString, S2CMessage, SkillId, StanceMode, WeenieError,
};
use asheron_rs::gameevents::{
    CommunicationHearDirectSpeech, ItemSetAppraiseInfo, ItemUseDone, MagicUpdateSpell,
    VendorVendorInfo,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, MovementSetObjectMovement,
};
use asheron_rs::types::{ItemProfile, MovementData};
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::object;
use common::vendors::{buy_from, greets_everyone, refused, sell_to};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::npcs::{self, NpcRecord};
use gromnie_server_core::skills;
use gromnie_server_core::store::Store;

/// The class of the Scroll of Harm Other.
const SCROLL: u32 = 1554;
const HARM_OTHER: u16 = 7;

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// This character starts to read, or stands still.
    Reads(u32),
    Stands(u32),
    Learns(u16),
    Says(ChatFragmentType, String),
    /// An effect on this character.
    Effect(u32, i32),
    Done(WeenieError),
    Item(Told),
}
use Answer::*;

fn read_answers(received: &[Received]) -> Vec<Answer> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            assert_eq!((data.autonomous, &data.stance), (0, &StanceMode::NonCombat));
            assert!(data.state.commands.is_empty());
            return match data.state.forward_command {
                Some(Command::Reading) => Reads(event.object_id.0),
                None => Stands(event.object_id.0),
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            return Says(text.type_, text.text);
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            assert_eq!(effect.speed, 1.0);
            return Effect(effect.object_id.0, effect.script_type);
        }
        if *opcode == GAME_EVENT {
            let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            let payload = &payload[12..];
            if event == GameEvent::ItemUseDone as u32 {
                return Done(read::<ItemUseDone>(payload).failure_type);
            }
            if event == GameEvent::MagicUpdateSpell as u32 {
                let spell = read::<MagicUpdateSpell>(payload).spell_id;
                assert_eq!(spell.layer, 0);
                return Learns(spell.id.0);
            }
        }
        Item(told(std::slice::from_ref(message)).remove(0))
    };
    received.iter().map(one).collect()
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// Someone whose client has loaded the world.
async fn play(test: &Test) -> Player {
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    ari.send(game_action(loaded, &[])).await;
    ari.pushed();
    ari
}

async fn send(player: &mut Player, message: Vec<u8>) -> Vec<Answer> {
    read_answers(&player.send(message).await)
}

/// Read a scroll to the end.
async fn finish(player: &mut Player, scroll: u32) -> Vec<Answer> {
    assert!(matches!(send(player, use_it(scroll)).await[..], [Reads(_)]));
    read_answers(&player.wake().await)
}

async fn known(test: &Test) -> Vec<u16> {
    let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.spells.known().iter().copied().collect()
}

#[tokio::test]
async fn a_scroll_teaches_its_spell_and_is_used_up() {
    let test = Test::new().await;
    let before = test.has().await;
    let scroll = test.give(SCROLL, 1).await;
    let me = test.ari;
    let mut ari = play(&test).await;
    assert_eq!(send(&mut ari, use_it(scroll)).await, [Reads(me)]);
    let reading = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((reading - 1.8).abs() < 0.001, "{reading}");
    assert_eq!(known(&test).await, []);

    let told = read_answers(&ari.wake().await);
    let expected = [
        Stands(me),
        Item(Told::Burden(0)),
        Learns(HARM_OTHER),
        Says(
            ChatFragmentType::Default,
            "You learn the Harm Other I spell.".into(),
        ),
        Effect(me, 0x1C),
        Item(Told::Gone(scroll)),
        Says(ChatFragmentType::Magic, "The scroll is destroyed.".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(told, expected);
    assert_eq!(known(&test).await, [HARM_OTHER]);
    assert_eq!(test.has().await, before);
    // It's gone.
    assert_eq!(
        send(&mut ari, use_it(scroll)).await,
        [Done(WeenieError::None)]
    );
}

#[tokio::test]
async fn scrolls_teach_spells_that_nobody_starts_with() {
    for (class, spell, name, does) in [
        (
            1588,
            35,
            "Aura of Blood Drinker Self I",
            "Increases a weapon's damage value by 2 points.",
        ),
        (
            1885,
            1587,
            "Aura of Heart Seeker Self I",
            "Increases a weapon's Attack Skill modifier by 2.5 percentage points.",
        ),
        (
            1880,
            1599,
            "Aura of Defender Self I",
            "Increases the Melee Defense skill modifier of a weapon or magic caster by 3%.",
        ),
        (
            1895,
            49,
            "Aura of Swift Killer Self I",
            "Improves a weapon's speed by 10 points.",
        ),
        (
            1896,
            1475,
            "Aura of Hermetic Link Self I",
            "Increases a magic casting implement's mana conversion bonus by 10%.",
        ),
        (
            28002,
            3253,
            "Aura of Spirit Drinker Self I",
            "Increases the elemental damage bonus of an elemental magic caster by 1%.",
        ),
        (
            1552,
            37,
            "Blade Bane I",
            "Increases a shield or piece of armor's resistance to slashing damage by 10%. Target yourself to cast this spell on all of your equipped armor.",
        ),
        (
            1589,
            36,
            "Blood Loather I",
            "Decreases a weapon's damage value by 2 points.",
        ),
        (
            1879,
            1487,
            "Brittlemail I",
            "Worsens a shield or piece of armor's armor value by 20 points.",
        ),
        (
            1891,
            1606,
            "Lure Blade I",
            "Decreases the Melee Defense skill modifier of a weapon or magic caster by 3%.",
        ),
        (
            1887,
            51,
            "Impenetrability I",
            "Improves a shield or piece of armor's armor value by 20 points. Target yourself to cast this spell on all of your equipped armor.",
        ),
        (
            1894,
            1575,
            "Strengthen Lock I",
            "Increases a lock's resistance to picking by 10 points.",
        ),
        (
            1898,
            1581,
            "Weaken Lock I",
            "Decreases a lock's resistance to picking by 10 points.",
        ),
        (
            1785,
            1177,
            "Revitalize Self I",
            "Restores 15-35 points of the caster's Stamina.",
        ),
        (
            1862,
            1278,
            "Health to Mana Self I",
            "Drains one-half of the caster's Health and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        (
            1872,
            1664,
            "Stamina to Health Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Health (maximum of 50).",
        ),
        (
            1874,
            1676,
            "Stamina to Mana Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        (
            8920,
            1796,
            "Flame Streak I",
            "Sends a bolt of flame streaking towards the target.  The bolt does 16-31 points of fire damage to the first thing it hits.",
        ),
        (
            21302,
            2739,
            "Flame Arc I",
            "Shoots a bolt of flame at the target.  The bolt does 16-30 points of fire damage to the first thing it hits.",
        ),
        (
            43310,
            5349,
            "Nether Bolt I",
            "Shoots a bolt of nether at the target. The bolt does 21-52 points of nether damage to the first thing it hits.",
        ),
        (
            43320,
            5339,
            "Destructive Curse I",
            "The target loses 56 points of health over 30 seconds.",
        ),
        (
            43286,
            5387,
            "Corrosion I",
            "Sends a bolt of corrosion towards the target. The bolt does 76 points of damage over 15 seconds.",
        ),
        (
            43294,
            5395,
            "Corruption I",
            "Sends 3 bolts of corruption outward from the caster. Each bolt does 56 points of damage over 30 seconds.",
        ),
        (
            43329,
            5371,
            "Festering Curse I",
            "The heal rating of the target is decreased by 5.",
        ),
        (
            43338,
            5379,
            "Weakening Curse I",
            "Decreases the target's damage rating by 1.",
        ),
        (
            43318,
            5357,
            "Nether Streak I",
            "Sends a bolt of nether streaking towards the target. The bolt does 10-27 points of nether damage to the first thing it hits.",
        ),
        (
            43302,
            5369,
            "Nether Arc I",
            "Shoots a bolt of nether at the target. The bolt does 21-52 points of nether damage to the first thing it hits.",
        ),
    ] {
        let test = Test::new().await;
        let scroll = test.give(class, 1).await;
        let mut ari = play(&test).await;
        let text = format!("Inscribed spell: {name}\n{does}");
        let using = "Use this item to attempt to learn its spell.";
        let strings = [
            (PropertyString::LongDesc, &*text),
            (PropertyString::Use, using),
        ];
        let mut seen = Seen::new(&[(VALUE, 1), (BURDEN, 30)], &strings);
        seen.flags |= 0x10; // It has a spell
        seen.spells = vec![spell];
        assert_eq!(examine(&mut ari, scroll).await, seen);

        let told = finish(&mut ari, scroll).await;
        let learned = format!("You learn the {name} spell.");
        assert!(told.contains(&Learns(spell)), "{told:?}");
        assert!(told.contains(&Says(ChatFragmentType::Default, learned)));
        assert_eq!(known(&test).await, [spell]);
    }
}

#[tokio::test]
async fn nobody_learns_a_spell_twice() {
    let test = Test::new().await;
    let first = test.give(SCROLL, 1).await;
    let second = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    finish(&mut ari, first).await;
    let before = test.has().await;
    let text = "You already know that spell!".into();
    let expected = [
        Stands(test.ari),
        Says(ChatFragmentType::Default, text),
        Done(WeenieError::None),
    ];
    assert_eq!(finish(&mut ari, second).await, expected);
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn nobody_reads_two_scrolls_at_once() {
    let test = Test::new().await;
    let first = test.give(SCROLL, 1).await;
    let second = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    assert_eq!(send(&mut ari, use_it(first)).await, [Reads(test.ari)]);
    for item in [first, second] {
        let busy = [Done(WeenieError::YoureTooBusy)];
        assert_eq!(send(&mut ari, use_it(item)).await, busy);
    }
    assert!(ari.wake().await.len() > 1);
    assert!(test.has().await.iter().any(|(id, ..)| *id == second));
}

#[tokio::test]
async fn a_scroll_that_is_gone_teaches_nothing() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    ari.send(action(GameAction::InventoryDropItem, &[scroll]))
        .await;
    let nothing = [Stands(test.ari), Done(WeenieError::None)];
    assert_eq!(read_answers(&ari.wake().await), nothing);
    assert_eq!(known(&test).await, []);
}

#[tokio::test]
async fn a_scroll_stays_if_something_is_wrong() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let before = test.has().await;
    let mut ari = play(&test).await;
    let failed = [Stands(test.ari), Done(WeenieError::ActionCancelled)];
    for failing in [&test.store.failing_spells, &test.store.failing_hand_ins] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(finish(&mut ari, scroll).await, failed);
        failing.store(false, Ordering::Relaxed);
    }
    assert_eq!(test.has().await, before);
    assert_eq!(known(&test).await, []);
}

#[tokio::test]
async fn others_see_someone_read() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = play(&test).await;
    let mut bob = test.server.enter("bob", bo).await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    bob.send(game_action(loaded, &[])).await;
    bob.pushed();
    let forward = |received: Vec<Received>| {
        let is_motion = |it: &&Received| it.0 == S2CMessage::MovementSetObjectMovement as u32;
        let motions = received.iter().filter(is_motion).map(|(_, payload)| {
            let event: MovementSetObjectMovement = read(payload);
            assert_eq!(event.object_id.0, test.ari);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            data.state.forward_command
        });
        motions.collect::<Vec<_>>()
    };
    send(&mut ari, use_it(scroll)).await;
    assert_eq!(forward(bob.pushed()), [Some(Command::Reading)]);
    ari.wake().await;
    assert_eq!(forward(bob.pushed()), [None]);
}

/// Walk 217 m to the west, which is out of sight.
async fn walk_away(test: &Test, player: &mut Player) {
    let [_, y, z] = SPAWN;
    for (number, x) in (1..).zip([24.0, -36.0, -96.0, -133.0]) {
        test.server.wait(10);
        player.send(stand_at(number, [x, y, z])).await;
    }
}

#[tokio::test]
async fn everyone_near_sees_someone_learn() {
    let test = Test::new().await;
    let scrolls = [test.give(SCROLL, 1).await, test.give(SCROLL, 1).await];
    let mut ari = play(&test).await;
    let mut others = Vec::new();
    for (account, name) in [("near", "Near"), ("far", "Far")] {
        let id = test.server.add(account, name).await;
        let mut player = test.server.enter(account, id).await;
        let loaded = GameAction::CharacterLoginCompleteNotification as u32;
        player.send(game_action(loaded, &[])).await;
        others.push(player);
    }
    let [near, far] = &mut others[..] else {
        unreachable!()
    };
    walk_away(&test, far).await;
    for player in [&mut ari, &mut *near, &mut *far] {
        player.pushed();
    }
    let effects = |received: Vec<Received>| {
        let is_effect = |it: &&Received| it.0 == S2CMessage::EffectsPlayScriptType as u32;
        let effects = received.iter().filter(is_effect).map(|(_, payload)| {
            let effect: EffectsPlayScriptType = read(payload);
            (effect.object_id.0, effect.script_type, effect.speed)
        });
        effects.collect::<Vec<_>>()
    };
    let purple = [(test.ari, 0x1C, 1.0)];
    // The second scroll teaches nothing new.
    for (scroll, expected) in [(scrolls[0], &purple[..]), (scrolls[1], &[])] {
        ari.send(use_it(scroll)).await;
        let mut received = ari.wake().await;
        received.extend(ari.pushed());
        assert_eq!(effects(received), expected);
        assert_eq!(effects(near.pushed()), expected);
        assert_eq!(effects(far.pushed()), []);
    }
}

#[tokio::test]
async fn whoever_reads_stops_fighting() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    let mode = CombatMode::MELEE.bits();
    ari.send(action(GameAction::CombatChangeCombatMode, &[mode]))
        .await;
    let received = ari.send(use_it(scroll)).await;
    let reads = received.last().map(std::slice::from_ref).unwrap();
    // Not ready to fight anymore, which `read_answers` checks
    assert_eq!(read_answers(reads), [Reads(test.ari)]);
    assert!(received.len() > 1);
}

/// As retail showed those of higher levels.
#[tokio::test]
async fn a_scroll_says_what_it_teaches() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    let text = "Inscribed spell: Harm Other I\nDrains 4-6 points of the target's Health.";
    let using = "Use this item to attempt to learn its spell.";
    let strings = [
        (PropertyString::LongDesc, text),
        (PropertyString::Use, using),
    ];
    let mut seen = Seen::new(&[(VALUE, 1), (BURDEN, 30)], &strings);
    seen.flags |= 0x10; // It has a spell
    seen.spells = vec![HARM_OTHER];
    assert_eq!(examine(&mut ari, scroll).await, seen);
}

#[tokio::test]
async fn nobody_gets_ready_to_fight_while_reading() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    let fight = action(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    let received = ari.send(fight).await;
    // The other message is about the mode.
    let [first, _, last] = &received[..] else {
        panic!("{received:?}");
    };
    let told = [first, last].map(|it| read_answers(std::slice::from_ref(it)).remove(0));
    let busy = Item(Told::Mistake(WeenieError::YoureTooBusy));
    assert_eq!(told, [Reads(test.ari), busy]);
    assert_eq!(read_answers(&ari.wake().await)[1], Item(Told::Burden(0)));
    assert_eq!(known(&test).await, [HARM_OTHER]);
}

/// As in ACE
#[tokio::test]
async fn nobody_recalls_while_reading() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let busy = Item(Told::Mistake(WeenieError::YoureTooBusy));
    assert_eq!(send(&mut ari, recall).await, [busy]);
    assert_eq!(
        read_answers(&ari.wake().await)[..2],
        [Stands(test.ari), Item(Told::Burden(0))]
    );
    assert_eq!(known(&test).await, [HARM_OTHER]);
}

/// Those in and near the building south of Holtburg, but here they stand where players arrive.
fn scrivener(id: u32) -> NpcRecord {
    let [orla, ..] = npcs::temporary();
    let scrivener = npcs::temporary().into_iter().find(|npc| npc.id == id);
    NpcRecord {
        cell: orla.cell,
        x: orla.x,
        y: orla.y,
        z: orla.z,
        qw: orla.qw,
        qz: orla.qz,
        ..scrivener.unwrap()
    }
}

/// In the captures, they had 150 of 150 in all 63 examinations, and the one of Void Magic in all
/// 31. ACE World has 40 for the first two.
#[tokio::test]
async fn the_scriveners_outside_have_as_much_health_as_in_retail() {
    for id in [0x7A9B_301A, 0x7A9B_301B, 0x7A9B_3013] {
        let test = Test::with_npcs(vec![scrivener(id)]).await;
        let mut ari = play(&test).await;
        let info = appraise(&mut ari, id).await;
        let creature = info.creature_profile.unwrap();
        assert_eq!((creature.health, creature.health_max), (150, 150), "{id:X}");
    }
}

/// An Umbraen, but clients were told that he's a Shadow, and has the motions of others. Those are
/// from all 1,401 times that he appeared, and all 31 examinations.
#[tokio::test]
async fn the_scrivener_of_void_magic_is_a_shadow() {
    const SCRIVENER: u32 = 0x7A9B_3013;
    let test = Test::with_npcs(vec![scrivener(SCRIVENER)]).await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let body = object(&received, SCRIVENER).unwrap().physics_description;
    let looks = [body.setup_id, body.motion_id, body.sound_id].map(|it| it.unwrap().0);
    assert_eq!(looks, [0x0200_196F, 0x0900_0001, 0x2000_0001]);
    let ints = appraise(&mut ari, SCRIVENER).await.int_properties;
    let expected = [
        (PropertyInt::CreatureType, CreatureType::Shadow as i32),
        (PropertyInt::Level, 14),
        (PropertyInt::Gender, 1),
        (PropertyInt::HeritageGroup, 5),
        (PropertyInt::PlayerKillerStatus, 0x10),
    ];
    assert_eq!(ints.unwrap().table, expected.into_iter().collect());
}

/// Their terms, their greeting and the order of their wares are from the captures, where
/// they were used 29 times. Each has the scrolls of all spells that work here.
#[tokio::test]
async fn scriveners_sell_the_scrolls_of_their_schools() {
    let wares = [
        (
            0x7A9B_3008,
            vec![
                15269, 15271, 1588, 1880, 1885, 1896, 28002, 1895, 1552, 1589, 1879, 1887, 1891,
                1894, 1898, 1638, 1569, 8920, 21302, 1639, 1573, 1640, 1641, 1642,
            ],
        ),
        (
            0x7A9B_3009,
            vec![
                15270, 1549, 1550, 1554, 1555, 1556, 1778, 1785, 1577, 1578, 1857, 1658, 1859,
                1862, 1872, 1874,
            ],
        ),
        (0x7A9B_300A, vec![15268, 1776, 1559, 1837, 1584, 1585, 3725]),
        // The one of level III, who also has some scrolls that say no level.
        (
            0x7A9B_301A,
            vec![15269, 2783, 2903, 20618, 1564, 1565, 20619, 20620, 20621],
        ),
        // The one of level IV
        (0x7A9B_301B, vec![15269, 2784, 2904, 20622]),
        // Those of levels II to IV, for the other schools
        (0x7A9B_300D, vec![15269, 15271, 2782, 5998]),
        (0x7A9B_300C, vec![15270, 2702]),
        (0x7A9B_300B, vec![15268, 1782]),
        (0x7A9B_3019, vec![15271, 5492, 5999, 2135]),
        (0x7A9B_3014, vec![15270, 2703]),
        (0x7A9B_3016, vec![15268, 1783]),
        (0x7A9B_3018, vec![15271, 6000]),
        (0x7A9B_3015, vec![15270, 2704]),
        (0x7A9B_3017, vec![15268, 2679]),
        // The one of Void Magic, who has levels I to IV in retail
        (
            0x7A9B_3013,
            vec![
                43173, 43310, 43302, 43318, 43286, 43294, 43320, 43329, 43338,
            ],
        ),
    ];
    let mut taught = Vec::new();
    for (id, expected) in wares {
        let test = Test::with_npcs(vec![greets_everyone(scrivener(id))]).await;
        let mut ari = play(&test).await;
        let received = ari.send(use_it(id)).await;
        let shop = &events(&received, GameEvent::VendorVendorInfo as u32)[0];
        let shop: VendorVendorInfo = read(shop);
        let profile = &shop.profile;
        let kinds = ItemType::MISC | ItemType::WRITABLE | ItemType::PROMISSORY_NOTE;
        assert_eq!(profile.categories, kinds);
        assert_eq!((profile.min_value, profile.max_value), (0, 100_000));
        assert_eq!((profile.buy_price, profile.sell_price), (0.5, 50.0));
        let goods = shop.items.list.iter().map(|item| match item {
            ItemProfile::TypeNeg1(item) => &item.weenie_description,
            other => panic!("{other:?}"),
        });
        let goods: Vec<_> = goods.collect();
        let classes: Vec<u32> = goods.iter().map(|it| it.weenie_class_id.0).collect();
        assert_eq!(classes, expected);
        for scroll in goods.iter().filter(|it| it.type_ == ItemType::WRITABLE) {
            let value = match scroll.weenie_class_id.0 {
                1565 | 20619 | 2904 | 20622 => 100, // Ties to portals, and summoning them
                _ if id == 0x7A9B_301A => 20,
                5998 | 1782 | 2702 | 2782 => 5,
                5492 | 5999 | 2135 | 1783 | 2703 => 20,
                6000 | 2679 | 2704 | 2784 => 100,
                _ => 1,
            };
            assert_eq!((scroll.value, scroll.burden), (Some(value), Some(30)));
            taught.push(scroll.spell_id.unwrap().0);
        }
        let greeting =
            "Isn't it wonderful what Asheron and the Arcanum were able to accomplish for us?";
        let told = events(&received, GameEvent::CommunicationHearDirectSpeech as u32);
        let told: CommunicationHearDirectSpeech = read(&told[0]);
        assert_eq!(told.message, greeting);
    }
    let spells = Test::new().await.store.inner.spells().await.unwrap();
    let mut castable: Vec<u16> = spells
        .iter()
        .filter(|it| it.effect != 0)
        .map(|it| it.id)
        // Acid Stream II, Shock Wave II and Drain Stamina Other I, which only monsters cast so far
        .filter(|id| ![59, 65, 1249].contains(id))
        // Those that only gems cast
        .filter(|id| ![2393, 2400, 3180, 3811].contains(id))
        // Those that only vendors cast
        .filter(|id| ![1847, 1853, 1859].contains(id))
        // Only the operator gives those from level V on, and nothing teaches Incantation of Imperil
        // Other.
        .filter(|id| *id != 4312 && !HARDER.iter().any(|it| it.1 == *id && it.2 >= 200))
        .collect();
    taught.sort_unstable();
    castable.sort_unstable();
    assert_eq!(taught, castable);
}

#[tokio::test]
async fn someone_buys_a_scroll_and_learns_its_spell() {
    let seller = scrivener(0x7A9B_3009);
    let test = Test::with_npcs(vec![seller.clone()]).await;
    test.give(PYREAL, 60).await;
    let mut ari = play(&test).await;
    let heal_self = 0x7F00_0005; // The sixth thing that he sells
    ari.send(buy_from(seller.id, &[(heal_self, 1)])).await;
    let has = test.has().await;
    let (scroll, coins) = (has[1], has[0]);
    assert_eq!(coins.1, 10, "a scroll costs 50 pyreals");
    test.server.wait(1);
    let told = finish(&mut ari, scroll.0).await;
    assert!(told.contains(&Learns(6)), "{told:?}");
}

/// Every mage starts with one, and retail's appraisals said that nobody buys it.
#[tokio::test]
async fn scriveners_buy_scrolls_but_no_foci() {
    const FOCUS: u32 = 15270;
    let seller = scrivener(0x7A9B_3009);
    let test = Test::with_npcs(vec![seller.clone()]).await;
    let focus = test.give(FOCUS, 1).await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    let bools = |info: ItemSetAppraiseInfo| info.bool_properties.map(|it| it.table);
    let shown = bools(appraise(&mut ari, focus).await).unwrap();
    assert_eq!(shown.get(&PropertyBool::IsSellable), Some(&false));
    assert_eq!(bools(appraise(&mut ari, scroll).await), None);

    let reason = refused(&test, &mut ari, sell_to(seller.id, &[(focus, 1)])).await;
    assert_eq!(reason, "This item cannot be sold.");
    ari.send(sell_to(seller.id, &[(scroll, 1)])).await;
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let classes: Vec<u32> = items.iter().map(|item| item.class).collect();
    assert_eq!(classes, [FOCUS, PYREAL]);
}

/// Someone who's this good at Item Enchantment, or didn't train it.
fn enchanter(level: Option<u32>) -> CharacterStats {
    let mut stats = CharacterStats::new();
    let Some(level) = level else {
        return stats;
    };
    let skill = skills::info(SkillId::ItemEnchantment as u32).unwrap();
    let price = skill.training_cost;
    stats.train_skill(skill, price, 1).unwrap();
    // A quarter of the focus counts.
    while stats.skill_level(skill).unwrap() < level {
        stats.attributes[4].innate += 1;
    }
    assert_eq!(stats.skill_level(skill), Some(level));
    stats
}

/// The first text is captured, 104 times for four schools, and so is its type. The other one
/// and how much skill it takes are ACE's: 50 less than the spell's power, which is 100.
#[tokio::test]
async fn scrolls_of_harder_spells_take_some_skill() {
    const TIE: (u32, u16) = (20618, 2644);
    let refusals = [
        (
            Some(49),
            "You are not skilled enough in Item Enchantment to learn this spell.",
        ),
        (None, "You are not trained in Item Enchantment!"),
    ];
    for (level, text) in refusals {
        let test = Test::new().await;
        let store = &test.store.inner;
        store.save_stats(test.ari, &enchanter(level)).await.unwrap();
        let scroll = test.give(TIE.0, 1).await;
        let mut ari = play(&test).await;
        let refused = [
            Stands(test.ari),
            Says(ChatFragmentType::Magic, text.into()),
            Done(WeenieError::None),
        ];
        assert_eq!(finish(&mut ari, scroll).await, refused);
        assert_eq!(known(&test).await, []);
        assert!(test.has().await.iter().any(|item| item.0 == scroll));
    }

    let test = Test::new().await;
    let store = &test.store.inner;
    let stats = enchanter(Some(50));
    store.save_stats(test.ari, &stats).await.unwrap();
    let scroll = test.give(TIE.0, 1).await;
    let mut ari = play(&test).await;
    let told = finish(&mut ari, scroll).await;
    assert!(told.contains(&Learns(TIE.1)), "{told:?}");
}

/// The scrolls of levels II to VIII: their class, their spell, its power, their value, the name of
/// the spell and its points, or which tie it's about.
///
/// All of that is from the captures. Vendors sold those up to level VI, and players found the
/// others. Only the texts of the last bolt, of Summon Portal and of the dispels are the client's, as
/// nobody examined those scrolls. Those for Incantation of Nullify Life Magic are from ACE
/// World, as nobody had them.
#[rustfmt::skip]
const HARDER: [(u32, u16, u32, u32, &str, &str); 38] = [
    (5998, 81, 50, 5, "Flame Bolt II", "26-52"),
    (5999, 82, 100, 20, "Flame Bolt III", "42-84"),
    (6000, 83, 150, 100, "Flame Bolt IV", "52-105"),
    (6001, 84, 200, 200, "Flame Bolt V", "68-136"),
    (6002, 85, 250, 1000, "Flame Bolt VI", "84-168"),
    (20440, 2128, 300, 2000, "Ilservian's Flame", "115-189"),
    (37777, 4439, 400, 60_000, "Incantation of Flame Bolt", "142-204"),
    (2135, 143, 125, 20, "Flame Volley III", "15-31"),
    (2930, 146, 275, 1000, "Flame Volley VI", "34-69"),
    (5492, 115, 125, 20, "Flame Blast III", "15-31"),
    (2927, 118, 275, 1000, "Flame Blast VI", "34-69"),
    (1782, 1422, 50, 5, "Focus Self II", "15"),
    (1783, 1423, 100, 20, "Focus Self III", "20"),
    (2679, 1424, 150, 100, "Focus Self IV", "25"),
    (2680, 1425, 200, 200, "Focus Self V", "30"),
    (2681, 1426, 250, 1000, "Focus Self VI", "35"),
    (20241, 2067, 300, 2000, "Inner Calm", "40"),
    (37787, 4305, 400, 60_000, "Incantation of Focus Self", "45"),
    (2702, 1323, 75, 5, "Imperil Other II", "50"),
    (2703, 1324, 125, 20, "Imperil Other III", "75"),
    (2704, 1325, 175, 100, "Imperil Other IV", "100"),
    (2705, 1326, 225, 200, "Imperil Other V", "150"),
    (2706, 1327, 275, 1000, "Imperil Other VI", "200"),
    (20246, 2074, 325, 2000, "Gossamer Flesh", "225"),
    (2905, 158, 225, 200, "Summon Primary Portal II", "Primary"),
    (2906, 1637, 250, 1000, "Summon Primary Portal III", "Primary"),
    (20623, 2649, 225, 200, "Summon Secondary Portal II", "Secondary"),
    (20624, 2650, 250, 1000, "Summon Secondary Portal III", "Secondary"),
    (2902, 1586, 250, 1000, "Weaken Lock VI", "150"),
    (2782, 1612, 50, 5, "Aura of Blood Drinker Self II", "4"),
    (2783, 1613, 100, 20, "Aura of Blood Drinker Self III", "8"),
    (2784, 1614, 150, 100, "Aura of Blood Drinker Self IV", "12"),
    (27237, 3194, 350, 1000, "Eradicate Life Magic Self", "Life Magic|7"),
    (37724, 4346, 400, 60_000, "Incantation of Nullify Life Magic Self", "Life Magic|8"),
    (27234, 3185, 350, 1000, "Eradicate Creature Magic Self", "Creature Magic|7"),
    (37721, 4337, 400, 60_000, "Incantation of Nullify Creature Magic Self", "Creature Magic|8"),
    (27236, 3193, 350, 1000, "Eradicate Life Magic Other", "Life Magic|7"),
    (37723, 4345, 400, 60_000, "Incantation of Nullify Life Magic Other", "Life Magic|8"),
];

#[tokio::test]
async fn harder_scrolls_say_what_they_teach() {
    for (class, spell, _, value, name, points) in HARDER {
        let test = Test::new().await;
        let scroll = test.give(class, 1).await;
        let mut ari = play(&test).await;
        let does = match spell {
            1323..=1327 | 2074 => {
                format!("Decreases the target's natural armor by {points} points.")
            }
            1612..=1614 => format!("Increases a weapon's damage value by {points} points."),
            81..=85 | 2128 | 4439 => format!(
                "Shoots a bolt of flame at the target.  The bolt does {points} points of fire damage to the first thing it hits."
            ),
            115 | 118 | 143 | 146 => {
                let whither = match spell {
                    143 | 146 => "toward the target",
                    _ => "outward from the caster",
                };
                format!(
                    "Shoots three bolts of flame {whither}. Each bolt does {points} points of fire damage to the first thing it hits."
                )
            }
            1586 => {
                format!("Decreases a lock's resistance to picking by {points} points.")
            }
            158 | 1637 | 2649 | 2650 => format!(
                "Summons a portal that goes to the destination of the caster's linked portal, set with {points} Portal Tie."
            ),
            3185 | 3193 | 3194 | 4337 | 4345 | 4346 => {
                let (school, level) = points.split_once('|').unwrap();
                let whom = match spell {
                    3193 | 4345 => "target",
                    _ => "caster",
                };
                format!(
                    "Dispels 3-6 negative {school} enchantments of level {level} or lower from the {whom}."
                )
            }
            _ => format!("Increases the caster's Focus by {points} points."),
        };
        let text = format!("Inscribed spell: {name}\n{does}");
        let using = "Use this item to attempt to learn its spell.";
        let strings = [
            (PropertyString::LongDesc, &*text),
            (PropertyString::Use, using),
        ];
        let mut seen = Seen::new(&[(VALUE, value as i32), (BURDEN, 30)], &strings);
        seen.flags |= 0x10; // It has a spell
        seen.spells = vec![spell];
        assert_eq!(examine(&mut ari, scroll).await, seen);
    }
}

/// Those of levels II to VI take the school, and enough of it. As in ACE, anyone can learn the
/// others, though they can't cast them. In the captures, nobody was refused one of those.
#[tokio::test]
async fn anyone_learns_the_hardest_spells() {
    for (class, spell, power, _, name, _) in HARDER {
        let test = Test::new().await;
        let scroll = test.give(class, 1).await;
        let mut ari = play(&test).await;
        let told = finish(&mut ari, scroll).await;
        let text = format!("You learn the {name} spell.");
        let learned = Says(ChatFragmentType::Default, text);
        assert_eq!(told.contains(&learned), power >= 300, "{told:?}");
        assert_eq!(known(&test).await.contains(&spell), power >= 300);
    }
}

/// What retail's said when someone examined them.
#[tokio::test]
async fn scrolls_about_ties_and_recalls_say_what_they_teach() {
    let last = |tie| {
        format!(
            "Transports the caster to the destination of the portal last successfully linked to with {tie} Portal Tie."
        )
    };
    let [first, second] = ["Primary", "Secondary"].map(last);
    let summons = |tie| {
        format!(
            "Summons a portal that goes to the destination of the caster's linked portal, set with {tie} Portal Tie."
        )
    };
    let [summons_first, summons_second] = ["Primary", "Secondary"].map(summons);
    for (class, spell, value, name, does) in [
        (
            20618,
            2644,
            20,
            "Lifestone Tie",
            "Links the caster to a targeted Lifestone.",
        ),
        (
            2903,
            1635,
            20,
            "Lifestone Recall",
            "Transports the caster to the Lifestone to which they have previously linked.",
        ),
        (
            1564,
            2645,
            20,
            "Portal Recall",
            "Transports the caster to the destination of the last recallable portal the caster traveled through.",
        ),
        (
            1565,
            47,
            100,
            "Primary Portal Tie",
            "Links the caster to a targeted portal.",
        ),
        (
            20619,
            2646,
            100,
            "Secondary Portal Tie",
            "Links the caster to a targeted portal.",
        ),
        (20620, 48, 20, "Primary Portal Recall", &*first),
        (20621, 2647, 20, "Secondary Portal Recall", &*second),
        (2904, 157, 100, "Summon Primary Portal I", &*summons_first),
        (
            20622,
            2648,
            100,
            "Summon Secondary Portal I",
            &*summons_second,
        ),
    ] {
        let test = Test::new().await;
        let scroll = test.give(class, 1).await;
        let mut ari = play(&test).await;
        let text = format!("Inscribed spell: {name}\n{does}");
        let using = "Use this item to attempt to learn its spell.";
        let strings = [
            (PropertyString::LongDesc, &*text),
            (PropertyString::Use, using),
        ];
        let mut seen = Seen::new(&[(VALUE, value), (BURDEN, 30)], &strings);
        seen.flags |= 0x10; // It has a spell
        seen.spells = vec![spell];
        assert_eq!(examine(&mut ari, scroll).await, seen);
    }
}
