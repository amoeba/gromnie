//! Integration tests for examining players.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::collections::BTreeMap;
use std::io::Cursor;

use asheron_rs::enums::{GameAction, GameEvent, PropertyInt, PropertyString};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{CreatureAppraisalProfile, PackableHashTable};
use common::allegiance::*;
use common::*;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::store::AddCharacter;

const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;

// Which parts a response has, from the masks in asheron-rs's protocol.xml.
const INTS: u32 = 0x1;
const STRINGS: u32 = 0x8;
const CREATURE: u32 = 0x100;

// Options that the client can change, by the numbers in ACE's CharacterOption.
const DECEIVE: u32 = 0x09;
const SHOW_BIRTH: u32 = 0x1C;
const SHOW_AGE: u32 = 0x1D;
const SHOW_DEATHS: u32 = 0x20;
const SHOW_TITLES: u32 = 0x28;

const APPRAISAL: u32 = 16;

fn table<K: Eq + std::hash::Hash, V>(
    table: Option<PackableHashTable<K, V>>,
    buckets: u16,
    number: impl Fn(K) -> u32,
) -> BTreeMap<u32, V> {
    let Some(table) = table else {
        return BTreeMap::new();
    };
    assert_eq!(usize::from(table.count), table.table.len());
    assert_eq!(table.max_size, buckets);
    let entries = table.table.into_iter();
    entries.map(|(k, v)| (number(k), v)).collect()
}

/// What a player saw about another one.
#[derive(Debug, PartialEq)]
struct Seen {
    id: u32,
    success: bool,
    flags: u32,
    ints: BTreeMap<u32, i32>,
    strings: BTreeMap<u32, String>,
    creature: Option<CreatureAppraisalProfile>,
}

impl Seen {
    fn int(&self, property: PropertyInt) -> Option<i32> {
        self.ints.get(&(property as u32)).copied()
    }

    fn string(&self, property: PropertyString) -> Option<&str> {
        self.strings.get(&(property as u32)).map(String::as_str)
    }
}

/// The only answer in here, if there's one.
fn answer(received: &[Received]) -> Option<Seen> {
    let events = events(received, EXAMINED);
    assert!(events.len() < 2);
    let event = events.first()?;
    let mut reader = Cursor::new(event);
    let info = ItemSetAppraiseInfo::read(&mut reader).unwrap();
    assert_eq!(reader.position(), event.len() as u64, "bytes are left");
    Some(Seen {
        id: info.object_id.0,
        success: info.success,
        flags: info.flags,
        ints: table(info.int_properties, 16, |k| k as u32),
        strings: table(info.string_properties, 8, |k| k as u32),
        creature: info.creature_profile,
    })
}

async fn ask(player: &mut Player, target: u32) -> Vec<Received> {
    player.send(game_action(EXAMINE, &words(&[target]))).await
}

async fn examine(player: &mut Player, target: u32) -> Seen {
    let received = ask(player, target).await;
    answer(&received).unwrap_or_else(|| panic!("no answer in {:04x?}", opcodes(&received)))
}

/// What there is to see of someone who isn't there.
fn nobody(id: u32) -> Seen {
    Seen {
        id,
        success: false,
        flags: 0,
        ints: BTreeMap::new(),
        strings: BTreeMap::new(),
        creature: None,
    }
}

/// Train a character so well at a skill that chance doesn't matter.
async fn master(server: &Server, id: u32, skill: u32) {
    let stats = server.store.get_stats(id).await.unwrap();
    let mut stats = serde_json::to_value(stats.unwrap_or_else(CharacterStats::new)).unwrap();
    stats["skills"][skill.to_string()] =
        serde_json::json!({ "advancement": "specialized", "experience_spent": 4_100_490_438u32 });
    let stats = serde_json::from_value(stats).unwrap();
    server.store.save_stats(id, &stats).await.unwrap();
}
const DECEPTION: u32 = 20;

#[tokio::test]
async fn players_see_what_the_real_game_showed() {
    let server = Server::new();
    register(&*server.store, "a").await;
    // A Lugian woman
    let setup = CharacterSetup::from_raw(8, 2);
    let added = server.store.add_character("a", "Ari", setup, 0.0).await;
    let Ok(AddCharacter::Added(ari)) = added else {
        panic!("{added:?}");
    };
    let bo = server.add("b", "Bo").await;
    let _ari = server.enter("a", ari).await;
    let mut player = server.enter("b", bo).await;
    player.pushed();

    let seen = examine(&mut player, ari).await;
    assert_eq!((seen.id, seen.success), (ari, true));
    assert_eq!(seen.flags, INTS | CREATURE);
    // The same properties, and no others, as retail sent about players without
    // an allegiance, gear or options that show more.
    let ints = [
        (PropertyInt::CreatureType, 31), // Human, for all but Olthoi
        (PropertyInt::Level, 2),
        (PropertyInt::Gender, 2),
        (PropertyInt::PlayerKillerStatus, 2), // Not a player killer
        (PropertyInt::HeritageGroup, 8),
        (PropertyInt::CharacterTitleId, 1),
        (PropertyInt::Enlightenment, 0),
    ];
    let ints = ints.map(|(property, value)| (property as u32, value));
    assert_eq!(seen.ints, BTreeMap::from(ints));
    let creature = seen.creature.unwrap();
    assert_eq!(
        creature.flags, 8,
        "there are attributes, without enchantments"
    );
    assert_eq!((creature.health, creature.health_max), (50, 55));
    for attribute in [
        creature.strength,
        creature.endurance,
        creature.quickness,
        creature.coordination,
        creature.focus,
        creature.self_,
    ] {
        assert_eq!(attribute, Some(10));
    }
    assert_eq!(
        (creature.stamina, creature.stamina_max),
        (Some(50), Some(60))
    );
    assert_eq!((creature.mana, creature.mana_max), (Some(50), Some(60)));
}

#[tokio::test]
async fn players_can_examine_themselves() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 1).await;
    master(&server, ids[0], DECEPTION).await;
    let mut player = server.enter("a", ids[0]).await;
    players.clear();
    player.option(DECEIVE, true).await;
    let seen = examine(&mut player, ids[0]).await;
    assert!(seen.success);
    assert_eq!(texts(&player.pushed()), [""; 0]);
}

#[tokio::test]
async fn an_olthoi_is_not_human() {
    let server = Server::new();
    register(&*server.store, "a").await;
    for (name, heritage) in [("Ari", 12), ("Bo", 13)] {
        let setup = CharacterSetup::from_raw(heritage, 1);
        let added = server.store.add_character("a", name, setup, 0.0).await;
        let Ok(AddCharacter::Added(id)) = added else {
            panic!("{added:?}");
        };
        let mut player = server.enter("a", id).await;
        let seen = examine(&mut player, id).await;
        assert_eq!(seen.int(PropertyInt::CreatureType), Some(1));
    }
}

#[tokio::test]
async fn progress_shows_at_once() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let strength = words(&[1, 110]); // Enough experience for one rank
    let raise = game_action(TRAIN_ATTRIBUTE, &strength);
    players[1].send(raise).await;
    let seen = examine(&mut players[0], ids[1]).await;
    assert_eq!(seen.creature.unwrap().strength, Some(11));
}

#[tokio::test]
async fn allegiances_show_who_leads() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    let [a, b, c, d] = &mut players[..] else {
        panic!();
    };
    sworn(b, a, ids[0]).await;
    sworn(c, b, ids[1]).await;
    let about = |seen: &Seen| {
        assert_eq!(seen.flags, INTS | STRINGS | CREATURE);
        let string = |property| seen.string(property).map(str::to_string);
        (
            seen.int(PropertyInt::AllegianceRank),
            seen.int(PropertyInt::AllegianceFollowers),
            string(PropertyString::MonarchsTitle),
            string(PropertyString::PatronsTitle),
            string(PropertyString::AllegianceName),
        )
    };
    // Retail sent an empty name for an allegiance that has none.
    let unnamed = Some(String::new());
    let monarch = Some("Yeoman Char a".to_string());
    let patron = Some("Yeoman Char b".to_string());
    server.wait(10);
    let seen = [
        about(&examine(d, ids[0]).await),
        about(&examine(d, ids[1]).await),
        about(&examine(d, ids[2]).await),
    ];
    assert_eq!(seen[0], (Some(1), Some(2), None, None, unnamed.clone()));
    let vassal = (
        Some(1),
        None,
        monarch.clone(),
        monarch.clone(),
        unnamed.clone(),
    );
    assert_eq!(seen[1], vassal);
    assert_eq!(seen[2], (Some(1), None, monarch, patron, unnamed));
    // The last one isn't in it
    let seen = examine(a, ids[3]).await;
    assert_eq!(seen.flags, INTS | CREATURE);

    b.break_from(ids[0]).await;
    b.break_from(ids[2]).await;
    assert_eq!(examine(d, ids[1]).await.flags, INTS | CREATURE);
}

#[tokio::test]
async fn fellowships_show_their_name() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let create = [string_bytes("Friends"), words(&[1])].concat();
    let create = game_action(FELLOWSHIP_CREATE, &create);
    players[1].send(create).await;
    let seen = examine(&mut players[0], ids[1]).await;
    assert_eq!(seen.string(PropertyString::Fellowship), Some("Friends"));
}

#[tokio::test]
async fn players_choose_whether_to_show_more() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let shown = |seen: &Seen| {
        (
            seen.int(PropertyInt::Age),
            seen.int(PropertyInt::NumCharacterTitles),
            seen.string(PropertyString::DateOfBirth).map(str::to_string),
            seen.int(PropertyInt::NumDeaths),
        )
    };
    for id in &ids {
        // Also not to themselves, as in retail
        let seen = examine(&mut players[1], *id).await;
        assert_eq!(shown(&seen), (None, None, None, None));
    }
    server.wait(100);
    for option in [SHOW_AGE, SHOW_BIRTH, SHOW_TITLES, SHOW_DEATHS] {
        players[1].option(option, true).await;
    }
    let birth = Some("14 November 2023".to_string());
    let seen = examine(&mut players[0], ids[1]).await;
    // Retail showed it as well if nobody had killed them yet.
    let deaths = Some(0);
    assert_eq!(shown(&seen), (Some(100), Some(1), birth.clone(), deaths));
    server.wait(200);
    let seen = examine(&mut players[0], ids[1]).await;
    assert_eq!(shown(&seen), (Some(300), Some(1), birth.clone(), deaths));

    // They're still set after logging in again, and the client knows.
    players[1].log_off().await;
    players.pop();
    server.wait(1000);
    let mut again = server.log_in("b").await;
    let entered = again.enter(ids[1]).await;
    let description = &events(&entered, PLAYER_DESCRIPTION)[0];
    let options = word(description, description.len() - 12);
    let show = 0x2 | 0x10 | 0x20 | 0x2000; // Birth, deaths, age, number of titles
    assert_eq!(options & show, show);
    // The animation counts too.
    players[0].pushed();
    let seen = examine(&mut players[0], ids[1]).await;
    assert_eq!(shown(&seen), (Some(305), Some(1), birth.clone(), deaths));

    again.option(SHOW_AGE, false).await;
    let seen = examine(&mut players[0], ids[1]).await;
    assert_eq!(shown(&seen), (None, Some(1), birth, Some(0)));
}

#[tokio::test]
async fn all_options_can_be_set_at_once() {
    const SET_OPTIONS: u32 = 0x1A1;
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 1).await;
    players[0].send(game_action(0xA1, &[])).await; // Login complete
    for (second, titles) in [(0x2000, Some(1)), (0, None)] {
        // Flags for the second set of options, the first set, no shortcuts or
        // spells, filters and the second set
        let mut data = words(&[0x40 | 0x20 | 0x400, 0x200]);
        data.extend(words(&[0; 8]));
        data.extend(words(&[0, second]));
        players[0].send(game_action(SET_OPTIONS, &data)).await;
        let seen = examine(&mut players[0], ids[0]).await;
        assert_eq!(seen.int(PropertyInt::NumCharacterTitles), titles);
    }
    let mut again = server.log_in("a").await;
    let entered = again.enter(ids[0]).await;
    let description = &events(&entered, PLAYER_DESCRIPTION)[0];
    let first = word(description, description.len() - 12 - 4 - 9 * 4);
    assert_eq!(first & 0x200, 0x200, "still tries to deceive others");
}

/// Let the first player examine the second, who deceives, until it fails. Even a
/// master is seen through once in about a thousand times.
async fn fail_to_assess(server: &Server, players: &mut [Player], ids: &[u32]) -> Seen {
    for _ in 0..10 {
        let seen = examine(&mut players[0], ids[1]).await;
        if !seen.success {
            return seen;
        }
        // A success lasts until they meet again.
        players[0] = server.enter("a", ids[0]).await;
    }
    panic!("it never fails");
}

#[tokio::test]
async fn a_player_who_deceives_is_hard_to_assess() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    master(&server, ids[1], DECEPTION).await;
    players[1] = server.enter("b", ids[1]).await;
    quiet(&mut players);
    assert!(examine(&mut players[0], ids[1]).await.success, "not yet");

    players[1].option(DECEIVE, true).await;
    let seen = fail_to_assess(&server, &mut players, &ids).await;
    // Retail told the level of those who aren't player killers anyway.
    assert_eq!(seen.int(PropertyInt::Level), Some(2));
    assert_eq!(seen.flags, INTS | CREATURE);
    let creature = seen.creature.unwrap();
    assert_eq!(creature.flags, 0, "only health");
    assert_eq!((creature.health, creature.health_max), (50, 55));
    assert_eq!((creature.strength, creature.mana), (None, None));

    // The client asks again and again, but the target is only told once in a
    // while.
    let notice = "Char a tried and failed to assess you!";
    for _ in 0..3 {
        assert!(!examine(&mut players[0], ids[1]).await.success);
    }
    let told = players[1].pushed();
    assert_eq!(texts(&told), [notice]);
    let kind = &only(&told, TEXT)[only(&told, TEXT).len() - 4..];
    assert_eq!(word(kind, 0), APPRAISAL);

    // They can squelch that.
    players[1].squelch("Char a", APPRAISAL).await;
    server.wait(5); // Or it's still the same failure
    fail_to_assess(&server, &mut players, &ids).await;
    assert_eq!(texts(&players[1].pushed()), [""; 0]);

    players[1].option(DECEIVE, false).await;
    assert!(examine(&mut players[0], ids[1]).await.success);
}

#[tokio::test]
async fn nobody_can_tell_who_is_online() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let offline = server.add("c", "Offline").await;
    for id in [offline, 0x5FFF_FFFF, 1, 0x8000_0001, u32::MAX] {
        assert_eq!(examine(&mut players[0], id).await, nobody(id));
    }
    assert!(examine(&mut players[0], ids[1]).await.success);
    // The other player leaves while the panel is open.
    players[1].log_off().await;
    assert_eq!(examine(&mut players[0], ids[1]).await, nobody(ids[1]));
    players[0].pushed();
    assert_eq!(examine(&mut players[0], ids[1]).await, nobody(ids[1]));
}

#[tokio::test]
async fn nonsense_gets_no_answer() {
    let server = Server::new();
    let (mut players, _) = crowd(&server, 1).await;
    // The client sends 0 when nothing is selected.
    assert_eq!(ask(&mut players[0], 0).await, []);
    for length in 0..4 {
        let cut_short = game_action(EXAMINE, &vec![1; length]);
        assert_eq!(players[0].send(cut_short).await, []);
    }
}

#[tokio::test]
async fn floods_get_no_answers() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let mut answers = 0;
    for turn in 0..200 {
        let target = [ids[1], 7][turn % 2];
        answers += usize::from(answer(&ask(&mut players[0], target).await).is_some());
    }
    assert_eq!(answers, 20);
    // Outside peace mode, an open panel asks every 0.75 seconds, and that's never
    // too often.
    server.wait(10);
    for _ in 0..100 {
        for _ in 0..4 {
            examine(&mut players[0], ids[1]).await;
        }
        server.wait(3);
    }
}

#[tokio::test]
async fn a_replaced_session_sees_nothing() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 2).await;
    let _new = server.enter("a", ids[0]).await;
    let received = ask(&mut players[0], ids[1]).await;
    assert_eq!(answer(&received), None);
}
