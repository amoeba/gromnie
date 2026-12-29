//! Integration tests for lockpicks, on doors and chests. The messages, their order and the
//! numbers are those of 833 uses in retail captures from January 2017, unless a test says
//! something else.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    Command, CurVitalId, GameAction, GameEvent, PropertyBool, PropertyInt, PropertyString,
    S2CMessage, SkillId, Sound, WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use common::examining::{event, examine};
use common::items::*;
use common::scripts::text;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Played, Store};

/// Plain and Excellent Lockpick
const PLAIN: u32 = 513;
const EXCELLENT: u32 = 514;
/// The locked door and the sarcophagus in the Holtburg Dungeon
const DOOR: u32 = 0x701F_6006;
const CHEST: u32 = 0x701F_609B;
const LOCKPICK: u32 = SkillId::Lockpick as u32;
/// No lock is so hard that anyone fails who has 4,000 of both attributes.
const PERFECT: Option<u32> = Some(4000);
const DONE: Told = Told::Used(WeenieError::None);

/// One of the temporary ones, this many meters north of where characters enter the world,
/// with a lock that's this hard to pick.
fn placed(id: u32, north: f32, resistance: Option<u32>) -> FixtureRecord {
    let mut fixture = temporary().into_iter().find(|it| it.id == id).unwrap();
    let [x, y, z] = SPAWN;
    (fixture.cell, fixture.x, fixture.y, fixture.z) = (SPAWN_CELL, x, y + north, z);
    // Its front is in the north.
    (fixture.qw, fixture.qz) = (1.0, 0.0);
    if let Some(resistance) = resistance {
        match &mut fixture.chest {
            Some(chest) => chest.resistance = resistance,
            None => fixture.resistance = resistance,
        }
    }
    fixture
}

/// Ari's in front of the door, and whoever is 1.5 m further north is behind it.
const IN_FRONT: f32 = -0.8;

impl Test {
    /// Ari has a lockpick, and this much of both attributes that count for the skill if they
    /// trained it.
    async fn burglary(fixture: FixtureRecord, class: u32, level: Option<u32>) -> (Self, u32) {
        let test = Self::with_store(MemoryStore::new().with_fixtures(vec![fixture])).await;
        test.train(test.ari, level).await;
        let pick = test.give(class, 1).await;
        (test, pick)
    }

    async fn train(&self, id: u32, level: Option<u32>) {
        let mut stats = CharacterStats::new();
        if let Some(level) = level {
            let skill = skills::info(LOCKPICK).unwrap();
            stats.train_skill(skill, skill.training_cost, 1).unwrap();
            for attribute in &mut stats.attributes[3..5] {
                attribute.innate = level;
            }
        }
        self.store.inner.save_stats(id, &stats).await.unwrap();
        self.rest(id, 60).await;
    }

    async fn rest(&self, id: u32, stamina: u32) {
        let played = Played {
            vitals: Some([5, stamina, 60]),
            ..Played::default()
        };
        self.store.inner.save_played(id, played).await.unwrap();
    }

    async fn stamina(&self) -> u32 {
        let played = self.store.inner.save_played(self.ari, Played::default());
        played.await.unwrap().vitals.unwrap()[1]
    }

    /// How often each of Ari's items can still be used.
    async fn uses(&self) -> Vec<Option<u16>> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        items.iter().map(|item| item.uses).collect()
    }

    /// Bo, who comes into the world next to Ari.
    async fn bo(&self) -> Player {
        let bo = self.server.add("bob", "Bo").await;
        let mut bo = self.server.enter("bob", bo).await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        bo.send(action(loaded, &[])).await;
        bo.pushed();
        bo
    }
}

fn pick_on(pick: u32, on: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[pick, on])
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// Without what the character learns from it.
async fn does(player: &mut Player, message: Vec<u8>) -> Vec<Told> {
    told(&without_practice(&player.send(message).await))
}

fn stamina(points: u32) -> Told {
    Told::Vital(CurVitalId::CurrentStamina, points)
}

/// What everyone near is told about a fixture.
fn about(received: &[Received], id: u32) -> Vec<Told> {
    let kinds = [
        S2CMessage::QualitiesUpdateBool,
        S2CMessage::MovementSetObjectMovement,
        S2CMessage::EffectsSoundEvent,
    ];
    let is_wanted = |it: &&Received| {
        let is_known = kinds.iter().any(|kind| kind.clone() as u32 == it.0);
        is_known && it.1.windows(4).any(|part| part == id.to_le_bytes())
    };
    told(
        &received
            .iter()
            .filter(is_wanted)
            .cloned()
            .collect::<Vec<_>>(),
    )
}

fn door_is_locked() -> [Told; 3] {
    [
        DONE,
        Told::Status("The door is locked!".into()),
        Told::Hears(DOOR, Sound::OpenFailDueToLock),
    ]
}

#[tokio::test]
async fn a_lockpick_unlocks_a_door() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let mut bo = test.bo().await;
    ari.pushed();
    assert_eq!(does(&mut ari, use_it(DOOR)).await, door_is_locked());
    let hears = [Told::Hears(DOOR, Sound::OpenFailDueToLock)];
    assert_eq!(about(&bo.pushed(), DOOR), hears);

    assert_eq!(
        does(&mut ari, pick_on(pick, DOOR)).await,
        [
            stamina(58),
            text(
                "You have successfully picked the lock!  It is now unlocked.\n Your lockpicks have 19 uses left."
            ),
            DONE,
            Told::Uses(pick, 19),
            Told::Locked(DOOR, false),
            Told::Hears(test.ari, Sound::Lockpicking),
        ]
    );
    assert_eq!(
        (test.uses().await, test.stamina().await),
        (vec![Some(19)], 58)
    );
    let seen = bo.pushed();
    assert_eq!(about(&seen, DOOR), [Told::Locked(DOOR, false)]);
    let hears = [Told::Hears(test.ari, Sound::Lockpicking)];
    assert_eq!(about(&seen, test.ari), hears);

    let opens = [Told::Moves(DOOR, Command::On), DONE];
    assert_eq!(does(&mut ari, use_it(DOOR)).await, opens);
}

#[tokio::test]
async fn failing_also_costs_a_use_and_stamina() {
    let door = placed(DOOR, IN_FRONT, Some(5000));
    let (test, pick) = Test::burglary(door, PLAIN, Some(10)).await;
    let mut ari = test.play().await;
    let mut bo = test.bo().await;
    ari.pushed();
    let experience = test.store.inner.get_stats(test.ari).await.unwrap();
    assert_eq!(
        does(&mut ari, pick_on(pick, DOOR)).await,
        [
            stamina(58),
            text(
                "You have failed to pick the lock.  It is still locked.  Your lockpicks have 19 uses left."
            ),
            DONE,
            Told::Uses(pick, 19),
            Told::Hears(DOOR, Sound::PicklockFail),
        ]
    );
    let hears = [Told::Hears(DOOR, Sound::PicklockFail)];
    assert_eq!(about(&bo.pushed(), DOOR), hears);
    assert_eq!(test.stamina().await, 58);
    // Nobody learns from it.
    let after = test.store.inner.get_stats(test.ari).await.unwrap();
    let total = |stats: Option<CharacterStats>| stats.unwrap().total_experience;
    assert_eq!(total(after), total(experience));

    for left in (2..19).rev() {
        does(&mut ari, pick_on(pick, DOOR)).await;
        assert_eq!(test.uses().await, [Some(left)]);
    }
    let told = does(&mut ari, pick_on(pick, DOOR)).await;
    let one =
        "You have failed to pick the lock.  It is still locked.  Your lockpicks have 1 use left.";
    assert!(told.contains(&text(one)), "{told:?}");
    let told = does(&mut ari, pick_on(pick, DOOR)).await;
    let last = [
        text("You have failed to pick the lock.  It is still locked.  Your lockpicks are used up."),
        DONE,
        Told::Gone(pick),
        Told::Hears(DOOR, Sound::PicklockFail),
    ];
    assert!(told.ends_with(&last), "{told:?}");
    assert_eq!(test.uses().await, []);
}

/// Retail took 2, but nobody had less than 57 left. Here, it's no reason not to try.
#[tokio::test]
async fn whoever_is_exhausted_can_still_pick_locks() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    test.rest(test.ari, 1).await;
    let mut ari = test.play().await;
    let told = does(&mut ari, pick_on(pick, DOOR)).await;
    assert_eq!(told[0], stamina(0));
    assert!(told.contains(&Told::Locked(DOOR, false)), "{told:?}");
    assert_eq!(test.stamina().await, 0);
}

/// It's as much as the lock is hard to pick, and also comes from locking it.
#[tokio::test]
async fn players_learn_from_success() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let told = tell(&mut ari, pick_on(pick, DOOR)).await;
    assert_eq!(told[0], stamina(58));
    assert!(told.contains(&Told::Skill(LOCKPICK, 122, 122)), "{told:?}");
    let skill = told.iter().position(|it| matches!(it, Told::Skill(..)));
    let words = told.iter().position(|it| matches!(it, Told::Text(_)));
    assert!(skill < words, "{told:?}");
}

/// In ACE, that isn't possible.
#[tokio::test]
async fn a_lockpick_locks_what_is_not_locked() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    does(&mut ari, pick_on(pick, DOOR)).await;
    assert_eq!(
        does(&mut ari, pick_on(pick, DOOR)).await,
        [
            stamina(56),
            text(
                "You have successfully picked the lock!  It is now locked.\n Your lockpicks have 18 uses left."
            ),
            DONE,
            Told::Uses(pick, 18),
            Told::Locked(DOOR, true),
            Told::Hears(test.ari, Sound::Lockpicking),
        ]
    );
    assert_eq!(does(&mut ari, use_it(DOOR)).await, door_is_locked());
}

/// In ACE, nobody can try locks from 9999 on.
#[tokio::test]
async fn the_hardest_locks_only_use_up_lockpicks() {
    let chest = placed(CHEST, 0.5, Some(9999));
    let (test, pick) = Test::burglary(chest, EXCELLENT, Some(100)).await;
    let mut ari = test.play().await;
    let told = does(&mut ari, pick_on(pick, CHEST)).await;
    assert!(told.contains(&Told::Uses(pick, 34)), "{told:?}");
    assert!(told.contains(&Told::Hears(CHEST, Sound::PicklockFail)));
}

/// It isn't locked on the inside, so nobody is caught there.
#[tokio::test]
async fn a_locked_door_opens_from_behind() {
    let (test, pick) = Test::burglary(placed(DOOR, 0.8, None), PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let opens = [Told::Moves(DOOR, Command::On), DONE];
    assert_eq!(does(&mut ari, use_it(DOOR)).await, opens);
    let open = [Told::Used(WeenieError::YouCannotLockWhatIsOpen)];
    assert_eq!(does(&mut ari, pick_on(pick, DOOR)).await, open);
    let closes = [Told::Moves(DOOR, Command::Off), DONE];
    assert_eq!(does(&mut ari, use_it(DOOR)).await, closes);
    // It's still locked for those in front, even while it's open. That's from ACE.
    let received = ari.send(use_it(DOOR)).await;
    assert_eq!(about(&received, DOOR), [Told::Moves(DOOR, Command::On)]);
    let [x, y, z] = SPAWN;
    test.server.wait(3);
    ari.send(stand_at(1, [x, y + 1.6, z])).await;
    assert_eq!(does(&mut ari, use_it(DOOR)).await, door_is_locked());
}

#[tokio::test]
async fn a_door_closes_and_locks_after_a_while() {
    let (test, pick) = Test::burglary(placed(DOOR, IN_FRONT, None), PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let waits = |ari: &mut Player, seconds| {
        test.server.wait(seconds);
        test.server.world.expire(test.server.now());
        about(&ari.pushed(), DOOR)
    };
    // As long as nobody uses it, it stays unlocked.
    does(&mut ari, pick_on(pick, DOOR)).await;
    assert_eq!(waits(&mut ari, 1000), []);
    does(&mut ari, use_it(DOOR)).await;
    assert_eq!(waits(&mut ari, 299), []);
    let locks = Told::Locked(DOOR, true);
    let both = [Told::Moves(DOOR, Command::Off), locks.clone()];
    assert_eq!(waits(&mut ari, 1), both);
    // The same for one that somebody closed.
    does(&mut ari, pick_on(pick, DOOR)).await;
    does(&mut ari, use_it(DOOR)).await;
    assert_eq!(waits(&mut ari, 100), []);
    does(&mut ari, use_it(DOOR)).await;
    assert_eq!(waits(&mut ari, 299), []);
    assert_eq!(waits(&mut ari, 1), [locks]);
    assert_eq!(does(&mut ari, use_it(DOOR)).await, door_is_locked());
    // Picking its lock doesn't change when. That's from ACE, as the captures don't show it.
    for message in [pick_on(pick, DOOR), use_it(DOOR), use_it(DOOR)] {
        does(&mut ari, message).await;
    }
    assert_eq!(waits(&mut ari, 100), []);
    for _ in 0..2 {
        does(&mut ari, pick_on(pick, DOOR)).await;
    }
    assert_eq!(waits(&mut ari, 199), []);
    assert_eq!(waits(&mut ari, 1), [Told::Locked(DOOR, true)]);
}

/// That's possible once the store took a minute. The use of the lockpick is stored after all.
#[tokio::test]
async fn a_lock_stays_picked_if_another_connection_takes_over() {
    let mut has_paid = false;
    for uses in 0.. {
        let door = placed(DOOR, IN_FRONT, None);
        let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
        let mut old = test.play().await;
        let mut new = test.server.log_in("alice").await;
        let picking = old.send(pick_on(pick, DOOR));
        let Ok(picking) = test.store.pause_after(uses, picking) else {
            assert!(has_paid, "nothing was paid after {uses} uses");
            return;
        };
        test.server.wait(60);
        let (_, received, has_waited) = interrupt(picking, new.enter(test.ari)).await;
        assert!(entered(&received) && !has_waited);
        let loaded = GameAction::CharacterLoginCompleteNotification;
        new.send(action(loaded, &[])).await;
        new.pushed();
        let told = does(&mut new, use_it(DOOR)).await;
        let is_locked = told == door_is_locked();
        let paid = test.uses().await == [Some(19)];
        assert_eq!(paid, !is_locked, "after {uses} uses: {told:?}");
        has_paid |= paid;
    }
}

#[tokio::test]
async fn a_lockpick_opens_a_chest_once() {
    let chest = placed(CHEST, 0.5, None);
    let (test, pick) = Test::burglary(chest, EXCELLENT, PERFECT).await;
    let mut ari = test.play().await;
    let mut bo = test.bo().await;
    let locked = [
        Told::Status("The Sarcophagus is locked!".into()),
        Told::Hears(CHEST, Sound::OpenFailDueToLock),
        DONE,
    ];
    ari.pushed();
    assert_eq!(does(&mut ari, use_it(CHEST)).await, locked);
    let hears = [Told::Hears(CHEST, Sound::OpenFailDueToLock)];
    assert_eq!(about(&bo.pushed(), CHEST), hears);
    let told = does(&mut ari, pick_on(pick, CHEST)).await;
    let end = [
        DONE,
        Told::Uses(pick, 34),
        Told::Locked(CHEST, false),
        Told::Hears(test.ari, Sound::Lockpicking),
    ];
    assert!(told.ends_with(&end), "{told:?}");
    // For a moment, it's only for whoever picked it.
    let used = Told::Status("The Sarcophagus is already in use by someone else!".into());
    assert_eq!(does(&mut bo, use_it(CHEST)).await, [used, DONE]);
    let told = does(&mut ari, use_it(CHEST)).await;
    assert!(matches!(told[0], Told::Holds(CHEST, _)), "{told:?}");
    let items = test.store.inner.list_items(CHEST).await.unwrap();
    let items: Vec<_> = items.iter().map(|it| (it.class, it.amount)).collect();
    assert_eq!(items, [(PYREAL, 19), (2596, 1)]);
    let open = [Told::Used(WeenieError::YouCannotLockWhatIsOpen)];
    assert_eq!(does(&mut ari, pick_on(pick, CHEST)).await, open);
    let closes = [
        Told::Closes(CHEST),
        Told::Locked(CHEST, true),
        Told::Moves(CHEST, Command::Off),
        DONE,
    ];
    assert_eq!(does(&mut ari, use_it(CHEST)).await, closes);
    assert_eq!(does(&mut ari, use_it(CHEST)).await, locked);
}

/// These three are in the captures. Nothing is used up.
#[tokio::test]
async fn some_things_cannot_be_picked() {
    let plain = FixtureRecord {
        resistance: 0,
        ..placed(DOOR, IN_FRONT, None)
    };
    let (test, pick) = Test::burglary(plain, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let no_lock = [Told::Used(WeenieError::YouCannotLockOrUnlockThat)];
    for target in [DOOR, CHEST, test.ari, pick] {
        let told = does(&mut ari, pick_on(pick, target)).await;
        assert_eq!(told, no_lock, "0x{target:08X}");
    }
    assert_eq!(test.uses().await, [None]);

    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, None).await;
    let mut ari = test.play().await;
    let untrained = [Told::Used(WeenieError::YouArentTrainedInLockpicking)];
    assert_eq!(does(&mut ari, pick_on(pick, DOOR)).await, untrained);
    assert_eq!(test.uses().await, [None]);
}

/// Neither does it open with a lockpick that someone else has.
#[tokio::test]
async fn nothing_is_lost_if_the_store_fails() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let failed = [Told::Used(WeenieError::ActionCancelled)];
    assert_eq!(does(&mut ari, pick_on(pick, DOOR)).await, failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!((test.uses().await, test.stamina().await), (vec![None], 60));
    let mut bo = test.bo().await;
    ari.pushed();
    let told = does(&mut bo, pick_on(pick, DOOR)).await;
    assert!(!told.contains(&Told::Locked(DOOR, false)), "{told:?}");
    assert_eq!(does(&mut ari, use_it(DOOR)).await, door_is_locked());
}

#[tokio::test]
async fn players_walk_up_to_the_lock() {
    let door = placed(DOOR, -5.0, None);
    let (test, pick) = Test::burglary(door, PLAIN, PERFECT).await;
    let mut ari = test.play().await;
    let received = ari.send(pick_on(pick, DOOR)).await;
    assert!(opcodes(&received).contains(&MOTION));
    assert_eq!(test.uses().await, [None]);
    let [x, y, z] = SPAWN;
    let received = ari.send(stand_at(1, [x, y - 4.0, z])).await;
    assert_eq!(about(&received, DOOR), [Told::Locked(DOOR, false)]);
    assert_eq!(test.uses().await, [Some(19)]);
}

/// The client tells how hard a lock looks by these numbers.
#[tokio::test]
async fn examining_a_lock_shows_how_hard_it_is() {
    // A third of both attributes together: a skill of 67
    for (level, percent) in [(Some(100), 16), (None, 2), (PERFECT, 100)] {
        let door = placed(DOOR, IN_FRONT, None);
        let (test, pick) = Test::burglary(door, PLAIN, level).await;
        let mut ari = test.play().await;
        let look = async |ari: &mut Player, id| -> ItemSetAppraiseInfo {
            let received = ari.send(action(GameAction::ItemAppraise, &[id])).await;
            read(event(&received, GameEvent::ItemSetAppraiseInfo))
        };
        let check = |info: ItemSetAppraiseInfo, is_open, is_locked, usage: &str| {
            assert_eq!((info.flags, info.success), (0x0B, true));
            let ints = [
                (PropertyInt::Value, 0),
                (PropertyInt::ResistLockpick, 122),
                (PropertyInt::AppraisalLockpickSuccessPercent, percent),
            ];
            let bools = [
                (PropertyBool::Open, is_open),
                (PropertyBool::Locked, is_locked),
            ];
            let strings = [(PropertyString::Use, usage.to_string())];
            assert_eq!(info.int_properties.unwrap().table, ints.into());
            assert_eq!(info.bool_properties.unwrap().table, bools.into());
            assert_eq!(info.string_properties.unwrap().table, strings.into());
        };
        let info = look(&mut ari, DOOR).await;
        check(info, false, true, "Use this item to open it.");
        if level == PERFECT {
            does(&mut ari, pick_on(pick, DOOR)).await;
            let info = look(&mut ari, DOOR).await;
            check(info, false, false, "Use this item to open it.");
            does(&mut ari, use_it(DOOR)).await;
            let info = look(&mut ari, DOOR).await;
            check(info, true, false, "Use this item to close it.");
        }
    }
}

#[tokio::test]
async fn examining_a_chest_shows_how_hard_its_lock_is() {
    let chest = placed(CHEST, 0.5, None);
    let (test, _) = Test::burglary(chest, PLAIN, Some(10)).await;
    let mut ari = test.play().await;
    let seen = examine(&mut ari, CHEST).await;
    let of = |key: PropertyInt| seen.ints.get(&(key as u32)).copied();
    assert_eq!(of(PropertyInt::ResistLockpick), Some(20));
    // A skill of 7
    let percent = of(PropertyInt::AppraisalLockpickSuccessPercent);
    assert_eq!(percent, Some(40));
}

#[tokio::test]
async fn examining_a_lockpick_shows_its_uses() {
    let door = placed(DOOR, IN_FRONT, None);
    let (test, pick) = Test::burglary(door, EXCELLENT, PERFECT).await;
    let mut ari = test.play().await;
    does(&mut ari, pick_on(pick, DOOR)).await;
    let seen = examine(&mut ari, pick).await;
    let expected = [
        (PropertyInt::Value, 728),
        (PropertyInt::EncumbranceVal, 50),
        (PropertyInt::MaxStructure, 35),
        (PropertyInt::Structure, 34),
        (PropertyInt::AppraisalLockpickSuccessPercent, 100),
    ];
    let expected = expected.map(|(key, value)| (key as u32, value));
    assert_eq!(seen.ints, expected.into());
    let usage = "Use this item on a locked door or chest to pick the lock.";
    let strings = [(PropertyString::Use as u32, usage.to_string())];
    assert_eq!(seen.strings, strings.into());
}
