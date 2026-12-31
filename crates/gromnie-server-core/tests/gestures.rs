//! Integration tests for NPCs that turn to whoever uses them or gives them something, and make
//! gestures. Who does what, the messages, their order and all numbers are from retail captures of
//! January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{Command, EmoteCategory, GameAction, GameEvent, S2CMessage, StanceMode};
use asheron_rs::gameevents::CommunicationHearDirectSpeech;
use asheron_rs::messages::s2c::{ItemCreateObject, MovementSetObjectMovement};
use asheron_rs::types::MovementData;
use common::items::*;
use common::running::SPAWN;
use common::scripts::{near, use_npc};
use common::vendors::{SHOP, USED, event, greets_everyone};
use common::*;
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::world::UPKEEP_INTERVAL;

const FLINRALA: &str = "Flinrala Ryndmad";
const RENALD: &str = "Shopkeeper Renald the Elder";
const AXE: u32 = 5027;
const USE: u32 = EmoteCategory::UseEmoteCategory as u32;
const TOLD: u32 = GameEvent::CommunicationHearDirectSpeech as u32;

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// The NPC turns to this player.
    Turns(u32),
    Makes(Command),
    /// It turns to this many degrees.
    TurnsBack(f32),
    Says(String),
    Shop,
    Done,
}
use Seen::*;

/// What clients were told about NPCs, with the parameters of each turn.
fn seen_with(received: &[Received]) -> Vec<(Seen, u32)> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        if *opcode == S2CMessage::MovementSetObjectMovement as u32 {
            let movement: MovementSetObjectMovement = read(payload);
            return Some(match movement.movement_data {
                MovementData::Type0(motion) => {
                    assert_eq!(
                        (motion.autonomous, motion.stance),
                        (0, StanceMode::NonCombat)
                    );
                    assert_eq!(motion.state.forward_command, None);
                    let [gesture] = &motion.state.commands[..] else {
                        panic!("one gesture");
                    };
                    assert_eq!(gesture.speed, 1.0);
                    (Makes(gesture.command_id.clone()), 0)
                }
                MovementData::Type8(turn) => {
                    assert_eq!(turn.turn_to_params.animation_speed, 1.0);
                    (Turns(turn.target_id.0), turn.turn_to_params.bitmember)
                }
                MovementData::Type9(turn) => {
                    let params = turn.turn_to_params;
                    assert_eq!(params.animation_speed, 1.0);
                    (TurnsBack(params.desired_heading), params.bitmember)
                }
                other => panic!("{other:?}"),
            });
        }
        match event(message) {
            TOLD => {
                let speech: CommunicationHearDirectSpeech = read(&payload[12..]);
                let words: Vec<&str> = speech.message.split(' ').take(3).collect();
                Some((Says(words.join(" ")), 0))
            }
            SHOP => Some((Shop, 0)),
            USED => Some((Done, 0)),
            _ => None,
        }
    };
    received.iter().filter_map(one).collect()
}

fn seen(received: &[Received]) -> Vec<Seen> {
    seen_with(received).into_iter().map(|(it, _)| it).collect()
}

/// This NPC, 2 meters to the north of where players arrive, who looks to the north.
fn looking_away(name: &str) -> NpcRecord {
    NpcRecord {
        qw: 1.0,
        qz: 0.0,
        ..near(name)
    }
}

async fn enter(npcs: Vec<NpcRecord>) -> (Test, Player) {
    let test = Test::with_npcs(npcs).await;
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

/// What someone sees when Bo comes, of an NPC: how it stands, in degrees.
async fn heading_for_newcomer(test: &Test, name: &str, npc: u32) -> f32 {
    let id = test.server.add(name, name).await;
    let mut player = test.server.log_in(name).await;
    let received = player.enter(id).await;
    let mut objects = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let object = objects.find_map(|(_, payload)| {
        let is_it = payload[..4] == npc.to_le_bytes();
        is_it.then(|| read::<ItemCreateObject>(payload))
    });
    let facing = object
        .unwrap()
        .physics_description
        .position
        .unwrap()
        .frame
        .orientation;
    (-2.0 * facing.z.atan2(facing.w))
        .to_degrees()
        .rem_euclid(360.0)
}

/// Send this and let that many milliseconds pass. Returns what the player saw, and when.
async fn after(
    test: &Test,
    player: &mut Player,
    message: Vec<u8>,
    millis: u64,
) -> Vec<(u64, Seen)> {
    let mut all: Vec<_> = seen(&player.send(message).await)
        .into_iter()
        .map(|it| (0, it))
        .collect();
    let upkeep = UPKEEP_INTERVAL.as_millis() as u64;
    for time in (0..=millis).step_by(10) {
        if time > 0 {
            test.server.wait_millis(10);
        }
        // As often as on a real server
        if time > 0 && time % upkeep == 0 {
            test.server.world.expire(test.server.now());
        }
        let mut received = player.pushed();
        while player.conn.wakes_in().is_some_and(|left| left.is_zero()) {
            received.extend(player.woken().await);
            received.extend(player.pushed());
        }
        all.extend(seen(&received).into_iter().map(|it| (time, it)));
    }
    all
}

/// Whether all of these came, in this order, and at about these times.
fn assert_seen(seen: &[(u64, Seen)], expected: &[(u64, Seen)]) {
    let kinds = |all: &[(u64, Seen)]| all.iter().map(|(_, it)| it.clone()).collect::<Vec<_>>();
    assert_eq!(kinds(seen), kinds(expected));
    for ((time, it), (expected, _)) in seen.iter().zip(expected) {
        assert!(
            time.abs_diff(*expected) <= 30,
            "{it:?} at {time}, not {expected}"
        );
    }
}

fn says(words: &str) -> Seen {
    Says(words.into())
}

/// She has to turn halfway around, at 1.5 radians per second. She was used 10 times in the captures.
#[tokio::test]
async fn flinrala_turns_to_a_player_and_bows_before_she_speaks() {
    let flinrala = looking_away(FLINRALA);
    let (test, mut ari) = enter(vec![flinrala.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    ari.pushed();
    bo.pushed();
    let heard = after(&test, &mut ari, use_npc(&flinrala), 10_000).await;
    let expected = [
        (0, Done),
        (0, Turns(test.ari)),
        (2094, Makes(Command::BowDeep)),
        (3484, says("Greetings! Welcome to")),
    ];
    assert_seen(&heard, &expected);
    // Everyone near sees it, but nobody else hears her.
    let others = seen_with(&bo.pushed());
    let expected = [(Turns(test.ari), 0x0041_EE0F), (Makes(Command::BowDeep), 0)];
    assert_eq!(others, expected);
    // She goes on looking there.
    let heading = heading_for_newcomer(&test, "Cat", flinrala.id).await;
    assert!((heading - 180.0).abs() < 0.1, "{heading}");
}

#[tokio::test]
async fn npcs_turn_to_whoever_gives_them_what_they_want() {
    let flinrala = looking_away(FLINRALA);
    let test = Test::with_npcs(vec![flinrala.clone()]).await;
    test.give(AXE, 1).await;
    let axe = test.has().await[0].0;
    let mut ari = play(&test).await;
    let give = action(
        GameAction::InventoryGiveObjectRequest,
        &[flinrala.id, axe, 1],
    );
    let heard = after(&test, &mut ari, give, 5000).await;
    let expected = [
        (0, Turns(test.ari)),
        (2094, says("You found one")),
        (3094, says("I'm sorry ...")),
        (4094, says("No, no, I'm")),
    ];
    assert_seen(&heard, &expected);
}

/// While an NPC turns, it's busy too.
#[tokio::test]
async fn nobody_else_can_talk_to_an_npc_that_still_turns() {
    let flinrala = looking_away(FLINRALA);
    let (test, mut ari) = enter(vec![flinrala.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    // She'd be done with the rest after 1.4 seconds.
    after(&test, &mut ari, use_npc(&flinrala), 3000).await;
    bo.pushed();
    let heard = after(&test, &mut bo, use_npc(&flinrala), 300).await;
    assert_seen(&heard, &[(0, Done)]);
    after(&test, &mut ari, loaded(), 500).await;
    bo.pushed();
    let heard = after(&test, &mut bo, use_npc(&flinrala), 300).await;
    assert_eq!(heard[..2], [(0, Done), (0, Turns(id))]);
}

/// In the captures, 26 of 26 players who used Thorolf saw no turn, and none of the 25 newcomers who
/// met Alcott did. He turned to all 7 who came back, and Buckminster to 16 of 17.
#[tokio::test]
async fn some_npcs_do_not_turn_to_whoever_uses_them() {
    for (name, turns) in [
        ("Alcott", false),
        ("Buckminster", true),
        ("Pathwarden Thorolf", false),
        ("Royal Guard", true),
        ("Aun Akuarea", true),
    ] {
        let npc = looking_away(name);
        let (test, mut ari) = enter(vec![npc.clone()]).await;
        let heard = after(&test, &mut ari, use_npc(&npc), 2500).await;
        assert_eq!(heard[0], (0, Done), "{name}");
        let has_turned = heard[1] == (0, Turns(test.ari));
        assert_eq!(has_turned, turns, "{name}");
        let first = heard.iter().find(|(_, it)| matches!(it, Says(_)));
        let expected = if turns { 2094 } else { 0 };
        assert!(
            first.unwrap().0.abs_diff(expected) <= 30,
            "{name} {heard:?}"
        );
    }
}

#[tokio::test]
async fn alcott_turns_to_whoever_comes_back() {
    let alcott = looking_away("Alcott");
    let (test, mut ari) = enter(vec![alcott.clone()]).await;
    after(&test, &mut ari, use_npc(&alcott), 10_000).await;
    let heard = after(&test, &mut ari, use_npc(&alcott), 2500).await;
    let expected = [
        (0, Done),
        (0, Turns(test.ari)),
        (2094, says("Don't forget to")),
    ];
    assert_seen(&heard, &expected);
}

/// The window opens at once. When the vendor looks at the player, it speaks, and makes one of four
/// gestures at the same time, or none. 2 to 4 seconds later, it turns back.
#[tokio::test]
async fn vendors_turn_to_customers_and_back() {
    let renald = greets_everyone(looking_away(RENALD));
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let gestures = [
        Command::Wave,
        Command::BowDeep,
        Command::Shrug,
        Command::Nod,
    ];
    let mut made = [0; 5];
    let mut pauses = Vec::new();
    for _ in 0..200 {
        // It has turned back by then.
        let heard = after(&test, &mut ari, use_npc(&renald), 8500).await;
        let (Some((back, TurnsBack(heading))), heard) = (heard.last(), &heard) else {
            panic!("{heard:?}");
        };
        assert!(heading.abs() < 0.1, "{heading}");
        pauses.push(back - 2094);
        let gesture = heard.iter().find_map(|(time, it)| match it {
            Makes(gesture) => Some((*time, gesture.clone())),
            _ => None,
        });
        let kind = gesture.as_ref().map_or(4, |(time, made)| {
            assert!(time.abs_diff(2094) <= 30, "{time}");
            gestures.iter().position(|it| it == made).unwrap()
        });
        made[kind] += 1;
        let rest = heard.iter().filter(|(_, it)| !matches!(it, Makes(_)));
        let expected = [
            (0, Done),
            (0, Shop),
            (0, Turns(test.ari)),
            (2094, says("Welcome! What's your")),
            (*back, TurnsBack(*heading)),
        ];
        assert_seen(&rest.cloned().collect::<Vec<_>>(), &expected);
    }
    // Each gesture has a chance of 12.5%, so this fails once in a million times or less.
    assert!(
        made[..4].iter().all(|count| (5..=60).contains(count)),
        "{made:?}"
    );
    assert!((60..=140).contains(&made[4]), "{made:?}");
    let (first, last) = (pauses.iter().min().unwrap(), pauses.iter().max().unwrap());
    assert!(
        (1970..2500).contains(first) && (3700..=4240).contains(last),
        "{first} {last}"
    );
}

/// Nearly all vendors: in the captures, 83 of 417 neither turned nor spoke when someone used them, and
/// made as many gestures as the others. Novedion and the Scrivener of Void Magic did both, all 12
/// times, and Ianto spoke all 15 times. In ACE World, the chances of the greetings are 80% and 100%.
#[tokio::test]
async fn vendors_neither_turn_nor_speak_one_time_in_five() {
    for (name, silent, gestures) in [
        (RENALD, 15..=70, 60..=140),
        ("Archmage Cindrue", 15..=70, 60..=140),
        ("Scrivener of War Magic", 15..=70, 60..=140),
        ("Asenala", 15..=70, 60..=140),
        ("Jeeves", 15..=70, 5..=60),
        ("Novedion the Gem Seller", 0..=0, 0..=0),
        ("Scrivener of Void Magic", 0..=0, 0..=0),
        ("Ianto", 0..=0, 0..=0),
    ] {
        let vendor = looking_away(name);
        let (test, mut ari) = enter(vec![vendor.clone()]).await;
        let (mut quiet, mut quiet_gestures, mut made) = (0, 0, 0);
        for _ in 0..200 {
            let heard = after(&test, &mut ari, use_npc(&vendor), 7000).await;
            assert_eq!(heard[..2], [(0, Done), (0, Shop)], "{name}");
            let is = |kind: fn(&Seen) -> bool| heard.iter().any(|(_, it)| kind(it));
            let has_turned = is(|it| matches!(it, Turns(_)));
            assert_eq!(is(|it| matches!(it, Says(_))), has_turned, "{heard:?}");
            assert_eq!(is(|it| matches!(it, TurnsBack(_))), has_turned, "{heard:?}");
            let gesture = heard.iter().find(|(_, it)| matches!(it, Makes(_)));
            made += usize::from(gesture.is_some());
            if !has_turned {
                quiet += 1;
                if let Some((time, _)) = gesture {
                    assert_eq!(*time, 0, "{name}");
                    quiet_gestures += 1;
                }
            }
        }
        // Each of these fails once in a million times or less.
        assert!(silent.contains(&quiet), "{name}: {quiet}");
        assert!(gestures.contains(&made), "{name}: {made}");
        assert!(quiet_gestures > 0 || made <= 60, "{name}: {made}");
    }
}

/// No capture shows Jeeves. In ACE World, his only gesture is a bow, one time in eight.
#[tokio::test]
async fn jeeves_only_bows() {
    let jeeves = looking_away("Jeeves");
    let (test, mut ari) = enter(vec![jeeves.clone()]).await;
    let mut bows = 0;
    for _ in 0..200 {
        for (_, seen) in after(&test, &mut ari, use_npc(&jeeves), 7000).await {
            if let Makes(gesture) = seen {
                assert_eq!(gesture, Command::BowDeep);
                bows += 1;
            }
        }
    }
    assert!((5..=60).contains(&bows), "{bows}");
}

/// It only turns back once the last customer had its attention.
#[tokio::test]
async fn a_vendor_looks_at_whoever_came_last() {
    let renald = greets_everyone(looking_away(RENALD));
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    after(&test, &mut ari, use_npc(&renald), 3000).await;
    let turns = seen_with(&bo.pushed());
    assert!(turns.contains(&(Turns(test.ari), 0x1F09_EE0F)), "{turns:?}");
    let heading = heading_for_newcomer(&test, "Cat", renald.id).await;
    assert!((heading - 180.0).abs() < 0.1, "{heading}");
    bo.pushed();
    // It looks there already, so it doesn't take any time.
    let heard = after(&test, &mut bo, use_npc(&renald), 7000).await;
    let turns = heard.iter().filter(|(_, it)| matches!(it, Turns(_)));
    assert_eq!(turns.collect::<Vec<_>>(), [&(0, Turns(id))]);
    let back: Vec<_> = heard
        .iter()
        .filter(|(_, it)| matches!(it, TurnsBack(_)))
        .collect();
    assert_eq!(back.len(), 1);
    assert!((1970..=4240).contains(&back[0].0), "{back:?}");
    let heading = heading_for_newcomer(&test, "Dee", renald.id).await;
    assert!(heading.min(360.0 - heading) < 0.1, "{heading}");
}

/// If it neither turns nor speaks, whoever has its attention keeps it for as long as before. If it
/// makes a gesture, that time starts anew.
#[tokio::test]
async fn a_vendor_that_ignores_someone_goes_on_looking_at_the_last_customer() {
    let renald = looking_away(RENALD);
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let mut ignored = [0; 2];
    for _ in 0..200 {
        let first = after(&test, &mut ari, use_npc(&renald), 3000).await;
        bo.pushed();
        let second = after(&test, &mut bo, use_npc(&renald), 8500).await;
        ari.pushed();
        let has_turned = |seen: &[(u64, Seen)], player| seen.contains(&(0, Turns(player)));
        if has_turned(&second, id) {
            continue;
        }
        assert!(!second.iter().any(|(_, it)| matches!(it, Says(_))));
        let back = second.iter().find(|(_, it)| matches!(it, TurnsBack(_)));
        assert_eq!(back.is_some(), has_turned(&first, test.ari));
        if let Some((back, _)) = back {
            let waves = second.iter().any(|(_, it)| matches!(it, Makes(_)));
            let expected = if waves { 1970..=4240 } else { 1060..=3340 };
            assert!(expected.contains(back), "{back} {waves}");
            ignored[usize::from(waves)] += 1;
        }
    }
    // The chance of each is 8%.
    assert!(ignored.iter().all(|count| *count > 0), "{ignored:?}");
}

/// It goes on to the second one from where it looks by then, and both hear it.
#[tokio::test]
async fn a_vendor_speaks_to_everyone_who_uses_it_while_it_turns() {
    let renald = greets_everyone(looking_away(RENALD));
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let first = after(&test, &mut ari, use_npc(&renald), 1000).await;
    assert!(!first.iter().any(|(_, it)| matches!(it, Says(_))));
    let second = after(&test, &mut bo, use_npc(&renald), 1500).await;
    let time = |seen: &[(u64, Seen)]| {
        let mut said = seen.iter().filter(|(_, it)| matches!(it, Says(_)));
        said.next().unwrap().0
    };
    // They stand in the same place.
    assert!(time(&second).abs_diff(1094) <= 30, "{second:?}");
    let first = after(&test, &mut ari, loaded(), 0).await;
    assert!(first.iter().any(|(_, it)| matches!(it, Says(_))));
    assert!(first.contains(&(0, Turns(id))), "{first:?}");
}

/// In the client, any other motion ends a turn. So it makes no gesture for the first one, who is
/// told the rest in time. The clients turn it from where it really looks.
#[tokio::test]
async fn a_vendor_makes_no_gesture_while_it_turns_to_someone_else() {
    let mut renald = greets_everyone(looking_away(RENALD));
    renald.emotes.truncate(1);
    renald.emotes[0].percent = 1.0; // It always waves.
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    // Bo stands to the north of it, and Ari to the south.
    let [x, y, z] = SPAWN;
    bo.send(stand_at(1, [x, y + 4.0, z])).await;
    ari.pushed();
    after(&test, &mut ari, use_npc(&renald), 1500).await;
    bo.pushed();
    let received = bo.send(use_npc(&renald)).await;
    assert_eq!(seen(&received), [Done, Shop]);
    // It turned by 2.25 radians so far, so it takes 1.5 seconds back to the north.
    let heard = after(&test, &mut ari, loaded(), 1400).await;
    assert_seen(
        &heard,
        &[(0, Turns(id)), (594, says("Welcome! What's your"))],
    );
    bo.pushed();
    let heard = after(&test, &mut bo, loaded(), 200).await;
    assert_seen(
        &heard,
        &[
            (100, says("Welcome! What's your")),
            (100, Makes(Command::Wave)),
        ],
    );
    let heading = heading_for_newcomer(&test, "Cat", renald.id).await;
    assert!(heading.min(360.0 - heading) < 0.1, "{heading}");
}

/// The limit for how long an NPC can have left to talk only tells whether the clock was set back. It's
/// the same for whoever she talks to and for all others: this is just below it.
#[tokio::test]
async fn an_npc_that_is_still_busy_does_not_say_the_rest_at_once() {
    let flinrala = looking_away(FLINRALA);
    let (test, mut ari) = enter(vec![flinrala.clone()]).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    after(&test, &mut ari, use_npc(&flinrala), 1000).await;
    // She bows in 1.09 seconds, and speaks 1.39 seconds later.
    test.server.set_back(1199);
    let left = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((left - 1200.09).abs() < 0.02, "{left}");
    bo.pushed();
    assert_eq!(seen(&bo.send(use_npc(&flinrala)).await), [Done]);
    assert_eq!(seen(&bo.pushed()), []);
}

/// The turn begins when it's told, so what comes after it waits for its end.
#[tokio::test]
async fn an_npc_still_turns_all_the_way_after_the_clock_was_set_back() {
    let mut flinrala = looking_away(FLINRALA);
    flinrala.emotes.retain(|it| it.category == USE);
    // She waits before she turns.
    flinrala.emotes[0].delay = 60.0;
    let (test, mut ari) = enter(vec![flinrala.clone()]).await;
    assert_seen(
        &after(&test, &mut ari, use_npc(&flinrala), 1000).await,
        &[(0, Done)],
    );
    test.server.set_back(3600);
    let heard = after(&test, &mut ari, loaded(), 4000).await;
    let expected = [
        (0, Turns(test.ari)),
        (2094, Makes(Command::BowDeep)),
        (3484, says("Greetings! Welcome to")),
    ];
    assert_seen(&heard, &expected);
}

/// It can still make a gesture.
#[tokio::test]
async fn a_vendor_without_a_greeting_does_not_turn() {
    let mut renald = looking_away(RENALD);
    renald.greeting = String::new();
    renald.emotes.truncate(2);
    for emote in &mut renald.emotes {
        emote.percent = 1.0;
    }
    let (test, mut ari) = enter(vec![renald.clone()]).await;
    let heard = after(&test, &mut ari, use_npc(&renald), 7000).await;
    assert_seen(&heard, &[(0, Done), (0, Shop), (0, Makes(Command::Wave))]);
}

/// Then it always turns and speaks, and makes no gestures, as without any.
#[tokio::test]
async fn a_vendor_whose_gestures_make_no_sense_still_greets_everyone() {
    let changes: [fn(&mut EmoteRecord); 2] = [
        |emote| emote.percent = 2.0,
        |emote| emote.amount = Command::Cheer as u32,
    ];
    for change in changes {
        let mut renald = looking_away(RENALD);
        let bad = renald.emotes.last_mut().unwrap();
        change(bad);
        let line = format!(
            "UNUSABLE_EMOTES of 0x{:08X}: category 2, item 0, quest \"\": bad row: category 2, item 0, quest \"\", step {}",
            renald.id, bad.step
        );
        let (test, mut ari) = enter(vec![renald.clone()]).await;
        assert!(ari.log().contains(&line), "{}", ari.log());
        for _ in 0..30 {
            let heard = after(&test, &mut ari, use_npc(&renald), 2200).await;
            assert_eq!(heard[..2], [(0, Done), (0, Shop)]);
            assert_eq!(heard[2], (0, Turns(test.ari)));
            assert!(matches!(heard[3..], [(_, Says(_))]), "{heard:?}");
            // It turns back.
            after(&test, &mut ari, loaded(), 7000).await;
        }
    }
}
