//! Integration tests for how health, stamina and mana come back over time.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{CombatMode, CurVitalId, GameAction};
use asheron_rs::messages::s2c::QualitiesPrivateUpdateAttribute2ndLevel;
use common::allegiance::words;
use common::items::{Test, press, read};
use common::*;

const LEVEL: u32 = 0x02E9;

/// Let some time pass, as a host does. Returns what the client is told about its own
/// character: the counter and the new value of this vital.
fn pass(test: &Test, player: &mut Player, seconds: u64) -> Vec<(u32, u8, u32)> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(player.pushed());
    }
    let levels = received.iter().filter(|(opcode, _)| *opcode == LEVEL);
    let levels = levels.map(|(_, payload)| read(payload));
    levels
        .map(|it: QualitiesPrivateUpdateAttribute2ndLevel| (it.key as u32, it.sequence, it.value))
        .collect()
}

fn of(levels: &[(u32, u8, u32)], vital: CurVitalId) -> Vec<(u8, u32)> {
    let id = vital as u32;
    let levels = levels.iter().filter(|(key, ..)| *key == id);
    levels.map(|(_, number, value)| (*number, *value)).collect()
}

/// New characters start with 50 of each, and can have 55 health, 60 stamina and 60
/// mana.
#[tokio::test]
async fn health_stamina_and_mana_come_back_every_five_seconds() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let levels = pass(&test, &mut ari, 21);
    let stamina = of(&levels, CurVitalId::CurrentStamina);
    assert_eq!(stamina, [(1, 53), (2, 56), (3, 59), (4, 60)]);
    let mana = of(&levels, CurVitalId::CurrentMana);
    assert_eq!(mana, [(1, 51), (2, 52), (3, 53), (4, 54)]);
    // 0.3 at a time
    assert_eq!(of(&levels, CurVitalId::CurrentHealth), [(1, 51)]);

    let levels = pass(&test, &mut ari, 100);
    let health = of(&levels, CurVitalId::CurrentHealth);
    assert_eq!(health.last(), Some(&(5, 55)));
    let mana = of(&levels, CurVitalId::CurrentMana);
    assert_eq!(mana.last(), Some(&(10, 60)));
    assert_eq!(of(&levels, CurVitalId::CurrentStamina), []);
    assert_eq!(pass(&test, &mut ari, 60), [], "there's nothing to add");
}

#[tokio::test]
async fn fighters_get_their_stamina_back_half_as_fast() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let mode = GameAction::CombatChangeCombatMode as u32;
    ari.send(game_action(mode, &words(&[CombatMode::MELEE.bits()])))
        .await;
    let levels = pass(&test, &mut ari, 21);
    let stamina = of(&levels, CurVitalId::CurrentStamina).into_iter();
    let stamina: Vec<u32> = stamina.map(|(_, value)| value).collect();
    assert_eq!(stamina, [51, 53, 54, 56]);
    assert_eq!(of(&levels, CurVitalId::CurrentMana).len(), 4);
}

/// The rates for stamina are from captures. Health and mana are tested where they're worked
/// out.
#[tokio::test]
async fn whoever_rests_gets_their_stamina_back_faster() {
    for (pose, expected) in [
        (0x4100_0012, [53, 57, 60]), // 3.75 each time while crouching
        (0x4100_0013, [54, 59, 60]), // 4.5 while sitting
        (0x4100_0014, [56, 60, 60]), // 6 while lying
    ] {
        let test = Test::new().await;
        let mut ari = test.play().await;
        press(&mut ari, 1, Some(pose), 0).await;
        pass(&test, &mut ari, 1); // The first beat is 5 seconds after this.
        let mut stamina = 50;
        for expected in expected {
            let levels = pass(&test, &mut ari, 5);
            let level = of(&levels, CurVitalId::CurrentStamina).pop();
            stamina = level.map_or(stamina, |(_, value)| value);
            assert_eq!(stamina, expected, "{pose:#x}");
        }
    }
}

/// Their client is told to stand, even if they were at peace already.
#[tokio::test]
async fn whoever_rests_stands_up_to_fight() {
    for modes in [
        &[CombatMode::MELEE, CombatMode::NON_COMBAT][..],
        &[CombatMode::NON_COMBAT],
    ] {
        let test = Test::new().await;
        let mut ari = test.play().await;
        press(&mut ari, 1, Some(0x4100_0014), 0).await;
        let kind = GameAction::CombatChangeCombatMode as u32;
        for mode in modes {
            ari.send(game_action(kind, &words(&[mode.bits()]))).await;
        }
        let levels = pass(&test, &mut ari, 6);
        let stamina = of(&levels, CurVitalId::CurrentStamina);
        assert_eq!(stamina, [(1, 53)], "{modes:?}");
    }
}
