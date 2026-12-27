//! Integration tests for monsters that pass the time while they're calm. The messages are
//! those that retail servers sent about chickens in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, GameAction, MovementOption, StanceMode,
};
use asheron_rs::messages::s2c::{MovementPositionEvent, MovementSetObjectMovement};
use asheron_rs::types::MovementData;
use common::allegiance::words;
use common::items::{SPAWN, read};
use common::*;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::MemoryStore;

/// How close to its home a chicken stays, in meters: the points where it goes are up to
/// 3.2 m away, and it stops before them.
const FAR: f32 = 3.2;

/// A chicken that lives this far north of where characters enter the world, and looks
/// north.
fn chicken(north: f32) -> MonsterRecord {
    let [_, _, _, chicken, ..] = temporary();
    MonsterRecord {
        cell: 0xA9B4_0019,
        x: SPAWN[0],
        y: SPAWN[1] + north,
        z: SPAWN[2],
        qw: 1.0,
        qz: 0.0,
        ..chicken
    }
}

async fn enter(monster: &MonsterRecord) -> (Server, Player) {
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let server = Server::with_store(Arc::new(store));
    let id = server.add("ari", "ari").await;
    let mut ari = server.enter("ari", id).await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    ari.send(game_action(loaded, &[])).await;
    (server, ari)
}

#[derive(Debug)]
enum Step {
    Moves(MovementData),
    /// How far it is from its home, and whether it looks north.
    At(f32, bool),
}

/// What a client hears about the monster in this time, and when. A host looks 5 times a
/// second.
fn pass(
    server: &Server,
    player: &mut Player,
    monster: &MonsterRecord,
    seconds: u32,
) -> Vec<(f32, Step)> {
    let mut steps = Vec::new();
    for tick in 1..=seconds * 5 {
        server.wait_millis(200);
        server.world.expire(server.now());
        for (opcode, payload) in player.pushed() {
            let step = if opcode == 0xF74C {
                let event: MovementSetObjectMovement = read(&payload);
                (event.object_id.0 == monster.id).then_some(Step::Moves(event.movement_data))
            } else if opcode == 0xF748 {
                let event: MovementPositionEvent = read(&payload);
                let here = event.position.origin.location;
                let far = (here.x - monster.x).hypot(here.y - monster.y);
                let looks_north = event.position.w_quat.is_some_and(|w| w.abs() > 0.999);
                (event.object_id.0 == monster.id).then_some(Step::At(far, looks_north))
            } else {
                None
            };
            steps.extend(step.map(|step| (tick as f32 * 0.2, step)));
        }
    }
    steps
}

/// The gesture, if that's one.
fn gesture(data: &MovementData) -> Option<Command> {
    let MovementData::Type0(motion) = data else {
        return None;
    };
    let command = motion.state.commands.first()?;
    assert_eq!(motion.stance, StanceMode::NonCombat);
    assert_eq!((motion.autonomous, command.speed), (0, 1.0));
    Some(command.command_id.clone())
}

#[tokio::test]
async fn a_chicken_passes_the_time_near_its_home() {
    let chicken = chicken(2.0);
    let (server, mut ari) = enter(&chicken).await;
    let steps = pass(&server, &mut ari, &chicken, 1000);
    let (mut gestures, mut turns, mut walks) = (Vec::new(), 0, 0);
    let mut began = Vec::new();
    let mut farthest: f32 = 0.0;
    for (i, (at, step)) in steps.iter().enumerate() {
        let data = match step {
            Step::At(far, _) => {
                farthest = farthest.max(*far);
                continue;
            }
            Step::Moves(data) => data,
        };
        match data {
            MovementData::Type7(way) => {
                walks += 1;
                assert_eq!(
                    (way.autonomous, &way.option_flags),
                    (0, &MovementOption::None)
                );
                assert_eq!(way.stance, StanceMode::NonCombat);
                assert!((way.my_run_rate - 1.359).abs() < 1e-3);
                let how = &way.move_to_params;
                assert_eq!(how.bitmember, 0x0041_EE4F);
                let distances = [how.distance_to_object, how.min_distance, how.fail_distance];
                assert_eq!(distances, [2.0, 0.0, f32::MAX]);
                assert_eq!([how.animation_speed, how.walk_run_threshold], [2.0, 15.0]);
                // Whole meters from home, as that looks north
                let to = &way.origin.location;
                let [x, y] = [to.x - chicken.x, to.y - chicken.y];
                assert!((x - x.round()).abs() < 1e-3 && (y - y.round()).abs() < 1e-3);
                assert!(x.hypot(y) < FAR && to.z == chicken.z);
                // It stands still at the end.
                let rest = &steps[i + 1..];
                let next = rest.iter().position(|(_, it)| matches!(it, Step::Moves(_)));
                let Some(next) = next else {
                    continue; // The time was over.
                };
                let [
                    ..,
                    (_, Step::At(_, true)),
                    (_, Step::Moves(MovementData::Type0(still))),
                ] = &rest[..=next]
                else {
                    panic!("{:?}", &rest[..=next]);
                };
                assert!(still.state.commands.is_empty());
                assert_eq!(still.state.forward_command, None);
                assert_eq!(still.stance, StanceMode::NonCombat);
            }
            MovementData::Type9(turn) => {
                turns += 1;
                let how = &turn.turn_to_params;
                assert_eq!((how.bitmember, how.animation_speed), (0x0041_EE0F, 1.0));
                assert_eq!(how.desired_heading % 36.0, 0.0);
                assert_eq!((turn.autonomous, &turn.stance), (0, &StanceMode::NonCombat));
            }
            data => match gesture(data) {
                Some(command) => gestures.push(command),
                None => continue,
            },
        }
        began.push(*at);
    }
    // One thing every 5 s, but one time in ten nothing
    let share = |count: usize| count as f32 / 200.0;
    for command in [Command::Twitch1, Command::Twitch2] {
        let count = gestures.iter().filter(|it| **it == command).count();
        assert!((0.13..0.37).contains(&share(count)), "{command:?}: {count}");
    }
    assert!((0.02..0.2).contains(&share(turns)), "{turns} turns");
    assert!((0.17..0.43).contains(&share(walks)), "{walks} walks");
    let gaps = began.windows(2).map(|two| two[1] - two[0]);
    let shortest = gaps.fold(f32::MAX, f32::min);
    assert!(shortest >= 3.75, "{shortest}");
    assert!((0.5..FAR).contains(&farthest), "{farthest}");
}

/// It leaves players alone until one of them attacks it, even in vain.
#[tokio::test]
async fn a_chicken_only_fights_whoever_attacked_it() {
    let chicken = MonsterRecord {
        melee_defense: 1_000_000,
        ..chicken(2.0)
    };
    let (server, mut ari) = enter(&chicken).await;
    let fights = |steps: &[(f32, Step)]| {
        steps.iter().any(|(_, step)| match step {
            Step::Moves(MovementData::Type0(motion)) => motion.stance == StanceMode::HandCombat,
            _ => false,
        })
    };
    assert!(!fights(&pass(&server, &mut ari, &chicken, 60)));

    let mode = CombatMode::MELEE.bits();
    let change = GameAction::CombatChangeCombatMode as u32;
    ari.send(game_action(change, &words(&[mode]))).await;
    let blow = words(&[chicken.id, AttackHeight::Low as u32, 0]);
    let attack = GameAction::CombatTargetedMeleeAttack as u32;
    ari.send(game_action(attack, &blow)).await;
    assert!(fights(&pass(&server, &mut ari, &chicken, 10)));
}

/// Clients only show a gesture or a swing with a higher number than the last one of the
/// same monster. Each client has its own count, as numbers that are too high don't work for
/// one that sees the monster for the first time.
#[tokio::test]
async fn gestures_and_swings_are_counted_together() {
    let chicken = MonsterRecord {
        melee_defense: 1_000_000,
        ..chicken(2.0)
    };
    let (server, mut ari) = enter(&chicken).await;
    let numbers = |steps: &[(f32, Step)]| {
        let steps = steps.iter().filter_map(|(_, step)| match step {
            Step::Moves(MovementData::Type0(motion)) => motion.state.commands.first(),
            _ => None,
        });
        steps.map(|it| it.packed_sequence).collect::<Vec<_>>()
    };
    let calm = numbers(&pass(&server, &mut ari, &chicken, 60));
    assert!(!calm.is_empty());
    let id = server.add("bo", "Bo").await;
    let mut bo = server.enter("bo", id).await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    bo.send(game_action(loaded, &[])).await;
    bo.pushed();
    let mode = CombatMode::MELEE.bits();
    let change = GameAction::CombatChangeCombatMode as u32;
    ari.send(game_action(change, &words(&[mode]))).await;
    let blow = words(&[chicken.id, AttackHeight::Low as u32, 0]);
    let attack = GameAction::CombatTargetedMeleeAttack as u32;
    ari.send(game_action(attack, &blow)).await;
    let fight = numbers(&pass(&server, &mut ari, &chicken, 10));
    assert!(fight.len() > 1);
    let all: Vec<u16> = [calm, fight].concat();
    let expected: Vec<u16> = (1..=all.len() as u16).collect();
    assert_eq!(all, expected);
    let theirs = numbers(&pass(&server, &mut bo, &chicken, 1));
    assert_eq!(theirs.first(), Some(&1));
}

/// The Chicken near Holtburg runs across the road and back, as in the captures. About every
/// ten seconds, it either does that or scratches.
#[tokio::test]
async fn the_chicken_crosses_the_road() {
    let [.., road] = temporary();
    let chicken = MonsterRecord {
        class: road.class,
        idles: road.idles,
        idles_every: road.idles_every,
        home_radius: road.home_radius,
        ..chicken(2.0)
    };
    let (server, mut ari) = enter(&chicken).await;
    let steps = pass(&server, &mut ari, &chicken, 2000);
    let (mut began, mut gestures, mut ways) = (Vec::new(), 0, Vec::new());
    for (i, (at, step)) in steps.iter().enumerate() {
        match step {
            Step::Moves(MovementData::Type7(way)) => {
                let how = &way.move_to_params;
                assert_eq!(how.bitmember, 0x0041_EE4F);
                let distances = [how.distance_to_object, how.min_distance, how.fail_distance];
                assert_eq!(distances, [2.0, 0.0, f32::MAX]);
                assert_eq!([how.animation_speed, how.walk_run_threshold], [1.0, 15.0]);
                assert!((way.my_run_rate - 1.359).abs() < 1e-3);
                let to = &way.origin.location;
                assert!((to.x - chicken.x).abs() < 1e-3);
                // Where it comes to a stop, and when
                let rest = &steps[i + 1..];
                let next = rest.iter().position(|(_, it)| matches!(it, Step::Moves(_)));
                if let Some(next) = next {
                    let Step::At(far, _) = rest[next - 1].1 else {
                        panic!("{:?}", &rest[..=next]);
                    };
                    ways.push((to.y - chicken.y, how.desired_heading, far));
                    // 4.6 s for the way, 0.8 s for the turn and 1 s to stop
                    let took = rest[next].0 - at;
                    assert!((6.3..6.9).contains(&took), "{took}");
                }
                began.push(*at);
            }
            Step::Moves(data) => {
                if let Some(command) = gesture(data) {
                    assert_eq!(command, Command::Twitch1);
                    gestures += 1;
                    began.push(*at);
                }
            }
            Step::At(..) => {}
        }
    }
    for (i, (to, heading, far)) in ways.iter().enumerate() {
        // It lives south of the road here, and looks north.
        let expected = if i % 2 == 0 {
            [17.97, 180.0, 15.4]
        } else {
            [-2.55, 0.0, 0.0]
        };
        for (is, should) in [to, heading, far].into_iter().zip(expected) {
            assert!((is - should).abs() < 0.05, "{i}: {is} instead of {should}");
        }
    }
    let gaps = began.windows(2).map(|two| two[1] - two[0]);
    assert!(gaps.clone().all(|gap| (8.7..11.5).contains(&gap)));
    let share = ways.len() as f32 / (ways.len() + gestures) as f32;
    assert!((0.15..0.52).contains(&share), "{share}");
}
