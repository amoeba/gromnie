//! Integration tests for food, drink and potions. The messages, their order and the
//! times are those of retail captures from January 2017.

#[path = "common/afflicted.rs"]
mod afflicted;
#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use afflicted::afflicted;
use asheron_rs::enums::{
    CombatMode, Command, CurVitalId, GameAction, S2CMessage, Sound, StanceMode, WeenieError,
};
use asheron_rs::messages::s2c::{
    EffectsSoundEvent, MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::types::MovementData;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{Played, Store};

const POTION_OF_HEALING: u32 = 377;
const STAMINA_POTION: u32 = 378;
const MANA_POTION: u32 = 379;

/// What a client is told while someone eats.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// This character stands like that, and eats if there's a command.
    Moves(u32, StanceMode, Option<Command>),
    Vital(CurVitalId, u32),
    Hears(u32, Sound),
    Item(Told),
}
use Seen::*;

const PEACE: StanceMode = StanceMode::NonCombat;
const FISTS: StanceMode = StanceMode::HandCombat;

fn seen(received: &[Received]) -> Vec<Seen> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |other: S2CMessage| *opcode == other as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            assert!(data.state.commands.is_empty());
            return Moves(event.object_id.0, data.stance, data.state.forward_command);
        }
        if is(S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel) {
            let update: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
            return Vital(update.key, update.value);
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let sound: EffectsSoundEvent = read(payload);
            assert_eq!(sound.volume, 1.0);
            return Hears(sound.object_id.0, sound.sound_type);
        }
        Item(told(std::slice::from_ref(message)).remove(0))
    };
    received.iter().map(one).collect()
}

fn text(text: &str) -> Seen {
    Item(Told::Text(text.into()))
}

fn done(reason: WeenieError) -> Seen {
    Item(Told::Used(reason))
}

fn use_item(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    action(GameAction::CombatChangeCombatMode, &[mode.bits()])
}

async fn table() -> Test {
    Test::with_npcs(Vec::<NpcRecord>::new()).await
}

impl Player {
    /// How long it takes until something happens, in milliseconds.
    fn sleeps(&self) -> Option<u64> {
        let time = self.conn.wakes_in()?;
        Some((time.as_secs_f64() * 1000.0).round() as u64)
    }
}

impl Test {
    async fn set_vitals(&self, vitals: [u32; 3]) {
        let played = Played {
            vitals: Some(vitals),
            ..Played::default()
        };
        let id = self.ari;
        self.store.inner.save_played(id, played).await.unwrap();
    }

    async fn vitals(&self) -> [u32; 3] {
        let nothing = Played::default();
        let played = self.store.inner.save_played(self.ari, nothing).await;
        played.unwrap().vitals.unwrap()
    }

    /// Ari's client has loaded the world.
    async fn sit_down(&self) -> Player {
        let mut ari = self.play().await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        ari.send(action(loaded, &[])).await;
        ari.pushed();
        ari
    }
}

#[tokio::test]
async fn an_apple_gives_stamina_and_is_used_up() {
    let test = table().await;
    let apples = test.give(APPLE, 2).await;
    test.set_vitals([55, 10, 60]).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;

    let started = ari.send(use_item(apples)).await;
    assert_eq!(seen(&started), [Moves(me, PEACE, Some(Command::Eat))]);
    assert_eq!(ari.sleeps(), Some(760));
    assert_eq!(test.vitals().await, [55, 10, 60]);

    let eaten = ari.wake().await;
    assert_eq!(
        seen(&eaten),
        [
            Moves(me, PEACE, None),
            Vital(CurVitalId::CurrentStamina, 14),
            Item(Told::Burden(50)),
            Item(Told::Size(apples, 1, 7)),
            text("The Apple restores 4 points of your stamina."),
            Hears(me, Sound::Eat1),
        ]
    );
    // Both are stored at once.
    assert_eq!(test.has().await, [(apples, 1, 0)]);
    assert_eq!(test.vitals().await, [55, 14, 60]);

    assert_eq!(ari.sleeps(), Some(750));
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
    assert_eq!(ari.sleeps(), None);

    // The last one
    ari.send(use_item(apples)).await;
    assert_eq!(
        seen(&ari.wake().await),
        [
            Moves(me, PEACE, None),
            Vital(CurVitalId::CurrentStamina, 18),
            Item(Told::Burden(0)),
            text("The Apple restores 4 points of your stamina."),
            Hears(me, Sound::Eat1),
            Item(Told::Gone(apples)),
        ]
    );
    assert_eq!(test.has().await, []);
}

#[tokio::test]
async fn each_kind_restores_what_it_did_in_retail() {
    let health = |value| Vital(CurVitalId::CurrentHealth, value);
    let stamina = |value| Vital(CurVitalId::CurrentStamina, value);
    let mana = |value| Vital(CurVitalId::CurrentMana, value);
    let (eats, drinks) = (Sound::Eat1, Sound::Drink1);
    for (class, name, vital, what, sound) in [
        (
            BREAD,
            "Bread",
            stamina(16),
            "6 points of your stamina",
            &eats,
        ),
        (
            WATER,
            "Water",
            stamina(14),
            "4 points of your stamina",
            &drinks,
        ),
        (
            APPLE_PIE,
            "Apple Pie",
            stamina(19),
            "9 points of your stamina",
            &eats,
        ),
        (
            POTION_OF_HEALING,
            "Potion of Healing",
            health(35),
            "25 points of your health",
            &drinks,
        ),
        (
            STAMINA_POTION,
            "Stamina Potion",
            stamina(35),
            "25 points of your stamina",
            &drinks,
        ),
        (
            MANA_POTION,
            "Mana Potion",
            mana(35),
            "25 points of your mana",
            &drinks,
        ),
    ] {
        let test = table().await;
        let item = test.give(class, 1).await;
        test.set_vitals([10; 3]).await;
        let mut ari = test.sit_down().await;
        // Retail had them eat drinks too.
        let started = seen(&ari.send(use_item(item)).await);
        assert_eq!(started, [Moves(test.ari, PEACE, Some(Command::Eat))]);
        let told = seen(&ari.wake().await);
        assert_eq!(told[1], vital, "{name}");
        assert_eq!(told[3], text(&format!("The {name} restores {what}.")));
        assert_eq!(told[4], Hears(test.ari, sound.clone()));
    }
}

/// As in retail: "The Egg restores 0 points of your stamina."
#[tokio::test]
async fn nobody_gets_more_than_they_can_have_but_it_is_still_used_up() {
    let test = table().await;
    let apples = test.give(APPLE, 2).await;
    test.set_vitals([55, 57, 60]).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;
    ari.send(use_item(apples)).await;
    let told = seen(&ari.wake().await);
    assert_eq!(told[1], Vital(CurVitalId::CurrentStamina, 60));
    assert_eq!(
        told[4],
        text("The Apple restores 3 points of your stamina.")
    );
    ari.wake().await;
    ari.send(use_item(apples)).await;
    assert_eq!(
        seen(&ari.wake().await),
        [
            Moves(me, PEACE, None),
            Item(Told::Burden(0)),
            text("The Apple restores 0 points of your stamina."),
            Hears(me, Sound::Eat1),
            Item(Told::Gone(apples)),
        ]
    );
}

#[tokio::test]
async fn others_near_see_and_hear_it() {
    let test = table().await;
    let apple = test.give(APPLE, 1).await;
    let me = test.ari;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.sit_down().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.pushed();
    ari.send(use_item(apple)).await;
    let eats = Moves(me, PEACE, Some(Command::Eat));
    assert_eq!(seen(&bob.pushed()), [eats]);
    ari.wake().await;
    let mut told = seen(&bob.pushed());
    told.sort_by_key(|it| matches!(it, Hears(..)));
    assert_eq!(told, [Moves(me, PEACE, None), Hears(me, Sound::Eat1)]);
}

/// Retail's characters put their hands down for it, and up again.
#[tokio::test]
async fn someone_ready_to_fight_is_again_after_eating() {
    let test = table().await;
    let apple = test.give(APPLE, 1).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let started = seen(&ari.send(use_item(apple)).await);
    assert_eq!(started, [Moves(me, PEACE, None)]);
    assert_eq!(ari.sleeps(), Some(580));
    let eats = Moves(me, PEACE, Some(Command::Eat));
    assert_eq!(seen(&ari.wake().await), [eats]);
    assert_eq!(ari.sleeps(), Some(760));
    assert_eq!(seen(&ari.wake().await)[0], Moves(me, PEACE, None));
    assert_eq!(ari.sleeps(), Some(750));
    assert_eq!(seen(&ari.wake().await), [Moves(me, FISTS, None)]);
    assert_eq!(ari.sleeps(), Some(590));
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
}

/// The client changes its mode itself, so the server has to go by the last one.
#[tokio::test]
async fn a_change_of_mode_while_eating_counts_after_it() {
    let test = table().await;
    let apples = test.give(APPLE, 2).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(use_item(apples)).await;
    let told = ari.send(change_mode(CombatMode::NON_COMBAT)).await;
    assert_eq!(seen(&told), []);
    ari.wake().await;
    ari.wake().await;
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);

    ari.send(use_item(apples)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.wake().await;
    assert_eq!(seen(&ari.wake().await), [Moves(me, FISTS, None)]);
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
}

#[tokio::test]
async fn nobody_does_two_things_at_once() {
    let test = table().await;
    let apples = test.give(APPLE, 2).await;
    let (flour, water) = (test.give(FLOUR, 1).await, test.give(WATER, 1).await);
    let before = test.has().await;
    let mut ari = test.sit_down().await;
    ari.send(use_item(apples)).await;
    let busy = [
        Item(Told::Mistake(WeenieError::YoureTooBusy)),
        done(WeenieError::None),
    ];
    let craft = action(GameAction::InventoryUseWithTargetEvent, &[flour, water]);
    assert_eq!(seen(&ari.send(use_item(water)).await), busy);
    let refused = [done(WeenieError::YoureTooBusy)];
    assert_eq!(seen(&ari.send(craft.clone()).await), refused);
    ari.wake().await;
    // It's not over yet.
    assert_eq!(seen(&ari.send(use_item(apples)).await), busy);
    ari.wake().await;
    let mut left = before;
    left[0].1 = 1;
    assert_eq!(test.has().await, left);

    ari.send(craft).await;
    assert_eq!(seen(&ari.send(use_item(apples)).await), busy);
    assert_eq!(test.has().await, left);
}

/// Whoever doesn't have it anymore by then gets nothing for it.
#[tokio::test]
async fn an_item_that_is_gone_does_nothing() {
    let test = table().await;
    let apple = test.give(APPLE, 1).await;
    test.set_vitals([55, 10, 60]).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;
    ari.send(use_item(apple)).await;
    ari.send(drop_item(apple)).await;
    ari.pushed();
    assert_eq!(seen(&ari.wake().await), [Moves(me, PEACE, None)]);
    assert_eq!(seen(&ari.wake().await), [done(WeenieError::None)]);
    assert_eq!(test.vitals().await, [55, 10, 60]);
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let test = table().await;
    let apples = test.give(APPLE, 2).await;
    test.set_vitals([55, 10, 60]).await;
    let me = test.ari;
    let mut ari = test.sit_down().await;
    ari.send(use_item(apples)).await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(seen(&ari.wake().await), [Moves(me, PEACE, None)]);
    let failed = done(WeenieError::ActionCancelled);
    assert_eq!(seen(&ari.wake().await), [failed]);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, [(apples, 2, 0)]);
    assert_eq!(test.vitals().await, [55, 10, 60]);

    // The world didn't change either.
    ari.send(use_item(apples)).await;
    let told = seen(&ari.wake().await);
    assert_eq!(told[1], Vital(CurVitalId::CurrentStamina, 14));
}

#[tokio::test]
async fn leaving_ends_the_meal_and_keeps_the_food() {
    let test = table().await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.sit_down().await;
    ari.send(use_item(apple)).await;
    ari.log_off().await;
    assert_eq!(test.has().await, [(apple, 1, 0)]);
}

/// Otherwise both would have it.
#[tokio::test]
async fn food_that_is_offered_in_a_trade_cannot_be_eaten() {
    let test = table().await;
    let apple = test.give(APPLE, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.sit_down().await;
    let mut bob = test.server.enter("bob", bo).await;
    let trade = action(GameAction::TradeOpenTradeNegotiations, &[test.ari]);
    bob.send(trade).await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[apple, 0]))
        .await;
    let refused = [done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(seen(&ari.send(use_item(apple)).await), refused);
    assert_eq!(ari.sleeps(), None);
}

/// Its rating of 5 leaves 25 / 1.05 points of health, rounded down. In the captures, stamina potions
/// still gave everything.
#[tokio::test]
async fn a_festering_curse_makes_potions_of_health_weaker() {
    for (class, name, vital, index, points) in [
        (POTION_OF_HEALING, "Potion of Healing", "health", 0, 23),
        (STAMINA_POTION, "Stamina Potion", "stamina", 1, 25),
        (MANA_POTION, "Mana Potion", "mana", 2, 25),
    ] {
        let test = table().await;
        let item = test.give(class, 1).await;
        let mut stats = CharacterStats::new();
        stats = afflicted(stats, &[5371]);
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        test.set_vitals([10; 3]).await;
        let mut ari = test.sit_down().await;
        ari.send(use_item(item)).await;
        let told = seen(&ari.wake().await);
        let expected = text(&format!(
            "The {name} restores {points} points of your {vital}."
        ));
        assert!(told.contains(&expected), "{told:?}");
        // As much is stored.
        assert_eq!(test.vitals().await[index], 10 + points);
    }
}
