//! Integration tests for monsters that cast spells. The messages and their order are
//! those that retail servers sent for Mud Golems in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{ChatFragmentType, Command, GameAction, StanceMode};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, ItemCreateObject, ItemDeleteObject,
    MovementSetObjectMovement,
};
use asheron_rs::types::{MovementData, Origin, SpellId};
use common::items::{SPAWN, SPAWN_CELL, read, stand_at};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::spells;
use gromnie_server_core::store::{MemoryStore, Store};

/// ACE's `PlayScript.Launch` and `PlayScript.Explode`
const LAUNCH: i32 = 4;
const EXPLODE: i32 = 5;

/// A Mud Golem that lives north of where characters enter the world. It always casts, and
/// nobody resists.
fn golem(away: f32) -> MonsterRecord {
    casting("Mud Golem", 64, away) // Shock Wave I
}

/// The same for any monster and one of its spells.
fn casting(name: &str, spell: u16, away: f32) -> MonsterRecord {
    let mut all = monsters::all().into_iter();
    let mut golem = all.find(|it| it.name == name).unwrap();
    golem.idles.clear();
    golem.spells.retain(|known| known.spell == spell);
    golem.spells[0].chance = 1.0;
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + away,
        z: SPAWN[2],
        // It looks south, at those who enter.
        qw: 0.0,
        qz: 1.0,
        war_magic: 1000,
        ..golem
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// The monster does this, this fast.
    Does(Command, f32, StanceMode),
    Stands(StanceMode),
    Swings,
    Runs,
    /// It turns to this player.
    Turns(u32),
    /// Something flies from here, this fast.
    Flies(u32, [f32; 3], [f32; 3]),
    /// The last is how strong it is.
    Effect(u32, i32, f32),
    Gone(u32),
    Reads(ChatFragmentType, String),
}
use Seen::*;

fn seen(received: &[Received], monster: &MonsterRecord) -> Vec<Seen> {
    let seen = received
        .iter()
        .filter_map(|(opcode, payload)| match *opcode {
            MOTION => {
                let event: MovementSetObjectMovement = read(payload);
                if event.object_id.0 != monster.id {
                    return None;
                }
                Some(match event.movement_data {
                    MovementData::Type0(motion) => {
                        assert_eq!(motion.autonomous, 0);
                        let state = motion.state;
                        match (state.forward_command, state.commands.is_empty()) {
                            (Some(Command::Reload), true) => return None,
                            (Some(command), true) => {
                                Does(command, state.forward_speed.unwrap(), motion.stance)
                            }
                            (None, true) => Stands(motion.stance),
                            _ => Swings,
                        }
                    }
                    MovementData::Type6(_) => Runs,
                    MovementData::Type8(turn) => {
                        assert_eq!(turn.stance, StanceMode::HandCombat);
                        assert_eq!(turn.turn_to_params.bitmember, 0x0041_EE0F);
                        assert_eq!(turn.turn_to_params.animation_speed, 1.0);
                        Turns(turn.target_id.0)
                    }
                    other => panic!("{other:?}"),
                })
            }
            CREATE_OBJECT => {
                let object: ItemCreateObject = read(payload);
                let body = object.physics_description;
                let speed = body.velocity?;
                let Origin { location, .. } = body.position.map(|it| Origin {
                    landcell: it.landcell,
                    location: it.frame.origin,
                })?;
                let bolt = (
                    object.weenie_description.name.as_str(),
                    object.weenie_description.spell_id,
                );
                // Shock Wave II has the number of level I too.
                let known = [("Shockwave", 64), ("Frost Bolt", 28)];
                let known = known.map(|(name, spell)| (name, Some(SpellId(spell))));
                assert!(known.contains(&bolt), "{bolt:?}");
                let start = [location.x, location.y, location.z];
                Some(Flies(
                    object.object_id.0,
                    start,
                    [speed.x, speed.y, speed.z],
                ))
            }
            DELETE_OBJECT => Some(Gone(read::<ItemDeleteObject>(payload).object_id.0)),
            0xF755 => {
                let effect: EffectsPlayScriptType = read(payload);
                Some(Effect(effect.object_id.0, effect.script_type, effect.speed))
            }
            0xF7E0 => {
                let text: CommunicationTextboxString = read(payload);
                Some(Reads(text.type_, text.text))
            }
            _ => None,
        });
    seen.collect()
}

struct Fight {
    server: Server,
    ari: Player,
    me: u32,
    monster: MonsterRecord,
}

impl Fight {
    async fn with(monster: MonsterRecord) -> Self {
        Self::in_store(MemoryStore::new(), monster).await
    }

    /// The player survives a lot. Whether they resist isn't up to chance.
    async fn in_store(store: MemoryStore, monster: MonsterRecord) -> Self {
        let store = Arc::new(store.with_monsters(vec![monster.clone()]));
        let server = Server::with_store(store.clone());
        let me = server.add("ari", "Ari").await;
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 10_000;
        stats.vitals[0].current = 10_000;
        // Magic Defense comes from focus and self, and is 500 with these.
        stats.attributes[4].innate = 1750;
        stats.attributes[5].innate = 1750;
        store.save_stats(me, &stats).await.unwrap();
        let mut ari = server.enter("ari", me).await;
        let loaded = GameAction::CharacterLoginCompleteNotification as u32;
        ari.send(game_action(loaded, &[])).await;
        ari.pushed();
        Self {
            server,
            ari,
            me,
            monster,
        }
    }

    /// Let a tenth of a second pass, as a host does.
    fn tick(&mut self) -> Vec<Seen> {
        self.server.wait_millis(100);
        self.server.world.expire(self.server.now());
        seen(&self.ari.pushed(), &self.monster)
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

fn is_cast(seen: &Seen) -> bool {
    matches!(seen, Does(Command::CastSpell, ..))
}

fn is_text(seen: &Seen) -> bool {
    matches!(seen, Reads(..))
}

#[tokio::test]
async fn a_golem_throws_a_shock_wave_at_a_player_whom_it_notices() {
    let golem = golem(10.0);
    let mut fight = Fight::with(golem.clone()).await;
    let begins = fight.until(is_cast);
    // It doesn't come any closer.
    let cast = Does(Command::CastSpell, 2.0, StanceMode::HandCombat);
    assert_eq!(begins, [Stands(StanceMode::HandCombat), cast]);

    let flies = fight.until(|it| matches!(it, Stands(_)));
    let [
        Flies(wave, start, speed),
        Effect(on, LAUNCH, 0.0),
        Stands(_),
    ] = flies[..]
    else {
        panic!("{flies:?}");
    };
    assert_eq!(on, wave);
    // Its line of flight comes from two thirds of the golem's height, 1.529 m, and goes a bit down. So it
    // starts a bit lower, right in front of the golem.
    assert!((start[2] - SPAWN[2] - 1.505).abs() < 0.001, "{start:?}");
    assert!((golem.y - start[1] - 0.784).abs() < 0.001, "{start:?}");
    assert!((13.0..15.0).contains(&-speed[1]), "{speed:?}");
    assert!(speed[0].abs() < 0.001 && speed[2] < 0.0, "{speed:?}");

    // It can begin the next one already.
    let mut hits = fight.until(is_text);
    hits.retain(|it| !is_cast(it));
    assert_eq!(hits[0], Effect(wave, EXPLODE, 0.0));
    assert!(
        matches!(hits[1], Effect(on, ..) if on == fight.me),
        "{hits:?}"
    );
    let Some(Reads(ChatFragmentType::Magic, text)) = hits.iter().find(|it| is_text(it)) else {
        panic!("{hits:?}");
    };
    let text = text.strip_prefix("Critical hit! ").unwrap_or(text);
    assert!(text.starts_with("Mud Golem "), "{text}");
    assert!(text.contains("es you for "), "{text}");
    assert!(text.ends_with(" points with Shock Wave I."), "{text}");

    // It goes on, and the wave is gone after 5 seconds.
    let more = fight.until(|it| *it == Gone(wave));
    assert!(more.iter().any(is_cast), "{more:?}");
    assert!(!more.contains(&Runs), "{more:?}");
}

/// In the captures, golems turned as fast as in their animation.
#[tokio::test]
async fn a_golem_turns_to_the_player_before_it_casts() {
    let golem = MonsterRecord {
        qw: 1.0,
        qz: 0.0,
        ..golem(10.0)
    };
    let mut fight = Fight::with(golem).await;
    let turns = Turns(fight.me);
    let begins = fight.until(|it| *it == turns);
    assert_eq!(begins, [Stands(StanceMode::HandCombat), turns]);
    let mut ticks = 1;
    let cast = loop {
        let seen = fight.tick();
        if !seen.is_empty() {
            break seen;
        }
        ticks += 1;
    };
    assert!(is_cast(&cast[0]), "{cast:?}");
    // Half a turn at 3 radians per second
    assert!((10..=11).contains(&ticks), "{ticks}");
    // It looks at the player now.
    let more = fight.until(|it| matches!(it, Stands(_)));
    assert!(more.iter().any(|it| matches!(it, Flies(..))), "{more:?}");
    let next = fight.until(is_cast);
    assert!(!next.iter().any(|it| matches!(it, Turns(_))), "{next:?}");
}

#[tokio::test]
async fn players_can_resist_the_spells_of_monsters() {
    let mut fight = Fight::with(MonsterRecord {
        war_magic: 0,
        ..golem(10.0)
    })
    .await;
    let told = fight.until(is_text);
    let text = "You resist the spell cast by Mud Golem".into();
    assert!(told.contains(&Reads(ChatFragmentType::Magic, text)));
}

#[tokio::test]
async fn a_spell_does_not_reach_someone_who_got_too_far_away() {
    let mut spells = spells::temporary().to_vec();
    for spell in &mut spells {
        (spell.range, spell.range_per_skill) = (10.0, 0.0);
    }
    let store = MemoryStore::new().with_spells(spells);
    let mut fight = Fight::in_store(store, golem(8.0)).await;
    fight.until(is_cast);
    let away = [SPAWN[0], SPAWN[1] - 4.0, SPAWN[2]];
    fight.ari.send(stand_at(2, away)).await;
    let told = fight.until(is_text);
    let text = "Mud Golem tried to cast a spell on you, but was too far away!";
    let expected = [
        Reads(ChatFragmentType::Magic, text.into()),
        Stands(StanceMode::HandCombat),
    ];
    assert_eq!(told[..2], expected, "{told:?}");
}

#[tokio::test]
async fn a_golem_that_does_not_cast_runs_and_swings() {
    let mut golem = golem(10.0);
    golem.spells[0].chance = 0.0;
    let mut fight = Fight::with(golem).await;
    let told = fight.until(|it| *it == Swings);
    assert_eq!(told, [Stands(StanceMode::HandCombat), Runs, Swings]);
}

/// In the captures, the Sludge Lord did up to 45 damage with this spell, and nobody read
/// one of level I from it.
#[tokio::test]
async fn a_sludge_lord_casts_a_shock_wave_of_level_two() {
    let lord = casting("Mud Golem Sludge Lord", 65, 10.0);
    let mut fight = Fight::with(lord.clone()).await;
    let flies = fight.until(|it| matches!(it, Flies(..)));
    let start = flies.iter().find_map(|it| match *it {
        Flies(wave, start, _) => Some((wave, start)),
        _ => None,
    });
    let (wave, start) = start.unwrap();
    // Those of level I are at 0.
    assert!(flies.contains(&Effect(wave, LAUNCH, 0.2)), "{flies:?}");
    // It's twice as big as its setup. The bolt's line of flight comes from 2.78 m
    // and goes down, so it starts lower.
    assert!((start[2] - SPAWN[2] - 2.592).abs() < 0.001, "{start:?}");
    assert!((lord.y - start[1] - 1.209).abs() < 0.001, "{start:?}");
    let hits = fight.until(is_text);
    assert!(hits.contains(&Effect(wave, EXPLODE, 0.2)), "{hits:?}");
    let Some(Reads(ChatFragmentType::Magic, text)) = hits.iter().find(|it| is_text(it)) else {
        panic!("{hits:?}");
    };
    let text = text.strip_prefix("Critical hit! ").unwrap_or(text);
    assert!(text.starts_with("Mud Golem Sludge Lord "), "{text}");
    assert!(text.ends_with(" points with Shock Wave II."), "{text}");
}

/// One golem in the captures cast it at least once, and ACE World has it cast that a third as
/// often as Shock Wave I.
#[tokio::test]
async fn a_golem_can_cast_a_shock_wave_of_level_two() {
    let mut fight = Fight::with(casting("Mud Golem", 65, 10.0)).await;
    let hits = fight.until(is_text);
    let Some(Reads(ChatFragmentType::Magic, text)) = hits.iter().find(|it| is_text(it)) else {
        panic!("{hits:?}");
    };
    assert!(text.ends_with(" points with Shock Wave II."), "{text}");
}

/// ACE's `PlayScript.HealthDownYellow`
const STAMINA_DOWN: i32 = 0x24;

/// In the captures, 8 of 9 players read this from golems, which hadn't lost any stamina.
#[tokio::test]
async fn a_golem_tries_to_drain_stamina() {
    let mut fight = Fight::with(casting("Mud Golem", 1249, 5.0)).await;
    let told = fight.until(is_text);
    let text =
        "You fail to affect your  stamina due to Mud Golem casting Drain Stamina Other I on you";
    let expected = [
        Stands(StanceMode::HandCombat),
        Does(Command::CastSpell, 2.0, StanceMode::HandCombat),
        Effect(fight.me, STAMINA_DOWN, 0.0),
        Reads(ChatFragmentType::Magic, text.into()),
        Stands(StanceMode::HandCombat),
    ];
    assert_eq!(told, expected);
}

#[tokio::test]
async fn players_can_resist_the_drain_of_a_golem() {
    let mut fight = Fight::with(MonsterRecord {
        war_magic: 0,
        ..casting("Mud Golem", 1249, 5.0)
    })
    .await;
    let told = fight.until(is_text);
    let text = "You resist the spell cast by Mud Golem".into();
    assert!(told.contains(&Reads(ChatFragmentType::Magic, text)));
    assert!(!told.contains(&Effect(fight.me, STAMINA_DOWN, 0.0)));
}

/// Each spell costs what it costs players. In the captures, no golem got that far.
#[tokio::test]
async fn a_golem_without_mana_runs_and_swings() {
    let mut fight = Fight::with(MonsterRecord {
        mana: 12,
        ..golem(8.0)
    })
    .await;
    let told = fight.until(|it| *it == Swings);
    // Each took 5.
    assert_eq!(told.iter().filter(|it| is_cast(it)).count(), 2, "{told:?}");
    assert!(told.contains(&Runs));
}

/// In the captures, it kept the arrow in its hand, and everything took longer than without a
/// bow: 1.9 seconds until the bolt left, and 3.8 more until it aimed.
#[tokio::test]
async fn a_shadow_child_casts_between_its_shots() {
    // Frost Bolt I
    let mut fight = Fight::with(casting("Small Shadow Child", 28, 10.0)).await;
    let cast = Does(Command::CastSpell, 2.0, StanceMode::BowCombat);
    let begins = fight.until(is_cast);
    // It stands ready once it has raised the bow, and once the arrow is in its hand.
    let ready = || Stands(StanceMode::BowCombat);
    assert_eq!(begins, [ready(), ready(), cast]);
    let mut ticks = 0;
    let flies = loop {
        let seen = fight.tick();
        ticks += 1;
        if !seen.is_empty() {
            break seen;
        }
    };
    assert!((19..=20).contains(&ticks), "{ticks}");
    assert!(
        matches!(flies[..], [Flies(..), Effect(_, LAUNCH, 0.0), Stands(_)]),
        "{flies:?}"
    );
    ticks = 0;
    while !fight.tick().iter().any(is_cast) {
        ticks += 1;
    }
    assert!((37..=39).contains(&ticks), "{ticks}");
}

/// Its setup is for several golems, and only the textures make it one of mud.
#[tokio::test]
async fn a_golem_has_its_own_textures() {
    let golem = golem(10.0);
    let store = MemoryStore::new().with_monsters(vec![golem.clone()]);
    let server = Server::with_store(Arc::new(store));
    let me = server.add("ari", "Ari").await;
    let received = server.log_in("ari").await.enter(me).await;
    let objects = received.iter().filter(|(it, _)| *it == CREATE_OBJECT);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let object = objects.find(|it| it.object_id.0 == golem.id).unwrap();
    let looks = object.object_description;
    assert_eq!(looks.palette.map(|id| id.0), Some(0xF46));
    assert_eq!((looks.texture_count, looks.model_count), (11, 0));
    let changes = looks.tm_changes.iter();
    let changes: Vec<_> = changes
        .map(|it| (it.part_index, it.old_tex_id.0, it.new_tex_id.0))
        .collect();
    assert_eq!(changes[..2], [(0, 0x18BA, 0x18B7), (0, 0x18BB, 0x18B8)]);
    let parts = changes[2..].iter().map(|it| {
        assert_eq!((it.1, it.2), (0x18BC, 0x18B9));
        it.0
    });
    assert!(parts.eq([1, 2, 4, 5, 7, 8, 9, 11, 12]));
    assert_eq!(object.physics_description.scale, Some(1.1));
}
