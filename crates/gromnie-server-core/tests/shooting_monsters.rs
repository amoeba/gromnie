//! Integration tests for monsters that shoot. The messages and their order are those that
//! retail servers sent for Small Shadow Children in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{
    Command, DamageType, EquipMask, GameAction, GameEvent, ParentLocation, Sound, StanceMode,
};
use asheron_rs::gameevents::{
    CombatHandleDefenderNotificationEvent, CombatHandleEvasionDefenderNotificationEvent,
};
use asheron_rs::messages::s2c::{
    EffectsSoundEvent, InventoryPickupEvent, ItemCreateObject, ItemDeleteObject,
    MovementSetObjectMovement,
};
use asheron_rs::types::MovementData;
use common::items::{SPAWN, SPAWN_CELL, Test, put, read, stand_at, tell, wear};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};

const YUMI: u32 = 23735;
const ARROW: u32 = 31717;

/// A Small Shadow Child north of where characters enter the world. It always hits.
fn child(away: f32) -> MonsterRecord {
    let [.., child, _] = temporary();
    MonsterRecord {
        spells: Vec::new(),
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + away,
        z: SPAWN[2],
        // It looks south, at those who enter.
        qw: 0.0,
        qz: 1.0,
        melee_attack: 100_000,
        ..child
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Does(Command),
    Stands(StanceMode),
    Runs,
    /// It turns to this player.
    Turns(u32),
    /// The monster has something of this class in a hand.
    Holds(u32, ParentLocation),
    PutsAway,
    Shoots,
    /// An arrow flies from here, this fast.
    Flies(u32, [f32; 3], [f32; 3]),
    Gone(u32),
    Hurt(String, DamageType, u32),
    Evaded(String),
}
use Seen::*;

struct Fight {
    server: Server,
    ari: Player,
    me: u32,
    monster: MonsterRecord,
    /// What it holds at the moment, by ID, and the class of each.
    held: Vec<(u32, u32)>,
    has_appeared: bool,
}

impl Fight {
    /// The player survives a lot.
    async fn with(monster: MonsterRecord) -> Self {
        let store = Arc::new(MemoryStore::new().with_monsters(vec![monster.clone()]));
        let server = Server::with_store(store.clone());
        let me = server.add("ari", "Ari").await;
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 10_000;
        stats.vitals[0].current = 10_000;
        // Missile Defense comes from quickness and coordination, and is 500 with these.
        stats.attributes[2].innate = 1250;
        stats.attributes[3].innate = 1250;
        store.save_stats(me, &stats).await.unwrap();
        let mut ari = server.log_in("ari").await;
        let received = ari.enter(me).await;
        let loaded = GameAction::CharacterLoginCompleteNotification as u32;
        ari.send(game_action(loaded, &[])).await;
        let mut fight = Self {
            server,
            ari,
            me,
            monster,
            held: Vec::new(),
            has_appeared: false,
        };
        // It has the bow in its hand at peace too.
        assert_eq!(
            fight.those_of_it(&received),
            [Holds(YUMI, ParentLocation::LeftHand)]
        );
        assert!(fight.has_appeared);
        fight
    }

    fn those_of_it(&mut self, received: &[Received]) -> Vec<Seen> {
        received.iter().filter_map(|it| self.one(it)).collect()
    }

    /// Run this far to the west from where characters enter the world.
    async fn run(&mut self, from: u32, to: u32) -> Vec<Seen> {
        let mut seen = Vec::new();
        for far in (from..to).step_by(5).map(|far| far + 5) {
            let place = [SPAWN[0] - far as f32, SPAWN[1], SPAWN[2]];
            let received = self.ari.send(stand_at(far + 1, place)).await;
            seen.extend(self.those_of_it(&received));
            for _ in 0..10 {
                seen.extend(self.tick());
            }
        }
        seen
    }

    fn one(&mut self, (opcode, payload): &Received) -> Option<Seen> {
        Some(match *opcode {
            MOTION => {
                let event: MovementSetObjectMovement = read(payload);
                if event.object_id.0 != self.monster.id {
                    return None;
                }
                let motion = match event.movement_data {
                    MovementData::Type0(motion) => motion,
                    MovementData::Type8(turn) => {
                        assert_eq!(turn.stance, StanceMode::BowCombat);
                        assert_eq!(turn.turn_to_params.bitmember, 0x1F09_EE0F);
                        assert_eq!(turn.turn_to_params.animation_speed, 1.0);
                        return Some(Turns(turn.target_id.0));
                    }
                    _ => return Some(Runs),
                };
                match motion.state.forward_command {
                    Some(command) => {
                        assert_eq!(motion.stance, StanceMode::BowCombat);
                        Does(command)
                    }
                    None => Stands(motion.stance),
                }
            }
            CREATE_OBJECT => {
                let object: ItemCreateObject = read(payload);
                let id = object.object_id.0;
                let class = object.weenie_description.weenie_class_id.0;
                let body = object.physics_description;
                if id == self.monster.id {
                    // All 334 in the captures were half transparent.
                    assert_eq!(body.translucency, Some(0.5));
                    assert_eq!(body.flags & 0x4_0000, 0x4_0000);
                    self.has_appeared = true;
                    return None;
                }
                // What it holds isn't.
                assert_eq!(body.translucency, None);
                if let Some(by) = body.parent_id {
                    assert_eq!(by.0, self.monster.id);
                    assert_eq!(object.weenie_description.wielder_id, Some(by));
                    // The child is half as big as people, but its bow isn't.
                    assert_eq!(body.scale, (class == YUMI).then_some(1.1));
                    self.held.push((id, class));
                    return Some(Holds(class, body.parent_location.unwrap()));
                }
                let speed = body.velocity?;
                assert_eq!(class, ARROW);
                let start = body.position?.frame.origin;
                Flies(id, [start.x, start.y, start.z], [speed.x, speed.y, speed.z])
            }
            0xF74A => {
                let id = read::<InventoryPickupEvent>(payload).object_id.0;
                let before = self.held.len();
                self.held.retain(|(held, _)| *held != id);
                assert_eq!(self.held.len() + 1, before);
                PutsAway
            }
            DELETE_OBJECT => Gone(read::<ItemDeleteObject>(payload).object_id.0),
            0xF750 => {
                let sound: EffectsSoundEvent = read(payload);
                if sound.sound_type != Sound::BowRelease {
                    return None;
                }
                assert_eq!(sound.object_id.0, self.monster.id);
                Shoots
            }
            GAME_EVENT => {
                let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                let payload = &payload[12..];
                if event == GameEvent::CombatHandleDefenderNotificationEvent as u32 {
                    let hit: CombatHandleDefenderNotificationEvent = read(payload);
                    Hurt(hit.attacker_name, hit.type_, hit.damage)
                } else if event == GameEvent::CombatHandleEvasionDefenderNotificationEvent as u32 {
                    let hit: CombatHandleEvasionDefenderNotificationEvent = read(payload);
                    Evaded(hit.attacker_name)
                } else {
                    return None;
                }
            }
            _ => return None,
        })
    }

    fn seen(&mut self) -> Vec<Seen> {
        let received = self.ari.pushed();
        self.those_of_it(&received)
    }

    /// Let a tenth of a second pass, as a host does.
    fn tick(&mut self) -> Vec<Seen> {
        self.server.wait_millis(100);
        self.server.world.expire(self.server.now());
        self.seen()
    }

    /// Go on until something happens that `is_last`, for 20 seconds at most.
    fn until(&mut self, is_last: impl Fn(&Seen) -> bool) -> Vec<Seen> {
        let mut all = Vec::new();
        for _ in 0..200 {
            all.extend(self.tick());
            if all.iter().any(&is_last) {
                return all;
            }
        }
        panic!("{all:?}");
    }
}

fn flies(seen: &Seen) -> bool {
    matches!(seen, Flies(..))
}

#[tokio::test]
async fn a_shadow_child_shoots_at_a_player_whom_it_notices() {
    let child = child(10.0);
    let mut fight = Fight::with(child.clone()).await;
    let begins = fight.until(flies);
    let begins = &begins[..=begins.iter().position(flies).unwrap()];
    let [.., Flies(arrow, start, speed)] = begins[..] else {
        panic!("{begins:?}");
    };
    let ready = || Stands(StanceMode::BowCombat);
    // It doesn't come any closer.
    assert_eq!(
        begins[..begins.len() - 1],
        [
            ready(),
            Does(Command::Reload),
            ready(),
            Holds(ARROW, ParentLocation::RightHand),
            Does(Command::AimHigh15),
            Does(Command::Reload),
            Shoots,
        ],
    );
    // As in the captures, where it was 0.6 to 0.7 m above the ground.
    assert!((0.55..0.75).contains(&(start[2] - SPAWN[2])), "{start:?}");
    assert!(child.y > start[1], "{start:?}");
    let speed = speed.iter().map(|part| part * part).sum::<f32>().sqrt();
    assert!((25.0..27.3).contains(&speed), "{speed}");

    let is_hit = |it: &Seen| matches!(it, Hurt(..));
    let hits = fight.until(is_hit);
    let hit = hits.iter().find(|it| is_hit(it)).unwrap();
    let Hurt(name, DamageType::PIERCING, damage) = hit else {
        panic!("{hit:?}");
    };
    assert_eq!(name, "Small Shadow Child");
    // Between 6.75 and 9, times 1.5 for the bow and 1.2 for coordination, and twice the most
    // of that for a critical hit
    assert!((12..=16).contains(damage) || *damage == 32, "{damage}");
    assert!(hits.contains(&Gone(arrow)));

    // The next one is on the bow, and then it goes on.
    let next = fight.until(flies);
    let next: Vec<_> = hits.into_iter().chain(next).collect();
    let nocked = next
        .iter()
        .position(|it| *it == Holds(ARROW, ParentLocation::RightHand));
    let aims = next.iter().position(|it| *it == Does(Command::AimHigh15));
    assert!(nocked.unwrap() < aims.unwrap(), "{next:?}");
    assert!(!next.contains(&Runs), "{next:?}");
}

/// As in the captures, it takes the arrow into its hand first, waits, and then turns as fast
/// as in its animation.
#[tokio::test]
async fn a_shadow_child_turns_to_the_player_before_it_aims() {
    let mut fight = Fight::with(MonsterRecord {
        qw: 1.0,
        qz: 0.0,
        ..child(10.0)
    })
    .await;
    let turns = Turns(fight.me);
    let begins = fight.until(|it| *it == turns);
    let ready = || Stands(StanceMode::BowCombat);
    let nocked = Holds(ARROW, ParentLocation::RightHand);
    assert_eq!(
        begins,
        [ready(), Does(Command::Reload), ready(), nocked, turns]
    );
    let mut ticks = 1;
    let aims = loop {
        let seen = fight.tick();
        if !seen.is_empty() {
            break seen;
        }
        ticks += 1;
    };
    assert_eq!(aims, [Does(Command::AimHigh15)]);
    // Half a turn at 1.5 radians per second
    assert!((20..=22).contains(&ticks), "{ticks}");
    // It looks at the player now.
    fight.until(flies);
    let next = fight.until(flies);
    assert!(!next.iter().any(|it| matches!(it, Turns(_))), "{next:?}");
}

#[tokio::test]
async fn players_can_evade_the_arrows_of_monsters() {
    let mut fight = Fight::with(MonsterRecord {
        melee_attack: 0,
        ..child(10.0)
    })
    .await;
    let hits = fight.until(|it| matches!(it, Evaded(_) | Hurt(..)));
    assert!(
        hits.contains(&Evaded("Small Shadow Child".into())),
        "{hits:?}"
    );
}

/// In the captures, most of them did that when the player was about 29 m away.
#[tokio::test]
async fn a_shadow_child_gives_up_someone_who_got_too_far_away() {
    let mut fight = Fight::with(child(10.0)).await;
    fight.until(flies);
    // It notices nobody 22 m away, but goes on with a fight.
    let near = fight.run(0, 20).await;
    assert!(!near.contains(&Stands(StanceMode::NonCombat)), "{near:?}");
    fight.until(flies);
    let mut end = fight.run(20, 30).await;
    while !end.contains(&Stands(StanceMode::NonCombat)) {
        end.extend(fight.tick());
        assert!(end.len() < 100, "{end:?}");
    }
    assert!(!end.contains(&Runs), "{end:?}");
    end.extend(fight.tick());
    let [(_, YUMI)] = fight.held[..] else {
        panic!("{:?}", fight.held);
    };
    let mut more: Vec<Seen> = (0..50).flat_map(|_| fight.tick()).collect();
    more.retain(|it| !matches!(it, Gone(_) | Hurt(..))); // The last arrow arrives.
    assert_eq!(more, []);
}

#[tokio::test]
async fn nobody_gets_what_a_shadow_child_holds() {
    let mut fight = Fight::with(child(3.0)).await;
    fight.until(|it| *it == Holds(ARROW, ParentLocation::RightHand));
    let held = fight.held.clone();
    assert_eq!(held.len(), 2);
    let before = fight.server.store.list_items(fight.me).await.unwrap();
    for (id, _) in held {
        fight.ari.send(put(id, fight.me, 0)).await;
        for slots in [EquipMask::MISSILE_WEAPON, EquipMask::AMMUNITION] {
            fight.ari.send(wear(id, slots)).await;
        }
    }
    let after = fight.server.store.list_items(fight.me).await.unwrap();
    assert_eq!(after, before);
    // It still has both.
    fight.until(flies);
}

/// No player can get one. Even if somebody had one, they couldn't shoot with it.
#[tokio::test]
async fn players_cannot_hold_the_bow_of_a_shadow_child() {
    let test = Test::new().await;
    let bow = test.give(YUMI, 1).await;
    let mut ari = test.play().await;
    let before = test.has().await;
    tell(&mut ari, wear(bow, EquipMask::MISSILE_WEAPON)).await;
    assert_eq!(test.has().await, before);
}
