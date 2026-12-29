//! What players see and hear when someone enters the world, recalls or
//! raises something: `Connection`s that share one world, driven with datagrams.

#[allow(dead_code)] // Not every test needs all of it
mod common;

use std::io::Cursor;

use asheron_rs::enums::Sound;
use asheron_rs::messages::s2c::{EffectsPlayScriptType, EffectsSoundEvent, ItemSetState};
use asheron_rs::readers::ACDataType;
use common::{
    CREATE_OBJECT, DELETE_OBJECT, LOG_OFF, Player, Received, Server, Whereabouts, game_action,
    message, opcodes, packet, train, whereabouts,
};
use gromnie_server_core::experience::CharacterStats;

const SET_STATE: u32 = 0xF74B;
const SOUND: u32 = 0xF750;
const TELEPORT: u32 = 0xF751;
const PLAY_SCRIPT: u32 = 0xF755;
const POSITION: u32 = 0xF748;
const TEXT: u32 = 0xF7E0;

const LOGIN_COMPLETE: u32 = 0xA1;
const AUTONOMOUS_POSITION: u32 = 0xF753;
const TRAIN_VITAL: u32 = 0x44;
const TRAIN_ATTRIBUTE: u32 = 0x45;
const RAISE_SKILL: u32 = 0x46;
const TRAIN_SKILL: u32 = 0x47;
const RUN: u32 = 24;

/// Recalls that take no time: to the PKL arena, the PK arena, the mansion and the
/// marketplace.
const RECALLS: [u32; 4] = [0x26, 0x27, 0x278, 0x28D];
const RECALL: u32 = 0x28D;

// PlayScript.WeddingBliss in ACE. It's what the retail captures have.
const FIREWORKS: i32 = 0x8D;

/// The states in the retail captures.
const HIDDEN: u32 = 0x0040_4410;
const VISIBLE: u32 = 0x0040_0408;

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut cursor = Cursor::new(payload);
    let message = T::read(&mut cursor).unwrap();
    assert_eq!(cursor.position(), payload.len() as u64);
    message
}

/// What a client is shown and hears, without the rest.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    /// A character appears in this state.
    Appears(u32, u32),
    /// A character changes to this state.
    State(u32, u32),
    Sound(u32, u32),
    Script(u32, i32),
    Gone(u32),
}
use Effect::{Appears, Gone, Script, State};

fn effects(received: &[Received]) -> Vec<Effect> {
    let effect = |(opcode, payload): &Received| {
        let id = || u32::from_le_bytes(payload[..4].try_into().unwrap());
        Some(match *opcode {
            CREATE_OBJECT => {
                let state = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                Appears(id(), state)
            }
            DELETE_OBJECT => Gone(id()),
            SET_STATE => {
                let state: ItemSetState = read(payload);
                assert_eq!(state.object_instance_sequence, 1);
                State(state.object_id.0, state.new_state.bits())
            }
            SOUND => {
                let sound: EffectsSoundEvent = read(payload);
                assert_eq!(sound.volume, 1.0);
                Effect::Sound(sound.object_id.0, sound.sound_type as u32)
            }
            PLAY_SCRIPT => {
                let script: EffectsPlayScriptType = read(payload);
                assert_eq!(script.speed, 1.0);
                Script(script.object_id.0, script.script_type)
            }
            _ => return None,
        })
    };
    received.iter().filter_map(effect).collect()
}

/// The numbers of the changes of state. Clients ignore any that isn't higher.
fn state_numbers(received: &[Received]) -> Vec<u16> {
    let states = received.iter().filter(|(opcode, _)| *opcode == SET_STATE);
    states
        .map(|(_, payload)| read::<ItemSetState>(payload).object_state_sequence)
        .collect()
}

async fn act(player: &mut Player, opcode: u32, values: &[u32]) -> Vec<Received> {
    let data: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    player.send(game_action(opcode, &data)).await
}

/// Wait, as the host does.
fn wait(server: &Server, seconds: u64) {
    server.wait(seconds);
    server.world.expire(server.now());
}

/// A player who has finished loading.
async fn enter(server: &Server, name: &str) -> (Player, u32) {
    let id = server.add(name, name).await;
    let mut player = server.enter(name, id).await;
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    (player, id)
}

/// Two players who stand next to each other, and the ID of the first.
async fn two(server: &Server) -> (Player, u32, Player) {
    let (player, id) = enter(server, "Actor").await;
    let (watcher, _) = enter(server, "Watcher").await;
    let mut both = (player, id, watcher);
    both.0.pushed();
    both
}

/// Go `meters` east of the spawn point, as fast as the server allows.
/// Returns what the client is told.
async fn go_east(
    server: &Server,
    player: &mut Player,
    from: u32,
    meters: u32,
    teleport: u16,
) -> Vec<Received> {
    let mut received = Vec::new();
    for distance in (from..=meters).step_by(50) {
        wait(server, 10);
        let x = 84 + distance;
        let (block, x) = (x / 192, x % 192);
        let cell = (0xA9 + block) << 24 | 0xB4_0000 | (x / 24 * 8 + 1);
        let mut data = [distance + 1, AUTONOMOUS_POSITION, cell]
            .map(u32::to_le_bytes)
            .concat();
        for value in [x as f32, 7.1, 94.005, 1.0, 0.0, 0.0, 0.0] {
            data.extend(value.to_le_bytes());
        }
        for value in [1, 0, teleport, 0, 1, 0] {
            data.extend(u16::to_le_bytes(value));
        }
        received.extend(player.send(message(0xF7B1, &data)).await);
    }
    received
}

/// Change what's stored about a character that isn't in the world.
async fn change_stats(server: &Server, id: u32, change: impl Fn(&mut CharacterStats)) {
    let mut stats = CharacterStats::new();
    stats.welcome();
    change(&mut stats);
    server.store.save_stats(id, &stats).await.unwrap();
}

#[tokio::test]
async fn a_player_enters_hidden_and_shows_once_loaded() {
    let server = Server::new();
    let (mut watcher, watcher_id) = enter(&server, "Watcher").await;
    let id = server.add("actor", "Actor").await;
    let mut player = server.log_in("actor").await;
    let received = player.enter(id).await;
    assert_eq!(
        effects(&received),
        [Appears(id, HIDDEN), Appears(watcher_id, VISIBLE)]
    );
    assert_eq!(effects(&watcher.pushed()), [Appears(id, HIDDEN)]);

    let received = act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&received), [State(id, VISIBLE)]);
    assert_eq!(state_numbers(&received), [1]);
    let received = watcher.pushed();
    assert_eq!(effects(&received), [State(id, VISIBLE)]);
    assert_eq!(state_numbers(&received), [1]);

    // Saying it again does nothing.
    assert_eq!(act(&mut player, LOGIN_COMPLETE, &[]).await, []);
    assert_eq!(watcher.pushed(), []);
}

#[tokio::test]
async fn every_recall_hides_the_player_until_it_has_loaded() {
    for recall in RECALLS {
        let server = Server::new();
        let (mut player, id, mut watcher) = two(&server).await;
        let received = act(&mut player, recall, &[]).await;
        // In this order, as in the captures
        assert_eq!(opcodes(&received), [TELEPORT, SET_STATE, POSITION]);
        assert_eq!(effects(&received), [State(id, HIDDEN)]);
        assert_eq!(state_numbers(&received), [2]);
        let received = watcher.pushed();
        // Others hear of the place first, also as in the captures.
        assert_eq!(opcodes(&received)[..2], [POSITION, SET_STATE]);
        assert_eq!(effects(&received), [State(id, HIDDEN)]);

        let received = act(&mut player, LOGIN_COMPLETE, &[]).await;
        assert_eq!(effects(&received), [State(id, VISIBLE)]);
        assert_eq!(state_numbers(&received), [3]);
        let received = watcher.pushed();
        assert_eq!(effects(&received), [State(id, VISIBLE)]);
        assert_eq!(state_numbers(&received), [2]);
    }
}

#[tokio::test]
async fn those_left_behind_see_the_player_vanish() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    // The watcher goes away, and the player comes along.
    go_east(&server, &mut watcher, 50, 250, 0).await;
    go_east(&server, &mut player, 50, 250, 0).await;
    watcher.pushed();

    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
    wait(&server, 4);
    assert_eq!(watcher.pushed(), [], "the effect takes a moment");
    // Neither does the watcher learn what happens at the spawn point.
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), []);
    wait(&server, 1);
    assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
    wait(&server, 10);
    assert_eq!(watcher.pushed(), []);
}

/// Some load faster than others hear about it.
#[tokio::test]
async fn those_left_behind_see_players_vanish_who_load_at_once() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    go_east(&server, &mut watcher, 50, 250, 0).await;
    go_east(&server, &mut player, 50, 250, 0).await;
    watcher.pushed();
    act(&mut player, RECALL, &[]).await;
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    let received = watcher.pushed();
    assert_eq!(effects(&received), [State(id, HIDDEN)]);
    assert_eq!(state_numbers(&received), [1], "the first since it appeared");
    wait(&server, 4);
    assert_eq!(watcher.pushed(), []);
    wait(&server, 1);
    assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
}

/// Not even if others only hear of all that afterwards.
#[tokio::test]
async fn players_who_walk_away_do_not_vanish() {
    for hears_of_recall in [true, false] {
        let server = Server::new();
        let (mut player, id, mut watcher) = two(&server).await;
        act(&mut player, RECALL, &[]).await;
        act(&mut player, LOGIN_COMPLETE, &[]).await;
        if hears_of_recall {
            watcher.pushed();
        }
        go_east(&server, &mut player, 50, 250, 1).await;
        assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
    }
}

#[tokio::test]
async fn a_clock_that_is_set_back_keeps_nobody_who_vanished() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    go_east(&server, &mut watcher, 50, 250, 0).await;
    go_east(&server, &mut player, 50, 250, 0).await;
    watcher.pushed();
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
    // There's no other news that makes the watcher look again.
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), []);
    server.set_back(60);
    server.world.expire(server.now());
    assert_eq!(watcher.pushed(), []);
    wait(&server, 5);
    assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
}

#[tokio::test]
async fn a_player_who_vanished_can_come_back() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    go_east(&server, &mut watcher, 50, 250, 0).await;
    go_east(&server, &mut player, 50, 250, 0).await;
    watcher.pushed();
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    // The watcher follows before the player is gone.
    let mut received = act(&mut watcher, RECALL, &[]).await;
    received.extend(watcher.pushed());
    let seen: Vec<_> = effects(&received)
        .into_iter()
        .filter(|effect| matches!(effect, Appears(..) | Gone(_)))
        .collect();
    assert_eq!(seen, [Gone(id), Appears(id, VISIBLE)]);
    wait(&server, 10);
    assert_eq!(effects(&watcher.pushed()), [], "nobody is removed later");
}

#[tokio::test]
async fn a_player_who_leaves_after_vanishing_is_gone_at_once() {
    // The second place is too far from the lifestone to hear what happens there.
    for meters in [250, 750] {
        let server = Server::new();
        let (mut player, id, mut watcher) = two(&server).await;
        go_east(&server, &mut watcher, 50, meters, 0).await;
        go_east(&server, &mut player, 50, meters, 0).await;
        watcher.pushed();
        act(&mut player, RECALL, &[]).await;
        assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
        drop(player); // Without the time that it takes to log off
        assert_eq!(effects(&watcher.pushed()), [Gone(id)], "{meters} m");
        wait(&server, 10);
        assert_eq!(watcher.pushed(), []);
    }
}

#[tokio::test]
async fn nobody_stays_hidden() {
    // Their client never says that it has loaded.
    let server = Server::new();
    let (mut watcher, _) = enter(&server, "Watcher").await;
    let id = server.add("actor", "Actor").await;
    let mut player = server.enter("actor", id).await;
    assert_eq!(effects(&watcher.pushed()), [Appears(id, HIDDEN)]);
    wait(&server, 29);
    assert_eq!(watcher.news(), []);
    wait(&server, 1);
    assert_eq!(effects(&watcher.pushed()), [State(id, VISIBLE)]);
    // What the client said may have been lost, so it's told, too.
    let received = player.pushed();
    assert_eq!(effects(&received), [State(id, VISIBLE)]);
    assert_eq!(state_numbers(&received), [1]);
    // Recalling doesn't hide them again, until they finish loading.
    for _ in 0..5 {
        let received = act(&mut player, RECALL, &[]).await;
        assert_eq!(effects(&received), [State(id, HIDDEN)]);
        assert!(!effects(&watcher.pushed()).contains(&State(id, HIDDEN)));
        wait(&server, 100);
        assert_eq!(effects(&player.pushed()), [State(id, VISIBLE)]);
    }
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    watcher.pushed();
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
}

#[tokio::test]
async fn those_who_arrive_see_who_is_hidden() {
    let server = Server::new();
    let (mut player, id) = enter(&server, "Actor").await;
    act(&mut player, RECALL, &[]).await;
    let watcher_id = server.add("watcher", "Watcher").await;
    let mut watcher = server.log_in("watcher").await;
    let received = watcher.enter(watcher_id).await;
    assert!(effects(&received).contains(&Appears(id, HIDDEN)));
    act(&mut watcher, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), []);

    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, VISIBLE)]);
    // Saying it again doesn't show the effect again.
    for _ in 0..5 {
        assert_eq!(act(&mut player, LOGIN_COMPLETE, &[]).await, []);
    }
    assert_eq!(watcher.pushed(), []);
}

#[tokio::test]
async fn a_player_who_leaves_while_hidden_is_gone() {
    const DISCONNECT: u32 = 0x8000;
    for disconnects in [false, true] {
        let server = Server::new();
        let (mut player, id, mut watcher) = two(&server).await;
        act(&mut player, RECALL, &[]).await;
        assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
        if disconnects {
            player.send(packet(DISCONNECT, &[])).await;
            assert_eq!(effects(&watcher.pushed()), [State(id, VISIBLE)]);
            wait(&server, 5);
        } else {
            player.log_off().await;
        }
        assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
        wait(&server, 60);
        assert_eq!(watcher.news(), []);
    }
}

#[tokio::test]
async fn walking_away_shows_a_hidden_player() {
    let server = Server::new();
    let (mut watcher, _) = enter(&server, "Watcher").await;
    let id = server.add("actor", "Actor").await;
    let mut player = server.enter("actor", id).await;
    watcher.pushed();
    let received = go_east(&server, &mut player, 50, 50, 0).await;
    assert_eq!(effects(&received), [State(id, VISIBLE)]);
    // They're there again before they go anywhere.
    let seen = whereabouts(&watcher.pushed(), id);
    assert!(
        matches!(seen[..], [Whereabouts::Hidden(false), Whereabouts::At(..)]),
        "{seen:?}"
    );
}

#[tokio::test]
async fn others_are_only_told_when_a_player_hides_or_shows() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
    // They recall again before they have loaded.
    for _ in 0..5 {
        let received = act(&mut player, RECALL, &[]).await;
        assert_eq!(effects(&received), [State(id, HIDDEN)]);
        assert_eq!(effects(&watcher.pushed()), []);
    }
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, VISIBLE)]);

    // Once they were hidden too often, they just stay visible.
    for _ in 0..5 {
        act(&mut player, RECALL, &[]).await;
        act(&mut player, LOGIN_COMPLETE, &[]).await;
        watcher.pushed();
    }
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), []);
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(effects(&watcher.pushed()), []);
}

/// Clients ignore numbers that are much higher too, as they could be old ones.
/// A player who gets there by recalling could stay invisible.
#[tokio::test]
async fn recalls_that_others_do_not_see_leave_no_gap_in_the_numbers() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    act(&mut player, RECALL, &[]).await;
    assert_eq!(state_numbers(&watcher.pushed()), [1]);
    // The player's own client is told each time.
    for number in 3..100 {
        let received = act(&mut player, RECALL, &[]).await;
        assert_eq!(state_numbers(&received), [number]);
    }
    let received = act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(state_numbers(&received), [100]);
    assert_eq!(state_numbers(&watcher.pushed()), [2]);

    // Nor do those that this watcher heard of too late.
    act(&mut player, RECALL, &[]).await;
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    assert_eq!(state_numbers(&watcher.pushed()), []);

    // Nor do those after the player was hidden too often.
    wait(&server, 100);
    watcher.pushed();
    let mut told = Vec::new();
    for _ in 0..100 {
        act(&mut player, RECALL, &[]).await;
        told.extend(state_numbers(&watcher.pushed()));
        act(&mut player, LOGIN_COMPLETE, &[]).await;
        told.extend(state_numbers(&watcher.pushed()));
    }
    wait(&server, 10);
    act(&mut player, RECALL, &[]).await;
    let received = watcher.pushed();
    assert_eq!(effects(&received), [State(id, HIDDEN)]);
    told.extend(state_numbers(&received));
    let expected: Vec<u16> = (3..).take(told.len()).collect();
    assert_eq!(told, expected);
}

#[tokio::test]
async fn a_flood_of_recalls_only_shows_a_few() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    let mut shown = Vec::new();
    for _ in 0..100 {
        // The recall itself always works.
        let received = act(&mut player, RECALL, &[]).await;
        assert_eq!(effects(&received), [State(id, HIDDEN)]);
        shown.extend(effects(&watcher.pushed()));
        let received = act(&mut player, LOGIN_COMPLETE, &[]).await;
        assert_eq!(effects(&received), [State(id, VISIBLE)]);
        shown.extend(effects(&watcher.pushed()));
    }
    let hidden = shown.iter().filter(|e| **e == State(id, HIDDEN)).count();
    assert_eq!(hidden, 3, "{shown:?}");
    // It works again after a while.
    wait(&server, 10);
    watcher.pushed();
    act(&mut player, RECALL, &[]).await;
    assert_eq!(effects(&watcher.pushed()), [State(id, HIDDEN)]);
}

#[tokio::test]
async fn raising_something_makes_a_sound_for_the_player_only() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    let sound = Effect::Sound(id, Sound::RaiseTrait as u32);
    assert_eq!(Sound::RaiseTrait as u32, 0x8B, "as in the captures");
    for (action, values) in [
        (TRAIN_ATTRIBUTE, [1, 300]),
        (TRAIN_VITAL, [1, 300]),
        (RAISE_SKILL, [RUN, 300]),
    ] {
        let received = act(&mut player, action, &values).await;
        assert_eq!(effects(&received), [sound], "0x{action:x}");
        // The sound comes first, as in the captures.
        let last: Vec<u32> = opcodes(&received).into_iter().rev().take(2).collect();
        assert_eq!(last, [TEXT, SOUND]);
    }
    assert_eq!(watcher.pushed(), []);
}

#[tokio::test]
async fn a_raise_that_fails_or_changes_nothing_has_no_effect() {
    let server = Server::new();
    let (mut player, _, mut watcher) = two(&server).await;
    for (action, values) in [
        (TRAIN_ATTRIBUTE, [1, 1]), // Not enough for a point
        (TRAIN_ATTRIBUTE, [1, 0]),
        (TRAIN_ATTRIBUTE, [1, u32::MAX]),
        (TRAIN_ATTRIBUTE, [99, 300]),
        (TRAIN_VITAL, [1, u32::MAX]),
        (RAISE_SKILL, [RUN, u32::MAX]),
        (RAISE_SKILL, [34, 300]), // Isn't trained
        (RAISE_SKILL, [999, 300]),
        (TRAIN_SKILL, [34, 99]),
    ] {
        let received = act(&mut player, action, &values).await;
        assert_eq!(effects(&received), [], "0x{action:x} {values:?}");
    }
    assert_eq!(watcher.pushed(), []);
}

#[tokio::test]
async fn reaching_the_maximum_shows_fireworks_to_those_who_are_near() {
    let server = Server::new();
    let (mut watcher, _) = enter(&server, "Watcher").await;
    let (mut distant, _) = enter(&server, "Distant").await;
    go_east(&server, &mut distant, 50, 250, 0).await;
    let id = server.add("actor", "Actor").await;
    change_stats(&server, id, |stats| stats.available_experience = u64::MAX).await;
    let mut player = server.enter("actor", id).await;
    act(&mut player, LOGIN_COMPLETE, &[]).await;
    watcher.pushed();
    distant.pushed();

    let sound = Effect::Sound(id, Sound::RaiseTrait as u32);
    let fireworks = Script(id, FIREWORKS);
    // What the highest strength and health take
    for (action, needed) in [
        (TRAIN_ATTRIBUTE, 4_019_438_644),
        (TRAIN_VITAL, 4_285_430_197),
    ] {
        let received = act(&mut player, action, &[1, needed]).await;
        assert_eq!(effects(&received), [sound, fireworks]);
        // In this order, as in the captures
        let last = opcodes(&received).into_iter().rev().take(3);
        assert_eq!(last.collect::<Vec<_>>(), [PLAY_SCRIPT, TEXT, SOUND]);
        let received = watcher.pushed();
        assert_eq!(opcodes(&received), [PLAY_SCRIPT]);
        assert_eq!(effects(&received), [fireworks]);
        assert_eq!(distant.pushed(), []);

        // It can't go any higher, so that's all.
        let received = act(&mut player, action, &[1, 100]).await;
        assert_eq!(effects(&received), []);
        assert_eq!(watcher.pushed(), []);
    }
}

#[tokio::test]
async fn a_replaced_session_has_no_effect() {
    let server = Server::new();
    let (mut old, id, mut watcher) = two(&server).await;
    let _new = server.enter("Actor", id).await;
    watcher.pushed();
    old.send(train()).await;
    act(&mut old, LOGIN_COMPLETE, &[]).await;
    act(&mut old, RECALL, &[]).await;
    assert_eq!(watcher.pushed(), []);
}

#[tokio::test]
async fn logging_off_is_only_an_animation() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    let received = player.log_off().await;
    assert_eq!(effects(&received), []);
    assert_eq!(opcodes(&received)[0], LOG_OFF);
    assert_eq!(effects(&watcher.pushed()), [Gone(id)]);
}
