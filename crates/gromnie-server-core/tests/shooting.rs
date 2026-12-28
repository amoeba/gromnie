//! Integration tests for shooting with a bow. The messages and their order are those that
//! retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, CurVitalId, DamageType, EquipMask, GameAction, GameEvent,
    ParentLocation, PhysicsState, Placement, SkillId, Sound, StanceMode, WeenieError,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleDefenderNotificationEvent, CombatHandleEvasionAttackerNotificationEvent,
    CommunicationTransientString, CommunicationWeenieError,
};
use asheron_rs::messages::s2c::{
    EffectsPlayScriptType, EffectsSoundEvent, InventoryPickupEvent, ItemCreateObject,
    ItemDeleteObject, ItemParentEvent, ItemServerSaysRemove, ItemUpdateStackSize,
    MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::types::{MovementData, ObjectId};
use common::allegiance::events;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const BOW: u32 = 12741;
const ARROW: u32 = 31717;
const CROSSBOW: u32 = 12749;
const QUARREL: u32 = 31716;
const ATLATL: u32 = 12746;
const DART: u32 = 31715;
const THROWING_DAGGER: u32 = 315;

/// Places in `CharacterStats::attributes`
const STRENGTH: usize = 0;
const COORDINATION: usize = 3;

/// ACE's `PlayScript.Launch`
const LAUNCH: i32 = 4;

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// This character starts to turn to something.
    Turns(u32, u32),
    /// It does this.
    Does(u32, Command),
    Stands(u32, StanceMode),
    /// It runs after someone.
    Runs(u32, u32),
    /// A shot after the first one begins.
    Began,
    Sound(u32, Sound, f32),
    /// An arrow flies.
    Flies(u32),
    Effect(u32, i32),
    /// Something isn't in the world anymore.
    Taken(u32),
    Gone(u32),
    /// So many are left of a stack.
    Left(u32, u32),
    UsedUp(u32),
    Nocked(u32),
    Hit(DamageType, u32),
    Missed,
    Stamina(u32),
    Status(String),
    Error(WeenieError),
    Done(u32),
}
use Seen::*;

fn seen(received: &[Received]) -> Vec<Seen> {
    received.iter().filter_map(one).collect()
}

fn one((opcode, payload): &Received) -> Option<Seen> {
    Some(match *opcode {
        0xF74C => {
            let motion: MovementSetObjectMovement = read(payload);
            let id = motion.object_id.0;
            match motion.movement_data {
                MovementData::Type6(data) => Runs(id, data.target.0),
                MovementData::Type0(data) => {
                    if !data.state.commands.is_empty() {
                        return None;
                    }
                    match data.state.forward_command {
                        Some(command) => Does(id, command),
                        None => Stands(id, data.stance),
                    }
                }
                MovementData::Type8(data) => {
                    assert_eq!(data.stance, StanceMode::BowCombat);
                    let how = data.turn_to_params;
                    assert_eq!((how.bitmember, how.animation_speed), (0x1F09_EE0F, 1.0));
                    Turns(id, data.target_id.0)
                }
                other => panic!("{other:?}"),
            }
        }
        0xF750 => {
            let sound: EffectsSoundEvent = read(payload);
            Sound(sound.object_id.0, sound.sound_type, sound.volume)
        }
        0xF745 => {
            let object: ItemCreateObject = read(payload);
            object.physics_description.velocity.as_ref()?;
            check_arrow(&object);
            Flies(object.object_id.0)
        }
        0xF755 => {
            let effect: EffectsPlayScriptType = read(payload);
            Effect(effect.object_id.0, effect.script_type)
        }
        0xF74A => Taken(read::<InventoryPickupEvent>(payload).object_id.0),
        0xF747 => Gone(read::<ItemDeleteObject>(payload).object_id.0),
        0x0197 => {
            let stack: ItemUpdateStackSize = read(payload);
            Left(stack.object_id.0, stack.amount)
        }
        0x0024 => UsedUp(read::<ItemServerSaysRemove>(payload).object_id.0),
        0xF749 => Nocked(read::<ItemParentEvent>(payload).child_id.0),
        0x02E9 => {
            let vital: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
            if vital.key != CurVitalId::CurrentStamina {
                return None;
            }
            Stamina(vital.value)
        }
        GAME_EVENT => return event(payload),
        _ => return None,
    })
}

fn event(payload: &[u8]) -> Option<Seen> {
    let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    let payload = &payload[12..];
    let is = |other: GameEvent| event == other as u32;
    Some(if is(GameEvent::CombatHandleCommenceAttackEvent) {
        Began
    } else if is(GameEvent::CombatHandleAttackerNotificationEvent) {
        let hit: CombatHandleAttackerNotificationEvent = read(payload);
        assert!(["Drudge Skulker", "Bo"].contains(&&*hit.defender_name));
        Hit(hit.type_, hit.damage)
    } else if is(GameEvent::CombatHandleEvasionAttackerNotificationEvent) {
        read::<CombatHandleEvasionAttackerNotificationEvent>(payload);
        Missed
    } else if is(GameEvent::CommunicationTransientString) {
        Status(read::<CommunicationTransientString>(payload).message)
    } else if is(GameEvent::CommunicationWeenieError) {
        Error(read::<CommunicationWeenieError>(payload).type_)
    } else if is(GameEvent::CombatHandleAttackDoneEvent) {
        Done(read::<CombatHandleAttackDoneEvent>(payload).number)
    } else {
        return None;
    })
}

/// Everything but the numbers of the flight is what retail sent for such an arrow. All 237
/// Throwing Daggers in flight spun twice a second.
fn check_arrow(object: &ItemCreateObject) {
    let body = &object.physics_description;
    let about = &object.weenie_description;
    if about.name == "Throwing Dagger" {
        assert_eq!((body.flags, body.state.bits()), (0x0002_9B15, 0x0002_0648));
        let spin = body.omega.as_ref().unwrap();
        assert!((spin.x - 12.566).abs() < 0.001 && (spin.y, spin.z) == (0.0, 0.0));
        assert_eq!(body.animation_frame, Some(Placement::MissileFlight as u32));
        assert_eq!((body.friction, body.elasticity), (Some(1.0), Some(0.0)));
        assert_eq!(about.stack_size, Some(1));
        assert_eq!(about.valid_slots, Some(EquipMask::MISSILE_WEAPON));
        return;
    }
    assert_eq!(body.flags, 0x0002_9B05);
    assert_eq!(body.state.bits(), 0x0002_0748);
    assert!(body.state.contains(PhysicsState::GRAVITY));
    assert_eq!(body.animation_frame, Some(Placement::MissileFlight as u32));
    assert_eq!((body.friction, body.elasticity), (Some(1.0), Some(0.0)));
    // Without the one for hooks in houses
    assert_eq!(about.header, 0x0021_3318);
    let names = ["Arrow", "Quarrel", "Atlatl Dart"];
    assert!(names.contains(&about.name.as_str()), "{}", about.name);
    assert_eq!(about.stack_size, Some(1));
    assert_eq!(about.container_id, None::<ObjectId>);
    assert_eq!(about.valid_slots, Some(EquipMask::AMMUNITION));
}

/// A drudge that stands this far north of where characters enter the world, who look that
/// way. Every arrow hits it. It doesn't fight back.
fn dummy(meters: f32) -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        cell: 0xA9B4_0019,
        x: SPAWN[0],
        y: SPAWN[1] + meters,
        z: SPAWN[2],
        home_radius: 0.0,
        qw: 1.0,
        qz: 0.0,
        health: 100_000,
        missile_defense: 0,
        attacks: Vec::new(),
        ..drudge
    }
}

/// Someone who's so good at it that no arrow misses a dummy.
fn marksman() -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.attributes[3].innate = 4000; // Coordination
    let bows = skills::info(SkillId::MissleWeapons as u32).unwrap();
    stats.train_skill(bows, bows.training_cost, 1).unwrap();
    stats
}

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    action(GameAction::CombatChangeCombatMode, &[mode.bits()])
}

fn shoot(target: u32, accuracy: f32) -> Vec<u8> {
    let height = AttackHeight::Medium as u32;
    action(
        GameAction::CombatTargetedMissileAttack,
        &[target, height, accuracy.to_bits()],
    )
}

/// Ari with a bow in the hand and an arrow on it.
struct Archer {
    test: Test,
    ari: Player,
    me: u32,
    arrows: u32,
}

impl Archer {
    async fn new(monsters: &[MonsterRecord], arrows: u32) -> Self {
        Self::with_stats(&marksman(), monsters, arrows).await
    }

    async fn with_stats(stats: &CharacterStats, monsters: &[MonsterRecord], arrows: u32) -> Self {
        Self::armed(stats, monsters, BOW, (ARROW, arrows)).await
    }

    async fn armed(
        stats: &CharacterStats,
        monsters: &[MonsterRecord],
        weapon: u32,
        (ammunition, amount): (u32, u32),
    ) -> Self {
        let store = MemoryStore::new().with_monsters(monsters.to_vec());
        let test = Test::with_store(store).await;
        let me = test.ari;
        let saved = test.store.inner.save_stats(me, stats).await;
        saved.unwrap();
        let bow = test.give(weapon, 1).await;
        let arrows = test.give(ammunition, amount).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        // New characters don't look exactly north.
        ari.send(stand_at(1, SPAWN)).await;
        ari.send(wear(bow, EquipMask::MISSILE_WEAPON)).await;
        ari.send(wear(arrows, EquipMask::AMMUNITION)).await;
        ari.send(change_mode(CombatMode::MISSLE)).await;
        let mut archer = Self {
            test,
            ari,
            me,
            arrows,
        };
        let ready = archer.pass(2.0).await;
        assert!(ready.contains(&Nocked(arrows)), "{ready:?}");
        archer
    }

    /// Ari with this many daggers to throw. They're in the hand from the start.
    async fn thrower(monsters: &[MonsterRecord], daggers: u32, has_shield: bool) -> Self {
        let store = MemoryStore::new().with_monsters(monsters.to_vec());
        let test = Test::with_store(store).await;
        let me = test.ari;
        let saved = test.store.inner.save_stats(me, &marksman()).await;
        saved.unwrap();
        let arrows = test.give(THROWING_DAGGER, daggers).await;
        let shield = test.give(BUCKLER, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(stand_at(1, SPAWN)).await;
        ari.send(wear(arrows, EquipMask::MISSILE_WEAPON)).await;
        if has_shield {
            ari.send(wear(shield, EquipMask::SHIELD)).await;
        }
        let mut archer = Self {
            test,
            ari,
            me,
            arrows,
        };
        let stance = if has_shield {
            StanceMode::ThrownShieldCombat
        } else {
            StanceMode::ThrownWeaponCombat
        };
        let ready = archer.send(change_mode(CombatMode::MISSLE)).await;
        assert_eq!(ready, [Stands(me, stance)]);
        // Nothing to reload, and nothing changes in the hand.
        assert_eq!(archer.pass(2.0).await, []);
        archer
    }

    async fn send(&mut self, message: Vec<u8>) -> Vec<Seen> {
        let mut received = self.ari.send(message).await;
        received.extend(self.ari.pushed());
        seen(&received)
    }

    /// Let time pass in steps of 10 ms, as a host does.
    async fn pass(&mut self, seconds: f64) -> Vec<Seen> {
        let mut all = Vec::new();
        for _ in 0..(seconds * 100.0).round() as u32 {
            self.test.server.wait_millis(10);
            self.test.server.world.expire(self.test.server.now());
            all.extend(self.ari.pushed());
            if self.ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
                all.extend(self.ari.woken().await);
            }
        }
        // Without what regeneration does
        seen(&all)
    }

    /// Someone else enters the world at the same place.
    async fn enter(&mut self, account: &str, name: &str, stats: &CharacterStats) -> Player {
        let id = self.test.server.add(account, name).await;
        let saved = self.test.store.inner.save_stats(id, stats).await;
        saved.unwrap();
        let mut player = self.test.server.enter(account, id).await;
        player.send(loaded()).await;
        player.pushed();
        self.ari.pushed();
        player
    }

    async fn arrows_left(&self) -> u32 {
        let has = self.test.has().await;
        let left = has.iter().find(|(id, ..)| *id == self.arrows);
        left.map_or(0, |(_, amount, _)| *amount)
    }
}

/// The parts of a shot come at the times and in the order of the captures.
#[tokio::test]
async fn an_archer_hits_a_monster() {
    let dummy = dummy(15.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 250).await;
    let (me, arrows) = (archer.me, archer.arrows);

    // They face it already, but the arrow falls on its way.
    let aims = archer.send(shoot(dummy.id, 0.0)).await;
    assert_eq!(aims[0], Does(me, Command::AimHigh15));
    assert!(matches!(aims[1..], [Stamina(_)]), "{aims:?}");

    assert_eq!(archer.pass(0.09).await, []);
    let shot = archer.pass(0.02).await;
    let Some(Flies(arrow)) = shot.iter().find(|it| matches!(it, Flies(_))) else {
        panic!("{shot:?}");
    };
    let arrow = *arrow;
    let expected = [
        Does(me, Command::Reload),
        Sound(me, Sound::BowRelease, 1.0),
        Flies(arrow),
        Effect(arrow, LAUNCH),
        Taken(arrows),
        Left(arrows, 249),
    ];
    assert_eq!(shot, expected);
    assert_eq!(archer.arrows_left().await, 249);

    // It flies about 0.7 s, and the next one is ready before.
    let landed = archer.pass(1.0).await;
    let ready = [Stands(me, StanceMode::BowCombat), Nocked(arrows)];
    assert_eq!(landed[..2], ready);
    let [
        sound,
        Hit(DamageType::PIERCING, damage),
        struck,
        blood,
        gone,
    ] = &landed[2..]
    else {
        panic!("{landed:?}");
    };
    assert_eq!(*sound, Sound(arrow, Sound::Collision, 1.0));
    assert_eq!(*struck, Sound(dummy.id, Sound::HitFlesh1, 0.5));
    assert!(matches!(blood, Effect(id, _) if *id == dummy.id));
    assert!(*damage > 0);
    assert_eq!(*gone, Gone(arrow));

    let done = archer.pass(0.3).await;
    // They go on until they stop.
    assert_eq!(done[..2], [Done(0), Began]);
}

/// Like a bow, but the pause after the next quarrel is longer: 1.26 s and not 0.74.
#[tokio::test]
async fn a_crossbow_shoots_quarrels() {
    let dummy = dummy(15.0);
    let monsters = std::slice::from_ref(&dummy);
    let mut archer = Archer::armed(&marksman(), monsters, CROSSBOW, (QUARREL, 250)).await;
    let (me, quarrels) = (archer.me, archer.arrows);
    let aims = archer.send(shoot(dummy.id, 0.0)).await;
    assert_eq!(aims[0], Does(me, Command::AimHigh15));
    assert_eq!(archer.pass(0.09).await, []);
    let shot = archer.pass(0.02).await;
    let release = [
        Does(me, Command::Reload),
        Sound(me, Sound::CrossbowRelease, 1.0),
    ];
    assert_eq!(shot[..2], release);
    assert!(shot.contains(&Left(quarrels, 249)), "{shot:?}");

    // With quickness 10 and the crossbow's time of 70: 0.274 s at 0.689 times the speed
    let reloads = archer.pass(0.37).await;
    assert!(!reloads.contains(&Nocked(quarrels)), "{reloads:?}");
    let ready = archer.pass(0.04).await;
    let expected = [Stands(me, StanceMode::CrossbowCombat), Nocked(quarrels)];
    assert_eq!(ready[..2], expected);
    let landed = archer.pass(1.2).await;
    let hits = |it: &Seen| matches!(it, Hit(DamageType::PIERCING, _));
    assert!(landed.iter().any(hits), "{landed:?}");
    assert!(!landed.contains(&Done(0)), "{landed:?}");
    let done = archer.pass(0.1).await;
    assert!(done.contains(&Done(0)), "{done:?}");
}

/// Throwing a dart takes 0.4 s, however high it goes. In the captures, the motion of the
/// next one came then, and no sound.
#[tokio::test]
async fn an_atlatl_throws_darts() {
    let dummy = dummy(5.0);
    let monsters = std::slice::from_ref(&dummy);
    let mut archer = Archer::armed(&marksman(), monsters, ATLATL, (DART, 250)).await;
    let (me, darts) = (archer.me, archer.arrows);
    let aims = archer.send(shoot(dummy.id, 0.0)).await;
    assert_eq!(aims[0], Does(me, Command::AimLevel));
    assert_eq!(archer.pass(0.39).await, []);
    let shot = archer.pass(0.02).await;
    assert_eq!(shot[0], Does(me, Command::Reload));
    assert!(!shot.iter().any(|it| matches!(it, Sound(..))), "{shot:?}");
    assert!(shot.contains(&Left(darts, 249)), "{shot:?}");

    // With quickness 10 and the atlatl's time of 20: 0.667 s at 0.906 times the speed
    let reloads = archer.pass(0.7).await;
    assert!(!reloads.contains(&Nocked(darts)), "{reloads:?}");
    let hits = |it: &Seen| matches!(it, Hit(DamageType::PIERCING, _));
    assert!(reloads.iter().any(hits), "{reloads:?}");
    let ready = archer.pass(0.06).await;
    let expected = [Stands(me, StanceMode::AtlatlCombat), Nocked(darts)];
    assert_eq!(ready[..2], expected);
}

/// The stack is gone from the hand while the thrower takes the next one, as in the
/// captures.
#[tokio::test]
async fn throwing_a_dagger_uses_up_one_of_those_in_the_hand() {
    for has_shield in [false, true] {
        let dummy = dummy(5.0);
        let monsters = std::slice::from_ref(&dummy);
        let mut archer = Archer::thrower(monsters, 20, has_shield).await;
        let (me, daggers) = (archer.me, archer.arrows);
        let aims = archer.send(shoot(dummy.id, 0.0)).await;
        assert_eq!(aims[0], Does(me, Command::AimLevel));
        assert_eq!(archer.pass(0.39).await, []);
        let shot = archer.pass(0.02).await;
        assert_eq!(shot[0], Does(me, Command::Reload));
        assert!(shot.iter().any(|it| matches!(it, Flies(_))), "{shot:?}");
        assert!(!shot.iter().any(|it| matches!(it, Sound(..))), "{shot:?}");
        assert!(shot.contains(&Taken(daggers)), "{shot:?}");
        assert!(shot.contains(&Left(daggers, 19)), "{shot:?}");

        // With quickness 10 and the dagger's time of 10: 0.667 s at 0.97 times the speed
        let reloads = archer.pass(0.66).await;
        assert!(!reloads.contains(&Nocked(daggers)), "{reloads:?}");
        let hits = |it: &Seen| matches!(it, Hit(DamageType::PIERCING, _));
        assert!(reloads.iter().any(hits), "{reloads:?}");
        let ready = archer.pass(0.08).await;
        assert!(
            matches!(ready[..2], [Stands(..), Nocked(id)] if id == daggers),
            "{ready:?}"
        );
        let waits = archer.pass(0.9).await;
        assert!(!waits.contains(&Done(0)), "{waits:?}");
        let done = archer.pass(0.1).await;
        assert!(done.contains(&Done(0)), "{done:?}");
    }
}

#[tokio::test]
async fn everyone_near_sees_the_hand_of_a_thrower() {
    let dummy = dummy(5.0);
    let mut archer = Archer::thrower(std::slice::from_ref(&dummy), 20, false).await;
    let (me, daggers) = (archer.me, archer.arrows);
    let mut bo = archer.enter("bo", "Bo", &CharacterStats::new()).await;
    // Whether the daggers come into the hand, or leave it
    let changes = |received: &[Received]| -> Vec<bool> {
        let change = |(opcode, payload): &Received| match *opcode {
            CREATE_OBJECT => {
                let object: ItemCreateObject = read(payload);
                let body = object.physics_description;
                (object.object_id.0 == daggers).then(|| {
                    assert_eq!(body.parent_id, Some(ObjectId(me)));
                    assert_eq!(body.parent_location, Some(ParentLocation::RightHand));
                    true
                })
            }
            0xF74A => {
                (read::<InventoryPickupEvent>(payload).object_id.0 == daggers).then_some(false)
            }
            _ => None,
        };
        received.iter().filter_map(change).collect()
    };
    archer.send(shoot(dummy.id, 0.0)).await;
    archer.pass(0.39).await;
    assert_eq!(changes(&bo.pushed()), []);
    archer.pass(0.1).await;
    assert_eq!(changes(&bo.pushed()), [false]);
    archer.pass(0.5).await;
    assert_eq!(changes(&bo.pushed()), []);
    archer.pass(0.2).await;
    assert_eq!(changes(&bo.pushed()), [true]);
}

/// In the captures, 4 of 4 players heard so once they'd have had the next one in the hand.
#[tokio::test]
async fn throwing_the_last_dagger_ends_the_fight() {
    for has_shield in [false, true] {
        let dummy = dummy(5.0);
        let monsters = std::slice::from_ref(&dummy);
        let mut archer = Archer::thrower(monsters, 1, has_shield).await;
        let (me, dagger) = (archer.me, archer.arrows);
        archer.send(shoot(dummy.id, 0.0)).await;
        let shot = archer.pass(0.41).await;
        assert_eq!(shot[0], Does(me, Command::Reload));
        assert!(shot.contains(&UsedUp(dagger)), "{shot:?}");
        assert!(!shot.iter().any(|it| matches!(it, Stands(..))), "{shot:?}");
        assert_eq!(archer.arrows_left().await, 0);
        archer.pass(0.6).await;
        let end = archer.pass(0.15).await;
        let error = Error(WeenieError::YouAreOutOfAmmunition);
        assert!(end.contains(&error), "{end:?}");
        assert!(end.contains(&Stands(me, StanceMode::NonCombat)), "{end:?}");
        let rest = archer.pass(3.0).await;
        assert!(!rest.contains(&Began), "{rest:?}");
    }
}

/// Peace, while the next one isn't in the hand yet
#[tokio::test]
async fn a_thrower_who_stops_has_the_daggers_in_the_hand_again() {
    let dummy = dummy(5.0);
    let mut archer = Archer::thrower(std::slice::from_ref(&dummy), 20, false).await;
    let (me, daggers) = (archer.me, archer.arrows);
    archer.send(shoot(dummy.id, 0.0)).await;
    archer.pass(0.5).await;
    let peace = archer.send(change_mode(CombatMode::NON_COMBAT)).await;
    let expected = [Stands(me, StanceMode::NonCombat), Nocked(daggers)];
    let place = |it| peace.iter().position(|seen| *seen == it);
    assert!(expected.into_iter().map(place).is_sorted(), "{peace:?}");
    assert!(peace.contains(&Nocked(daggers)), "{peace:?}");
    // Otherwise, nothing changes in the hand.
    let calm = archer.pass(2.0).await;
    assert!(!calm.contains(&Nocked(daggers)), "{calm:?}");
    archer.send(change_mode(CombatMode::MISSLE)).await;
    archer.pass(1.0).await;
    let peace = archer.send(change_mode(CombatMode::NON_COMBAT)).await;
    assert_eq!(peace, [Stands(me, StanceMode::NonCombat)]);
}

/// The client would let them vanish from the ground otherwise.
#[tokio::test]
async fn a_thrower_can_drop_the_daggers_while_none_is_in_the_hand() {
    let dummy = dummy(5.0);
    let mut archer = Archer::thrower(std::slice::from_ref(&dummy), 20, false).await;
    let (me, daggers) = (archer.me, archer.arrows);
    archer.send(shoot(dummy.id, 0.0)).await;
    archer.pass(0.5).await;
    let dropped = archer.send(drop_item(daggers)).await;
    assert!(!dropped.contains(&Nocked(daggers)), "{dropped:?}");
    let rest = archer.pass(3.0).await;
    assert!(!rest.contains(&Nocked(daggers)), "{rest:?}");
    assert!(!rest.contains(&Taken(daggers)), "{rest:?}");
    assert!(!rest.contains(&Does(me, Command::AimLevel)), "{rest:?}");
}

/// As in ACE: coordination counts for quarrels, and strength for darts.
#[tokio::test]
async fn what_makes_a_missile_hurt_more_depends_on_the_weapon() {
    let dummy = dummy(5.0);
    // Only the attribute that counts makes it more than the 12 or 14 of the ammunition.
    for (weapon, ammunition, attribute, more) in [
        (CROSSBOW, QUARREL, COORDINATION, true),
        (CROSSBOW, QUARREL, STRENGTH, false),
        (ATLATL, DART, STRENGTH, true),
        (ATLATL, DART, COORDINATION, false),
    ] {
        let mut stats = CharacterStats::new();
        stats.attributes[attribute].innate = 1000;
        let missiles = skills::info(SkillId::MissleWeapons as u32).unwrap();
        stats
            .train_skill(missiles, missiles.training_cost, 1)
            .unwrap();
        let monsters = std::slice::from_ref(&dummy);
        let mut archer = Archer::armed(&stats, monsters, weapon, (ammunition, 250)).await;
        archer.send(shoot(dummy.id, 1.0)).await;
        let seen = archer.pass(30.0).await;
        let hits = seen.iter().filter_map(|it| match it {
            Hit(DamageType::PIERCING, damage) => Some(*damage),
            _ => None,
        });
        let hits: Vec<_> = hits.collect();
        assert!(!hits.is_empty(), "{weapon} {attribute}");
        // The least with it, before armor: 0.75 of 12 x 0.8 x 8.56. The most without it, a
        // critical hit, is twice as much as 14 x 0.8.
        let is_more = |damage: &u32| *damage > 28;
        assert!(
            hits.iter().all(|it| is_more(it) == more),
            "{weapon} {attribute}: {hits:?}"
        );
    }
}

/// It's at home 22 m away, where an arrow would fly for 1 s, and comes closer by 1 m/s.
#[tokio::test]
async fn an_arrow_hits_a_monster_where_it_has_run_to() {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    let runner = MonsterRecord {
        awareness: 24.0,
        home_radius: 24.0,
        run_speed: 0.5,
        attacks: drudge.attacks,
        ..dummy(22.0)
    };
    let mut archer = Archer::new(std::slice::from_ref(&runner), 250).await;
    archer.pass(10.0).await;
    let me = archer.me;
    let aims = archer.send(shoot(runner.id, 0.0)).await;
    assert!(matches!(aims[0], Does(id, _) if id == me), "{aims:?}");
    let shot = archer.pass(0.12).await;
    assert!(shot.iter().any(|it| matches!(it, Flies(_))), "{shot:?}");
    let landed = archer.pass(0.75).await;
    let hit = |it: &Seen| matches!(it, Hit(DamageType::PIERCING, _));
    assert!(landed.iter().any(hit), "{landed:?}");
}

#[tokio::test]
async fn an_archer_turns_first_and_goes_on_until_they_stop() {
    let behind = dummy(-5.0);
    let mut archer = Archer::new(std::slice::from_ref(&behind), 250).await;
    let me = archer.me;
    assert_eq!(
        archer.send(shoot(behind.id, 0.5)).await,
        [Turns(me, behind.id)]
    );
    // Half a turn takes 2.1 s.
    assert_eq!(archer.pass(2.0).await, []);
    let aims = archer.pass(0.12).await;
    assert!(aims.contains(&Does(me, Command::AimLevel)), "{aims:?}");

    // The next shot begins by itself, after the accuracy bar has filled again.
    let first = archer.pass(1.2).await;
    assert!(first.contains(&Done(0)), "{first:?}");
    assert!(!first.contains(&Began), "{first:?}");
    let second = archer.pass(0.6).await;
    let begins = [Began, Does(me, Command::AimLevel)];
    let begins = second.windows(2).any(|part| part == begins);
    assert!(begins, "{second:?}");
    archer
        .send(action(GameAction::CombatCancelAttack, &[]))
        .await;
    let rest = archer.pass(4.0).await;
    assert!(rest.contains(&Done(0)), "{rest:?}");
    assert!(!rest.contains(&Began), "{rest:?}");
    assert_eq!(archer.arrows_left().await, 248);
}

#[tokio::test]
async fn everyone_near_sees_a_shot() {
    let dummy = dummy(-5.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 250).await;
    let (me, arrows) = (archer.me, archer.arrows);
    let mut bo = archer.enter("bo", "Bo", &CharacterStats::new()).await;
    archer.send(shoot(dummy.id, 1.0)).await;
    let mut received = Vec::new();
    for _ in 0..40 {
        archer.pass(0.1).await;
        received.extend(bo.pushed());
    }
    let seen = seen(&received);
    let Some(Flies(arrow)) = seen.iter().find(|it| matches!(it, Flies(_))) else {
        panic!("{seen:?}");
    };
    let expected = [
        Turns(me, dummy.id),
        Does(me, Command::AimLevel),
        Sound(me, Sound::BowRelease, 1.0),
        Flies(*arrow),
        Effect(*arrow, LAUNCH),
        Does(me, Command::Reload),
        Taken(arrows),
        Sound(*arrow, Sound::Collision, 1.0),
        Sound(dummy.id, Sound::HitFlesh1, 0.5),
        Gone(*arrow),
        Stands(me, StanceMode::BowCombat),
    ];
    for expected in expected {
        assert!(seen.contains(&expected), "{expected:?}: {seen:?}");
    }
}

/// Whoever isn't a killer reads why not, and the arrow stays on the bow.
#[tokio::test]
async fn killers_can_shoot_each_other() {
    let mut archer = Archer::new(&[], 250).await;
    // One who survives a hit
    let mut stats = CharacterStats::new();
    stats.vitals[0].innate = 100_000;
    stats.vitals[0].current = 100_000;
    let mut bo = archer.enter("bo", "Bo", &stats).await;
    let target = archer.test.store.find("Bo").await;
    let refused = archer.send(shoot(target, 0.5)).await;
    assert_eq!(refused, [Done(WeenieError::ActionCancelled as u32)]);

    let lite = || action(GameAction::CharacterEnterPKLite, &[]);
    archer.send(change_mode(CombatMode::NON_COMBAT)).await;
    archer.send(lite()).await;
    bo.send(lite()).await;
    archer.pass(15.0).await;
    bo.woken().await;
    archer.send(change_mode(CombatMode::MISSLE)).await;
    archer.pass(1.5).await;
    bo.pushed();
    archer.send(shoot(target, 1.0)).await;
    archer.pass(8.0).await;
    let hurt = events(
        &bo.pushed(),
        GameEvent::CombatHandleDefenderNotificationEvent as u32,
    );
    let hurt: CombatHandleDefenderNotificationEvent = read(hurt.first().unwrap());
    assert_eq!(hurt.attacker_name, "Ari");
    assert_eq!(hurt.type_, DamageType::PIERCING);
    // Nobody gets away for a while after that.
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let told = seen(&bo.send(recall).await);
    let refused = [WeenieError::YouHaveBeenInPKBattleTooRecently];
    assert_eq!(told, refused.map(Error));
}

#[tokio::test]
async fn an_arrow_can_defeat_a_player_killer() {
    let mut stats = marksman();
    stats.is_player_killer = true;
    let mut archer = Archer::with_stats(&stats, &[], 250).await;
    stats.vitals[0].current = 1;
    let mut bo = archer.enter("bo", "Bo", &stats).await;
    let target = archer.test.store.find("Bo").await;
    archer.send(shoot(target, 1.0)).await;
    archer.pass(8.0).await;
    bo.pushed();
    bo.woken().await;
    let store = &archer.test.store.inner;
    let stats = store.get_stats(target).await.unwrap().unwrap();
    assert!(stats.respite_until.is_some());
    archer.ari.woken().await;
    let stats = store.get_stats(archer.me).await.unwrap().unwrap();
    assert!(stats.killed_at.is_some());
}

/// The shot is called off, but they still turn.
#[tokio::test]
async fn an_archer_who_stops_while_turning_keeps_the_arrow() {
    let behind = dummy(-5.0);
    let mut archer = Archer::new(std::slice::from_ref(&behind), 5).await;
    archer.send(shoot(behind.id, 0.0)).await;
    archer.pass(1.0).await;
    let stop = action(GameAction::CombatCancelAttack, &[]);
    assert_eq!(archer.send(stop).await, []);
    let cancelled = Done(WeenieError::ActionCancelled as u32);
    let rest = archer.pass(3.0).await;
    assert!(rest.contains(&cancelled), "{rest:?}");
    assert!(!rest.iter().any(|it| matches!(it, Does(..))), "{rest:?}");
    assert_eq!(archer.arrows_left().await, 5);
}

/// As in ACE.
#[tokio::test]
async fn whoever_shoots_the_last_arrow_stands_at_peace() {
    let dummy = dummy(5.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 1).await;
    archer.send(shoot(dummy.id, 0.0)).await;
    let rest = archer.pass(2.0).await;
    let text = Status("You are out of ammunition!".into());
    let expected = [
        text,
        UsedUp(archer.arrows),
        Stands(archer.me, StanceMode::NonCombat),
        Done(WeenieError::ActionCancelled as u32),
    ];
    for expected in expected {
        assert!(rest.contains(&expected), "{expected:?}: {rest:?}");
    }
    let hits = rest.iter().any(|it| matches!(it, Hit(..)));
    assert!(hits, "{rest:?}");
    assert_eq!(archer.arrows_left().await, 0);
}

/// The first is as in ACE. The bow's arrows get 51.7 m far.
#[tokio::test]
async fn arrows_only_get_so_far() {
    for (meters, is_possible) in [(53.0, false), (51.0, true)] {
        let far = dummy(meters);
        let mut archer = Archer::new(std::slice::from_ref(&far), 5).await;
        let told = archer.send(shoot(far.id, 0.0)).await;
        if is_possible {
            assert!(matches!(told[0], Does(..)), "{told:?}");
        } else {
            let refused = [Error(WeenieError::MissileOutOfRange), Done(0)];
            assert_eq!(told, refused);
        }
    }
}

#[tokio::test]
async fn an_arrow_can_miss() {
    let nimble = MonsterRecord {
        missile_defense: 100_000,
        ..dummy(10.0)
    };
    let mut archer = Archer::new(std::slice::from_ref(&nimble), 5).await;
    archer.send(shoot(nimble.id, 1.0)).await;
    let seen = archer.pass(2.5).await;
    assert!(seen.contains(&Missed), "{seen:?}");
}

/// Some monsters only fight those who attacked them. An arrow that misses is enough.
#[tokio::test]
async fn an_arrow_provokes_a_peaceful_monster() {
    let [drudge, ..] = temporary();
    let peaceful = MonsterRecord {
        missile_defense: 100_000,
        peaceful: 1,
        attacks: drudge.attacks,
        home_radius: 24.0,
        ..dummy(8.0)
    };
    let mut archer = Archer::new(std::slice::from_ref(&peaceful), 5).await;
    let fights = Stands(peaceful.id, StanceMode::HandCombat);
    let before = archer.pass(10.0).await;
    assert!(!before.contains(&fights), "{before:?}");
    archer.send(shoot(peaceful.id, 1.0)).await;
    let seen = archer.pass(4.0).await;
    let flies = seen.iter().position(|it| matches!(it, Flies(_)));
    let fights = seen.iter().position(|it| *it == fights);
    assert!(seen.contains(&Missed) && flies < fights, "{seen:?}");
}

/// It only notices players within 10 m by itself. It runs to whoever attacked it from further
/// away, but only within its circle of 24 m, even if nothing hit it.
#[tokio::test]
async fn a_monster_goes_after_whoever_shoots_at_it_from_afar() {
    let [drudge, ..] = temporary();
    for (away, comes) in [(20.0, true), (26.0, false)] {
        let skulker = MonsterRecord {
            missile_defense: 100_000,
            attacks: drudge.attacks.clone(),
            awareness: 10.0,
            home_radius: 24.0,
            ..dummy(away)
        };
        let id = skulker.id;
        let mut archer = Archer::new(&[skulker], 5).await;
        let roused = Stands(id, StanceMode::HandCombat);
        let before = archer.pass(10.0).await;
        assert!(!before.contains(&roused), "{before:?}");
        archer.send(shoot(id, 1.0)).await;
        let aimed = archer.pass(0.5).await;
        archer
            .send(action(GameAction::CombatCancelAttack, &[]))
            .await;
        let seen = [aimed, archer.pass(9.5).await].concat();
        assert!(seen.contains(&Missed), "{away}: {seen:?}");
        let flies = seen.iter().position(|it| matches!(it, Flies(_)));
        let fights = seen.iter().position(|it| *it == roused);
        assert_eq!(fights.is_some(), comes, "{away}: {seen:?}");
        assert!(!comes || flies < fights, "{seen:?}");
        assert_eq!(
            seen.contains(&Runs(id, archer.me)),
            comes,
            "{away}: {seen:?}"
        );
    }
}

/// An arrow from 20 m away wakes a drudge. That calls the other one of its kind within the 10 m
/// from which that one notices players. The rat isn't one, and the last drudge is only close to
/// the one that was called.
#[tokio::test]
async fn a_monster_that_is_shot_at_calls_others_of_its_kind() {
    let [drudge, rat, ..] = temporary();
    let first = dummy(20.0);
    let place = |number: u32, east: f32, north: f32, kind: u32| MonsterRecord {
        id: first.id + number,
        x: first.x + east,
        y: first.y + north,
        kind,
        missile_defense: 100_000,
        attacks: drudge.attacks.clone(),
        awareness: 10.0,
        home_radius: 24.0,
        ..first.clone()
    };
    let monsters = [
        place(0, 0.0, 0.0, drudge.kind),
        place(1, 6.0, -2.0, drudge.kind),
        place(2, -6.0, -2.0, rat.kind),
        place(3, 11.0, -2.0, drudge.kind),
    ];
    let mut archer = Archer::new(&monsters, 5).await;
    let me = archer.me;
    let runs = |seen: &[Seen]| {
        monsters
            .each_ref()
            .map(|it| seen.contains(&Runs(it.id, me)))
    };
    let before = archer.pass(5.0).await;
    assert_eq!(runs(&before), [false; 4], "{before:?}");
    archer.send(shoot(first.id, 1.0)).await;
    let aimed = archer.pass(0.5).await;
    archer
        .send(action(GameAction::CombatCancelAttack, &[]))
        .await;
    // They come within 10 m of the others only later.
    let seen = [aimed, archer.pass(3.5).await].concat();
    assert_eq!(runs(&seen), [true, true, false, false], "{seen:?}");
    let ready = |id| Stands(id, StanceMode::HandCombat);
    let ready = monsters
        .each_ref()
        .map(|it| seen.iter().position(|seen| *seen == ready(it.id)));
    assert!(ready[0] < ready[1], "{ready:?}");
}

/// The store doesn't take the arrow, so there's none to shoot.
#[tokio::test]
async fn no_arrow_flies_that_is_not_paid_for() {
    let dummy = dummy(10.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 5).await;
    archer.send(shoot(dummy.id, 0.0)).await;
    archer
        .test
        .store
        .failing_moves
        .store(true, Ordering::Relaxed);
    let seen = archer.pass(1.0).await;
    let flies = seen.iter().any(|it| matches!(it, Flies(_)));
    assert!(!flies, "{seen:?}");
    let cancelled = Done(WeenieError::ActionCancelled as u32);
    assert!(seen.contains(&cancelled), "{seen:?}");
}

/// Until a trade ends, everything has to stay as the other one saw it.
#[tokio::test]
async fn nobody_shoots_arrows_that_they_offer() {
    let dummy = dummy(5.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 5).await;
    let mut bo = archer.enter("bo", "Bo", &CharacterStats::new()).await;
    let bo_id = archer.test.store.find("Bo").await;
    let open = |with| action(GameAction::TradeOpenTradeNegotiations, &[with]);
    bo.send(open(archer.me)).await;
    archer.send(open(bo_id)).await;
    let offer = action(GameAction::TradeAddToTrade, &[archer.arrows, 0]);
    let offered = archer.ari.send(offer).await;
    assert!(!events(&offered, GameEvent::TradeAddToTrade as u32).is_empty());
    archer.send(change_mode(CombatMode::MISSLE)).await;
    archer.pass(1.5).await;
    archer.send(shoot(dummy.id, 0.0)).await;
    let seen = archer.pass(1.0).await;
    assert!(!seen.iter().any(|it| matches!(it, Flies(_))), "{seen:?}");
    assert_eq!(archer.arrows_left().await, 5);
}

/// Melee attacks need another stance, and shots this one.
#[tokio::test]
async fn attacks_have_to_fit_the_stance() {
    let dummy = dummy(1.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 5).await;
    let cancelled = [Done(WeenieError::ActionCancelled as u32)];
    let height = AttackHeight::Medium as u32;
    let punch = action(
        GameAction::CombatTargetedMeleeAttack,
        &[dummy.id, height, 0],
    );
    assert_eq!(archer.send(punch).await, cancelled);
    archer.send(change_mode(CombatMode::NON_COMBAT)).await;
    assert_eq!(archer.send(shoot(dummy.id, 0.0)).await, cancelled);
}

/// Retail sent every arrow in flight with the same colors as one in someone's pack.
#[tokio::test]
async fn an_arrow_has_its_colors_in_flight() {
    let dummy = dummy(15.0);
    let mut archer = Archer::new(std::slice::from_ref(&dummy), 5).await;
    let clothing = Clothing {
        fits: [(0x0200_0124, Changes::default())].into(),
        colors: [(
            4,
            Color {
                icon: 0,
                dyes: vec![Dye {
                    palettes: vec![0x0400_0BF6],
                    ranges: vec![(0, 0)],
                }],
            },
        )]
        .into(),
    };
    let tables = Tables {
        clothing: [(0x1000_034F, clothing)].into(),
        ..Tables::default()
    };
    archer.test.store.inner.set_look_tables(tables).unwrap();
    // The world learns about it when someone enters.
    archer.enter("bob", "Bo", &marksman()).await;
    let mut received = archer.ari.send(shoot(dummy.id, 0.5)).await;
    for _ in 0..200 {
        archer.test.server.wait_millis(10);
        archer.test.server.world.expire(archer.test.server.now());
        received.extend(archer.ari.pushed());
        if archer.ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(archer.ari.woken().await);
        }
    }
    let objects = received.iter().filter(|(it, _)| *it == CREATE_OBJECT);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let arrow = objects.find(|it| it.physics_description.velocity.is_some());
    let look = arrow.unwrap().object_description;
    assert_eq!(look.palette.unwrap().0, 0xBEF);
    let palettes = look.subpalettes.iter();
    let palettes = palettes.map(|it| (it.palette.0, it.offset, it.num_colors));
    assert_eq!(palettes.collect::<Vec<_>>(), [(0xBF6, 0, 0)]);
}
