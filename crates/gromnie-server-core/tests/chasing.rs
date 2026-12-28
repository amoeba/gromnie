//! Integration tests for monsters that run after players, and go home when they lose them.
//! The messages are those that retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{GameAction, MovementOption, StanceMode};
use asheron_rs::messages::s2c::{
    ItemCreateObject, MovementPositionEvent, MovementSetObjectMovement,
};
use asheron_rs::types::{MovementData, MovementDataType0, Origin};
use common::items::{SPAWN, read, stand_at};
use common::*;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::MemoryStore;

/// A drudge that lives 9 m north of where characters enter the world. It always hits, but
/// its hits do nothing. Whichever attack it picks lasts longer than it stays with its target.
fn drudge() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 0.0;
        attack.lasts = 3.0;
    }
    MonsterRecord {
        cell: 0xA9B4_0019,
        x: SPAWN[0],
        y: SPAWN[1] + 9.0,
        z: SPAWN[2],
        ..drudge
    }
}

fn server(monster: &MonsterRecord) -> Server {
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    Server::with_store(Arc::new(store))
}

/// Enter the world. The client hasn't loaded it yet, so monsters leave the player alone.
async fn enter(server: &Server, name: &str) -> (Player, u32) {
    let id = server.add(name, name).await;
    (server.enter(name, id).await, id)
}

fn loaded() -> Vec<u8> {
    game_action(GameAction::CharacterLoginCompleteNotification as u32, &[])
}

/// What a client hears about how the monster moves.
#[derive(Debug, PartialEq)]
enum Step {
    /// How far it is from its home, and from a player at the spawn point.
    At(f64, f64),
    Moves(MovementData),
}

fn steps(received: &[Received], monster: &MonsterRecord) -> Vec<Step> {
    let far = |origin: &Origin, [x, y, z]: [f32; 3]| {
        let block = |cell: u32| [cell >> 24, (cell >> 16) & 0xFF].map(|it| it as f32 * 192.0);
        let ([east, north], [home_east, home_north]) =
            (block(origin.landcell.0), block(monster.cell));
        let here = &origin.location;
        let [x, y] = [
            here.x + east - x - home_east,
            here.y + north - y - home_north,
        ];
        f64::from(x.hypot(y).hypot(here.z - z))
    };
    let steps = received.iter().filter_map(|(opcode, payload)| {
        if *opcode == 0xF748 {
            let event: MovementPositionEvent = read(payload);
            let origin = &event.position.origin;
            let home = far(origin, [monster.x, monster.y, monster.z]);
            (event.object_id.0 == monster.id).then(|| Step::At(home, far(origin, SPAWN)))
        } else if *opcode == 0xF74C {
            let event: MovementSetObjectMovement = read(payload);
            (event.object_id.0 == monster.id).then_some(Step::Moves(event.movement_data))
        } else {
            None
        }
    });
    steps.collect()
}

/// Let some time pass, as a host does, which looks 5 times a second.
fn pass(server: &Server, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        server.wait(1);
        for tick in (0..5).rev() {
            server.world.expire(server.now() - f64::from(tick) * 0.2);
            received.extend(player.pushed());
        }
    }
    received
}

fn is_swing(step: &Step) -> bool {
    matches!(step, Step::Moves(MovementData::Type0(motion)) if !motion.state.commands.is_empty())
}

/// Only its stance, without anything that it does.
fn stance(step: &Step) -> Option<StanceMode> {
    let Step::Moves(MovementData::Type0(motion)) = step else {
        return None;
    };
    let MovementDataType0 {
        stance,
        state,
        autonomous,
        ..
    } = motion;
    let is_still = state.commands.is_empty() && state.forward_command.is_none() && *autonomous == 0;
    is_still.then(|| stance.clone())
}

#[tokio::test]
async fn a_monster_runs_to_a_player_whom_it_notices_and_fights_them() {
    let monster = drudge();
    let server = server(&monster);
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    assert_eq!(steps(&pass(&server, &mut ari, 5), &monster), []);
    bo.pushed();
    ari.send(loaded()).await;
    let seen = steps(&pass(&server, &mut ari, 6), &monster);

    // It gets ready, and runs a moment later.
    assert_eq!(stance(&seen[0]), Some(StanceMode::HandCombat), "{seen:?}");
    assert_eq!(seen[1], Step::At(0.0, 9.0));
    let Step::Moves(MovementData::Type6(run)) = &seen[2] else {
        panic!("{seen:?}");
    };
    assert_eq!(run.target.0, id);
    assert_eq!(run.stance, StanceMode::HandCombat);
    assert_eq!(run.autonomous, 0);
    let place = &run.origin.location;
    assert_eq!([place.x, place.y, place.z], SPAWN);
    let how = &run.move_to_params;
    assert_eq!(how.bitmember, 0x0041_EFF0);
    assert_eq!(how.distance_to_object, 1.1);
    assert_eq!([how.min_distance, how.fail_distance], [0.1, 100.0]);
    assert_eq!([how.animation_speed, how.walk_run_threshold], [1.0, 15.0]);
    assert!((run.my_run_rate - 2.179).abs() < 1e-3);

    // Clients hear where it is once a second, and before it swings.
    let swing = seen.iter().position(is_swing).expect("it should swing");
    let way = &seen[3..swing];
    assert!((1..=2).contains(&way.len()), "{way:?}");
    let Some(Step::At(_, left)) = way.last() else {
        panic!("{way:?}");
    };
    // The space between them, half of the monster, and half of the player
    let near = 1.1 + 0.6166 * 0.95 + 0.6788;
    assert!((left - near).abs() < 0.02, "{left}");

    // Others see the same.
    let others = steps(&bo.pushed(), &monster);
    assert_eq!(others[..swing], seen[..swing]);
}

#[tokio::test]
async fn a_monster_goes_home_when_a_player_gets_too_far_away() {
    let monster = drudge();
    let server = server(&monster);
    let (mut ari, _) = enter(&server, "ari").await;
    ari.send(loaded()).await;
    let seen = steps(&pass(&server, &mut ari, 6), &monster);
    assert!(seen.iter().any(is_swing), "{seen:?}");

    // The player runs west, and the monster can't keep up after the start of a swing.
    wait_for_swing(&server, &mut ari, &monster);
    let mut seen = Vec::new();
    for step in 1..=7u32 {
        let place = [SPAWN[0] - 5.0 * step as f32, SPAWN[1], SPAWN[2]];
        let received = ari.send(stand_at(step + 1, place)).await;
        seen.extend(steps(&received, &monster));
        seen.extend(steps(&pass(&server, &mut ari, 1), &monster));
    }
    seen.extend(steps(&pass(&server, &mut ari, 60), &monster));
    let is_chase = |step: &Step| matches!(step, Step::Moves(MovementData::Type6(_)));
    let is_return = |step: &Step| matches!(step, Step::Moves(MovementData::Type7(_)));
    assert!(seen.iter().any(is_chase));
    let turn = seen.iter().position(is_return).expect("it should go home");
    let Step::Moves(MovementData::Type7(back)) = &seen[turn] else {
        unreachable!();
    };
    assert_eq!(back.stance, StanceMode::HandCombat);
    let place = &back.origin.location;
    let home = [monster.x, monster.y, monster.z];
    assert_eq!([place.x, place.y, place.z], home);
    let how = &back.move_to_params;
    assert_eq!(how.bitmember, 0x0041_EE0F);
    let distances = [how.distance_to_object, how.min_distance, how.fail_distance];
    assert_eq!(distances, [0.0, 0.0, f32::MAX]);
    assert_eq!([how.animation_speed, how.walk_run_threshold], [1.0, 15.0]);

    // It never leaves the open ground around its home, and it's calm once it's back.
    let from_home = seen.iter().filter_map(|step| match step {
        Step::At(home, _) => Some(*home),
        Step::Moves(_) => None,
    });
    let from_home: Vec<f64> = from_home.collect();
    let most = from_home.iter().copied().fold(0.0, f64::max);
    assert!((8.0..=24.001).contains(&most), "{most}");
    assert_eq!(from_home.last(), Some(&0.0));
    let last = seen.last().unwrap();
    assert_eq!(stance(last), Some(StanceMode::NonCombat), "{last:?}");
    assert_eq!(steps(&pass(&server, &mut ari, 20), &monster), []);
}

#[tokio::test]
async fn whoever_comes_during_a_chase_sees_it_go_on() {
    let monster = MonsterRecord {
        // Slow enough to still be on its way
        run_speed: 0.2,
        ..drudge()
    };
    let server = server(&monster);
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(loaded()).await;
    pass(&server, &mut ari, 6);
    let bo = server.add("bo", "bo").await;
    let received = server.log_in("bo").await.enter(bo).await;
    let is_monster = |payload: &[u8]| payload[..4] == monster.id.to_le_bytes();
    let created = received
        .iter()
        .position(|(o, it)| *o == 0xF745 && is_monster(it));
    let created = created.expect("the monster should be in sight");
    let physics = read::<ItemCreateObject>(&received[created].1).physics_description;
    let place = physics.position.unwrap().frame.origin;
    assert!(place.y < monster.y - 0.5, "{place:?}");
    // The client ignores what isn't newer than the object.
    let seen = steps(&received[created..], &monster);
    let [Step::Moves(MovementData::Type6(run))] = &seen[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(run.target.0, id);
    let ahead = run
        .object_movement_sequence
        .wrapping_sub(physics.object_movement_sequence);
    assert_eq!(ahead, 1);
}

fn wait_for_swing(server: &Server, player: &mut Player, monster: &MonsterRecord) -> Step {
    for _ in 0..50 {
        server.wait_millis(200);
        server.world.expire(server.now());
        let seen = steps(&player.pushed(), monster);
        if let Some(swing) = seen.into_iter().find(is_swing) {
            return swing;
        }
    }
    panic!("it should swing");
}

/// In the captures, monsters stayed with a player who ran for the first second of a swing,
/// and stood still for the rest of it. Clients do that by themselves.
#[tokio::test]
async fn a_monster_stays_with_its_target_for_a_second_of_a_swing() {
    let monster = drudge();
    let server = server(&monster);
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(loaded()).await;
    let swing = wait_for_swing(&server, &mut ari, &monster);
    let Step::Moves(MovementData::Type0(swing)) = swing else {
        unreachable!();
    };
    assert_eq!(swing.option_flags, MovementOption::StickToObject);
    assert_eq!(swing.sticky_object.map(|it| it.0), Some(id));

    let from = |step: u32, west: f32| {
        let place = [SPAWN[0] - west, SPAWN[1], SPAWN[2]];
        // `Step::At` has the distance from there first.
        let there = MonsterRecord {
            x: place[0],
            y: place[1],
            ..monster.clone()
        };
        (stand_at(step, place), there)
    };
    let (runs, there) = from(2, 6.0);
    ari.send(runs).await;
    let mut seen = Vec::new();
    for _ in 0..5 {
        server.wait_millis(200);
        server.world.expire(server.now());
        seen.extend(steps(&ari.pushed(), &there));
    }
    // 0.3 m between them, half of the monster, and half of the player
    let near = 0.3 + 0.6166 * 0.95 + 0.6788;
    let Some(Step::At(left, _)) = seen.iter().rfind(|it| matches!(it, Step::At(..))) else {
        panic!("{seen:?}");
    };
    assert!((left - near).abs() < 0.02, "{left}");

    // The second is over. It has to run after them again.
    let (runs, there) = from(3, 12.0);
    ari.send(runs).await;
    let seen = steps(&pass(&server, &mut ari, 3), &there);
    let next = seen.iter().find(|it| matches!(it, Step::Moves(_)));
    assert!(
        matches!(next, Some(Step::Moves(MovementData::Type6(_)))),
        "{seen:?}"
    );
}

/// It never leaves the open ground around its home, and tells clients so, as those have it
/// go on.
#[tokio::test]
async fn whoever_leaves_the_circle_during_a_swing_gets_away() {
    let monster = drudge();
    let server = server(&monster);
    let (mut ari, _) = enter(&server, "ari").await;
    ari.send(loaded()).await;
    wait_for_swing(&server, &mut ari, &monster);
    let place = [SPAWN[0] - 23.0, SPAWN[1], SPAWN[2]];
    ari.send(stand_at(2, place)).await;
    let mut seen = Vec::new();
    for _ in 0..5 {
        server.wait_millis(200);
        server.world.expire(server.now());
        seen.extend(steps(&ari.pushed(), &monster));
    }
    let [Step::At(home, _)] = seen[..] else {
        panic!("{seen:?}");
    };
    assert!((5.0..9.0).contains(&home), "{home}");
}
