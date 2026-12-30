//! Integration tests for vendors that cast a spell on whoever pays for it. The messages, their
//! order, the texts and all numbers are from retail captures of January 2017, where 742 such
//! services were sold, 8 of them dispels.

#[path = "common/afflicted.rs"]
mod afflicted;
#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use afflicted::afflicted;
use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, CombatMode, Command, CurVitalId, GameAction, GameEvent,
    ItemType, ObjectDescriptionFlag, PropertyInt, S2CMessage, StanceMode, Usable, WeenieError,
};
use asheron_rs::gameevents::{MagicDispelMultipleEnchantments, VendorVendorInfo};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, MovementPositionEvent,
    MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::types::{ItemProfile, MovementData};
use common::allegiance::events;
use common::examining::examine;
use common::items::*;
use common::running::run;
use common::vendors::{SHOP, SOUND, USED, buy_from, event, refused, vendor};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::{MAX_PACK_ITEMS, NewItem};
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::spells;
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::world::UPKEEP_INTERVAL;
use std::sync::atomic::Ordering;

const PYREAL: u32 = 273;
const CINDRUE: u32 = 0x7A9B_4033;
const EVAPORATE: u32 = 8180;
const EXTINGUISH: u32 = 8181;
const CLEANSE: u32 = 8182;
const LEAD_SCARAB: u32 = 691;
/// To Ryndya, with a burden of only 5
const LETTER: u32 = 30492;
// What the window calls the goods of `cindrue`.
const EVAPORATE_ID: u32 = 0x7F00_0000;
const EXTINGUISH_ID: u32 = 0x7F00_0001;
const CLEANSE_ID: u32 = 0x7F00_0002;
const SCARAB_ID: u32 = 0x7F00_0003;
/// The effect of spells that end others of all schools
const DISPEL_ALL: i32 = 0x94;
// Spells of level I, with a power of 1. Armor Self I does good.
const WEAKNESS: u16 = 3;
const ARMOR: u16 = 24;
const FESTER: u16 = 171;
/// With a power of 50
const ENDURANCE_II: u16 = 1350;
/// Of a gem, with a power of 100. It does good too.
const FORCE_ARMOR: u16 = 2393;
/// With a power of 400
const IMPERIL_VIII: u16 = 4312;

/// Archmage Cindrue, 2 meters to the north of where players arrive, who looks to the north.
fn cindrue() -> NpcRecord {
    let cindrue = temporary().into_iter().find(|it| it.id == CINDRUE);
    let mut cindrue = NpcRecord {
        cell: vendor().cell,
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        z: SPAWN[2],
        qw: 1.0,
        qz: 0.0,
        ..cindrue.unwrap()
    };
    if let Some(shop) = &mut cindrue.shop {
        shop.goods = vec![EVAPORATE, EXTINGUISH, CLEANSE, LEAD_SCARAB];
    }
    // Only services matter here, so she greets everyone and makes no gestures.
    cindrue.emotes = Vec::new();
    cindrue
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// The vendor turns to this player.
    Turns(u32),
    /// It turns to this many degrees.
    TurnsBack(f32),
    /// It holds out its arms, this fast.
    Casts(f32),
    Stands,
    Waves,
    /// These spells were dispelled.
    Dispelled(Vec<u16>),
    Reads(String),
    Shows(u32, i32, f32),
}
use Seen::*;

fn seen(received: &[Received]) -> Vec<Seen> {
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let movement: MovementSetObjectMovement = read(payload);
            if movement.object_id.0 != CINDRUE {
                return None;
            }
            return Some(match movement.movement_data {
                MovementData::Type0(motion) => {
                    assert_eq!(motion.autonomous, 0);
                    assert_eq!(motion.stance, StanceMode::NonCombat);
                    if let [gesture] = &motion.state.commands[..] {
                        assert_eq!(gesture.command_id, Command::Wave);
                        return Some(Waves);
                    }
                    assert!(motion.state.commands.is_empty());
                    match motion.state.forward_command {
                        Some(command) => {
                            assert_eq!(command, Command::CastSpell);
                            Casts(motion.state.forward_speed.unwrap())
                        }
                        None => Stands,
                    }
                }
                MovementData::Type8(turn) => {
                    assert_eq!(turn.stance, StanceMode::NonCombat);
                    assert_eq!(turn.turn_to_params.bitmember, 0x1F09_EE0F);
                    assert_eq!(turn.turn_to_params.animation_speed, 1.0);
                    Turns(turn.target_id.0)
                }
                MovementData::Type9(turn) => TurnsBack(turn.turn_to_params.desired_heading),
                other => panic!("{other:?}"),
            });
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            assert_eq!(text.type_, ChatFragmentType::Magic);
            return Some(Reads(text.text));
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            return Some(Shows(effect.object_id.0, effect.script_type, effect.speed));
        }
        let dispels = GameEvent::MagicDispelMultipleEnchantments as u32;
        if *opcode == GAME_EVENT && event(&(*opcode, payload.clone())) == dispels {
            let ended = read::<MagicDispelMultipleEnchantments>(&payload[12..]).enchantments;
            return Some(Dispelled(ended.list.iter().map(|id| id.id.0).collect()));
        }
        None
    };
    received.iter().filter_map(one).collect()
}

/// Ari, whom these spells work on, with coins, at Cindrue's.
async fn enter(spells: &[u16], coins: u16) -> (Test, Player) {
    enter_with(cindrue(), spells, coins).await
}

async fn enter_with(cindrue: NpcRecord, spells: &[u16], coins: u16) -> (Test, Player) {
    let test = Test::with_npcs(vec![cindrue]).await;
    test.fill(&[NewItem::new(PYREAL, coins)]).await;
    let spells: Vec<u32> = spells.iter().copied().map(u32::from).collect();
    let stats = afflicted(CharacterStats::new(), &spells);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ari = play(&test).await;
    (test, ari)
}

async fn play(test: &Test) -> Player {
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.pushed();
    ari
}

fn loaded() -> Vec<u8> {
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(loaded, &[])
}

fn buy(goods: &[u32]) -> Vec<u8> {
    let goods: Vec<_> = goods.iter().map(|id| (*id, 1)).collect();
    buy_from(CINDRUE, &goods)
}

/// The spells that still work on Ari
async fn left(test: &Test) -> Vec<u16> {
    let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    let stored = serde_json::to_value(&stats.enchantments).unwrap();
    let spells = stored["spells"].as_array().unwrap().iter();
    spells
        .map(|it| it["spell"].as_u64().unwrap() as u16)
        .collect()
}

/// Let this many milliseconds pass, as a host does, and return what these players see and when.
async fn pass<const N: usize>(
    test: &Test,
    milliseconds: u64,
    mut players: [&mut Player; N],
) -> [Vec<(u64, Seen)>; N] {
    let mut all = [const { Vec::new() }; N];
    for step in 1..=milliseconds / 10 {
        test.server.wait_millis(10);
        // So everything in between has to wake the players' connections.
        if step % (UPKEEP_INTERVAL.as_millis() as u64 / 10) == 0 {
            test.server.world.expire(test.server.now());
        }
        for (player, all) in players.iter_mut().zip(&mut all) {
            let mut received = player.pushed();
            if player.conn.wakes_in().is_some_and(|left| left.is_zero()) {
                received.extend(player.woken().await);
                received.extend(player.pushed());
            }
            all.extend(seen(&received).into_iter().map(|it| (step * 10, it)));
        }
    }
    all
}

fn without_times(seen: &[(u64, Seen)]) -> Vec<Seen> {
    seen.iter().map(|(_, it)| it.clone()).collect()
}

fn time_of(seen: &[(u64, Seen)], one: &Seen) -> u64 {
    seen.iter().find(|(_, it)| it == one).unwrap().0
}

const FAILS: &str = "Archmage Cindrue casts Cleanse All Magic Other on you, but the dispel fails.";

#[tokio::test]
async fn a_vendor_casts_what_a_player_pays_for() {
    let spells = [WEAKNESS, ARMOR, FORCE_ARMOR, IMPERIL_VIII];
    let (test, mut ari) = enter(&spells, 5000).await;
    let me = test.ari;
    let bo = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", bo).await;
    bo.send(loaded()).await;
    ari.pushed();
    bo.pushed();

    let received = ari.send(buy(&[CLEANSE_ID])).await;
    // The coins are the last. There's no sound, as nobody picks anything up.
    let kinds: Vec<u32> = received.iter().map(event).collect();
    let [total, coins] = [
        S2CMessage::QualitiesPrivateUpdateInt as u32,
        S2CMessage::ItemUpdateStackSize as u32,
    ];
    assert_eq!(kinds, [total, SHOP, USED, coins]);
    assert_eq!(told(&received[..1]), [Told::Coins(950)]);
    let done = &events(&received, USED)[0];
    assert_eq!(done[..4], (WeenieError::None as u32).to_le_bytes());
    let has = test.has().await;
    assert_eq!(has.len(), 1);
    assert_eq!(has[0].1, 950);

    // She has to turn halfway around, at 1.5 radians per second.
    assert_eq!(seen(&received), []);
    let (now, theirs) = (seen(&ari.pushed()), seen(&bo.pushed()));
    assert_eq!((&now, &theirs), (&vec![Turns(me)], &vec![Turns(me)]));
    let [own, others] = pass(&test, 4000, [&mut ari, &mut bo]).await;
    let text = "Archmage Cindrue casts Cleanse All Magic Other on you and dispels: ";
    let shows = Shows(me, DISPEL_ALL, 0.4);
    let [Casts(speed), Dispelled(ended), rest @ ..] = &without_times(&own)[..] else {
        panic!("{own:?}");
    };
    assert_eq!(*speed, 2.0);
    let mut ended = ended.clone();
    ended.sort_unstable();
    assert_eq!(ended, [WEAKNESS, ARMOR, FORCE_ARMOR]);
    assert_eq!(rest.len(), 3);
    assert!(
        matches!(&rest[0], Reads(it) if it.starts_with(text) && it.ends_with('.')),
        "{rest:?}"
    );
    assert_eq!(rest[1..], [shows.clone(), Stands]);
    assert_eq!(without_times(&others), [Casts(2.0), shows.clone(), Stands]);
    let casts = time_of(&own, &Casts(2.0));
    assert!((2090..=2110).contains(&casts), "{casts}");
    let lands = time_of(&own, &shows) - casts;
    assert!((560..=580).contains(&lands), "{lands}");
    assert_eq!(left(&test).await, [IMPERIL_VIII]);
}

#[tokio::test]
async fn two_vendors_can_serve_a_player_at_once() {
    let other = NpcRecord {
        id: CINDRUE - 1,
        name: "Someone Else".into(),
        ..cindrue()
    };
    let test = Test::with_npcs(vec![cindrue(), other]).await;
    test.fill(&[NewItem::new(PYREAL, 5400)]).await;
    let spells = [ARMOR, FORCE_ARMOR].map(u32::from);
    let stats = afflicted(CharacterStats::new(), &spells);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = play(&test).await;
    ari.send(buy_from(CINDRUE - 1, &[(EVAPORATE_ID, 1)])).await;
    // Here, what Cindrue sells has other IDs, after those of the other vendor's four things.
    ari.send(buy(&[CLEANSE_ID + 4])).await;
    assert_eq!(test.has().await, []);
    // They land at the same time, so sooner than one vendor could cast both.
    let [own] = pass(&test, 3000, [&mut ari]).await;
    let texts = own.iter().filter_map(|(_, it)| match it {
        Reads(text) => Some(text.as_str()),
        _ => None,
    });
    let expected = [
        "Someone Else casts Evaporate All Magic Other on you and dispels: Armor Self I.",
        "Archmage Cindrue casts Cleanse All Magic Other on you and dispels: Force Armor.",
    ];
    assert_eq!(texts.collect::<Vec<_>>(), expected);
    // Cindrue's comes second. She only stands after that, too.
    let shows = Shows(test.ari, DISPEL_ALL, 0.4);
    let kinds = without_times(&own);
    let place = |one: &Seen| kinds.iter().position(|it| it == one);
    assert!(
        place(&shows).is_some() && place(&shows) < place(&Stands),
        "{own:?}"
    );
    assert!(left(&test).await.is_empty());
}

/// 7 of the 8 dispels in the captures failed like this.
#[tokio::test]
async fn a_service_costs_as_much_if_there_is_nothing_to_dispel() {
    let (test, mut ari) = enter(&[], 4050).await;
    let received = ari.send(buy(&[CLEANSE_ID])).await;
    assert_eq!(told(&received[..1]), [Told::Coins(0)]);
    assert_eq!(test.has().await, []);
    let [own] = pass(&test, 4000, [&mut ari]).await;
    let expected = [
        Casts(2.0),
        Reads(FAILS.into()),
        Shows(test.ari, DISPEL_ALL, 0.4),
        Stands,
    ];
    let own = without_times(&own);
    assert_eq!(own[own.len() - 4..], expected);
}

/// The client needn't wait for the rest of it.
#[tokio::test]
async fn all_that_a_service_does_is_told_at_once() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    pass(&test, 2600, [&mut ari]).await;
    test.server.wait_millis(200);
    let kinds = seen(&ari.woken().await);
    assert!(
        matches!(kinds[..], [Dispelled(_), Reads(_), Shows(..), Stands]),
        "{kinds:?}"
    );
}

/// Without a spell for their endurance, they can't have as much stamina and health as before.
#[tokio::test]
async fn what_a_service_takes_from_vitals_is_told_with_it() {
    let test = Test::with_npcs(vec![cindrue()]).await;
    test.fill(&[NewItem::new(PYREAL, 4050)]).await;
    let mut stats = afflicted(CharacterStats::new(), &[ENDURANCE_II.into()]);
    for index in [0, 1] {
        assert!(stats.max_vital(index) > CharacterStats::new().max_vital(index));
        stats.vitals[index].current = stats.max_vital(index);
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = play(&test).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    pass(&test, 2600, [&mut ari]).await;
    test.server.wait_millis(200);
    let told = ari.woken().await;
    let vital = S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
    let first = |is: &dyn Fn(&Received) -> bool| told.iter().position(is);
    let vitals = told.iter().filter(|(opcode, _)| *opcode == vital);
    let vitals: Vec<_> = vitals
        .map(|(_, payload)| read::<QualitiesPrivateUpdateAttribute2ndLevel>(payload))
        .map(|it| (it.key, it.value))
        .collect();
    let most = |index| CharacterStats::new().max_vital(index);
    let expected = [
        (CurVitalId::CurrentHealth, most(0)),
        (CurVitalId::CurrentStamina, most(1)),
    ];
    assert_eq!(vitals, expected);
    let text = S2CMessage::CommunicationTextboxString as u32;
    assert!(first(&|(opcode, _)| *opcode == vital) < first(&|(opcode, _)| *opcode == text));
}

/// The limits are ACE World's. Those of the first two are below the power of Force Armor.
#[tokio::test]
async fn weaker_services_end_weaker_spells() {
    let services = [
        (EVAPORATE_ID, "Evaporate", 1350, 0.0),
        (EXTINGUISH_ID, "Extinguish", 2700, 0.2),
    ];
    for (service, name, price, strength) in services {
        let (test, mut ari) = enter(&[ARMOR, FORCE_ARMOR], price).await;
        ari.send(buy(&[service])).await;
        assert_eq!(test.has().await, []);
        let [own] = pass(&test, 4000, [&mut ari]).await;
        let text = format!(
            "Archmage Cindrue casts {name} All Magic Other on you and dispels: Armor Self I."
        );
        let own = without_times(&own);
        assert!(own.contains(&Reads(text)), "{own:?}");
        assert!(own.contains(&Shows(test.ari, DISPEL_ALL, strength)));
        assert_eq!(left(&test).await, [FORCE_ARMOR]);
    }
}

/// In the captures, the vendor cast one after the other, both if a player bought two at once and
/// if they bought another one before the first was over.
#[tokio::test]
async fn services_come_one_after_the_other() {
    let (test, mut ari) = enter(&[ARMOR, FORCE_ARMOR, FESTER], 8100).await;
    ari.send(buy(&[EVAPORATE_ID, CLEANSE_ID])).await;
    ari.send(buy(&[EXTINGUISH_ID])).await;
    let [own] = pass(&test, 9000, [&mut ari]).await;
    let texts = own.iter().filter_map(|(_, it)| match it {
        Reads(text) => Some(text.as_str()),
        _ => None,
    });
    let texts: Vec<&str> = texts.collect();
    let failed = "Archmage Cindrue casts Extinguish All Magic Other on you, but the dispel fails.";
    assert_eq!(texts.len(), 3, "{own:?}");
    assert!(texts[0].starts_with("Archmage Cindrue casts Evaporate All Magic Other on you and"));
    assert_eq!(
        texts[1],
        "Archmage Cindrue casts Cleanse All Magic Other on you and dispels: Force Armor."
    );
    assert_eq!(texts[2], failed);
    let casts = own.iter().filter(|(_, it)| *it == Casts(2.0));
    let casts: Vec<u64> = casts.map(|(time, _)| *time).collect();
    // The spell lands after 0.57 seconds, and the next one begins 0.87 seconds after that.
    for pair in casts.windows(2) {
        let between = pair[1] - pair[0];
        assert!((1430..=1470).contains(&between), "{casts:?}");
    }
    assert!(left(&test).await.is_empty());
}

#[tokio::test]
async fn services_and_goods_can_be_bought_together() {
    let (test, mut ari) = enter(&[ARMOR], 4064).await;
    let received = ari.send(buy(&[SCARAB_ID, CLEANSE_ID])).await;
    assert!(received.iter().any(|it| event(it) == SOUND));
    let has = test.has().await;
    assert_eq!(has.len(), 1, "{has:?}");
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    assert_eq!(has[0].class, LEAD_SCARAB);
    pass(&test, 4000, [&mut ari]).await;
    assert!(left(&test).await.is_empty());
}

/// As in ACE, which allows one of each at a time.
#[tokio::test]
async fn nobody_buys_the_same_service_twice_at_once() {
    let (test, mut ari) = enter(&[ARMOR], 10_000).await;
    for wanted in [
        &[(CLEANSE_ID, 2)][..],
        &[(CLEANSE_ID, 1), (SCARAB_ID, 1), (CLEANSE_ID, 1)],
    ] {
        let reason = refused(&test, &mut ari, buy_from(CINDRUE, wanted)).await;
        assert_eq!(reason, "Invalid amount");
    }
    let [own] = pass(&test, 4000, [&mut ari]).await;
    assert_eq!(own, []);
}

/// The coins that are left still take up a place.
#[tokio::test]
async fn a_service_needs_no_room() {
    let (test, mut ari) = enter(&[], 0).await;
    ari.log_off().await;
    let mut items = vec![NewItem::new(LETTER, 1); MAX_PACK_ITEMS.into()];
    items[0] = NewItem::new(PYREAL, 5000);
    test.fill(&items).await;
    let mut ari = play(&test).await;
    let full = test.has().await;
    assert_eq!(full.len(), usize::from(MAX_PACK_ITEMS));
    let reason = refused(&test, &mut ari, buy(&[SCARAB_ID])).await;
    assert_eq!(
        reason,
        "You don't have enough room in your main pack to buy that."
    );
    ari.send(buy(&[CLEANSE_ID])).await;
    let has = test.has().await;
    assert_eq!(has.len(), full.len());
    let amounts = |has: &[(u32, u32, u32)]| has.iter().map(|it| it.1).sum::<u32>();
    assert_eq!(amounts(&full) - amounts(&has), 4050);
    let [own] = pass(&test, 4000, [&mut ari]).await;
    assert!(without_times(&own).contains(&Reads(FAILS.into())));
}

#[tokio::test]
async fn a_service_that_is_too_expensive_is_refused() {
    let (test, mut ari) = enter(&[ARMOR], 4049).await;
    let reason = refused(&test, &mut ari, buy(&[CLEANSE_ID])).await;
    assert_eq!(reason, "You don't have enough pyreals.");
    let [own] = pass(&test, 4000, [&mut ari]).await;
    assert_eq!(own, []);
}

/// As in ACE, which looks at the amounts first.
#[tokio::test]
async fn an_invalid_amount_counts_before_the_price() {
    let (test, mut ari) = enter(&[ARMOR], 1).await;
    for wanted in [
        &[(CLEANSE_ID, 2)][..],
        // More than anyone could pay
        &[(CLEANSE_ID, 0x00FF_FFFF)],
        &[(CLEANSE_ID, 1), (CLEANSE_ID, 1)],
    ] {
        let reason = refused(&test, &mut ari, buy_from(CINDRUE, wanted)).await;
        assert_eq!(reason, "Invalid amount");
    }
}

/// As in ACE (`ItemsToReceive.cs`), although services weigh nothing. No capture shows it.
#[tokio::test]
async fn whoever_carries_too_much_cannot_buy_services() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    test.give(APPLE, 100).await;
    let reason = refused(&test, &mut ari, buy(&[CLEANSE_ID])).await;
    assert_eq!(reason, "You are too encumbered to buy that!");
    let [own] = pass(&test, 4000, [&mut ari]).await;
    assert_eq!(own, []);
}

/// None of the 8 in the captures was resisted.
#[tokio::test]
async fn nobody_resists_services() {
    let (test, ari) = enter(&[ARMOR], 4050).await;
    drop(ari);
    let mut stats = afflicted(CharacterStats::new(), &[ARMOR.into()]);
    // Magic Defense comes from focus and self.
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 100_000;
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = play(&test).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    let [own] = pass(&test, 4000, [&mut ari]).await;
    let own = without_times(&own);
    assert!(own.contains(&Dispelled(vec![ARMOR])), "{own:?}");
    assert!(left(&test).await.is_empty());
}

/// As in ACE. Players can't cast dispels then.
#[tokio::test]
async fn services_work_soon_after_a_fight_with_a_player() {
    let (test, ari) = enter(&[ARMOR], 4050).await;
    drop(ari);
    let mut stats = afflicted(CharacterStats::new(), &[ARMOR.into()]);
    // So much health that Bo's fists don't kill
    stats.attributes[1].innate = 1000;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = play(&test).await;
    let id = test.server.add("bo", "Bo").await;
    // Bo always hits.
    let mut theirs = CharacterStats::new();
    theirs.attributes[3].innate = 100_000;
    test.store.inner.save_stats(id, &theirs).await.unwrap();
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    for player in [&mut ari, &mut bo] {
        let lite = GameAction::CharacterEnterPKLite as u32;
        player.send(game_action(lite, &[])).await;
        player.wake().await;
    }
    let mode = GameAction::CombatChangeCombatMode;
    bo.send(action(mode, &[CombatMode::MELEE.bits()])).await;
    let how = [test.ari, AttackHeight::High as u32, 0];
    bo.send(action(GameAction::CombatTargetedMeleeAttack, &how))
        .await;
    // What they read about the fight doesn't matter here.
    ari.pushed();
    bo.pushed();
    pass(&test, 1000, [&mut ari, &mut bo]).await;
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let refused = ari.send(recall).await;
    let error = GameEvent::CommunicationWeenieError as u32;
    let too_recent = WeenieError::YouHaveBeenInPKBattleTooRecently as u32;
    assert_eq!(events(&refused, error)[0][..4], too_recent.to_le_bytes());

    ari.send(buy(&[CLEANSE_ID])).await;
    let [own] = pass(&test, 4000, [&mut ari]).await;
    let own = without_times(&own);
    assert!(own.contains(&Dispelled(vec![ARMOR])), "{own:?}");
    assert!(left(&test).await.is_empty());
}

/// The first one worked before they died, and the store only took long. The second one didn't.
#[tokio::test]
async fn whoever_dies_while_one_service_is_stored_misses_the_others() {
    let (test, mut ari) = enter(&[ARMOR, FORCE_ARMOR], 5400).await;
    let id = test.server.add("bo", "Bo").await;
    // Bo always hits, and kills.
    let mut theirs = CharacterStats::new();
    theirs.attributes[0].innate = 100_000;
    theirs.attributes[3].innate = 100_000;
    test.store.inner.save_stats(id, &theirs).await.unwrap();
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    for player in [&mut ari, &mut bo] {
        let lite = GameAction::CharacterEnterPKLite as u32;
        player.send(game_action(lite, &[])).await;
        player.wake().await;
    }
    let mode = GameAction::CombatChangeCombatMode;
    bo.send(action(mode, &[CombatMode::MELEE.bits()])).await;
    ari.pushed();
    bo.pushed();

    // Both wait for the store.
    test.store.failing_stats.store(true, Ordering::Relaxed);
    ari.send(buy(&[EVAPORATE_ID, CLEANSE_ID])).await;
    let [own] = pass(&test, 6000, [&mut ari]).await;
    let works = |it: &Seen| matches!(it, Shows(..) | Reads(_) | Dispelled(_));
    assert!(!own.iter().any(|(_, it)| works(it)), "{own:?}");
    test.store.failing_stats.store(false, Ordering::Relaxed);
    test.store.hanging_stats.store(true, Ordering::Relaxed);
    let wait = ari.conn.wakes_in().unwrap();
    test.server.wait_millis(wait.as_millis() as u64 + 1);
    let dies = async {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let how = [test.ari, AttackHeight::High as u32, 0];
        bo.send(action(GameAction::CombatTargetedMeleeAttack, &how))
            .await;
        // Until they're back
        let mut received = Vec::new();
        for _ in 0..30 {
            test.server.wait_millis(100);
            test.server.world.expire(test.server.now());
            received.extend(bo.pushed());
        }
        let death = S2CMessage::CombatHandlePlayerDeathEvent as u32;
        assert!(received.iter().any(|(opcode, _)| *opcode == death));
        test.store.hanging_stats.store(false, Ordering::Relaxed);
        // So that it's looked at again
        tokio::task::yield_now().await;
    };
    let (mut received, ()) = tokio::join!(ari.woken(), dies);
    for _ in 0..100 {
        test.server.wait_millis(100);
        test.server.world.expire(test.server.now());
        received.extend(ari.pushed());
        received.extend(ari.woken().await);
    }
    let texts = received.iter().filter_map(|(opcode, payload)| {
        let is_text = *opcode == S2CMessage::CommunicationTextboxString as u32;
        is_text.then(|| read::<CommunicationTextboxString>(payload).text)
    });
    let casts: Vec<_> = texts.filter(|it| it.contains("Cindrue casts")).collect();
    let text = "Archmage Cindrue casts Evaporate All Magic Other on you and dispels: Armor Self I.";
    assert_eq!(casts, [text]);
}

/// The operator can have services with spells that vendors can't cast, or that don't exist.
#[tokio::test]
async fn services_without_a_spell_that_vendors_can_cast_are_refused() {
    let without = || spells::temporary().into_iter().filter(|it| it.id != 1859);
    let mut other: Vec<_> = spells::temporary().into();
    let flame = other.iter().find(|it| it.id == 27).unwrap().effect;
    let cleanse = other.iter_mut().find(|it| it.id == 1859).unwrap();
    assert_eq!(cleanse.effect, 24);
    cleanse.effect = flame;
    for spells in [without().collect(), other] {
        let store = MemoryStore::new().with_npcs(vec![cindrue()]);
        let test = Test::with_store(store.with_spells(spells)).await;
        test.fill(&[NewItem::new(PYREAL, 8100)]).await;
        let mut ari = play(&test).await;
        let reason = refused(&test, &mut ari, buy(&[CLEANSE_ID])).await;
        assert_eq!(reason, "You can't buy that.");
        let reason = refused(&test, &mut ari, buy_from(CINDRUE, &[(CLEANSE_ID, 2)])).await;
        assert_eq!(reason, "Invalid amount");
        let [own] = pass(&test, 4000, [&mut ari]).await;
        assert_eq!(own, []);
        // The others still work.
        ari.send(buy(&[EVAPORATE_ID])).await;
        let [own] = pass(&test, 4000, [&mut ari]).await;
        assert!(without_times(&own).contains(&Shows(test.ari, DISPEL_ALL, 0.0)));
    }
}

/// The vendor doesn't wait for that, but whoever paid gets the spell later.
#[tokio::test]
async fn a_service_that_cannot_be_stored_works_later() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    let [own] = pass(&test, 9000, [&mut ari]).await;
    let kinds = without_times(&own);
    let casts = time_of(&own, &Casts(2.0));
    let stands = time_of(&own, &Stands);
    assert!((550..=600).contains(&(stands - casts)), "{own:?}");
    let works = |it: &Seen| matches!(it, Shows(..) | Reads(_) | Dispelled(_));
    assert!(!kinds.iter().any(works), "{kinds:?}");
    assert_eq!(left(&test).await, [ARMOR]);
    // It isn't tried all the time.
    assert!(!ari.conn.wakes_in().is_some_and(|left| left.is_zero()));
    test.store.failing_stats.store(false, Ordering::Relaxed);
    let [own] = pass(&test, 5500, [&mut ari]).await;
    let kinds = without_times(&own);
    assert_eq!(kinds.iter().filter(|it| works(it)).count(), 3, "{kinds:?}");
    assert!(left(&test).await.is_empty());
}

/// The vendor goes on with the next player.
#[tokio::test]
async fn whoever_leaves_misses_what_they_paid_for() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    test.give_to("Bo", PYREAL, 1350).await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.pushed();
    ari.send(buy(&[CLEANSE_ID])).await;
    bo.send(buy(&[EVAPORATE_ID])).await;
    ari.log_off().await;
    let mut all = seen(&bo.pushed());
    let [more] = pass(&test, 5000, [&mut bo]).await;
    all.extend(without_times(&more));
    assert!(
        !all.iter()
            .any(|it| matches!(it, Shows(on, ..) if *on == test.ari))
    );
    assert!(all.contains(&Shows(id, DISPEL_ALL, 0.0)), "{all:?}");
    assert_eq!(left(&test).await, [ARMOR]);
}

/// It counts from when the store failed, not from when it was asked.
#[tokio::test]
async fn a_slow_store_is_not_asked_again_at_once() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    pass(&test, 2600, [&mut ari]).await;
    test.server.wait_millis(200);
    test.store.failing_saves.store(true, Ordering::Relaxed);
    test.store.hanging_stats.store(true, Ordering::Relaxed);
    let release = async {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        test.server.wait(6);
        test.store.hanging_stats.store(false, Ordering::Relaxed);
        // So that it's looked at again
        tokio::task::yield_now().await;
    };
    let now = test.server.now();
    tokio::join!(ari.woken(), release);
    assert_eq!(test.server.now(), now + 6.0);
    assert_eq!(left(&test).await, [ARMOR]);
    let wait = ari.conn.wakes_in().unwrap();
    assert!((4.9..=5.0).contains(&wait.as_secs_f64()), "{wait:?}");
}

/// Also after it waited for a connection that's stuck.
#[tokio::test]
async fn the_vendor_always_stands_for_a_moment() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    test.give_to("Bo", PYREAL, 1350).await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    bo.send(buy(&[EVAPORATE_ID])).await;
    let [others] = pass(&test, 10_000, [&mut bo]).await;
    let stands = time_of(&others, &Stands);
    let casts = others.iter().rfind(|(_, it)| *it == Casts(2.0)).unwrap().0;
    assert!((860..=890).contains(&(casts - stands)), "{others:?}");
}

/// The client is told how much the gift weighs, too.
#[tokio::test]
async fn totals_are_right_after_a_gift_and_a_service() {
    let (test, mut ari) = enter(&[], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    let apples = test.give_to("Bo", APPLE, 3).await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.pushed();
    bo.send(give(test.ari, apples, 3)).await;
    let mut received = ari.send(buy(&[CLEANSE_ID])).await;
    received.retain(|it| ![SHOP, USED].contains(&event(it)));
    let told = told(&received);
    assert!(told.contains(&Told::New(apples, test.ari, 3)), "{told:?}");
    let burdens: Vec<_> = told
        .iter()
        .filter(|it| matches!(it, Told::Burden(_)))
        .collect();
    assert_eq!(burdens, [&Told::Burden(150)]);
}

/// Whoever dies loses the service that waits, and doesn't wait for the next one because of it.
#[tokio::test]
async fn a_lost_service_does_not_delay_the_next_one() {
    let (test, mut ari) = enter(&[ARMOR], 1350).await;
    // They die after 15 seconds, just after the spell works.
    ari.send(action(GameAction::CharacterSuicide, &[])).await;
    let start = test.server.now();
    pass(&test, 12_000, [&mut ari]).await;
    ari.send(buy(&[EVAPORATE_ID])).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    let [own] = pass(&test, 2900, [&mut ari]).await;
    assert!(without_times(&own).contains(&Stands), "{own:?}");
    assert_eq!(left(&test).await, [ARMOR]);
    test.store.failing_stats.store(false, Ordering::Relaxed);
    let mut has_died = false;
    while test.server.now() < start + 16.5 {
        test.server.wait_millis(100);
        test.server.world.expire(test.server.now());
        let mut received = ari.pushed();
        received.extend(ari.woken().await);
        let died = S2CMessage::CombatHandlePlayerDeathEvent as u32;
        has_died |= received.iter().any(|(opcode, _)| *opcode == died);
    }
    assert!(has_died);
    ari.send(loaded()).await;
    test.give(PYREAL, 1350).await;
    ari.pushed();
    let received = ari.send(buy(&[EVAPORATE_ID])).await;
    assert_eq!(events(&received, USED).len(), 1);
    // The store would be asked again after 19.7 seconds.
    let [own] = pass(&test, 2800, [&mut ari]).await;
    let shows = Shows(test.ari, DISPEL_ALL, 0.0);
    let shown = own.iter().filter(|(_, it)| *it == shows);
    assert_eq!(shown.count(), 1, "{own:?}");
}

/// The connection already waits because of the first one, but the vendor doesn't.
#[tokio::test]
async fn services_that_cannot_be_stored_do_not_hold_up_the_vendor() {
    let (test, mut ari) = enter(&[ARMOR], 6750).await;
    ari.send(buy(&[EXTINGUISH_ID, CLEANSE_ID])).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    let [mut own] = pass(&test, 6500, [&mut ari]).await;
    // It can turn back by then, or later.
    own.retain(|(_, it)| !matches!(it, TurnsBack(_)));
    assert_eq!(
        without_times(&own),
        [Turns(test.ari), Casts(2.0), Stands, Casts(2.0), Stands]
    );
    let times: Vec<u64> = own[1..].iter().map(|(time, _)| *time).collect();
    // The pause is from when the spell works.
    let expected = [2100, 2670, 3540, 4110];
    for (time, expected) in times.iter().zip(expected) {
        assert!(time.abs_diff(expected) <= 50, "{times:?}");
    }
    test.store.failing_stats.store(false, Ordering::Relaxed);
    let [own] = pass(&test, 5500, [&mut ari]).await;
    let shown = own.iter().filter(|(_, it)| matches!(it, Shows(..)));
    assert_eq!(shown.count(), 2);
    assert!(left(&test).await.is_empty());
}

/// Whoever died earlier, which isn't stored yet either, gets what they pay for after that.
#[tokio::test]
async fn an_older_death_does_not_take_a_service() {
    let (test, mut ari) = enter(&[], 4050).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    ari.send(action(GameAction::CharacterSuicide, &[])).await;
    // Until they're back
    for _ in 0..20 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        ari.pushed();
        ari.woken().await;
    }
    ari.send(loaded()).await;
    ari.pushed();
    let has = test.has().await;
    let received = ari.send(buy(&[EVAPORATE_ID])).await;
    assert_ne!(test.has().await, has, "{received:?}");
    let [own] = pass(&test, 9000, [&mut ari]).await;
    assert!(without_times(&own).contains(&Stands), "{own:?}");
    assert!(!own.iter().any(|(_, it)| matches!(it, Shows(..))));
    test.store.failing_stats.store(false, Ordering::Relaxed);
    let [own] = pass(&test, 11_000, [&mut ari]).await;
    let shows = Shows(test.ari, DISPEL_ALL, 0.0);
    assert!(without_times(&own).contains(&shows), "{own:?}");
}

/// The vendor looks where it turned to, also if whoever was there left meanwhile.
#[tokio::test]
async fn a_vendor_does_not_turn_twice_to_the_same_place() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    test.give_to("Bo", PYREAL, 1350).await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    bo.send(buy(&[EVAPORATE_ID])).await;
    assert_eq!(seen(&bo.pushed()), [Turns(test.ari)]);
    ari.start_log_off().await;
    let [others] = pass(&test, 4000, [&mut bo]).await;
    let kinds = without_times(&others);
    assert!(!kinds.iter().any(|it| matches!(it, Turns(_))), "{kinds:?}");
    // So she casts as soon as she has turned, and doesn't wait until Ari is gone.
    let casts = time_of(&others, &Casts(2.0));
    assert!((2090..=2110).contains(&casts), "{casts}");
}

/// The vendor doesn't wait for a connection that's stuck. That player still gets the spell.
#[tokio::test]
async fn a_player_whose_connection_is_stuck_does_not_hold_up_others() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    test.server.add("bo", "Bo").await;
    test.give_to("Bo", PYREAL, 1350).await;
    let id = test.store.find("Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    bo.send(buy(&[EVAPORATE_ID])).await;
    let shows = Shows(id, DISPEL_ALL, 0.0);
    let [others] = pass(&test, 6000, [&mut bo]).await;
    assert!(!without_times(&others).contains(&shows), "{others:?}");
    let [others] = pass(&test, 5000, [&mut bo]).await;
    assert!(without_times(&others).contains(&shows), "{others:?}");
    assert_eq!(left(&test).await, [ARMOR]);
    pass(&test, 100, [&mut ari]).await;
    assert!(left(&test).await.is_empty());
}

/// Whoever comes later sees which way the vendor looks now, and what it does next.
#[tokio::test]
async fn newcomers_see_the_vendor_as_it_stands_now() {
    let (test, mut ari) = enter(&[], 8100).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    // She's done, but hasn't turned back yet.
    pass(&test, 4000, [&mut ari]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.log_in("bo").await;
    let mut received = bo.enter(id).await;
    received.extend(bo.send(loaded()).await);
    received.extend(bo.pushed());
    let cindrue = looks::object(&received, CINDRUE).unwrap();
    let body = cindrue.physics_description;
    let facing = body.position.unwrap().frame.orientation;
    assert!(facing.w.abs() < 0.001, "{facing:?}");
    assert!((facing.z.abs() - 1.0).abs() < 0.001, "{facing:?}");
    let (motions, positions) = (body.object_movement_sequence, body.object_position_sequence);
    assert!(motions > 0 && positions > 0);

    // She doesn't have to turn again.
    ari.pushed();
    ari.send(buy(&[CLEANSE_ID])).await;
    let received = bo.pushed();
    assert_eq!(seen(&received), [Casts(2.0)]);
    let movement: MovementSetObjectMovement = read(only(
        &received,
        S2CMessage::MovementSetObjectMovement as u32,
    ));
    let MovementData::Type0(motion) = movement.movement_data else {
        panic!("{:?}", movement.movement_data);
    };
    assert!(motion.object_movement_sequence > motions);
    let place: MovementPositionEvent =
        read(only(&received, S2CMessage::MovementPositionEvent as u32));
    assert!(place.position.object_position_sequence > positions);
}

/// Whoever goes out of sight for a moment sees how the vendor stands when they're back.
#[tokio::test]
async fn whoever_comes_back_sees_where_the_vendor_looks() {
    let (test, mut ari) = enter(&[], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let mut left = run(&mut bo, &test.server, 0.0, 230.0).await;
    left.extend(bo.pushed());
    let is_gone = |(opcode, payload): &Received| {
        *opcode == DELETE_OBJECT && payload[..4] == CINDRUE.to_le_bytes()
    };
    assert!(left.iter().any(is_gone));
    // Still just out of sight
    run(&mut bo, &test.server, 230.0, 200.0).await;
    bo.pushed();
    ari.send(buy(&[CLEANSE_ID])).await;
    let [own, others] = pass(&test, 3000, [&mut ari, &mut bo]).await;
    assert_eq!(others, []);
    assert!(without_times(&own).contains(&Stands), "{own:?}");
    // She turns back 2 seconds later at the earliest.
    let mut back = run(&mut bo, &test.server, 200.0, 190.0).await;
    test.server.world.expire(test.server.now());
    back.extend(bo.pushed());
    let cindrue = looks::object(&back, CINDRUE).unwrap();
    let facing = cindrue.physics_description.position.unwrap().frame;
    assert!(facing.orientation.w.abs() < 0.001, "{facing:?}");
}

/// In the captures, 1,035 windows had them like this.
#[tokio::test]
async fn services_look_as_in_retail() {
    let (_test, mut ari) = enter(&[], 1).await;
    let received = ari
        .send(action(GameAction::InventoryUseEvent, &[CINDRUE]))
        .await;
    let shop: VendorVendorInfo = read(&events(&received, SHOP)[0]);
    let expected = [
        (EVAPORATE, "Evaporate All Magic Other", 1000, 1847),
        (EXTINGUISH, "Extinguish All Magic Other", 2000, 1853),
        (CLEANSE, "Cleanse All Magic Other", 3000, 1859),
    ];
    for (item, (class, name, value, spell)) in shop.items.list.iter().zip(expected) {
        let ItemProfile::TypeNeg1(item) = item else {
            panic!("{item:?}");
        };
        let about = &item.weenie_description;
        assert_eq!(about.weenie_class_id.0, class);
        assert_eq!(about.name, name);
        assert_eq!(about.value, Some(value));
        assert_eq!(about.spell_id.as_ref().unwrap().0, spell);
        // Value, usability, container and spell, and nothing else
        assert_eq!(about.header, 0x0040_4018);
        assert_eq!(about.icon.0 & 0xFFFF, 0x1D4F);
        assert_eq!(about.type_, ItemType::SERVICE);
        assert_eq!(about.behavior, ObjectDescriptionFlag::ATTACKABLE);
        assert_eq!(about.useability, Some(Usable::SOURCE_UNUSABLE));
    }
    let seen = examine(&mut ari, CLEANSE_ID).await;
    let ints = [
        (PropertyInt::Value as u32, 3000),
        (PropertyInt::EncumbranceVal as u32, 0),
    ];
    assert_eq!(seen.ints, ints.into());
    assert_eq!(seen.spells, [1859]);
    // Nobody learns that spell.
    assert!(seen.strings.is_empty(), "{:?}", seen.strings);
}

/// A vendor that's busy with a service still shows its goods and speaks, but only turns to whoever
/// it serves. When it's done, it turns back after 2 to 4 seconds.
#[tokio::test]
async fn a_vendor_finishes_its_services_and_turns_back() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.pushed();
    ari.send(buy(&[CLEANSE_ID])).await;
    assert_eq!(seen(&bo.pushed()), [Turns(test.ari)]);
    let received = bo
        .send(action(GameAction::InventoryUseEvent, &[CINDRUE]))
        .await;
    assert_eq!(events(&received, SHOP).len(), 1);
    let told = GameEvent::CommunicationHearDirectSpeech as u32;
    assert_eq!(events(&received, told).len(), 1);
    let [theirs, others] = pass(&test, 9000, [&mut ari, &mut bo]).await;
    let kinds = without_times(&others);
    let shows = Shows(test.ari, DISPEL_ALL, 0.4);
    assert_eq!(kinds, [Casts(2.0), shows, Stands, TurnsBack(0.0)]);
    let pause = time_of(&others, &TurnsBack(0.0)) - time_of(&others, &Stands);
    // The world only looks after that now and then.
    let most = 4040 + UPKEEP_INTERVAL.as_millis() as u64;
    assert!((1970..=most).contains(&pause), "{pause}");
    assert!(theirs.iter().any(|(_, it)| *it == TurnsBack(0.0)));
    assert!(left(&test).await.is_empty());
}

/// Someone who buys a service while the vendor still turns to them gets it once it looks at them.
#[tokio::test]
async fn a_vendor_that_still_turns_casts_when_it_is_done() {
    let (test, mut ari) = enter(&[ARMOR], 4050).await;
    ari.send(action(GameAction::InventoryUseEvent, &[CINDRUE]))
        .await;
    assert_eq!(seen(&ari.pushed()), [Turns(test.ari)]);
    pass(&test, 500, [&mut ari]).await;
    ari.send(buy(&[CLEANSE_ID])).await;
    let bought = seen(&ari.pushed());
    assert!(!bought.contains(&Casts(2.0)), "{bought:?}");
    let [own] = pass(&test, 4000, [&mut ari]).await;
    let casts = time_of(&own, &Casts(2.0));
    // She turns halfway around, at 1.5 radians per second.
    assert!(casts.abs_diff(2094 - 500) <= 30, "{casts}");
    assert!(!without_times(&own).contains(&Turns(test.ari)));
    assert!(left(&test).await.is_empty());
}

/// That would end what she does for whoever paid.
#[tokio::test]
async fn a_vendor_makes_no_gestures_during_a_service() {
    let mut waves = temporary().into_iter().find(|it| it.id == CINDRUE).unwrap();
    // She neither turns nor speaks, but always waves.
    waves.emotes.truncate(2);
    waves.emotes[0].percent = 0.0;
    waves.emotes[1].percent = 1.0;
    let cindrue = NpcRecord {
        emotes: waves.emotes,
        ..cindrue()
    };
    let (test, mut ari) = enter_with(cindrue, &[ARMOR], 4050).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.pushed();
    let using = || action(GameAction::InventoryUseEvent, &[CINDRUE]);
    ari.send(buy(&[CLEANSE_ID])).await;
    assert_eq!(seen(&bo.pushed()), [Turns(test.ari)]);
    // While she turns, casts and stands
    for wait in [1000, 1300, 700] {
        let received = bo.send(using()).await;
        assert_eq!(events(&received, SHOP).len(), 1);
        let [_, others] = pass(&test, wait, [&mut ari, &mut bo]).await;
        assert!(!without_times(&others).contains(&Waves), "{others:?}");
    }
    pass(&test, 1000, [&mut ari, &mut bo]).await;
    bo.send(using()).await;
    assert_eq!(seen(&bo.pushed()), [Waves]);
}
